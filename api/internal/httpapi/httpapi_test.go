package httpapi

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/shopspring/decimal"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/jobs"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

const (
	email    = "admin@example.com"
	password = "change-me-now"
	riskJSON = `{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50","max_drawdown_pct":"20","max_open_orders":3}`
	dcaJSON  = `{"quote_amount":"10","every_n_candles":1,"max_buys":null,"limit_offset_bps":"5"}`
)

// syncBuf is a goroutine-safe log sink.
type syncBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (s *syncBuf) Write(p []byte) (int, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.Write(p)
}

func (s *syncBuf) String() string {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.b.String()
}

type env struct {
	t      *testing.T
	srv    *httptest.Server
	s      *store.Store
	f      *testengine.Fake
	status *grpcclient.StatusTracker
	user   uuid.UUID
	token  string
	logs   *syncBuf
	reg    *prometheus.Registry
}

func newEnv(t *testing.T) *env {
	t.Helper()
	s := testengine.NewStore(t)
	f := testengine.Start(t)
	c, err := grpcclient.Dial(f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return newEnvWith(t, s, f, c)
}

func newEnvWith(t *testing.T, s *store.Store, f *testengine.Fake, e grpcclient.Engine) *env {
	t.Helper()
	return newEnvVenue(t, s, f, e, "")
}

// newEnvVenue is newEnvWith with Cfg.Venue set (mainnet tests).
func newEnvVenue(t *testing.T, s *store.Store, f *testengine.Fake, e grpcclient.Engine, venue string) *env {
	t.Helper()
	logs := &syncBuf{}
	log := slog.New(slog.NewJSONHandler(logs, &slog.HandlerOptions{Level: slog.LevelDebug}))
	hub := ws.NewHub(log)
	tr := grpcclient.NewStatusTracker()
	runner := jobs.NewRunner(e, s, hub)
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { runner.Run(ctx); close(done) }()
	t.Cleanup(func() { cancel(); <-done })
	cfg := config.Config{
		JWTSecret: []byte("0123456789abcdef0123456789abcdef"), CORSOrigin: "http://localhost:5173", DefaultMode: "paper",
		Venue: venue, MainnetCapQuote: decimal.NewFromInt(20),
	}
	reg := prometheus.NewRegistry()
	h := NewRouter(Deps{
		Store: s, Engine: e, Hub: hub, Status: tr, Markets: grpcclient.NewMarketManager(e, s, hub), Jobs: runner, Cfg: cfg, Log: log,
		Metrics: metrics.New(reg),
	})
	srv := httptest.NewServer(h)
	t.Cleanup(srv.Close)
	en := &env{t: t, srv: srv, s: s, f: f, status: tr, logs: logs, reg: reg}
	en.user = testengine.SeedUser(t, s, email, password)
	var out loginOut
	en.do("POST", "/api/auth/login", "", `{"email":"`+email+`","password":"`+password+`"}`, http.StatusOK, &out)
	en.token = out.Token
	return en
}

// do sends a request (token "" = none) and checks the status; out (if non-nil) gets the JSON body.
// It returns the raw body.
func (e *env) do(method, path, token, body string, want int, out any) string {
	e.t.Helper()
	var rd io.Reader
	if body != "" {
		rd = strings.NewReader(body)
	}
	req, err := http.NewRequest(method, e.srv.URL+path, rd)
	if err != nil {
		e.t.Fatal(err)
	}
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	if body != "" {
		req.Header.Set("Content-Type", "application/json")
	}
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		e.t.Fatal(err)
	}
	defer func() { _ = resp.Body.Close() }()
	b, _ := io.ReadAll(resp.Body)
	if resp.StatusCode != want {
		e.t.Fatalf("%s %s: status %d want %d: %s", method, path, resp.StatusCode, want, b)
	}
	if out != nil {
		if err := json.Unmarshal(b, out); err != nil {
			e.t.Fatalf("%s %s: decode %s: %v", method, path, b, err)
		}
	}
	return string(b)
}

func (e *env) api(method, path, body string, want int, out any) string {
	e.t.Helper()
	return e.do(method, path, e.token, body, want, out)
}

func errCode(t *testing.T, body string) string {
	t.Helper()
	var b errorBody
	if err := json.Unmarshal([]byte(body), &b); err != nil {
		t.Fatalf("error body %s: %v", body, err)
	}
	return b.Error.Code
}

func strategyBody(name string) string {
	return `{"name":"` + name + `","kind":"dca","symbol":"BTCUSDT","interval":"1m","params":` + dcaJSON +
		`,"risk_limits":` + riskJSON + `,"initial_quote_balance":"1000"}`
}

func (e *env) createStrategy(name string) store.Strategy {
	e.t.Helper()
	var st store.Strategy
	e.api("POST", "/api/strategies", strategyBody(name), http.StatusCreated, &st)
	return st
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timeout waiting for %s", what)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

// ---------------------------------------------------------------- auth, health

func TestLogin(t *testing.T) {
	e := newEnv(t)
	var out loginOut
	e.do("POST", "/api/auth/login", "", `{"email":"ADMIN@example.com","password":"`+password+`"}`, http.StatusOK, &out)
	if out.Token == "" || out.ExpiresMs <= time.Now().UnixMilli() {
		t.Fatalf("login %+v", out)
	}
	wrong := e.do("POST", "/api/auth/login", "", `{"email":"`+email+`","password":"nope"}`, http.StatusUnauthorized, nil)
	unknown := e.do("POST", "/api/auth/login", "", `{"email":"x@example.com","password":"nope"}`, http.StatusUnauthorized, nil)
	if wrong != unknown || errCode(t, wrong) != "unauthorized" {
		t.Fatalf("different 401 bodies: %s vs %s", wrong, unknown)
	}
	for _, body := range []string{`{`, `{"email":"a","password":"b","x":1}`, `{"email":"","password":""}`, ``, `{"email":"a","password":"b"} {}`} {
		if c := errCode(t, e.do("POST", "/api/auth/login", "", body, http.StatusBadRequest, nil)); c != "bad_request" {
			t.Errorf("body %q: code %s", body, c)
		}
	}
	big := `{"email":"` + strings.Repeat("a", maxBody) + `","password":"x"}`
	e.do("POST", "/api/auth/login", "", big, http.StatusBadRequest, nil)
}

func TestAuthRequiredAndHealth(t *testing.T) {
	e := newEnv(t)
	for _, p := range []string{"/api/status", "/api/strategies", "/api/orders", "/api/fills", "/api/positions", "/api/backtests"} {
		e.do("GET", p, "", "", http.StatusUnauthorized, nil)
		e.do("GET", p, "bogus", "", http.StatusUnauthorized, nil)
	}
	e.do("POST", "/api/halt", "", `{"reason":"x"}`, http.StatusUnauthorized, nil)
	e.do("GET", "/api/ws?token=bogus", "", "", http.StatusUnauthorized, nil)
	var h struct {
		Status string         `json:"status"`
		Engine map[string]any `json:"engine"`
	}
	e.do("GET", "/api/health", "", "", http.StatusOK, &h)
	if h.Status != "ok" || h.Engine["connected"] != false || h.Engine["engine_run_id"] != nil {
		t.Fatalf("health %+v", h)
	}
	e.status.Set(grpcclient.StatusFromProto(&enginepb.GetStatusResponse{EngineRunId: "r1", Version: "v"}))
	var st map[string]any
	e.api("GET", "/api/status", "", http.StatusOK, &st)
	if st["connected"] != true || st["engine_run_id"] != "r1" || st["version"] != "v" {
		t.Fatalf("status %+v", st)
	}
	if c := errCode(t, e.api("GET", "/api/nope", "", http.StatusNotFound, nil)); c != "not_found" {
		t.Fatalf("code %s", c)
	}
}

// ---------------------------------------------------------------- strategies

func TestStrategiesCRUD(t *testing.T) {
	e := newEnv(t)
	raw := e.api("POST", "/api/strategies", strategyBody("dca-1"), http.StatusCreated, nil)
	for _, want := range []string{`"initial_quote_balance":"1000"`, `"mode":"paper"`, `"state":"stopped"`, `"quote_amount":"10"`, `"state_message":null`} {
		if !strings.Contains(raw, want) {
			t.Errorf("create body lacks %s: %s", want, raw)
		}
	}
	var st store.Strategy
	_ = json.Unmarshal([]byte(raw), &st)
	var list itemsOut[store.Strategy]
	e.api("GET", "/api/strategies", "", http.StatusOK, &list)
	if len(list.Items) != 1 || list.Items[0].ID != st.ID {
		t.Fatalf("list %+v", list)
	}
	var got store.Strategy
	e.api("GET", "/api/strategies/"+st.ID.String(), "", http.StatusOK, &got)
	if got.Name != "dca-1" {
		t.Fatalf("get %+v", got)
	}
	e.api("GET", "/api/strategies/"+uuid.NewString(), "", http.StatusNotFound, nil)
	e.api("GET", "/api/strategies/not-a-uuid", "", http.StatusBadRequest, nil)
	upd := strings.Replace(strategyBody("dca-renamed"), `"interval":"1m"`, `"interval":"1h","mode":"live"`, 1)
	e.api("PUT", "/api/strategies/"+st.ID.String(), upd, http.StatusOK, &got)
	if got.Name != "dca-renamed" || got.Interval != "1h" || got.Mode != "live" {
		t.Fatalf("put %+v", got)
	}
	e.api("PUT", "/api/strategies/"+uuid.NewString(), upd, http.StatusNotFound, nil)
	e.api("POST", "/api/strategies", strategyBody("dca-renamed"), http.StatusConflict, nil) // duplicate name

	// Not stopped → PUT/DELETE 409.
	if _, err := e.s.SetStrategyState(context.Background(), st.ID, "running", nil); err != nil {
		t.Fatal(err)
	}
	e.api("PUT", "/api/strategies/"+st.ID.String(), upd, http.StatusConflict, nil)
	e.api("DELETE", "/api/strategies/"+st.ID.String(), "", http.StatusConflict, nil)
	if _, err := e.s.SetStrategyState(context.Background(), st.ID, "stopped", nil); err != nil {
		t.Fatal(err)
	}
	e.api("DELETE", "/api/strategies/"+st.ID.String(), "", http.StatusNoContent, nil)
	e.api("DELETE", "/api/strategies/"+st.ID.String(), "", http.StatusNotFound, nil)
}

func TestStrategyValidation400(t *testing.T) {
	e := newEnv(t)
	good := strategyBody("v")
	cases := map[string]string{
		"empty name":         strings.Replace(good, `"name":"v"`, `"name":""`, 1),
		"long name":          strings.Replace(good, `"name":"v"`, `"name":"`+strings.Repeat("n", 101)+`"`, 1),
		"bad kind":           strings.Replace(good, `"kind":"dca"`, `"kind":"grid"`, 1),
		"bad symbol":         strings.Replace(good, `"BTCUSDT"`, `"btc-usdt"`, 1),
		"unknown quote":      strings.Replace(good, `"BTCUSDT"`, `"BTCXYZ"`, 1),
		"bad interval":       strings.Replace(good, `"1m"`, `"2m"`, 1),
		"backtest mode":      strings.Replace(good, `"interval":"1m"`, `"interval":"1m","mode":"backtest"`, 1),
		"numeric decimal":    strings.Replace(good, `"initial_quote_balance":"1000"`, `"initial_quote_balance":1000`, 1),
		"zero balance":       strings.Replace(good, `"initial_quote_balance":"1000"`, `"initial_quote_balance":"0"`, 1),
		"missing balance":    strings.Replace(good, `,"initial_quote_balance":"1000"`, ``, 1),
		"unknown field":      strings.Replace(good, `"name":"v"`, `"name":"v","extra":1`, 1),
		"params unknown":     strings.Replace(good, `"max_buys":null`, `"max_buys":null,"x":1`, 1),
		"every_n 0":          strings.Replace(good, `"every_n_candles":1`, `"every_n_candles":0`, 1),
		"max_buys 0":         strings.Replace(good, `"max_buys":null`, `"max_buys":0`, 1),
		"offset 10000":       strings.Replace(good, `"limit_offset_bps":"5"`, `"limit_offset_bps":"10000"`, 1),
		"quote bad decimal":  strings.Replace(good, `"quote_amount":"10"`, `"quote_amount":"ten"`, 1),
		"missing params":     strings.Replace(good, `"params":`+dcaJSON+`,`, ``, 1),
		"risk order>pos":     strings.Replace(good, `"max_order_quote":"100"`, `"max_order_quote":"5000"`, 1),
		"risk drawdown>100":  strings.Replace(good, `"max_drawdown_pct":"20"`, `"max_drawdown_pct":"101"`, 1),
		"risk open orders 0": strings.Replace(good, `"max_open_orders":3`, `"max_open_orders":0`, 1),
		"risk unknown":       strings.Replace(good, `"max_open_orders":3`, `"max_open_orders":3,"x":"1"`, 1),
		"ema fast>=slow": strings.Replace(strings.Replace(good, `"kind":"dca"`, `"kind":"ema_cross_rsi"`, 1), dcaJSON,
			`{"fast_period":21,"slow_period":9,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}`, 1),
		"ema rsi order": strings.Replace(strings.Replace(good, `"kind":"dca"`, `"kind":"ema_cross_rsi"`, 1), dcaJSON,
			`{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"80","rsi_sell_min":"70","quote_amount":"100"}`, 1),
	}
	for name, body := range cases {
		if body == good {
			t.Fatalf("%s: replacement did not apply", name)
		}
		raw := e.api("POST", "/api/strategies", body, http.StatusBadRequest, nil)
		if errCode(t, raw) != "bad_request" {
			t.Errorf("%s: %s", name, raw)
		}
	}
	ema := strings.Replace(strings.Replace(good, `"kind":"dca"`, `"kind":"ema_cross_rsi"`, 1), dcaJSON,
		`{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}`, 1)
	e.api("POST", "/api/strategies", ema, http.StatusCreated, nil)
	tv := strings.Replace(strings.Replace(strings.Replace(good, `"kind":"dca"`, `"kind":"trend_vol"`, 1), dcaJSON,
		`{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, 1), `"name":"`, `"name":"tv-`, 1)
	e.api("POST", "/api/strategies", tv, http.StatusCreated, nil)
}

func TestStartStopStrategy(t *testing.T) {
	e := newEnv(t)
	st := e.createStrategy("s")
	// Restored position travels as initial_position.
	ctx := context.Background()
	if _, _, _, err := e.s.ApplyEvent(ctx, "run-x", &enginepb.EngineEvent{Seq: 1, Event: &enginepb.EngineEvent_Position{Position: &enginepb.Position{
		StrategyId: st.ID.String(), Symbol: "BTCUSDT", Qty: "0.001", AvgEntryPrice: "50000", RealizedPnl: "0", FeesPaidQuote: "0.05", UpdatedMs: 5,
	}}}); err != nil {
		t.Fatal(err)
	}
	var got store.Strategy
	e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusOK, &got)
	if got.State != "running" {
		t.Fatalf("start state %s", got.State)
	}
	starts := e.f.Starts()
	if len(starts) != 1 {
		t.Fatalf("starts %d", len(starts))
	}
	r := starts[0]
	if r.GetStrategyId() != st.ID.String() || r.GetKind() != enginepb.StrategyKind_STRATEGY_KIND_DCA || r.GetMode() != enginepb.Mode_MODE_PAPER ||
		r.GetInterval() != enginepb.Interval_INTERVAL_1M || r.GetInitialQuoteBalance() != "1000" ||
		r.GetInitialPosition().GetQty() != "0.001" || r.GetRiskLimits().GetMaxOrderQuote() != "100" ||
		!json.Valid([]byte(r.GetParamsJson())) || !strings.Contains(r.GetParamsJson(), `"every_n_candles": 1`) {
		t.Fatalf("start request %v", r)
	}
	// Restart-safe risk seed (approved 2026-12-20): no fills → both equal the initial quote.
	if r.DayStartEquity == nil || r.PeakEquity == nil || r.GetDayStartEquity() != "1000" || r.GetPeakEquity() != "1000" {
		t.Fatalf("risk seed day %v peak %v", r.DayStartEquity, r.PeakEquity)
	}
	if c := errCode(t, e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusConflict, nil)); c != "conflict" {
		t.Fatal(c)
	}
	e.api("POST", "/api/strategies/"+st.ID.String()+"/stop", `{"cancel_open_orders":true}`, http.StatusOK, &got)
	if got.State != "stopped" || !e.f.Stops()[0].GetCancelOpenOrders() {
		t.Fatalf("stop %+v", got)
	}
	e.api("POST", "/api/strategies/"+st.ID.String()+"/stop", `{"bogus":true}`, http.StatusBadRequest, nil)
	e.api("POST", "/api/strategies/"+uuid.NewString()+"/stop", "", http.StatusNotFound, nil)
	e.api("POST", "/api/strategies/"+uuid.NewString()+"/start", "", http.StatusNotFound, nil)

	// Engine NOT_FOUND on stop → DB row stopped anyway.
	e.f.StopFunc = func(*enginepb.StopStrategyRequest) (*enginepb.StopStrategyResponse, error) {
		return nil, status.Error(codes.NotFound, "unknown strategy")
	}
	e.api("POST", "/api/strategies/"+st.ID.String()+"/stop", "", http.StatusOK, &got)

	// Halted (tracked) → 409 without calling the engine.
	e.status.Set(grpcclient.StatusFromProto(&enginepb.GetStatusResponse{Halted: true}))
	e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusConflict, nil)
	e.status.Set(grpcclient.StatusFromProto(&enginepb.GetStatusResponse{}))

	// Engine FAILED_PRECONDITION / ALREADY_EXISTS → 409 with the engine message; UNAVAILABLE → 503.
	for code, want := range map[codes.Code]int{
		codes.FailedPrecondition: http.StatusConflict, codes.AlreadyExists: http.StatusConflict,
		codes.Unavailable: http.StatusServiceUnavailable, codes.InvalidArgument: http.StatusBadRequest,
	} {
		e.f.StartFunc = func(*enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
			return nil, status.Error(code, "live mode disabled")
		}
		raw := e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", want, nil)
		if want == http.StatusConflict && !strings.Contains(raw, "live mode disabled") {
			t.Errorf("%v: %s", code, raw)
		}
		if want == http.StatusServiceUnavailable && errCode(t, raw) != "engine_unavailable" {
			t.Errorf("%v: %s", code, raw)
		}
	}
}

// F1: a live start sends the strategy's DB-open client_order_ids; paper sends none.
// A cold live start takes ~5 s on testnet; it must not hit the 5 s control-call deadline.
func TestStartToleratesSlowEngineStart(t *testing.T) {
	if testing.Short() {
		t.Skip("sleeps past the 5 s control deadline")
	}
	e := newEnv(t)
	st := e.createStrategy("slow")
	e.f.StartFunc = func(*enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
		time.Sleep(engineCallTimeout + 500*time.Millisecond)
		return &enginepb.StartStrategyResponse{State: enginepb.StrategyState_STRATEGY_STATE_RUNNING}, nil
	}
	var got store.Strategy
	e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusOK, &got)
	if got.State != "running" {
		t.Fatalf("state %s", got.State)
	}
}

func TestStartLiveSendsOwnedClientOrderIDs(t *testing.T) {
	e := newEnv(t)
	live := strings.Replace(strategyBody("live"), `"interval":"1m"`, `"interval":"1m","mode":"live"`, 1)
	var st store.Strategy
	e.api("POST", "/api/strategies", live, http.StatusCreated, &st)
	paper := e.createStrategy("paper")
	ctx := context.Background()
	var seq uint64
	put := func(sid, coid string, status enginepb.OrderStatus) {
		seq++
		ev := orderEvent(sid, coid, int64(seq))
		ev.Seq = seq
		ev.GetOrderUpdate().Status = status
		if _, _, _, err := e.s.ApplyEvent(ctx, "run-x", ev); err != nil {
			t.Fatal(err)
		}
	}
	put(st.ID.String(), "live-open-b", enginepb.OrderStatus_ORDER_STATUS_NEW)
	put(st.ID.String(), "live-open-a", enginepb.OrderStatus_ORDER_STATUS_PENDING_NEW)
	put(st.ID.String(), "live-done", enginepb.OrderStatus_ORDER_STATUS_CANCELED)
	put(paper.ID.String(), "paper-open", enginepb.OrderStatus_ORDER_STATUS_NEW)

	e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusOK, nil)
	e.api("POST", "/api/strategies/"+paper.ID.String()+"/start", "", http.StatusOK, nil)
	starts := e.f.Starts()
	if len(starts) != 2 {
		t.Fatalf("starts %d", len(starts))
	}
	if r := starts[0]; r.GetMode() != enginepb.Mode_MODE_LIVE || !slices.Equal(r.GetOwnedClientOrderIds(), []string{"live-open-a", "live-open-b"}) {
		t.Fatalf("live start %v", r)
	}
	if r := starts[1]; r.GetMode() != enginepb.Mode_MODE_PAPER || len(r.GetOwnedClientOrderIds()) != 0 {
		t.Fatalf("paper start %v", r)
	}
}

func TestEngineDown503(t *testing.T) {
	s := testengine.NewStore(t)
	c, err := grpcclient.Dial("127.0.0.1:1") // nothing listens
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	e := newEnvWith(t, s, nil, c)
	st := e.createStrategy("down")
	if c := errCode(t, e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusServiceUnavailable, nil)); c != "engine_unavailable" {
		t.Fatal(c)
	}
	e.api("POST", "/api/halt", `{"reason":"x"}`, http.StatusServiceUnavailable, nil)
	e.api("POST", "/api/resume", `{"reason":"x"}`, http.StatusServiceUnavailable, nil)
}

// ---------------------------------------------------------------- orders, fills, positions, candles

func orderEvent(sid string, coid string, created int64) *enginepb.EngineEvent {
	price := "50000"
	return &enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
		ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
		Price: &price, Qty: "0.001", FilledQty: "0", Status: enginepb.OrderStatus_ORDER_STATUS_NEW, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: created, UpdatedMs: created,
	}}}
}

func TestOrdersFillsPositions(t *testing.T) {
	e := newEnv(t)
	st := e.createStrategy("o")
	sid := st.ID.String()
	ctx := context.Background()
	var seq uint64
	apply := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := e.s.ApplyEvent(ctx, "run-1", ev); err != nil {
			t.Fatal(err)
		}
	}
	for i, ms := range []int64{1000, 2000, 3000} {
		apply(orderEvent(sid, "c"+string(rune('1'+i)), ms))
		apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
			FillId: "1", ClientOrderId: "c" + string(rune('1'+i)), StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
			Price: "50000", Qty: "0.001", Fee: "0.05", FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_MAKER,
			Mode: enginepb.Mode_MODE_PAPER, TsMs: ms + 1,
		}}})
	}
	apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Position{Position: &enginepb.Position{
		StrategyId: sid, Symbol: "BTCUSDT", Qty: "0.003", AvgEntryPrice: "50000", RealizedPnl: "-0.15", FeesPaidQuote: "0.15", UpdatedMs: 3001,
	}}})

	var p pageOut[store.Order]
	raw := e.api("GET", "/api/orders?limit=2", "", http.StatusOK, &p)
	if len(p.Items) != 2 || p.Items[0].CreatedMs != 3000 || p.NextCursor == nil || *p.NextCursor != store.EncodeCursor(2000, "c2") {
		t.Fatalf("page 1 %s", raw)
	}
	if !strings.Contains(raw, `"qty":"0.001"`) || !strings.Contains(raw, `"price":"50000"`) {
		t.Fatalf("decimals not strings: %s", raw)
	}
	raw = e.api("GET", "/api/orders?limit=2&cursor="+*p.NextCursor, "", http.StatusOK, &p)
	if len(p.Items) != 1 || p.Items[0].CreatedMs != 1000 || p.NextCursor != nil || !strings.Contains(raw, `"next_cursor":null`) {
		t.Fatalf("page 2 %s", raw)
	}
	e.api("GET", "/api/orders?status=new&strategy_id="+sid, "", http.StatusOK, &p)
	if len(p.Items) != 3 {
		t.Fatalf("filtered %d", len(p.Items))
	}
	e.api("GET", "/api/orders?status=filled", "", http.StatusOK, &p)
	if len(p.Items) != 0 || p.Items == nil {
		t.Fatalf("filled %+v", p)
	}
	for _, q := range []string{"limit=0", "limit=x", "status=open", "strategy_id=nope"} {
		e.api("GET", "/api/orders?"+q, "", http.StatusBadRequest, nil)
	}
	// Invalid cursors → 400 bad_request (C7), for every paginated list.
	for _, path := range []string{
		"/api/orders?cursor=%25%25", "/api/orders?cursor=" + store.EncodeCursor(1, ""),
		"/api/fills?cursor=x", "/api/fills?cursor=" + store.EncodeCursor(1, "not-a-row-id"),
		"/api/backtests?cursor=x", "/api/backtests?cursor=" + store.EncodeCursor(1, "not-a-uuid"),
	} {
		if c := errCode(t, e.api("GET", path, "", http.StatusBadRequest, nil)); c != "bad_request" {
			t.Errorf("%s: %s", path, c)
		}
	}
	var fp pageOut[store.Fill]
	e.api("GET", "/api/fills?limit=2", "", http.StatusOK, &fp)
	if len(fp.Items) != 2 || fp.Items[0].TsMs != 3001 || fp.NextCursor == nil {
		t.Fatalf("fills %+v", fp)
	}
	e.api("GET", "/api/fills?limit=2&cursor="+*fp.NextCursor, "", http.StatusOK, &fp)
	if len(fp.Items) != 1 || fp.Items[0].TsMs != 1001 || fp.NextCursor != nil {
		t.Fatalf("fills page 2 %+v", fp)
	}
	e.api("GET", "/api/fills?limit=9999", "", http.StatusOK, &fp)
	if len(fp.Items) != 3 {
		t.Fatalf("fills clamp %d", len(fp.Items))
	}
	e.api("GET", "/api/fills?strategy_id=bad", "", http.StatusBadRequest, nil)
	var pos itemsOut[store.Position]
	raw = e.api("GET", "/api/positions", "", http.StatusOK, &pos)
	if len(pos.Items) != 1 || !strings.Contains(raw, `"realized_pnl":"-0.15"`) {
		t.Fatalf("positions %s", raw)
	}
}

func TestCandles(t *testing.T) {
	e := newEnv(t)
	for _, open := range []int64{120_000, 60_000, 0} {
		c, err := store.CandleFromProto(&enginepb.Candle{Symbol: "BTCUSDT", Interval: enginepb.Interval_INTERVAL_1M, OpenTimeMs: open,
			CloseTimeMs: open + 59_999, Open: "1", High: "2", Low: "0.5", Close: "1.5", Volume: "3", QuoteVolume: "4", Trades: 1, Closed: true})
		if err != nil {
			t.Fatal(err)
		}
		if err := e.s.UpsertCandle(context.Background(), c); err != nil {
			t.Fatal(err)
		}
	}
	var out itemsOut[store.Candle]
	raw := e.api("GET", "/api/candles?symbol=BTCUSDT&interval=1m&start_ms=0&end_ms=120000", "", http.StatusOK, &out)
	if len(out.Items) != 2 || out.Items[0].OpenTimeMs != 0 || !strings.Contains(raw, `"close":"1.5"`) {
		t.Fatalf("candles %s", raw)
	}
	for _, q := range []string{"interval=1m&start_ms=0&end_ms=1", "symbol=BTCUSDT&interval=2m&start_ms=0&end_ms=1",
		"symbol=BTCUSDT&interval=1m&end_ms=1", "symbol=BTCUSDT&interval=1m&start_ms=5&end_ms=1"} {
		e.api("GET", "/api/candles?"+q, "", http.StatusBadRequest, nil)
	}
}

// ---------------------------------------------------------------- backtests

func backtestBody(extra string) string {
	return `{"kind":"dca","symbol":"BTCUSDT","interval":"1m","params":` + dcaJSON + `,"risk_limits":` + riskJSON +
		`,"start_ms":1700000000000,"end_ms":1700000600000,"initial_quote":"1000"` + extra + `}`
}

func (e *env) waitRun(id uuid.UUID, want string) store.BacktestRun {
	e.t.Helper()
	var run store.BacktestRun
	waitFor(e.t, "backtest "+want, func() bool {
		e.api("GET", "/api/backtests/"+id.String(), "", http.StatusOK, &run)
		return run.Status == want
	})
	return run
}

func TestBacktests(t *testing.T) {
	e := newEnv(t)
	var run store.BacktestRun
	raw := e.api("POST", "/api/backtests", backtestBody(`,"slippage_bps":"2.5"`), http.StatusAccepted, &run)
	if run.Status != "queued" || !strings.Contains(raw, `"fee_maker_bps":"10"`) || !strings.Contains(raw, `"slippage_bps":"2.5"`) {
		t.Fatalf("create %s", raw)
	}
	done := e.waitRun(run.ID, "done")
	if done.Metrics == nil || done.FinishedMs == nil {
		t.Fatalf("done %+v", done)
	}
	var eq itemsOut[store.EquityPoint]
	raw = e.api("GET", "/api/backtests/"+run.ID.String()+"/equity", "", http.StatusOK, &eq)
	if len(eq.Items) != 2 || eq.Items[0].TsMs >= eq.Items[1].TsMs || !strings.Contains(raw, `"equity":"1001.5"`) {
		t.Fatalf("equity %s", raw)
	}
	var fills itemsOut[store.Fill]
	e.api("GET", "/api/backtests/"+run.ID.String()+"/fills", "", http.StatusOK, &fills)
	if len(fills.Items) != 1 || fills.Items[0].Mode != "backtest" {
		t.Fatalf("fills %+v", fills)
	}
	var list pageOut[store.BacktestRun]
	e.api("GET", "/api/backtests?limit=1", "", http.StatusOK, &list)
	if len(list.Items) != 1 || list.Items[0].ID != run.ID || list.NextCursor == nil {
		t.Fatalf("list %+v", list)
	}
	e.api("GET", "/api/backtests?limit=1&cursor="+*list.NextCursor, "", http.StatusOK, &list)
	if len(list.Items) != 0 || list.NextCursor != nil {
		t.Fatalf("list page 2 %+v", list)
	}
	if c := errCode(t, e.api("POST", "/api/backtests/"+run.ID.String()+"/cancel", "", http.StatusConflict, nil)); c != "conflict" {
		t.Fatal(c)
	}
	e.api("GET", "/api/backtests/"+uuid.NewString(), "", http.StatusNotFound, nil)
	e.api("GET", "/api/backtests/"+uuid.NewString()+"/equity", "", http.StatusNotFound, nil)
	e.api("GET", "/api/backtests/"+uuid.NewString()+"/fills", "", http.StatusNotFound, nil)
	e.api("POST", "/api/backtests/"+uuid.NewString()+"/cancel", "", http.StatusNotFound, nil)
	for name, body := range map[string]string{
		"start>=end":   strings.Replace(backtestBody(""), `"end_ms":1700000600000`, `"end_ms":1`, 1),
		"no quote":     strings.Replace(backtestBody(""), `,"initial_quote":"1000"`, ``, 1),
		"neg fee":      backtestBody(`,"fee_taker_bps":"-1"`),
		"numeric fee":  backtestBody(`,"fee_taker_bps":1`),
		"bad params":   strings.Replace(backtestBody(""), `"every_n_candles":1`, `"every_n_candles":-1`, 1),
		"unknown":      backtestBody(`,"x":1`),
		"bad kind":     strings.Replace(backtestBody(""), `"kind":"dca"`, `"kind":"x"`, 1),
		"missing risk": strings.Replace(backtestBody(""), `,"risk_limits":`+riskJSON, ``, 1),
	} {
		if c := errCode(t, e.api("POST", "/api/backtests", body, http.StatusBadRequest, nil)); c != "bad_request" {
			t.Errorf("%s: %s", name, c)
		}
	}

	// Cancel a running run.
	started := make(chan struct{}, 1)
	e.f.BacktestFunc = func(_ *enginepb.RunBacktestRequest, st enginepb.EngineService_RunBacktestServer) error {
		started <- struct{}{}
		<-st.Context().Done()
		return st.Context().Err()
	}
	e.api("POST", "/api/backtests", backtestBody(""), http.StatusAccepted, &run)
	<-started
	e.waitRun(run.ID, "running")
	var canceled store.BacktestRun
	e.api("POST", "/api/backtests/"+run.ID.String()+"/cancel", "", http.StatusOK, &canceled)
	if canceled.Status != "canceled" {
		t.Fatalf("cancel running %+v", canceled)
	}
}

// ---------------------------------------------------------------- halt / resume

func TestHaltResume(t *testing.T) {
	e := newEnv(t)
	var h haltOut
	e.api("POST", "/api/halt", `{"reason":"panic button"}`, http.StatusOK, &h)
	if h.CanceledOrders != 2 || h.StoppedStrategies != 1 || e.f.Halts()[0] != "panic button" {
		t.Fatalf("halt %+v %v", h, e.f.Halts())
	}
	if !e.status.Get().Halted {
		t.Fatal("tracker not halted after halt")
	}
	var st map[string]any
	e.api("POST", "/api/resume", `{"reason":"all good"}`, http.StatusOK, &st)
	if st["halted"] != false || st["connected"] != true || e.f.Resumes()[0] != "all good" {
		t.Fatalf("resume %+v", st)
	}
	e.api("POST", "/api/halt", ``, http.StatusOK, nil) // empty body → default reason
	e.api("POST", "/api/halt", `{"reason":1}`, http.StatusBadRequest, nil)
}

// ---------------------------------------------------------------- middleware

func TestAccessLogNeverLogsSecrets(t *testing.T) {
	e := newEnv(t)
	e.api("GET", "/api/strategies", "", http.StatusOK, nil)
	e.do("GET", "/api/ws?token=super-secret-query-token", "", "", http.StatusUnauthorized, nil)
	e.do("POST", "/api/auth/login", "", `{"email":"`+email+`","password":"`+password+`"}`, http.StatusOK, nil)
	logs := e.logs.String()
	for _, secret := range []string{e.token, "super-secret-query-token", "Bearer", password} {
		if strings.Contains(logs, secret) {
			t.Fatalf("log contains %q:\n%s", secret, logs)
		}
	}
	for _, want := range []string{`"route":"GET /api/strategies"`, `"route":"GET /api/ws"`, `"status":401`, `"duration_ms":`, `"request_id":`} {
		if !strings.Contains(logs, want) {
			t.Fatalf("log lacks %s:\n%s", want, logs)
		}
	}
}

func TestCORSAndRequestID(t *testing.T) {
	e := newEnv(t)
	req, _ := http.NewRequest("OPTIONS", e.srv.URL+"/api/strategies", nil)
	req.Header.Set("Origin", "http://localhost:5173")
	req.Header.Set("Access-Control-Request-Method", "POST")
	resp, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNoContent || resp.Header.Get("Access-Control-Allow-Origin") != "http://localhost:5173" ||
		!strings.Contains(resp.Header.Get("Access-Control-Allow-Headers"), "Authorization") {
		t.Fatalf("preflight %d %v", resp.StatusCode, resp.Header)
	}
	req, _ = http.NewRequest("GET", e.srv.URL+"/api/health", nil)
	req.Header.Set("Origin", "http://evil.example")
	req.Header.Set("X-Request-ID", "abc-123")
	resp, err = http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.Header.Get("Access-Control-Allow-Origin") != "" || resp.Header.Get("X-Request-ID") != "abc-123" {
		t.Fatalf("headers %v", resp.Header)
	}
}

func TestRecoverMiddleware(t *testing.T) {
	logs := &syncBuf{}
	h := recoverMW(slog.New(slog.NewJSONHandler(logs, nil)))(http.HandlerFunc(func(http.ResponseWriter, *http.Request) {
		panic("boom")
	}))
	rec := httptest.NewRecorder()
	h.ServeHTTP(rec, httptest.NewRequest("GET", "/", nil))
	if rec.Code != http.StatusInternalServerError || errCode(t, rec.Body.String()) != "internal" || !strings.Contains(logs.String(), "boom") {
		t.Fatalf("recover %d %s", rec.Code, rec.Body)
	}
}

func TestMetricsUseRoutePatterns(t *testing.T) {
	e := newEnv(t)
	st := e.createStrategy("metrics")
	e.api("GET", "/api/strategies/"+st.ID.String(), "", http.StatusOK, nil)
	e.api("GET", "/api/strategies/"+uuid.NewString(), "", http.StatusNotFound, nil)
	e.do("GET", "/api/strategies", "", "", http.StatusUnauthorized, nil)
	e.do("GET", "/nope/"+st.ID.String(), "", "", http.StatusNotFound, nil)
	rec := httptest.NewRecorder()
	metrics.Handler(e.reg).ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	out := rec.Body.String()
	for _, want := range []string{
		`makerbook_api_http_requests_total{method="GET",route="GET /api/strategies/{id}",status="200"} 1`,
		`makerbook_api_http_requests_total{method="GET",route="GET /api/strategies/{id}",status="404"} 1`,
		`makerbook_api_http_requests_total{method="GET",route="GET /api/strategies",status="401"} 1`,
		`makerbook_api_http_requests_total{method="POST",route="POST /api/auth/login",status="200"} 1`,
		`makerbook_api_http_requests_total{method="GET",route="/",status="404"} 1`,
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q in\n%s", want, out)
		}
	}
	if strings.Contains(out, st.ID.String()) || strings.Contains(out, "/nope") {
		t.Error("raw path leaked into metric labels")
	}
}
