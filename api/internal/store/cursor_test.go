package store

import (
	"context"
	"errors"
	"fmt"
	"slices"
	"testing"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func TestEncodeDecodeCursor(t *testing.T) {
	for _, tc := range []struct {
		ms int64
		pk string
	}{{0, "x"}, {1_704_067_200_000, "mb-abc_1"}, {5, "123"}, {7, "0190a1b2-c3d4-7e5f-8a9b-000000000001"}} {
		c := EncodeCursor(tc.ms, tc.pk)
		ms, pk, err := DecodeCursor(c)
		if err != nil || ms != tc.ms || pk != tc.pk {
			t.Fatalf("%v → %q → %d %q %v", tc, c, ms, pk, err)
		}
		if slices.Contains([]byte(c), '=') {
			t.Fatalf("padding in %q", c)
		}
	}
	for _, bad := range []string{"%%%", "MTIz", EncodeCursor(1, "")[:2], "LTE6eA", "YWJjOng", "Onh4"} {
		// "MTIz"=123 (no colon), "LTE6eA"=-1:x, "YWJjOng"=abc:x, "Onh4"=:xx
		if _, _, err := DecodeCursor(bad); !errors.Is(err, ErrInvalidCursor) {
			t.Fatalf("%q: %v", bad, err)
		}
	}
}

// ≥3 rows share one millisecond across a limit-2 page boundary: each row appears exactly once.
func TestCursorPagesSharedMillisecond(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	a := seedStrategy(t, s, user, "a")
	sid := a.ID.String()
	var seq uint64
	put := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := s.ApplyEvent(ctx, runA, ev); err != nil {
			t.Fatal(err)
		}
	}
	const n = 5
	var wantOrders, wantFills []string
	for i := 0; i < n; i++ {
		coid := fmt.Sprintf("same-ms-%d", i)
		wantOrders = append(wantOrders, coid)
		put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
			ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
			OrderType: enginepb.OrderType_ORDER_TYPE_MARKET, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_IOC,
			Qty: "1", FilledQty: "0", Status: enginepb.OrderStatus_ORDER_STATUS_NEW, Mode: enginepb.Mode_MODE_PAPER,
			CreatedMs: 7000, UpdatedMs: 7000,
		}}})
		put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
			FillId: "1", ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
			Price: "10", Qty: "1", Fee: "0", FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_TAKER,
			Mode: enginepb.Mode_MODE_PAPER, TsMs: 7001,
		}}})
		wantFills = append(wantFills, coid)
	}
	var gotOrders []string
	cursor, pages := "", 0
	for {
		items, next, err := s.ListOrders(ctx, user, OrderFilter{Limit: 2, Cursor: cursor})
		if err != nil {
			t.Fatal(err)
		}
		for _, o := range items {
			gotOrders = append(gotOrders, o.ClientOrderID)
		}
		pages++
		if next == nil {
			break
		}
		cursor = *next
	}
	slices.Reverse(wantOrders) // newest first = client_order_id DESC within the millisecond
	if !slices.Equal(gotOrders, wantOrders) || pages != 3 {
		t.Fatalf("orders %v (pages %d), want %v", gotOrders, pages, wantOrders)
	}

	var gotFills []string
	cursor = ""
	for {
		items, next, err := s.ListFills(ctx, user, FillFilter{Limit: 2, Cursor: cursor})
		if err != nil {
			t.Fatal(err)
		}
		for _, f := range items {
			gotFills = append(gotFills, f.ClientOrderID)
		}
		if next == nil {
			break
		}
		cursor = *next
	}
	slices.Reverse(wantFills) // fills.id DESC = newest inserted first
	if !slices.Equal(gotFills, wantFills) {
		t.Fatalf("fills %v, want %v", gotFills, wantFills)
	}

	// Backtest runs: created_at from now() has microseconds; three runs in one millisecond.
	var wantRuns []string
	for i := 0; i < 3; i++ {
		r := newRun(t, s, user)
		ts := fmt.Sprintf("2024-01-01 00:00:00.000%d00+00", i+1)
		if _, err := pool.Exec(ctx, "UPDATE backtest_runs SET created_at = $1::timestamptz WHERE id = $2", ts, r.ID); err != nil {
			t.Fatal(err)
		}
		wantRuns = append(wantRuns, r.ID.String())
	}
	slices.Sort(wantRuns)
	slices.Reverse(wantRuns) // same millisecond → id DESC
	var gotRuns []string
	cursor = ""
	for {
		items, next, err := s.ListBacktests(ctx, user, 2, cursor)
		if err != nil {
			t.Fatal(err)
		}
		for _, r := range items {
			if r.CreatedMs != 1_704_067_200_000 {
				t.Fatalf("created_ms %d", r.CreatedMs)
			}
			gotRuns = append(gotRuns, r.ID.String())
		}
		if next == nil {
			break
		}
		cursor = *next
	}
	if !slices.Equal(gotRuns, wantRuns) {
		t.Fatalf("runs %v, want %v", gotRuns, wantRuns)
	}

	// Malformed cursors are rejected, never treated as the first page.
	if _, _, err := s.ListOrders(ctx, user, OrderFilter{Cursor: "%%%"}); !errors.Is(err, ErrInvalidCursor) {
		t.Fatalf("orders bad cursor: %v", err)
	}
	if _, _, err := s.ListFills(ctx, user, FillFilter{Cursor: EncodeCursor(1, "not-a-number")}); !errors.Is(err, ErrInvalidCursor) {
		t.Fatalf("fills bad cursor: %v", err)
	}
	if _, _, err := s.ListBacktests(ctx, user, 2, EncodeCursor(1, "not-a-uuid")); !errors.Is(err, ErrInvalidCursor) {
		t.Fatalf("backtests bad cursor: %v", err)
	}
}

func TestOwnedClientOrderIDs(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	a := seedStrategy(t, s, user, "a")
	b := seedStrategy(t, s, user, "b")
	var seq uint64
	apply := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := s.ApplyEvent(ctx, runA, ev); err != nil {
			t.Fatal(err)
		}
	}
	order := func(st Strategy, coid string, status enginepb.OrderStatus) {
		sid := st.ID.String()
		apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
			ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
			OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
			Price: ptr("100"), Qty: "1", FilledQty: "0", Status: status, Mode: enginepb.Mode_MODE_LIVE,
			CreatedMs: int64(seq + 1), UpdatedMs: int64(seq + 1),
		}}})
	}
	// fill without strategy_id: an order no running strategy owned (C4 §4).
	fill := func(coid string, ts int64) {
		apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
			FillId: "f-" + coid, ClientOrderId: coid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
			Price: "100", Qty: "1", Fee: "0", FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_MAKER,
			Mode: enginepb.Mode_MODE_LIVE, TsMs: ts,
		}}})
	}
	order(a, "a-new", enginepb.OrderStatus_ORDER_STATUS_NEW)
	order(a, "a-pending", enginepb.OrderStatus_ORDER_STATUS_PENDING_NEW)
	order(a, "a-filled", enginepb.OrderStatus_ORDER_STATUS_FILLED)
	order(a, "a-canceled", enginepb.OrderStatus_ORDER_STATUS_CANCELED)
	order(b, "b-new", enginepb.OrderStatus_ORDER_STATUS_NEW)
	ids, err := s.OwnedClientOrderIDs(ctx, a.ID)
	if err != nil || !slices.Equal(ids, []string{"a-new", "a-pending"}) {
		t.Fatalf("open ids %v %v", ids, err)
	}

	// A filled order whose fill is newer than the stored position is owned too; one whose
	// fill the position already holds is not.
	order(a, "a-settled", enginepb.OrderStatus_ORDER_STATUS_FILLED)
	fill("a-settled", 30)
	apply(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Position{Position: &enginepb.Position{
		StrategyId: a.ID.String(), Symbol: "BTCUSDT", Qty: "1", AvgEntryPrice: "100", RealizedPnl: "0",
		FeesPaidQuote: "0", UpdatedMs: 40,
	}}})
	fill("a-filled", 50)
	ids, err = s.OwnedClientOrderIDs(ctx, a.ID)
	if err != nil || !slices.Equal(ids, []string{"a-filled", "a-new", "a-pending"}) {
		t.Fatalf("owned ids %v %v", ids, err)
	}
	// The strategy-less fills were stored under their order's strategy.
	fills, _, err := s.ListFills(ctx, user, FillFilter{StrategyID: &a.ID})
	if err != nil || len(fills) != 2 || fills[0].StrategyID == nil || *fills[0].StrategyID != a.ID {
		t.Fatalf("fills %v %v", fills, err)
	}

	ids, err = s.OwnedClientOrderIDs(ctx, user) // no such strategy
	if err != nil || len(ids) != 0 {
		t.Fatalf("unknown strategy %v %v", ids, err)
	}
}

func ptr[T any](v T) *T { return &v }
