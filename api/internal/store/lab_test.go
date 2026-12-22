package store

import (
	"context"
	"testing"

	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func decStr(p *decimal.Decimal) string {
	if p == nil {
		return "<nil>"
	}
	return p.String()
}

func TestPctChange(t *testing.T) {
	cases := []struct{ a, b, want string }{
		{"1100", "1000", "10"},
		{"900", "1000", "-10"},
		{"1000", "3", "33233.3333"},
		{"5", "0", "0"},
		{"5", "-1", "0"},
	}
	for _, c := range cases {
		if got := pctChange(d(c.a), d(c.b)); !got.Equal(d(c.want)) {
			t.Errorf("pctChange(%s,%s) = %s, want %s", c.a, c.b, got, c.want)
		}
	}
}

func TestComputeLab(t *testing.T) {
	const day = int64(dayMs)
	start := 10 * day
	buy := LabFill{ClientOrderID: "o1", FillFlow: FillFlow{Side: "buy", Price: d("100"), Qty: d("5"), Fee: d("0.5"), FeeAsset: "USDT", TsMs: start + 1000}}
	buy2 := LabFill{ClientOrderID: "o1", FillFlow: FillFlow{Side: "buy", Price: d("100"), Qty: d("1"), Fee: d("0.001"), FeeAsset: "BTC", TsMs: start + 2000}}
	sell := LabFill{ClientOrderID: "o2", FillFlow: FillFlow{Side: "sell", Price: d("150"), Qty: d("3"), Fee: d("0"), FeeAsset: "USDT", TsMs: start + 2*day}}
	marks := []Mark{{start + day - 1, d("120")}, {start + 2*day - 1, d("80")}, {start + 3*day - 1, d("150")}}

	t.Run("no fills, no marks", func(t *testing.T) {
		r := ComputeLab(d("1000"), "BTCUSDT", start, nil, nil, LabPrices{})
		if !r.Equity.Equal(d("1000")) || !r.ReturnPct.IsZero() || !r.MaxDrawdownPct.IsZero() || r.Trades != 0 ||
			r.MarkPrice != nil || r.BHReturnPct != nil || r.BHStartPrice != nil || len(r.Points) != 1 || r.Points[0].BHReturnPct != nil {
			t.Fatalf("%+v", r)
		}
	})

	t.Run("holding usdt, b&h moves", func(t *testing.T) {
		r := ComputeLab(d("1000"), "BTCUSDT", start, nil, marks, LabPrices{Start: &Mark{start - 5, d("100")}})
		// B&H after the 0.1 % buy fee: 150/100 × 0.999 − 1 = 49.85 %; at the start only the fee.
		if !r.Equity.Equal(d("1000")) || !r.ReturnPct.IsZero() || !r.ExposurePct.IsZero() || decStr(r.BHReturnPct) != "49.85" ||
			len(r.Points) != 4 || decStr(r.Points[2].BHReturnPct) != "-20.08" || decStr(r.Points[0].BHReturnPct) != "-0.1" {
			t.Fatalf("%+v", r)
		}
		if r.BHApprox || r.BHStartMs == nil || *r.BHStartMs != start-5 {
			t.Fatalf("start %v approx %v", r.BHStartMs, r.BHApprox)
		}
	})

	t.Run("now price marks equity and b&h alike, with a final point", func(t *testing.T) {
		now := &Mark{start + 3*day + 5000, d("200")}
		r := ComputeLab(d("1000"), "BTCUSDT", start, []LabFill{buy}, marks, LabPrices{Start: &Mark{start, d("100")}, Now: now})
		// quote 499.5, qty 5 at 200 → 1499.5 (+49.95 %); B&H 200/100 × 0.999 − 1 = 99.8 %.
		if !r.Equity.Equal(d("1499.5")) || !r.ReturnPct.Equal(d("49.95")) || decStr(r.BHReturnPct) != "99.8" ||
			r.MarkPrice == nil || !r.MarkPrice.Equal(d("200")) || *r.MarkMs != now.TsMs {
			t.Fatalf("%+v", r)
		}
		last := r.Points[len(r.Points)-1]
		if len(r.Points) != 5 || last.TsMs != now.TsMs || !last.Equity.Equal(d("1499.5")) || decStr(last.BHReturnPct) != "99.8" {
			t.Fatalf("points %+v", r.Points)
		}
		// A now price at the last mark's time adds no point.
		r = ComputeLab(d("1000"), "BTCUSDT", start, nil, marks, LabPrices{Start: &Mark{start, d("100")}, Now: &Mark{marks[2].TsMs, d("150")}})
		if len(r.Points) != 4 {
			t.Fatalf("points %d", len(r.Points))
		}
	})

	t.Run("no start price: first mark, approximate", func(t *testing.T) {
		r := ComputeLab(d("1000"), "BTCUSDT", start, nil, marks, LabPrices{})
		if !r.BHApprox || r.BHStartMs == nil || *r.BHStartMs != marks[0].TsMs || decStr(r.BHStartPrice) != "120" {
			t.Fatalf("%+v", r)
		}
	})

	t.Run("buy, mark, sell, mark", func(t *testing.T) {
		// After both buys: quote 1000-500-0.5-100 = 399.5, qty 5.999.
		// Mark 120 → 399.5+719.88 = 1119.38 (peak). Mark 80 → 399.5+479.92 = 879.42:
		// dd = (1119.38-879.42)/1119.38 = 21.4369…%. Sell 3@150 at the day-2 close time+1
		// (after the 80 mark): quote 849.5, qty 2.999. Mark 150 → 849.5+449.85 = 1299.35.
		r := ComputeLab(d("1000"), "BTCUSDT", start, []LabFill{buy, buy2, sell}, marks, LabPrices{})
		if !r.Equity.Equal(d("1299.35")) || !r.ReturnPct.Equal(d("29.935")) {
			t.Fatalf("equity %s return %s", r.Equity, r.ReturnPct)
		}
		if !r.MaxDrawdownPct.Equal(d("21.4369")) {
			t.Fatalf("max dd %s", r.MaxDrawdownPct)
		}
		if r.Trades != 2 || r.Fills != 3 || !r.BaseQty.Equal(d("2.999")) || !r.QuoteQty.Equal(d("849.5")) {
			t.Fatalf("trades %d fills %d qty %s quote %s", r.Trades, r.Fills, r.BaseQty, r.QuoteQty)
		}
		// Exposure 449.85 / 1299.35 = 34.6212%. B&H start = first mark (no base) 120 → 150, after fee = 24.875%.
		if !r.ExposurePct.Equal(d("34.6212")) || decStr(r.BHStartPrice) != "120" || decStr(r.BHReturnPct) != "24.875" {
			t.Fatalf("exposure %s bh %s/%s", r.ExposurePct, decStr(r.BHStartPrice), decStr(r.BHReturnPct))
		}
		if len(r.Points) != 4 || !r.Points[1].Equity.Equal(d("1119.38")) || !r.Points[2].ReturnPct.Equal(d("-12.058")) ||
			r.MarkMs == nil || *r.MarkMs != marks[2].TsMs {
			t.Fatalf("points %+v", r.Points)
		}
	})

	t.Run("fill price marks before any candle", func(t *testing.T) {
		r := ComputeLab(d("1000"), "BTCUSDT", start, []LabFill{buy}, nil, LabPrices{})
		// quote 499.5 + 5×100 = 999.5: −0.05 %, dd 0.05 %, exposure 50.025…%.
		if !r.Equity.Equal(d("999.5")) || !r.ReturnPct.Equal(d("-0.05")) || !r.MaxDrawdownPct.Equal(d("0.05")) ||
			!r.ExposurePct.Equal(d("50.025")) || r.BHReturnPct != nil {
			t.Fatalf("%+v", r)
		}
	})
}

// DB: LabSummary from rows — start = created_at, B&H base = the close at or before the start
// (any interval), daily marks = last close per UTC day, other users' strategies hidden.
func TestLabSummaryDB(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "lab@b.c")
	other := seedUser(t, pool, "other@b.c")
	const day = int64(dayMs)
	start := 20 * day
	mk := func(name string) Strategy {
		t.Helper()
		st, err := s.CreateStrategy(ctx, user, StrategyIn{
			Name: name, Kind: "trend_vol", Symbol: "BTCUSDT", Interval: "1d", Mode: "paper",
			Params:     []byte(`{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`),
			RiskLimits: []byte(riskJSON), InitialQuoteBalance: d("1000"),
		})
		if err != nil {
			t.Fatal(err)
		}
		if _, err := pool.Exec(ctx, "UPDATE strategies SET created_at = $2 WHERE id = $1", st.ID, msToTS(start)); err != nil {
			t.Fatal(err)
		}
		return st
	}
	st := mk("lab-a")
	if _, err := s.CreateStrategy(ctx, other, StrategyIn{
		Name: "hidden", Kind: "trend_vol", Symbol: "BTCUSDT", Interval: "1d", Mode: "paper",
		Params:     []byte(`{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`),
		RiskLimits: []byte(riskJSON), InitialQuoteBalance: d("1000"),
	}); err != nil {
		t.Fatal(err)
	}
	candle := func(iv string, open, dur int64, c string) {
		t.Helper()
		if err := s.UpsertCandle(ctx, Candle{
			Symbol: "BTCUSDT", Interval: iv, OpenTimeMs: open, CloseTimeMs: open + dur - 1,
			Open: d(c), High: d(c), Low: d(c), Close: d(c), Volume: d("1"), QuoteVolume: d(c), Trades: 1, Closed: true,
		}); err != nil {
			t.Fatal(err)
		}
	}
	candle("1d", start-day, day, "100")       // closes just before the start: B&H base
	candle("1m", start+60_000, 60_000, "105") // same day as the next 1d close, earlier
	candle("1d", start, day, "110")           // day 20 last close
	candle("1m", start+day+60_000, 60_000, "90")
	candle("1m", start+day+120_000, 60_000, "95") // day 21 last close
	candle("1d", start+5*day, day, "999")         // after now: ignored

	sid := st.ID.String()
	var seq uint64
	put := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := s.ApplyEvent(ctx, "run-lab", ev); err != nil {
			t.Fatal(err)
		}
	}
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
		ClientOrderId: "lab-1", StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_MARKET, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
		Qty: "5", FilledQty: "0", Status: enginepb.OrderStatus_ORDER_STATUS_NEW, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: start + 1000, UpdatedMs: start + 1000,
	}}})
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
		FillId: "1", ClientOrderId: "lab-1", StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		Price: "100", Qty: "5", Fee: "0", FeeAsset: "USDT", Liquidity: enginepb.Liquidity_LIQUIDITY_TAKER,
		Mode: enginepb.Mode_MODE_PAPER, TsMs: start + 1000,
	}}})

	now := start + 2*day + 3_600_000
	got, err := s.LabSummary(ctx, user, now, nil)
	if err != nil {
		t.Fatal(err)
	}
	if len(got) != 1 || got[0].Name != "lab-a" || got[0].StartMs != start {
		t.Fatalf("items %+v", got)
	}
	r := got[0]
	// quote 500, qty 5. Day 20 last close 110 → 1050; day 21 last close 95 → 975 (dd from 1050:
	// 7.1428…%). B&H 100 → 95 after the buy fee = −5.095 %, approximate (no 1m start candle).
	if len(r.Points) != 3 || !r.Points[1].Equity.Equal(d("1050")) || !r.Equity.Equal(d("975")) ||
		!r.ReturnPct.Equal(d("-2.5")) || !r.MaxDrawdownPct.Equal(d("7.1429")) {
		t.Fatalf("result %+v", r.LabResult)
	}
	if decStr(r.BHStartPrice) != "100" || decStr(r.BHReturnPct) != "-5.095" || !r.BHApprox || r.Trades != 1 || r.MarkMs == nil ||
		*r.MarkMs != start+day+180_000-1 {
		t.Fatalf("bh %s/%s trades %d mark %v", decStr(r.BHStartPrice), decStr(r.BHReturnPct), r.Trades, r.MarkMs)
	}

	// A 1m candle covering the start becomes the exact start price (close 102).
	candle("1m", start-30_000, 60_000, "102")
	got, err = s.LabSummary(ctx, user, now, nil)
	if err != nil {
		t.Fatal(err)
	}
	r = got[0]
	// 95/102 × 0.999 − 1 = −6.9559 %.
	if decStr(r.BHStartPrice) != "102" || r.BHApprox || *r.BHStartMs != start+29_999 || decStr(r.BHReturnPct) != "-6.9559" {
		t.Fatalf("1m start: %s %v %v %s", decStr(r.BHStartPrice), r.BHApprox, r.BHStartMs, decStr(r.BHReturnPct))
	}
	// A live price newer than the newest close is the now price for equity and B&H.
	live := map[string]Mark{"BTCUSDT": {TsMs: now - 1000, Price: d("99")}}
	got, err = s.LabSummary(ctx, user, now, live)
	if err != nil {
		t.Fatal(err)
	}
	r = got[0]
	// equity 500 + 5×99 = 995 (−0.5 %); B&H 99/102 × 0.999 − 1 = −3.0397 %.
	if !r.Equity.Equal(d("995")) || !r.ReturnPct.Equal(d("-0.5")) || decStr(r.BHReturnPct) != "-3.0382" ||
		len(r.Points) != 4 || r.Points[3].TsMs != now-1000 {
		t.Fatalf("live: %+v", r.LabResult)
	}

	// Backfill start: 5 min before the strategy's creation until a 1m candle near it is stored
	// (then the newest stored 1m open).
	from, err := s.Backfill1mFrom(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := from["BTCUSDT"]; ok {
		t.Fatalf("stopped/draft strategies must not need a backfill: %v", from)
	}
	if _, err := pool.Exec(ctx, "UPDATE strategies SET state = 'running' WHERE id = $1", st.ID); err != nil {
		t.Fatal(err)
	}
	from, err = s.Backfill1mFrom(ctx)
	if err != nil || from["BTCUSDT"] != start+day+120_000 {
		t.Fatalf("with stored 1m: %v %v", from, err)
	}
	if _, err := pool.Exec(ctx, "DELETE FROM candles WHERE interval = '1m' AND open_time = $1", msToTS(start-30_000)); err != nil {
		t.Fatal(err)
	}
	from, err = s.Backfill1mFrom(ctx)
	if err != nil || from["BTCUSDT"] != start-5*60_000 {
		t.Fatalf("no 1m at start: %v %v", from, err)
	}

	// Halt reason from the newest halted event.
	if _, _, ok, err := s.LatestEngineHalt(ctx); ok || err != nil {
		t.Fatalf("no halt yet: %v %v", ok, err)
	}
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{Reason: "mainnet key check failed: ip"}}})
	reason, _, ok, err := s.LatestEngineHalt(ctx)
	if !ok || err != nil || reason != "mainnet key check failed: ip" {
		t.Fatalf("halt %q %v %v", reason, ok, err)
	}
}
