package store

import (
	"context"
	"fmt"
	"testing"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func TestListOrdersFillsPositionsPagination(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	other := seedUser(t, pool, "x@y.z")
	a := seedStrategy(t, s, user, "a")
	b := seedStrategy(t, s, user, "b")
	o := seedStrategy(t, s, other, "o")
	var seq uint64
	put := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := s.ApplyEvent(ctx, runA, ev); err != nil {
			t.Fatal(err)
		}
	}
	for i := 0; i < 5; i++ {
		for _, st := range []Strategy{a, b, o} {
			sid := st.ID.String()
			status := enginepb.OrderStatus_ORDER_STATUS_NEW
			if i%2 == 0 {
				status = enginepb.OrderStatus_ORDER_STATUS_FILLED
			}
			coid := fmt.Sprintf("o-%s-%d", st.Name, i)
			put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
				ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
				OrderType: enginepb.OrderType_ORDER_TYPE_MARKET, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_IOC,
				Qty: "1", FilledQty: "0", Status: status, Mode: enginepb.Mode_MODE_PAPER, CreatedMs: int64(1000 * (i + 1)), UpdatedMs: int64(1000 * (i + 1)),
			}}})
			put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
				FillId: "1", ClientOrderId: coid, StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
				Price: "10", Qty: "1", Fee: "0", FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_TAKER,
				Mode: enginepb.Mode_MODE_PAPER, TsMs: int64(1000*(i+1) + 1),
			}}})
		}
	}
	// page by 2: each created_ms group holds one order of a and one of b
	items, next, err := s.ListOrders(ctx, user, OrderFilter{Limit: 2})
	if err != nil || len(items) != 2 || next == nil || *next != EncodeCursor(5000, items[1].ClientOrderID) || items[0].CreatedMs != 5000 {
		t.Fatalf("page1 %v %v %v", items, next, err)
	}
	items, next, _ = s.ListOrders(ctx, user, OrderFilter{Limit: 2, Cursor: *next})
	if len(items) != 2 || items[0].CreatedMs != 4000 || *next != EncodeCursor(4000, items[1].ClientOrderID) {
		t.Fatalf("page2 %v", items)
	}
	all, next, _ := s.ListOrders(ctx, user, OrderFilter{})
	if len(all) != 10 || next != nil {
		t.Fatalf("all %d next %v", len(all), next)
	}
	for i := 1; i < len(all); i++ {
		if all[i].CreatedMs > all[i-1].CreatedMs {
			t.Fatal("not newest first")
		}
	}
	byStrat, _, _ := s.ListOrders(ctx, user, OrderFilter{StrategyID: &a.ID, Status: "filled"})
	if len(byStrat) != 3 {
		t.Fatalf("filter strategy+status %d", len(byStrat))
	}
	for _, o := range byStrat {
		if o.Status != "filled" || *o.StrategyID != a.ID || o.Price != nil {
			t.Fatalf("bad row %+v", o)
		}
	}
	if items, _, _ := s.ListOrders(ctx, user, OrderFilter{StrategyID: &o.ID}); len(items) != 0 {
		t.Fatal("other user's orders visible")
	}

	fills, next, err := s.ListFills(ctx, user, FillFilter{Limit: 2})
	if err != nil || len(fills) != 2 || fills[0].TsMs != 5001 || next == nil || fills[0].Liquidity != "taker" {
		t.Fatalf("fills %v %v %v", fills, next, err)
	}
	if ms, _, err := DecodeCursor(*next); err != nil || ms != 5001 {
		t.Fatalf("fill cursor %v %v", ms, err)
	}
	fills, next, _ = s.ListFills(ctx, user, FillFilter{StrategyID: &b.ID, Cursor: *next})
	if len(fills) != 4 || next != nil {
		t.Fatalf("fills b %d", len(fills))
	}

	for _, st := range []Strategy{a, o} {
		put(posEv(st.ID, "2", 10))
	}
	pos, err := s.ListPositions(ctx, user)
	if err != nil || len(pos) != 1 || pos[0].StrategyID != a.ID {
		t.Fatalf("positions %v %v", pos, err)
	}
	if _, err := s.GetPosition(ctx, uuid.New(), "BTCUSDT"); err == nil {
		t.Fatal("expected not found")
	}
}

func TestClampLimit(t *testing.T) {
	for in, want := range map[int]int32{0: 100, -1: 100, 1: 1, 500: 500, 501: 500} {
		if got := clampLimit(in, 100, 500); got != want {
			t.Errorf("clamp(%d)=%d", in, got)
		}
	}
}
