package jobs

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/shopspring/decimal"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

type env struct {
	f    *testengine.Fake
	s    *store.Store
	r    *Runner
	user uuid.UUID
}

func setup(t *testing.T) *env {
	t.Helper()
	s := testengine.NewStore(t)
	f := testengine.Start(t)
	c, err := grpcclient.Dial(f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	r := NewRunner(c, s, ws.NewHub(nil))
	r.poll = 10 * time.Millisecond
	return &env{f: f, s: s, r: r, user: testengine.SeedUser(t, s, "bt@example.com", "pw-123456")}
}

func (e *env) start(t *testing.T) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { e.r.Run(ctx); close(done) }()
	t.Cleanup(func() { cancel(); <-done })
}

func (e *env) create(t *testing.T) store.BacktestRun {
	t.Helper()
	d := decimal.RequireFromString
	run, err := e.s.CreateBacktest(context.Background(), e.user, store.BacktestCreate{
		Kind: "dca", Symbol: "BTCUSDT", Interval: "1m",
		Params:     []byte(`{"quote_amount":"10","every_n_candles":1,"max_buys":null,"limit_offset_bps":"5"}`),
		RiskLimits: []byte(`{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50","max_drawdown_pct":"20","max_open_orders":3}`),
		StartMs:    1_700_000_000_000, EndMs: 1_700_000_600_000, InitialQuote: d("1000"),
		FeeMakerBps: d("10"), FeeTakerBps: d("10"), SlippageBps: d("0"),
	})
	if err != nil {
		t.Fatal(err)
	}
	return run
}

func (e *env) waitStatus(t *testing.T, id uuid.UUID, want string) store.BacktestRun {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		run, err := e.s.GetBacktest(context.Background(), e.user, id)
		if err == nil && run.Status == want {
			return run
		}
		if time.Now().After(deadline) {
			t.Fatalf("run %s: status %q, want %q (%v)", id, run.Status, want, err)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestRunnerDone(t *testing.T) {
	e := setup(t)
	reg := prometheus.NewRegistry()
	e.r.SetMetrics(metrics.New(reg))
	run := e.create(t)
	e.start(t)
	got := e.waitStatus(t, run.ID, "done")
	scrapeUntil(t, reg, `makerbook_api_backtests_total{status="running"} 1`, `makerbook_api_backtests_total{status="done"} 1`)
	if got.Metrics == nil || got.ProcessedCandles != 2 || got.TotalCandles != 2 || got.FinishedMs == nil {
		t.Fatalf("run %+v", got)
	}
	eq, err := e.s.ListEquity(context.Background(), e.user, run.ID)
	if err != nil || len(eq) != 2 || !eq[1].Equity.Equal(decimal.RequireFromString("1001.5")) {
		t.Fatalf("equity %+v %v", eq, err)
	}
	fills, err := e.s.ListBacktestFills(context.Background(), e.user, run.ID)
	if err != nil || len(fills) != 1 {
		t.Fatalf("fills %+v %v", fills, err)
	}
	reqs := e.f.Backtests()
	if len(reqs) != 1 || reqs[0].GetRunId() != run.ID.String() || reqs[0].GetKind() != enginepb.StrategyKind_STRATEGY_KIND_DCA ||
		reqs[0].GetFeeMakerBps() != "10" || reqs[0].GetRiskLimits().GetMaxOpenOrders() != 3 {
		t.Fatalf("request %+v", reqs)
	}
}

func TestRunnerFailed(t *testing.T) {
	e := setup(t)
	e.f.BacktestFunc = func(*enginepb.RunBacktestRequest, enginepb.EngineService_RunBacktestServer) error {
		return status.Error(codes.InvalidArgument, "bad params_json")
	}
	run := e.create(t)
	e.start(t)
	got := e.waitStatus(t, run.ID, "failed")
	if got.Error == nil || *got.Error != "engine: InvalidArgument: bad params_json" || got.Metrics != nil {
		t.Fatalf("run %+v", got)
	}
}

func TestRunnerNoResultFails(t *testing.T) {
	e := setup(t)
	e.f.BacktestFunc = func(*enginepb.RunBacktestRequest, enginepb.EngineService_RunBacktestServer) error { return nil }
	run := e.create(t)
	e.start(t)
	e.waitStatus(t, run.ID, "failed")
}

func TestRunnerCancelQueued(t *testing.T) {
	e := setup(t)
	run := e.create(t)
	ok, err := e.r.Cancel(context.Background(), run.ID)
	if err != nil || !ok {
		t.Fatalf("cancel: %v %v", ok, err)
	}
	e.waitStatus(t, run.ID, "canceled")
	// Finished → false.
	if ok, err := e.r.Cancel(context.Background(), run.ID); err != nil || ok {
		t.Fatalf("second cancel: %v %v", ok, err)
	}
	if _, err := e.r.Cancel(context.Background(), uuid.New()); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("missing: %v", err)
	}
}

func TestRunnerCancelRunning(t *testing.T) {
	e := setup(t)
	started := make(chan struct{})
	e.f.BacktestFunc = func(_ *enginepb.RunBacktestRequest, st enginepb.EngineService_RunBacktestServer) error {
		if err := st.Send(&enginepb.BacktestUpdate{Update: &enginepb.BacktestUpdate_Progress{
			Progress: &enginepb.BacktestProgress{ProcessedCandles: 1, TotalCandles: 10}}}); err != nil {
			return err
		}
		close(started)
		<-st.Context().Done()
		return st.Context().Err()
	}
	run := e.create(t)
	e.start(t)
	<-started
	deadline := time.Now().Add(5 * time.Second)
	for r := e.waitStatus(t, run.ID, "running"); r.ProcessedCandles != 1; r = e.waitStatus(t, run.ID, "running") {
		if time.Now().After(deadline) {
			t.Fatal("progress not stored")
		}
		time.Sleep(5 * time.Millisecond)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	ok, err := e.r.Cancel(ctx, run.ID)
	if err != nil || !ok {
		t.Fatalf("cancel: %v %v", ok, err)
	}
	got, err := e.s.GetBacktest(ctx, e.user, run.ID)
	if err != nil || got.Status != "canceled" || got.ProcessedCandles != 1 {
		t.Fatalf("run %+v %v", got, err)
	}
}

// scrapeUntil polls reg's /metrics text until it contains every want (5 s deadline).
func scrapeUntil(t *testing.T, reg *prometheus.Registry, want ...string) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for {
		rec := httptest.NewRecorder()
		metrics.Handler(reg).ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
		out, missing := rec.Body.String(), ""
		for _, w := range want {
			if !strings.Contains(out, w) {
				missing = w
				break
			}
		}
		if missing == "" {
			return
		}
		if time.Now().After(deadline) {
			t.Fatalf("metrics missing %q in\n%s", missing, out)
		}
		time.Sleep(5 * time.Millisecond)
	}
}
