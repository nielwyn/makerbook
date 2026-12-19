package store

import (
	"context"
	"encoding/json"
	"errors"
	"strings"
	"sync"
	"testing"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func newRun(t *testing.T, s *Store, user uuid.UUID) BacktestRun {
	t.Helper()
	r, err := s.CreateBacktest(context.Background(), user, BacktestCreate{
		Kind: "dca", Symbol: "BTCUSDT", Interval: "1h", Params: []byte(`{}`), RiskLimits: []byte(riskJSON),
		StartMs: 0, EndMs: 86_400_000, InitialQuote: dec("1000"), FeeMakerBps: dec("7.5"), FeeTakerBps: dec("10"), SlippageBps: dec("1"),
	})
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func TestBacktestLifecycle(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	other := seedUser(t, pool, "x@y.z")
	r := newRun(t, s, user)
	if r.Status != "queued" || !r.FeeMakerBps.Equal(dec("7.5")) || r.Metrics != nil || r.StartedMs != nil {
		t.Fatalf("created %+v", r)
	}
	b, _ := json.Marshal(r)
	var m map[string]any
	_ = json.Unmarshal(b, &m)
	if m["metrics"] != nil || m["fee_maker_bps"] != "7.5" || !strings.Contains(string(b), `"end_ms":86400000,`) {
		t.Fatalf("json %s", b)
	}
	if _, err := s.GetBacktest(ctx, other, r.ID); !errors.Is(err, ErrNotFound) {
		t.Fatal("other user sees run")
	}
	claimed, err := s.ClaimQueuedBacktest(ctx)
	if err != nil || claimed.ID != r.ID || claimed.Status != "running" || claimed.StartedMs == nil {
		t.Fatalf("claim %+v %v", claimed, err)
	}
	if _, err := s.ClaimQueuedBacktest(ctx); !errors.Is(err, ErrNotFound) {
		t.Fatalf("empty claim: %v", err)
	}
	if err := s.UpdateBacktestProgress(ctx, r.ID, 10, 24); err != nil {
		t.Fatal(err)
	}
	pts := []*enginepb.EquityPoint{{TsMs: 0, Equity: "1000"}, {TsMs: 3_600_000, Equity: "1001.5"}, {TsMs: 7_200_000, Equity: "999"}}
	if n, err := s.InsertEquity(ctx, r.ID, pts); err != nil || n != 3 {
		t.Fatalf("equity %d %v", n, err)
	}
	if _, err := s.InsertEquity(ctx, r.ID, []*enginepb.EquityPoint{{Equity: "x"}}); err == nil {
		t.Fatal("bad equity accepted")
	}
	fill := func(seq uint32) *enginepb.BacktestFill {
		return &enginepb.BacktestFill{Seq: seq, Fill: &enginepb.Fill{FillId: "1", ClientOrderId: "bt-x", Symbol: "BTCUSDT",
			Side: enginepb.Side_SIDE_BUY, Price: "100", Qty: "0.1", Fee: "0.0075", FeeAsset: "USDT",
			Liquidity: enginepb.Liquidity_LIQUIDITY_MAKER, Mode: enginepb.Mode_MODE_BACKTEST, TsMs: int64(seq) * 1000}}
	}
	if err := s.InsertBacktestFills(ctx, r.ID, []*enginepb.BacktestFill{fill(0), fill(1)}); err != nil {
		t.Fatal(err)
	}
	if err := s.InsertBacktestFills(ctx, r.ID, []*enginepb.BacktestFill{fill(1), fill(2)}); err != nil {
		t.Fatal(err)
	}
	eq, err := s.ListEquity(ctx, user, r.ID)
	if err != nil || len(eq) != 3 || eq[1].TsMs != 3_600_000 || !eq[1].Equity.Equal(dec("1001.5")) {
		t.Fatalf("list equity %v %v", eq, err)
	}
	if eq, _ := s.ListEquity(ctx, other, r.ID); len(eq) != 0 {
		t.Fatal("other user sees equity")
	}
	fills, err := s.ListBacktestFills(ctx, user, r.ID)
	if err != nil || len(fills) != 3 || fills[2].FillID != "2" || fills[0].Mode != "backtest" || fills[0].Symbol != "BTCUSDT" {
		t.Fatalf("fills %v %v", fills, err)
	}
	metrics := &enginepb.BacktestMetrics{InitialEquity: "1000", FinalEquity: "999", TotalReturnPct: "-0.1", BuyHoldReturnPct: "1",
		MaxDrawdownPct: "0.25", SharpeRatio: "0", NumTrades: 3, WinRatePct: "0", FeesPaid: "0.0225", ExposurePct: "50"}
	done, err := s.FinishBacktest(ctx, r.ID, "done", metrics, nil)
	if err != nil || done.Status != "done" || done.FinishedMs == nil || done.ProcessedCandles != 10 || done.TotalCandles != 24 {
		t.Fatalf("finish %+v %v", done, err)
	}
	var mm map[string]any
	if err := json.Unmarshal(done.Metrics, &mm); err != nil || mm["fees_paid"] != "0.0225" || !strings.Contains(string(done.Metrics), `"num_trades": 3`) {
		t.Fatalf("metrics %s", done.Metrics)
	}
	if _, err := s.FinishBacktest(ctx, r.ID, "failed", nil, nil); !errors.Is(err, ErrConflict) {
		t.Fatalf("finish twice: %v", err)
	}
	if _, err := s.FinishBacktest(ctx, uuid.New(), "failed", nil, nil); !errors.Is(err, ErrNotFound) {
		t.Fatalf("finish missing: %v", err)
	}
	if _, err := s.FinishBacktest(ctx, r.ID, "queued", nil, nil); err == nil {
		t.Fatal("bad status accepted")
	}
	if err := s.UpdateBacktestProgress(ctx, r.ID, 1, 1); !errors.Is(err, ErrNotFound) {
		t.Fatalf("progress after finish: %v", err)
	}
	if _, err := s.CancelQueued(ctx, user, r.ID); !errors.Is(err, ErrConflict) {
		t.Fatalf("cancel finished: %v", err)
	}

	q := newRun(t, s, user)
	c, err := s.CancelQueued(ctx, user, q.ID)
	if err != nil || c.Status != "canceled" || c.FinishedMs == nil {
		t.Fatalf("cancel %+v %v", c, err)
	}
	if _, err := s.CancelQueued(ctx, other, q.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("cancel other: %v", err)
	}

	// failed on startup
	f := newRun(t, s, user)
	if _, err := s.ClaimQueuedBacktest(ctx); err != nil {
		t.Fatal(err)
	}
	if n, err := s.FailRunningOnStartup(ctx); err != nil || n != 1 {
		t.Fatalf("fail running %d %v", n, err)
	}
	got, _ := s.GetBacktestByID(ctx, f.ID)
	if got.Status != "failed" || got.Error == nil || *got.Error != "api restarted" {
		t.Fatalf("failed run %+v", got)
	}

	// list newest first with cursor
	list, next, err := s.ListBacktests(ctx, user, 2, nil)
	if err != nil || len(list) != 2 || next == nil || list[0].CreatedMs < list[1].CreatedMs {
		t.Fatalf("list %v %v %v", list, next, err)
	}
	all, next, _ := s.ListBacktests(ctx, user, 0, nil)
	if len(all) != 3 || next != nil {
		t.Fatalf("all %d", len(all))
	}
}

func TestClaimQueuedBacktestConcurrent(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	const runs = 20
	for i := 0; i < runs; i++ {
		newRun(t, s, user)
	}
	var mu sync.Mutex
	seen := map[uuid.UUID]int{}
	var wg sync.WaitGroup
	for w := 0; w < 2; w++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for {
				r, err := s.ClaimQueuedBacktest(ctx)
				if errors.Is(err, ErrNotFound) {
					return
				}
				if err != nil {
					t.Error(err)
					return
				}
				mu.Lock()
				seen[r.ID]++
				mu.Unlock()
			}
		}()
	}
	wg.Wait()
	if len(seen) != runs {
		t.Fatalf("claimed %d distinct of %d", len(seen), runs)
	}
	for id, n := range seen {
		if n != 1 {
			t.Fatalf("run %s claimed %d times", id, n)
		}
	}
}
