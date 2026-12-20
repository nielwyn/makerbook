package store

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

const runA = "11111111-1111-4111-8111-111111111111"

type evSeq struct {
	t   *testing.T
	s   *Store
	seq uint64
}

func (e *evSeq) apply(ev *enginepb.EngineEvent) (string, json.RawMessage, bool) {
	e.t.Helper()
	e.seq++
	ev.EngineRunId, ev.Seq, ev.TsMs = runA, e.seq, int64(e.seq)
	kind, data, applied, err := e.s.ApplyEvent(context.Background(), "", ev)
	if err != nil {
		e.t.Fatalf("apply seq %d: %v", e.seq, err)
	}
	return kind, data, applied
}

func orderEv(sid uuid.UUID, status enginepb.OrderStatus, filled string, updated int64) *enginepb.EngineEvent {
	s := sid.String()
	return &enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
		ClientOrderId: "mb-o1", StrategyId: &s, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
		Price: sp("50000"), Qty: "0.002", FilledQty: filled, Status: status, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: 1000, UpdatedMs: updated,
	}}}
}

func fillEv(sid uuid.UUID, fillID string, side enginepb.Side, price, qty, fee string) *enginepb.EngineEvent {
	s := sid.String()
	return &enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
		FillId: fillID, ClientOrderId: "mb-o1", StrategyId: &s, Symbol: "BTCUSDT", Side: side, Price: price, Qty: qty,
		Fee: fee, FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_MAKER, Mode: enginepb.Mode_MODE_PAPER, TsMs: 2000,
	}}}
}

func posEv(sid uuid.UUID, qty string, updated int64) *enginepb.EngineEvent {
	return &enginepb.EngineEvent{Event: &enginepb.EngineEvent_Position{Position: &enginepb.Position{
		StrategyId: sid.String(), Symbol: "BTCUSDT", Qty: qty, AvgEntryPrice: "50000", RealizedPnl: "-0.1",
		FeesPaidQuote: "0.1", UpdatedMs: updated,
	}}}
}

func orderRow(t *testing.T, pool *pgxpool.Pool) (status, filled string, updatedMs int64) {
	t.Helper()
	err := pool.QueryRow(context.Background(),
		"SELECT status, filled_qty::text, (extract(epoch from updated_at)*1000)::bigint FROM orders WHERE client_order_id='mb-o1'").
		Scan(&status, &filled, &updatedMs)
	if err != nil {
		t.Fatal(err)
	}
	return
}

func count(t *testing.T, pool *pgxpool.Pool, q string) int {
	t.Helper()
	var n int
	if err := pool.QueryRow(context.Background(), q).Scan(&n); err != nil {
		t.Fatal(err)
	}
	return n
}

func TestApplyEventOrderRules(t *testing.T) {
	s, pool := testDB(t)
	user := seedUser(t, pool, "a@b.c")
	st := seedStrategy(t, s, user, "s1")
	e := &evSeq{t: t, s: s}

	kind, data, applied := e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000))
	if kind != "order_update" || !applied {
		t.Fatalf("kind %s applied %v", kind, applied)
	}
	for _, want := range []string{`"status":"new"`, `"qty":"0.002"`, `"side":"buy"`, `"order_type":"limit_maker"`, `"mode":"paper"`, `"client_order_id":"mb-o1"`} {
		if !strings.Contains(string(data), want) {
			t.Fatalf("payload %s missing %s", data, want)
		}
	}
	// stored payload equals returned data (snake_case, decimal strings, C1 enums)
	var stored json.RawMessage
	if err := pool.QueryRow(context.Background(), "SELECT payload FROM engine_events WHERE seq=1").Scan(&stored); err != nil {
		t.Fatal(err)
	}
	var a, b map[string]any
	_ = json.Unmarshal(stored, &a)
	_ = json.Unmarshal(data, &b)
	if a["price"] != "50000" || a["status"] != "new" || a["filled_qty"] != "0" {
		t.Fatalf("stored payload %s", stored)
	}

	// same status, older updated_ms → ignored
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 900))
	if _, _, u := orderRow(t, pool); u != 1000 {
		t.Fatalf("older same-status applied: %d", u)
	}
	// same status, newer → applied
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1100))
	if _, _, u := orderRow(t, pool); u != 1100 {
		t.Fatalf("newer same-status ignored: %d", u)
	}
	// forward to filled
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_FILLED, "0.002", 1200))
	// regress filled → new (even with newer ts) → stays filled
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 5000))
	status, filled, u := orderRow(t, pool)
	if status != "filled" || filled != "0.002000000000000000" || u != 1200 {
		t.Fatalf("regressed: %s %s %d", status, filled, u)
	}
	if n := count(t, pool, "SELECT count(*) FROM engine_events"); n != 5 {
		t.Fatalf("engine_events %d", n)
	}
}

func TestApplyEventFillPositionStatusReplay(t *testing.T) {
	s, pool := testDB(t)
	user := seedUser(t, pool, "a@b.c")
	st := seedStrategy(t, s, user, "s1")
	e := &evSeq{t: t, s: s}
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000))

	kind, data, _ := e.apply(fillEv(st.ID, "1", enginepb.Side_SIDE_BUY, "50000", "0.002", "0.1"))
	if kind != "fill" || !strings.Contains(string(data), `"liquidity":"maker"`) || !strings.Contains(string(data), `"fee":"0.1"`) {
		t.Fatalf("fill %s %s", kind, data)
	}
	// duplicate fill with a new seq → ignored by natural key
	e.apply(fillEv(st.ID, "1", enginepb.Side_SIDE_BUY, "50000", "0.002", "0.1"))
	if n := count(t, pool, "SELECT count(*) FROM fills"); n != 1 {
		t.Fatalf("fills %d", n)
	}

	e.apply(posEv(st.ID, "0.002", 2000))
	e.apply(posEv(st.ID, "0.5", 1500)) // older → ignored
	var qty string
	_ = pool.QueryRow(context.Background(), "SELECT qty::text FROM positions").Scan(&qty)
	if qty != "0.002000000000000000" {
		t.Fatalf("older position applied: %s", qty)
	}
	p, err := s.GetPosition(context.Background(), st.ID, "BTCUSDT")
	if err != nil || !p.Qty.Equal(dec("0.002")) || p.UpdatedMs != 2000 {
		t.Fatalf("GetPosition %v %v", p, err)
	}

	kind, data, _ = e.apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_StrategyStatus{StrategyStatus: &enginepb.StrategyStatus{
		StrategyId: st.ID.String(), State: enginepb.StrategyState_STRATEGY_STATE_RUNNING, Message: sp("ok")}}})
	if kind != "strategy_status" || string(data) != `{"strategy_id":"`+st.ID.String()+`","state":"running","message":"ok"}` {
		t.Fatalf("status %s %s", kind, data)
	}
	got, _ := s.GetStrategy(context.Background(), user, st.ID)
	if got.State != "running" || got.StateMessage == nil || *got.StateMessage != "ok" {
		t.Fatalf("state %v", got)
	}

	// audit-only kinds
	kind, data, _ = e.apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{Reason: "x", CanceledOrders: 2}}})
	if kind != "halted" || string(data) != `{"reason":"x","canceled_orders":2}` {
		t.Fatalf("halted %s %s", kind, data)
	}
	kind, data, _ = e.apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Resumed{Resumed: &enginepb.Resumed{Reason: "y"}}})
	if kind != "resumed" || string(data) != `{"reason":"y"}` {
		t.Fatalf("resumed %s %s", kind, data)
	}
	sig := &enginepb.Signal{StrategyId: st.ID.String(), Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		Size: &enginepb.Signal_QuoteAmount{QuoteAmount: "25"}, Urgency: enginepb.Urgency_URGENCY_PASSIVE, Reason: "dca", TsMs: 3}
	if kind, _, _ = e.apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Signal{Signal: sig}}); kind != "signal" {
		t.Fatal(kind)
	}
	kind, data, _ = e.apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_RiskRejected{RiskRejected: &enginepb.RiskRejected{
		StrategyId: st.ID.String(), Signal: sig, Reason: "too big"}}})
	if kind != "risk_rejected" || !strings.Contains(string(data), `"signal":{"strategy_id"`) || !strings.Contains(string(data), `"size":{"quote_amount":"25"}`) {
		t.Fatalf("risk_rejected %s", data)
	}

	// replay of an existing (run, seq) → applied=false and no changes, even with different content
	before := count(t, pool, "SELECT count(*) FROM engine_events")
	replay := posEv(st.ID, "9", 99999)
	replay.EngineRunId, replay.Seq, replay.TsMs = runA, 4, 4
	_, _, applied, err := s.ApplyEvent(context.Background(), runA, replay)
	if err != nil || applied {
		t.Fatalf("replay applied=%v err=%v", applied, err)
	}
	_ = pool.QueryRow(context.Background(), "SELECT qty::text FROM positions").Scan(&qty)
	if qty != "0.002000000000000000" || count(t, pool, "SELECT count(*) FROM engine_events") != before {
		t.Fatalf("replay changed state: qty %s", qty)
	}

	// bad decimal → error, nothing stored
	bad := fillEv(st.ID, "2", enginepb.Side_SIDE_BUY, "nope", "1", "0")
	bad.Seq = 1000
	if _, _, _, err := s.ApplyEvent(context.Background(), runA, bad); err == nil {
		t.Fatal("expected bad decimal error")
	}
	if _, _, _, err := s.ApplyEvent(context.Background(), runA, &enginepb.EngineEvent{Seq: 1001}); err == nil {
		t.Fatal("expected empty oneof error")
	}
	if _, _, _, err := s.ApplyEvent(context.Background(), "", &enginepb.EngineEvent{Seq: 1}); err == nil {
		t.Fatal("expected missing run id error")
	}

	// QuoteBalance = 1000 − 50000·0.002 − 0.1 = 899.9
	qb, err := s.QuoteBalance(context.Background(), st.ID)
	if err != nil || !qb.Equal(dec("899.9")) {
		t.Fatalf("quote balance %s %v", qb, err)
	}
}

func TestQuoteBalanceSellsAndFeeAssets(t *testing.T) {
	s, pool := testDB(t)
	user := seedUser(t, pool, "a@b.c")
	st := seedStrategy(t, s, user, "s1")
	e := &evSeq{t: t, s: s}
	qb, err := s.QuoteBalance(context.Background(), st.ID)
	if err != nil || !qb.Equal(dec("1000")) {
		t.Fatalf("empty %s %v", qb, err)
	}
	e.apply(orderEv(st.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000))
	e.apply(fillEv(st.ID, "1", enginepb.Side_SIDE_BUY, "100", "2", "0.2"))
	e.apply(fillEv(st.ID, "2", enginepb.Side_SIDE_SELL, "110", "1", "0.11"))
	bnb := fillEv(st.ID, "3", enginepb.Side_SIDE_SELL, "120", "0.5", "0.01")
	bnb.GetFill().FeeAsset = "BNB"
	e.apply(bnb)
	// 1000 − 200 + 110 + 60 − 0.2 − 0.11 = 969.69 (BNB fee ignored)
	qb, err = s.QuoteBalance(context.Background(), st.ID)
	if err != nil || !qb.Equal(dec("969.69")) {
		t.Fatalf("quote balance %s %v", qb, err)
	}
	if _, err := s.QuoteBalance(context.Background(), uuid.New()); err == nil {
		t.Fatal("expected not found")
	}
}

func TestResumePoint(t *testing.T) {
	s, pool := testDB(t)
	run, seq, err := s.ResumePoint(context.Background())
	if err != nil || run != "" || seq != 0 {
		t.Fatalf("empty: %q %d %v", run, seq, err)
	}
	user := seedUser(t, pool, "a@b.c")
	st := seedStrategy(t, s, user, "s1")
	e := &evSeq{t: t, s: s}
	e.apply(posEv(st.ID, "1", 1))
	e.apply(posEv(st.ID, "1", 2))
	ev := posEv(st.ID, "1", 3)
	ev.Seq, ev.TsMs = 1, 1
	if _, _, _, err := s.ApplyEvent(context.Background(), "22222222-2222-4222-8222-222222222222", ev); err != nil {
		t.Fatal(err)
	}
	run, seq, err = s.ResumePoint(context.Background())
	if err != nil || run != "22222222-2222-4222-8222-222222222222" || seq != 1 {
		t.Fatalf("got %q %d %v", run, seq, err)
	}
}

func TestReconcile(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	kept := seedStrategy(t, s, user, "kept")
	gone := seedStrategy(t, s, user, "gone")
	idle := seedStrategy(t, s, user, "idle")
	for _, id := range []uuid.UUID{kept.ID, gone.ID} {
		if _, err := s.SetStrategyState(ctx, id, "running", nil); err != nil {
			t.Fatal(err)
		}
	}
	e := &evSeq{t: t, s: s}
	// DB-open order of `gone` that the engine no longer reports → warning only
	e.apply(orderEv(gone.ID, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000))

	keptID := kept.ID.String()
	open := &enginepb.Order{ClientOrderId: "mb-o2", StrategyId: &keptID, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC, Price: sp("1"),
		Qty: "1", FilledQty: "0.5", Status: enginepb.OrderStatus_ORDER_STATUS_PARTIALLY_FILLED, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: 10, UpdatedMs: 20}
	status := &enginepb.GetStatusResponse{EngineRunId: "33333333-3333-4333-8333-333333333333", Strategies: []*enginepb.StrategyRuntime{
		{StrategyId: keptID, Kind: enginepb.StrategyKind_STRATEGY_KIND_DCA, Symbol: "BTCUSDT", Mode: enginepb.Mode_MODE_PAPER,
			State: enginepb.StrategyState_STRATEGY_STATE_RUNNING,
			Position: &enginepb.Position{StrategyId: keptID, Symbol: "BTCUSDT", Qty: "0.5", AvgEntryPrice: "1",
				RealizedPnl: "0", FeesPaidQuote: "0", UpdatedMs: 20},
			OpenOrders: []*enginepb.Order{open}},
		{StrategyId: uuid.NewString(), State: enginepb.StrategyState_STRATEGY_STATE_RUNNING}, // unknown to DB → skipped
	}}
	if err := s.Reconcile(ctx, status); err != nil {
		t.Fatal(err)
	}
	for id, want := range map[uuid.UUID][2]string{kept.ID: {"running", ""}, gone.ID: {"stopped", "engine restarted"}, idle.ID: {"stopped", ""}} {
		got, _ := s.GetStrategy(ctx, user, id)
		msg := ""
		if got.StateMessage != nil {
			msg = *got.StateMessage
		}
		if got.State != want[0] || msg != want[1] {
			t.Errorf("strategy %s: %s %q, want %v", got.Name, got.State, msg, want)
		}
	}
	var st string
	_ = pool.QueryRow(ctx, "SELECT status FROM orders WHERE client_order_id='mb-o2'").Scan(&st)
	if st != "partially_filled" {
		t.Fatalf("open order not upserted: %q", st)
	}
	if s, _, _ := orderRow(t, pool); s != "new" {
		t.Fatalf("missing order status changed: %s", s)
	}
	p, err := s.GetPosition(ctx, kept.ID, "BTCUSDT")
	if err != nil || !p.Qty.Equal(dec("0.5")) {
		t.Fatalf("position %v %v", p, err)
	}
	// empty status → every active strategy stopped
	if _, err := s.SetStrategyState(ctx, kept.ID, "starting", nil); err != nil {
		t.Fatal(err)
	}
	if err := s.Reconcile(ctx, &enginepb.GetStatusResponse{}); err != nil {
		t.Fatal(err)
	}
	if got, _ := s.GetStrategy(ctx, user, kept.ID); got.State != "stopped" {
		t.Fatalf("kept not stopped: %s", got.State)
	}
	if err := s.Reconcile(ctx, nil); err == nil {
		t.Fatal("nil status")
	}
}

func TestApplyEventReopenWrittenOff(t *testing.T) {
	s, pool := testDB(t)
	user := seedUser(t, pool, "a@b.c")
	st := seedStrategy(t, s, user, "s1")
	step := func(e *evSeq, status enginepb.OrderStatus, filled string, ms int64, want string) {
		t.Helper()
		e.apply(orderEv(st.ID, status, filled, ms))
		if got, _, _ := orderRow(t, pool); got != want {
			t.Fatalf("after %s@%d: status %s, want %s", status, ms, got, want)
		}
	}
	clear := func() {
		t.Helper()
		if _, err := pool.Exec(context.Background(), "DELETE FROM orders"); err != nil {
			t.Fatal(err)
		}
	}
	e := &evSeq{t: t, s: s}

	// rejected → new → filled
	step(e, enginepb.OrderStatus_ORDER_STATUS_PENDING_NEW, "0", 1000, "pending_new")
	step(e, enginepb.OrderStatus_ORDER_STATUS_REJECTED, "0", 1100, "rejected")
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1200, "new")
	step(e, enginepb.OrderStatus_ORDER_STATUS_FILLED, "0.002", 1300, "filled")
	if _, f, _ := orderRow(t, pool); f != "0.002000000000000000" {
		t.Fatalf("filled_qty %s", f)
	}

	// expired → partially_filled → filled
	clear()
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000, "new")
	step(e, enginepb.OrderStatus_ORDER_STATUS_EXPIRED, "0", 1100, "expired")
	step(e, enginepb.OrderStatus_ORDER_STATUS_PARTIALLY_FILLED, "0.001", 1200, "partially_filled")
	step(e, enginepb.OrderStatus_ORDER_STATUS_FILLED, "0.002", 1300, "filled")

	// canceled → new stays canceled
	clear()
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000, "new")
	step(e, enginepb.OrderStatus_ORDER_STATUS_CANCELED, "0", 1100, "canceled")
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1200, "canceled")

	// filled → new stays filled
	clear()
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1000, "new")
	step(e, enginepb.OrderStatus_ORDER_STATUS_FILLED, "0.002", 1100, "filled")
	step(e, enginepb.OrderStatus_ORDER_STATUS_NEW, "0", 1200, "filled")
}
