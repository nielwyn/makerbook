package store

import (
	"context"
	"testing"

	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func d(s string) decimal.Decimal { return decimal.RequireFromString(s) }

func TestComputeRiskSeed(t *testing.T) {
	const day = int64(dayMs)
	now := 10*day + 3_600_000 // 01:00 UTC on day 10
	buy := FillFlow{Side: "buy", Price: d("100"), Qty: d("10"), Fee: d("0.01"), FeeAsset: "BTC", TsMs: 2 * day}
	sell := FillFlow{Side: "sell", Price: d("130"), Qty: d("5"), Fee: d("0.65"), FeeAsset: "USDT", TsMs: 8 * day}
	cases := []struct {
		name          string
		fills         []FillFlow
		marks         []Mark
		dayStart, pek string
	}{
		{"no fills", nil, nil, "1000", "1000"},
		{
			// After the buy: quote 0, qty 9.99. Peak at mark 150 (1498.5); day start uses the
			// 120 close of day 9 after the sell: quote 649.35 + 4.99*120 = 1248.15.
			"buy, peak, sell, day start",
			[]FillFlow{buy, sell},
			[]Mark{{3 * day, d("150")}, {9*day + 1, d("120")}, {10*day + 60_000, d("80")}},
			"1248.15", "1498.5",
		},
		{
			// Only fills today: the day starts at the initial quote.
			"fills today only",
			[]FillFlow{{Side: "buy", Price: d("100"), Qty: d("1"), Fee: d("0.1"), FeeAsset: "USDT", TsMs: now - 1000}},
			[]Mark{{now - 500, d("200")}},
			"1000", "1099.9",
		},
		{
			// Third-asset fee is not converted; events after now are ignored.
			"bnb fee and future",
			[]FillFlow{{Side: "buy", Price: d("100"), Qty: d("1"), Fee: d("0.01"), FeeAsset: "BNB", TsMs: day}},
			[]Mark{{2 * day, d("110")}, {now + 1, d("1000")}},
			"1010", "1010",
		},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			got := ComputeRiskSeed(d("1000"), "BTCUSDT", c.fills, c.marks, now)
			if !got.DayStartEquity.Equal(d(c.dayStart)) || !got.PeakEquity.Equal(d(c.pek)) {
				t.Fatalf("got day %s peak %s, want %s / %s", got.DayStartEquity, got.PeakEquity, c.dayStart, c.pek)
			}
		})
	}
}

// DB: trend_vol kind (migration 00002), positions.other_fees round trip, RiskSeed from rows.
func TestTrendVolKindOtherFeesAndRiskSeedDB(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "tv@b.c")
	st, err := s.CreateStrategy(ctx, user, StrategyIn{
		Name: "tv", Kind: "trend_vol", Symbol: "BTCUSDT", Interval: "1d", Mode: "paper",
		Params:              []byte(`{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`),
		RiskLimits:          []byte(riskJSON),
		InitialQuoteBalance: d("1000"),
	})
	if err != nil {
		t.Fatalf("create trend_vol: %v", err)
	}
	if _, err := pool.Exec(ctx, "INSERT INTO strategies (user_id, name, kind, symbol, interval, risk_limits, initial_quote_balance) VALUES ($1, 'bad', 'grid', 'BTCUSDT', '1d', '{}', 1)", user); err == nil {
		t.Fatal("kind CHECK must still reject unknown kinds")
	}
	sid := st.ID.String()
	var seq uint64
	put := func(ev *enginepb.EngineEvent) {
		seq++
		ev.Seq = seq
		if _, _, _, err := s.ApplyEvent(ctx, "run-tv", ev); err != nil {
			t.Fatal(err)
		}
	}
	const day = int64(dayMs)
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_OrderUpdate{OrderUpdate: &enginepb.Order{
		ClientOrderId: "tv-1", StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		OrderType: enginepb.OrderType_ORDER_TYPE_MARKET, TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC,
		Qty: "5", FilledQty: "0", Status: enginepb.OrderStatus_ORDER_STATUS_NEW, Mode: enginepb.Mode_MODE_PAPER,
		CreatedMs: day, UpdatedMs: day,
	}}})
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Fill{Fill: &enginepb.Fill{
		FillId: "1", ClientOrderId: "tv-1", StrategyId: &sid, Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_BUY,
		Price: "100", Qty: "5", Fee: "0.005", FeeAsset: "BTC", Liquidity: enginepb.Liquidity_LIQUIDITY_TAKER,
		Mode: enginepb.Mode_MODE_PAPER, TsMs: day + 1,
	}}})
	put(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_Position{Position: &enginepb.Position{
		StrategyId: sid, Symbol: "BTCUSDT", Qty: "4.995", AvgEntryPrice: "100.1", RealizedPnl: "0",
		FeesPaidQuote: "0.5", UpdatedMs: day + 1, OtherFees: map[string]string{"BNB": "0.0012"},
	}}})
	pos, err := s.GetPosition(ctx, st.ID, "BTCUSDT")
	if err != nil || !pos.OtherFees["BNB"].Equal(d("0.0012")) || len(pos.OtherFees) != 1 {
		t.Fatalf("position %+v %v", pos, err)
	}
	for i, c := range []string{"140", "90"} { // closes of day 1 and day 2
		if err := s.UpsertCandle(ctx, Candle{
			Symbol: "BTCUSDT", Interval: "1d", OpenTimeMs: (int64(i) + 1) * day, CloseTimeMs: (int64(i)+2)*day - 1,
			Open: d(c), High: d(c), Low: d(c), Close: d(c), Volume: d("1"), QuoteVolume: d(c), Trades: 1, Closed: true,
		}); err != nil {
			t.Fatal(err)
		}
	}
	// Now = day 3, 01:00. quote 500, qty 4.995: peak 500 + 4.995*140 = 1199.3; day start
	// (after the 90 close) 500 + 4.995*90 = 949.55.
	seed, err := s.RiskSeed(ctx, st.ID, 3*day+3_600_000)
	if err != nil || !seed.PeakEquity.Equal(d("1199.3")) || !seed.DayStartEquity.Equal(d("949.55")) {
		t.Fatalf("seed %+v %v", seed, err)
	}
}
