package grpcclient

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"
	"github.com/shopspring/decimal"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

var secret = []byte("0123456789abcdef0123456789abcdef")

func dialFake(t *testing.T) (*testengine.Fake, *Client) {
	t.Helper()
	f := testengine.Start(t)
	c, err := Dial(f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return f, c
}

type frame struct {
	Type string          `json:"type"`
	Data json.RawMessage `json:"data"`
}

// wsClient is a hub plus one connected browser whose frames land in a channel.
type wsClient struct {
	hub    *ws.Hub
	conn   *websocket.Conn
	frames chan frame
}

func newWSClient(t *testing.T, status func() any, onSub func(string, string, int)) *wsClient {
	t.Helper()
	hub := ws.NewHub(nil)
	srv := httptest.NewServer(hub.Handler(secret, "", status, onSub))
	t.Cleanup(srv.Close)
	tok, _, err := auth.IssueToken(secret, uuid.New(), time.Now())
	if err != nil {
		t.Fatal(err)
	}
	ctx := context.Background()
	c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(srv.URL, "http")+"/?token="+tok, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.CloseNow() })
	w := &wsClient{hub: hub, conn: c, frames: make(chan frame, 1024)}
	go func() {
		for {
			_, b, err := c.Read(ctx)
			if err != nil {
				return
			}
			var f frame
			if json.Unmarshal(b, &f) == nil {
				w.frames <- f
			}
		}
	}()
	if f := w.next(t); f.Type != "engine_status" {
		t.Fatalf("first frame %q", f.Type)
	}
	return w
}

func (w *wsClient) next(t *testing.T) frame {
	t.Helper()
	select {
	case f := <-w.frames:
		return f
	case <-time.After(5 * time.Second):
		t.Fatal("timeout waiting for ws frame")
	}
	return frame{}
}

// nextOf skips frames of other types.
func (w *wsClient) nextOf(t *testing.T, typ string) frame {
	t.Helper()
	for {
		if f := w.next(t); f.Type == typ {
			return f
		}
	}
}

func (w *wsClient) none(t *testing.T, d time.Duration) {
	t.Helper()
	select {
	case f := <-w.frames:
		t.Fatalf("unexpected frame %s %s", f.Type, f.Data)
	case <-time.After(d):
	}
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

// ---------------------------------------------------------------- client + convert

func TestClientRoundTrip(t *testing.T) {
	f, c := dialFake(t)
	ctx := context.Background()
	if r, err := c.StartStrategy(ctx, &enginepb.StartStrategyRequest{StrategyId: "s"}); err != nil || r.GetState() != enginepb.StrategyState_STRATEGY_STATE_RUNNING {
		t.Fatalf("start: %v %v", r, err)
	}
	if r, err := c.StopStrategy(ctx, &enginepb.StopStrategyRequest{StrategyId: "s", CancelOpenOrders: true}); err != nil || r.GetState() != enginepb.StrategyState_STRATEGY_STATE_STOPPED {
		t.Fatalf("stop: %v %v", r, err)
	}
	if r, err := c.Halt(ctx, "test"); err != nil || r.GetCanceledOrders() != 2 {
		t.Fatalf("halt: %v %v", r, err)
	}
	if st, err := c.GetStatus(ctx); err != nil || !st.GetHalted() || st.GetEngineRunId() != f.RunID() {
		t.Fatalf("status: %v %v", st, err)
	}
	if err := c.Resume(ctx, "ok"); err != nil {
		t.Fatal(err)
	}
	if got := f.Halts(); len(got) != 1 || got[0] != "test" {
		t.Fatalf("halts %v", got)
	}
	if got := f.Resumes(); len(got) != 1 || got[0] != "ok" {
		t.Fatalf("resumes %v", got)
	}
	bt, err := c.RunBacktest(ctx, &enginepb.RunBacktestRequest{RunId: "r", Symbol: "BTCUSDT"})
	if err != nil {
		t.Fatal(err)
	}
	n := 0
	for {
		if _, err := bt.Recv(); err != nil {
			break
		}
		n++
	}
	if n != 4 {
		t.Fatalf("backtest updates %d", n)
	}
	f.Emit(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Resumed{Resumed: &enginepb.Resumed{Reason: "x"}}})
	sctx, cancel := context.WithCancel(ctx)
	defer cancel()
	evs, err := c.StreamEvents(sctx, "", 0)
	if err != nil {
		t.Fatal(err)
	}
	if ev, err := evs.Recv(); err != nil || ev.GetSeq() != 1 {
		t.Fatalf("event %v %v", ev, err)
	}
	ms, err := c.StreamMarket(sctx, "BTCUSDT", enginepb.Interval_INTERVAL_1M)
	if err != nil {
		t.Fatal(err)
	}
	f.MarketFeed("BTCUSDT", enginepb.Interval_INTERVAL_1M) <- &enginepb.MarketUpdate{Update: &enginepb.MarketUpdate_Trade{Trade: &enginepb.Trade{Symbol: "BTCUSDT"}}}
	if u, err := ms.Recv(); err != nil || u.GetTrade() == nil {
		t.Fatalf("market %v %v", u, err)
	}
	err = c.SetExchangeCredentials(ctx, &enginepb.SetExchangeCredentialsRequest{Exchange: "binance", Testnet: true})
	if err != nil || len(f.CredentialsCalls()) != 1 {
		t.Fatalf("credentials: %v", err)
	}
}

func TestEnumConversions(t *testing.T) {
	for s, want := range map[string]enginepb.Interval{"1m": enginepb.Interval_INTERVAL_1M, "1d": enginepb.Interval_INTERVAL_1D} {
		if got, err := IntervalFromString(s); err != nil || got != want {
			t.Errorf("interval %s: %v %v", s, got, err)
		}
	}
	if _, err := IntervalFromString("2m"); err == nil {
		t.Error("2m accepted")
	}
	if got, err := KindFromString("ema_cross_rsi"); err != nil || got != enginepb.StrategyKind_STRATEGY_KIND_EMA_CROSS_RSI {
		t.Errorf("kind: %v %v", got, err)
	}
	if got, err := KindFromString("trend_vol"); err != nil || got != enginepb.StrategyKind_STRATEGY_KIND_TREND_VOL {
		t.Errorf("kind trend_vol: %v %v", got, err)
	}
	p := PositionToProto(store.Position{OtherFees: map[string]decimal.Decimal{"BNB": decimal.RequireFromString("0.5")}})
	if p.GetOtherFees()["BNB"] != "0.5" || len(PositionToProto(store.Position{}).GetOtherFees()) != 0 {
		t.Errorf("other_fees: %v", p.GetOtherFees())
	}
	if _, err := KindFromString("grid"); err == nil {
		t.Error("grid accepted")
	}
	if got, err := ModeFromString("paper"); err != nil || got != enginepb.Mode_MODE_PAPER {
		t.Errorf("mode: %v %v", got, err)
	}
	if _, err := ModeFromString(""); err == nil {
		t.Error("empty mode accepted")
	}
}

func TestRiskLimitsAndPositionToProto(t *testing.T) {
	rl := RiskLimitsToProto(store.RiskLimits{
		MaxOrderQuote: dec("100"), MaxPositionQuote: dec("1000"), MaxDailyLossQuote: dec("50"),
		MaxDrawdownPct: dec("20.5"), MaxOpenOrders: 3,
	})
	if rl.GetMaxOrderQuote() != "100" || rl.GetMaxDrawdownPct() != "20.5" || rl.GetMaxOpenOrders() != 3 {
		t.Fatalf("risk %v", rl)
	}
	id := uuid.New()
	p := PositionToProto(store.Position{StrategyID: id, Symbol: "BTCUSDT", Qty: dec("0.001"), AvgEntryPrice: dec("50000"),
		RealizedPnl: dec("-1.5"), FeesPaidQuote: dec("0.05"), UpdatedMs: 7})
	if p.GetStrategyId() != id.String() || p.GetQty() != "0.001" || p.GetRealizedPnl() != "-1.5" || p.GetUpdatedMs() != 7 {
		t.Fatalf("position %v", p)
	}
}

func TestStatusFromProto(t *testing.T) {
	st := StatusFromProto(&enginepb.GetStatusResponse{EngineRunId: "r", Halted: true, Version: "v", StartedMs: 9})
	if !st.Connected || !st.Halted || *st.EngineRunID != "r" || *st.Version != "v" || *st.StartedMs != 9 {
		t.Fatalf("%+v", st)
	}
	empty := StatusFromProto(&enginepb.GetStatusResponse{})
	if empty.EngineRunID != nil || empty.Version != nil || empty.StartedMs != nil {
		t.Fatalf("%+v", empty)
	}
}

func TestValidateEvent(t *testing.T) {
	good := orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_NEW, 1)
	good.EngineRunId, good.Seq = "r", 1
	badDec := orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_NEW, 1)
	badDec.EngineRunId, badDec.Seq = "r", 2
	badDec.GetOrderUpdate().Qty = "abc"
	unspecified := &enginepb.EngineEvent{EngineRunId: "r", Seq: 3, Event: &enginepb.EngineEvent_StrategyStatus{
		StrategyStatus: &enginepb.StrategyStatus{StrategyId: uuid.NewString()}}}
	badUUID := &enginepb.EngineEvent{EngineRunId: "r", Seq: 4, Event: &enginepb.EngineEvent_StrategyStatus{
		StrategyStatus: &enginepb.StrategyStatus{StrategyId: "nope", State: enginepb.StrategyState_STRATEGY_STATE_RUNNING}}}
	tests := []struct {
		name string
		ev   *enginepb.EngineEvent
		ok   bool
	}{
		{"good", good, true},
		{"halted", &enginepb.EngineEvent{EngineRunId: "r", Seq: 1, Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{}}}, true},
		{"bad decimal", badDec, false},
		{"unspecified enum", unspecified, false},
		{"bad uuid", badUUID, false},
		{"empty oneof", &enginepb.EngineEvent{EngineRunId: "r", Seq: 1}, false},
		{"no seq", &enginepb.EngineEvent{EngineRunId: "r", Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{}}}, false},
	}
	for _, tt := range tests {
		if err := validateEvent(tt.ev); (err == nil) != tt.ok {
			t.Errorf("%s: %v", tt.name, err)
		}
	}
}

func TestPermanentDBError(t *testing.T) {
	if permanentDBError(errors.New("conn reset")) {
		t.Error("plain error is permanent")
	}
}

// ---------------------------------------------------------------- status

func TestStatusPoller(t *testing.T) {
	f, c := dialFake(t)
	tr := NewStatusTracker()
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go runStatusPoller(ctx, c, tr, w.hub, 20*time.Millisecond)
	var st dto.EngineStatus
	if err := json.Unmarshal(w.nextOf(t, "engine_status").Data, &st); err != nil || !st.Connected || *st.EngineRunID != f.RunID() {
		t.Fatalf("connected status %+v %v", st, err)
	}
	w.none(t, 100*time.Millisecond) // unchanged → no re-broadcast
	f.SetStatus(nil, status.Error(codes.Unavailable, "down"))
	if err := json.Unmarshal(w.nextOf(t, "engine_status").Data, &st); err != nil || st.Connected {
		t.Fatalf("disconnected status %+v %v", st, err)
	}
	if tr.Get().Connected {
		t.Fatal("tracker still connected")
	}
}

// ---------------------------------------------------------------- events

func dec(s string) decimal.Decimal { return decimal.RequireFromString(s) }

func orderEv(coid string, st enginepb.OrderStatus, updated int64) *enginepb.EngineEvent {
	price := "50000"
	return &enginepb.EngineEvent{TsMs: updated, Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
		ClientOrderId: coid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
		Price: &price, Qty: "0.001", FilledQty: "0", Status: st, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: 1, UpdatedMs: updated,
	}}}
}

func seedRunning(t *testing.T, s *store.Store) (uuid.UUID, store.Strategy) {
	t.Helper()
	user := testengine.SeedUser(t, s, "u@example.com", "pw-123456")
	st, err := s.CreateStrategy(context.Background(), user, store.StrategyIn{
		Name: "dca", Kind: "dca", Symbol: "BTCUSDT", Interval: "1m", Mode: "paper",
		Params:              []byte(`{"quote_amount":"10","every_n_candles":1,"max_buys":null,"limit_offset_bps":"5"}`),
		RiskLimits:          []byte(`{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50","max_drawdown_pct":"20","max_open_orders":3}`),
		InitialQuoteBalance: dec("1000"),
	})
	if err != nil {
		t.Fatal(err)
	}
	if st, err = s.SetStrategyState(context.Background(), st.ID, "running", nil); err != nil {
		t.Fatal(err)
	}
	return user, st
}

// replayAll makes every StreamEvents call start from the oldest buffered event, so replays happen.
type replayAll struct{ *Client }

func (r replayAll) StreamEvents(ctx context.Context, runID string, _ uint64) (enginepb.EngineService_StreamEventsClient, error) {
	return r.Client.StreamEvents(ctx, runID, 0)
}

func startConsumer(t *testing.T, e Engine, s *store.Store, w *wsClient, tr *StatusTracker) {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { RunEventConsumer(ctx, e, s, w.hub, tr); close(done) }()
	t.Cleanup(func() { cancel(); <-done })
}

func TestEventConsumerPersistsAndBroadcastsInOrder(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	user, strat := seedRunning(t, s)
	tr := NewStatusTracker()
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	reg := prometheus.NewRegistry()
	SetMetrics(metrics.New(reg))
	t.Cleanup(func() { SetMetrics(nil) })
	sid := strat.ID.String()
	for _, ev := range []*enginepb.EngineEvent{
		orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_NEW, 10),
		orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_CANCELED, 20),
	} {
		ev.GetOrderUpdate().StrategyId = &sid
		f.Emit(ev)
	}
	startConsumer(t, replayAll{c}, s, w, tr)
	for i, want := range []string{"order_update", "order_update"} {
		if fr := w.next(t); fr.Type != want {
			t.Fatalf("frame %d: %s", i, fr.Type)
		}
	}
	orders, _, err := s.ListOrders(context.Background(), user, store.OrderFilter{})
	if err != nil || len(orders) != 1 || orders[0].Status != "canceled" {
		t.Fatalf("orders %+v %v", orders, err)
	}
	// Reconnect: the engine replays 1..2 (duplicates, not re-broadcast) and then streams seq 3.
	before := badEvents.Load()
	f.DropStreams()
	bad := orderEv("c2", enginepb.OrderStatus_ORDER_STATUS_NEW, 30)
	bad.GetOrderUpdate().Qty = "not-a-number"
	f.Emit(bad)
	f.Emit(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Resumed{Resumed: &enginepb.Resumed{Reason: "r"}}})
	if fr := w.nextOf(t, "resumed"); string(fr.Data) != `{"reason":"r"}` {
		t.Fatalf("resumed data %s", fr.Data)
	}
	if got := badEvents.Load() - before; got < 1 {
		t.Fatalf("bad events counted %d", got)
	}
	w.none(t, 100*time.Millisecond)
	if rp, seq, _ := s.ResumePoint(context.Background()); rp != f.RunID() || seq != 4 {
		t.Fatalf("resume point %s %d", rp, seq)
	}
	// Duplicates from the replay are not counted again; the drop counts one reconnect.
	scrapeUntil(t, reg,
		`makerbook_api_events_persisted_total{kind="order_update"} 2`,
		`makerbook_api_events_persisted_total{kind="resumed"} 1`,
		`makerbook_api_event_stream_reconnects_total 1`)
}

func TestEventConsumerResumesAfterLastSeq(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	tr := NewStatusTracker()
	tr.Set(dto.EngineStatus{Connected: true})
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	f.Emit(orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_NEW, 10))
	startConsumer(t, c, s, w, tr)
	w.nextOf(t, "order_update")
	f.DropStreams()
	var st dto.EngineStatus
	if err := json.Unmarshal(w.nextOf(t, "engine_status").Data, &st); err != nil || st.Connected {
		t.Fatalf("expected disconnected broadcast, got %+v %v", st, err)
	}
	f.Emit(orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_FILLED, 20))
	w.nextOf(t, "order_update")
	calls := f.EventsCalls()
	last := calls[len(calls)-1]
	if calls[0] != (testengine.EventsCall{}) || last.RunID != f.RunID() || last.AfterSeq != 1 {
		t.Fatalf("calls %+v", calls)
	}
}

func TestEventConsumerReconcilesOnFailedPrecondition(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	user, strat := seedRunning(t, s)
	tr := NewStatusTracker()
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	f.Emit(orderEv("c1", enginepb.OrderStatus_ORDER_STATUS_NEW, 10))
	startConsumer(t, c, s, w, tr)
	w.nextOf(t, "order_update")
	newRun := f.Restart() // stream dropped; resume with the old run id → FAILED_PRECONDITION
	var st dto.EngineStatus
	for {
		if err := json.Unmarshal(w.nextOf(t, "engine_status").Data, &st); err != nil {
			t.Fatal(err)
		}
		if st.Connected && st.EngineRunID != nil && *st.EngineRunID == newRun {
			break
		}
	}
	got, err := s.GetStrategy(context.Background(), user, strat.ID)
	if err != nil || got.State != "stopped" || got.StateMessage == nil || *got.StateMessage != "engine restarted" {
		t.Fatalf("strategy %+v %v", got, err)
	}
	f.Emit(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{Reason: "h"}}})
	w.nextOf(t, "halted")
	calls := f.EventsCalls()
	if last := calls[len(calls)-1]; last.RunID != newRun || last.AfterSeq != 0 {
		t.Fatalf("calls %+v", calls)
	}
}

// ---------------------------------------------------------------- market

type refCounter struct {
	mu sync.Mutex
	m  *MarketManager
}

func (r *refCounter) on(symbol, interval string, delta int) {
	r.mu.Lock()
	m := r.m
	r.mu.Unlock()
	m.Ref(symbol, interval, delta)
}

func TestMarketManagerRefcountAndCandles(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	rc := &refCounter{}
	w := newWSClient(t, func() any { return nil }, rc.on)
	m := NewMarketManager(c, s, w.hub)
	m.now = func() time.Time { return time.UnixMilli(100_000) } // inside the forming 60_000 bar
	rc.mu.Lock()
	rc.m = m
	rc.mu.Unlock()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { m.Run(ctx); close(done) }()
	defer func() { cancel(); <-done }()

	iv := enginepb.Interval_INTERVAL_1M
	m.Ref("BTCUSDT", "1m", 1)
	m.Ref("BTCUSDT", "1m", 1)
	waitFor(t, "stream open", func() bool { return f.MarketStreams("BTCUSDT", iv) == 1 })
	m.Ref("BTCUSDT", "1m", -1)
	m.Ref("BTCUSDT", "1m", -1)
	waitFor(t, "stream closed", func() bool { return f.MarketStreams("BTCUSDT", iv) == 0 })

	// A WS subscription keeps the stream open and receives frames.
	if err := w.conn.Write(ctx, websocket.MessageText, []byte(`{"type":"subscribe_market","data":{"symbol":"BTCUSDT","interval":"1m"}}`)); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "stream reopened", func() bool { return f.MarketStreams("BTCUSDT", iv) == 1 })
	candle := func(open int64, closed bool) *enginepb.MarketUpdate {
		return &enginepb.MarketUpdate{Update: &enginepb.MarketUpdate_Candle{Candle: &enginepb.Candle{
			Symbol: "BTCUSDT", Interval: iv, OpenTimeMs: open, CloseTimeMs: open + 59_999, Open: "1", High: "2",
			Low: "0.5", Close: "1.5", Volume: "10", QuoteVolume: "15", Trades: 3, Closed: closed,
		}}}
	}
	feed := f.MarketFeed("BTCUSDT", iv)
	feed <- candle(0, true)
	feed <- candle(60_000, false)
	feed <- &enginepb.MarketUpdate{Update: &enginepb.MarketUpdate_TopOfBook{TopOfBook: &enginepb.TopOfBook{
		Symbol: "BTCUSDT", BidPrice: "1", BidQty: "1", AskPrice: "2", AskQty: "1", TsMs: 5}}}
	for _, want := range []string{"candle", "candle", "top_of_book"} {
		if fr := w.next(t); fr.Type != want {
			t.Fatalf("got %s want %s", fr.Type, want)
		}
	}
	cs, err := s.ListCandles(ctx, "BTCUSDT", "1m", 0, 1_000_000, 0)
	if err != nil || len(cs) != 1 || cs[0].OpenTimeMs != 0 || !cs[0].Closed {
		t.Fatalf("candles %+v %v", cs, err)
	}
	_ = w.conn.Close(websocket.StatusNormalClosure, "")
	waitFor(t, "stream closed after ws close", func() bool { return f.MarketStreams("BTCUSDT", iv) == 0 })
}

func TestClaimCandleNotOlderThanLastPublished(t *testing.T) {
	m := NewMarketManager(nil, nil, nil)
	btc, eth := market{"BTCUSDT", "1m"}, market{"ETHUSDT", "1m"}
	steps := []struct {
		k    market
		open int64
		want bool
	}{
		{btc, 120_000, true},  // first candle of the market
		{btc, 60_000, false},  // older (backfill / replay): stored only
		{btc, 120_000, true},  // same bar again (forming update or its close)
		{btc, 180_000, true},  // newer
		{btc, 0, false},       // backfill after a reconnect
		{eth, 0, true},        // markets are independent
		{btc, 180_000, true},  // still the latest bar
		{btc, 179_999, false}, // older by 1 ms
	}
	for i, st := range steps {
		if got := m.claimCandle(st.k, st.open); got != st.want {
			t.Fatalf("step %d %v open %d: got %v want %v", i, st.k, st.open, got, st.want)
		}
	}
}

func TestMarketManagerStoresBackfillButPublishesOnlyNewer(t *testing.T) {
	s := testengine.NewStore(t)
	subscribed := make(chan struct{}, 1)
	w := newWSClient(t, func() any { return nil }, func(string, string, int) {
		select {
		case subscribed <- struct{}{}:
		default:
		}
	})
	m := NewMarketManager(nil, s, w.hub)
	m.now = func() time.Time { return time.UnixMilli(200_000) }
	ctx := context.Background()
	if err := w.conn.Write(ctx, websocket.MessageText, []byte(`{"type":"subscribe_market","data":{"symbol":"BTCUSDT","interval":"1m"}}`)); err != nil {
		t.Fatal(err)
	}
	select {
	case <-subscribed:
	case <-time.After(5 * time.Second):
		t.Fatal("no subscription")
	}
	iv := enginepb.Interval_INTERVAL_1M
	candle := func(open int64, closed bool) *enginepb.MarketUpdate {
		return &enginepb.MarketUpdate{Update: &enginepb.MarketUpdate_Candle{Candle: &enginepb.Candle{
			Symbol: "BTCUSDT", Interval: iv, OpenTimeMs: open, CloseTimeMs: open + 59_999, Open: "1", High: "2",
			Low: "0.5", Close: "1.5", Volume: "10", QuoteVolume: "15", Trades: 3, Closed: closed,
		}}}
	}
	k := market{"BTCUSDT", "1m"}
	for _, u := range []*enginepb.MarketUpdate{
		candle(120_000, true),  // published
		candle(60_000, true),   // older: stored only
		candle(180_000, false), // newer forming bar: published, not stored
		candle(180_000, false), // forming update of the same bar: published
		candle(120_000, true),  // replay: stored (idempotent) only
		candle(180_000, true),  // the bar closes: published + stored
	} {
		m.handle(ctx, k, u)
	}
	var got []int64
	for range 4 {
		var c struct {
			OpenTimeMs int64 `json:"open_time_ms"`
		}
		if err := json.Unmarshal(w.nextOf(t, "candle").Data, &c); err != nil {
			t.Fatal(err)
		}
		got = append(got, c.OpenTimeMs)
	}
	if want := []int64{120_000, 180_000, 180_000, 180_000}; !slices.Equal(got, want) {
		t.Fatalf("published %v want %v", got, want)
	}
	w.none(t, 100*time.Millisecond)
	cs, err := s.ListCandles(ctx, "BTCUSDT", "1m", 0, 1_000_000, 0)
	if err != nil {
		t.Fatal(err)
	}
	var stored []int64
	for _, c := range cs {
		stored = append(stored, c.OpenTimeMs)
	}
	if want := []int64{60_000, 120_000, 180_000}; !slices.Equal(stored, want) {
		t.Fatalf("stored %v want %v", stored, want)
	}
}

func TestHistoricalCandles(t *testing.T) {
	now := time.UnixMilli(9*60_000 + 30_000) // halfway through the 9th bar
	bar := func(open int64, closed bool) store.Candle {
		return store.Candle{OpenTimeMs: open, CloseTimeMs: open + 59_999, Closed: closed}
	}
	cases := []struct {
		name string
		c    store.Candle
		want bool
	}{
		{"forming bar", bar(9*60_000, false), false},
		{"bar that just closed", bar(8*60_000, true), false},
		{"closed two bars ago", bar(7*60_000, true), true},
		{"backfill from an hour ago", bar(0, true), true},
		{"old but not closed (never history)", bar(0, false), false},
	}
	for _, tc := range cases {
		if got := historical(tc.c, now); got != tc.want {
			t.Errorf("%s: got %v want %v", tc.name, got, tc.want)
		}
	}
}

func TestMarketManagerDBRefs(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	seedRunning(t, s)
	m := NewMarketManager(c, s, ws.NewHub(nil))
	m.refresh = 20 * time.Millisecond
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { m.Run(ctx); close(done) }()
	defer func() { cancel(); <-done }()
	waitFor(t, "running strategy stream", func() bool { return f.MarketStreams("BTCUSDT", enginepb.Interval_INTERVAL_1M) == 1 })
	m.Ref("bad", "1m", 1) // ignored
	cancel()
	<-done
	waitFor(t, "streams stopped on shutdown", func() bool { return f.MarketStreams("BTCUSDT", enginepb.Interval_INTERVAL_1M) == 0 })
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

func TestOnEngineRestartFiresOnlyForANewRun(t *testing.T) {
	tr := NewStatusTracker()
	got := make(chan [2]string, 4)
	tr.OnEngineRestart(func(prev, run string) { got <- [2]string{prev, run} })
	tr.engineRestarted("a", "a")
	tr.engineRestarted("a", "")
	tr.engineRestarted("a", "b")
	select {
	case c := <-got:
		if c != [2]string{"a", "b"} {
			t.Fatalf("hook %v", c)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("hook not fired")
	}
	select {
	case c := <-got:
		t.Fatalf("extra hook %v", c)
	case <-time.After(50 * time.Millisecond):
	}
}
