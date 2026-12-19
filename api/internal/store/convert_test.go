package store

import (
	"encoding/json"
	"strings"
	"testing"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func TestEnumString(t *testing.T) {
	tests := []struct {
		in   interface{ String() string }
		want string
	}{
		{enginepb.Side_SIDE_BUY, "buy"},
		{enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER, "limit_maker"},
		{enginepb.Interval_INTERVAL_1M, "1m"},
		{enginepb.Interval_INTERVAL_15M, "15m"},
		{enginepb.TimeInForce_TIME_IN_FORCE_GTC, "gtc"},
		{enginepb.OrderStatus_ORDER_STATUS_PARTIALLY_FILLED, "partially_filled"},
		{enginepb.StrategyKind_STRATEGY_KIND_EMA_CROSS_RSI, "ema_cross_rsi"},
		{enginepb.StrategyState_STRATEGY_STATE_STOPPING, "stopping"},
		{enginepb.Mode_MODE_PAPER, "paper"},
		{enginepb.Liquidity_LIQUIDITY_MAKER, "maker"},
		{enginepb.Urgency_URGENCY_PASSIVE, "passive"},
		{enginepb.Side_SIDE_UNSPECIFIED, ""},
		{enginepb.Side(99), ""},
	}
	for _, tt := range tests {
		var got string
		switch v := tt.in.(type) {
		case enginepb.Side:
			got = EnumString(v)
		case enginepb.OrderType:
			got = EnumString(v)
		case enginepb.Interval:
			got = EnumString(v)
		case enginepb.TimeInForce:
			got = EnumString(v)
		case enginepb.OrderStatus:
			got = EnumString(v)
		case enginepb.StrategyKind:
			got = EnumString(v)
		case enginepb.StrategyState:
			got = EnumString(v)
		case enginepb.Mode:
			got = EnumString(v)
		case enginepb.Liquidity:
			got = EnumString(v)
		case enginepb.Urgency:
			got = EnumString(v)
		}
		if got != tt.want {
			t.Errorf("EnumString(%v)=%q want %q", tt.in, got, tt.want)
		}
	}
	if EnumString(nil) != "" {
		t.Error("nil enum")
	}
}

func TestQuoteAsset(t *testing.T) {
	for in, want := range map[string]string{"BTCUSDT": "USDT", "ETHUSDT": "USDT", "ETHBTC": "BTC", "BNBFDUSD": "FDUSD", "X": ""} {
		got, err := QuoteAsset(in)
		if got != want || (want == "") != (err != nil) {
			t.Errorf("QuoteAsset(%s)=%q,%v", in, got, err)
		}
	}
}

func sp(s string) *string { return &s }

func protoOrder() *enginepb.Order {
	return &enginepb.Order{
		ClientOrderId: "mb1", StrategyId: sp("6f1c2d3e-0000-4000-8000-000000000001"), Symbol: "BTCUSDT",
		Side: enginepb.Side_SIDE_BUY, OrderType: enginepb.OrderType_ORDER_TYPE_LIMIT_MAKER,
		TimeInForce: enginepb.TimeInForce_TIME_IN_FORCE_GTC, Price: sp("64250.50"), Qty: "0.001", FilledQty: "0",
		Status: enginepb.OrderStatus_ORDER_STATUS_NEW, Mode: enginepb.Mode_MODE_PAPER, CreatedMs: 1, UpdatedMs: 2,
	}
}

func TestOrderFromProtoJSON(t *testing.T) {
	o, err := OrderFromProto(protoOrder())
	if err != nil {
		t.Fatal(err)
	}
	b, _ := json.Marshal(o)
	want := `{"client_order_id":"mb1","exchange_order_id":null,"strategy_id":"6f1c2d3e-0000-4000-8000-000000000001","symbol":"BTCUSDT","side":"buy","order_type":"limit_maker","time_in_force":"gtc","price":"64250.5","qty":"0.001","filled_qty":"0","avg_fill_price":null,"status":"new","mode":"paper","reject_reason":null,"created_ms":1,"updated_ms":2}`
	if string(b) != want {
		t.Fatalf("got  %s\nwant %s", b, want)
	}
}

func TestFromProtoErrors(t *testing.T) {
	bad := []func() error{
		func() error { p := protoOrder(); p.Qty = "abc"; _, err := OrderFromProto(p); return err },
		func() error { p := protoOrder(); p.Qty = ""; _, err := OrderFromProto(p); return err },
		func() error { p := protoOrder(); p.Side = 0; _, err := OrderFromProto(p); return err },
		func() error { p := protoOrder(); p.StrategyId = sp("nope"); _, err := OrderFromProto(p); return err },
		func() error { _, err := OrderFromProto(nil); return err },
		func() error {
			_, err := FillFromProto(&enginepb.Fill{FillId: "1", ClientOrderId: "x", Price: "1.0.0"})
			return err
		},
		func() error { _, err := PositionFromProto(&enginepb.Position{StrategyId: "bad"}); return err },
		func() error {
			_, err := SignalFromProto(&enginepb.Signal{StrategyId: "6f1c2d3e-0000-4000-8000-000000000001", Side: 1})
			return err
		},
		func() error { _, err := CandleFromProto(&enginepb.Candle{Interval: 1, Open: "x"}); return err },
		func() error { _, err := TradeFromProto(&enginepb.Trade{Price: "1", Qty: ""}); return err },
		func() error { _, err := TopOfBookFromProto(&enginepb.TopOfBook{BidPrice: "1"}); return err },
		func() error { _, err := BacktestMetricsFromProto(&enginepb.BacktestMetrics{}); return err },
	}
	for i, f := range bad {
		if f() == nil {
			t.Errorf("case %d: expected error", i)
		}
	}
}

func TestSignalAndMarketJSON(t *testing.T) {
	base := enginepb.Signal{StrategyId: "6f1c2d3e-0000-4000-8000-000000000001", Symbol: "BTCUSDT", Side: enginepb.Side_SIDE_SELL,
		Urgency: enginepb.Urgency_URGENCY_URGENT, Reason: "r", TsMs: 5}
	cases := []struct {
		set  func(p *enginepb.Signal)
		want string
	}{
		{func(p *enginepb.Signal) { p.Size = &enginepb.Signal_BaseQty{BaseQty: "0.01"} }, `"size":{"base_qty":"0.01"}`},
		{func(p *enginepb.Signal) { p.Size = &enginepb.Signal_QuoteAmount{QuoteAmount: "100"} }, `"size":{"quote_amount":"100"}`},
		{func(p *enginepb.Signal) { p.Size = &enginepb.Signal_ClosePosition{ClosePosition: true} }, `"size":"close_position"`},
	}
	for _, c := range cases {
		p := &enginepb.Signal{StrategyId: base.StrategyId, Symbol: base.Symbol, Side: base.Side, Urgency: base.Urgency, Reason: base.Reason, TsMs: base.TsMs}
		c.set(p)
		s, err := SignalFromProto(p)
		if err != nil {
			t.Fatal(err)
		}
		b, _ := json.Marshal(s)
		if !strings.Contains(string(b), c.want) || !strings.Contains(string(b), `"urgency":"urgent"`) || !strings.Contains(string(b), `"limit_price":null`) {
			t.Fatalf("signal json %s", b)
		}
	}
	tob, err := TopOfBookFromProto(&enginepb.TopOfBook{Symbol: "BTCUSDT", BidPrice: "1", BidQty: "2", AskPrice: "3", AskQty: "4", TsMs: 9})
	if err != nil {
		t.Fatal(err)
	}
	b, _ := json.Marshal(tob)
	if string(b) != `{"symbol":"BTCUSDT","bid":{"price":"1","qty":"2"},"ask":{"price":"3","qty":"4"},"ts_ms":9}` {
		t.Fatalf("tob %s", b)
	}
	tr, err := TradeFromProto(&enginepb.Trade{Symbol: "BTCUSDT", TradeId: 7, Price: "1.5", Qty: "2", TsMs: 3, BuyerIsMaker: true})
	if err != nil {
		t.Fatal(err)
	}
	b, _ = json.Marshal(tr)
	if string(b) != `{"symbol":"BTCUSDT","trade_id":7,"price":"1.5","qty":"2","ts_ms":3,"buyer_is_maker":true}` {
		t.Fatalf("trade %s", b)
	}
	c, err := CandleFromProto(&enginepb.Candle{Symbol: "BTCUSDT", Interval: enginepb.Interval_INTERVAL_1H, OpenTimeMs: 0, CloseTimeMs: 3599999,
		Open: "1", High: "2", Low: "0.5", Close: "1.5", Volume: "10", QuoteVolume: "15", Trades: 4, Closed: true})
	if err != nil {
		t.Fatal(err)
	}
	b, _ = json.Marshal(c)
	if string(b) != `{"symbol":"BTCUSDT","interval":"1h","open_time_ms":0,"close_time_ms":3599999,"open":"1","high":"2","low":"0.5","close":"1.5","volume":"10","quote_volume":"15","trades":4,"closed":true}` {
		t.Fatalf("candle %s", b)
	}
	m, err := BacktestMetricsFromProto(&enginepb.BacktestMetrics{InitialEquity: "1000", FinalEquity: "1100", TotalReturnPct: "10",
		BuyHoldReturnPct: "5", MaxDrawdownPct: "2", SharpeRatio: "1.2", NumTrades: 3, WinRatePct: "66.6", FeesPaid: "1", ExposurePct: "50"})
	if err != nil {
		t.Fatal(err)
	}
	b, _ = json.Marshal(m)
	if !strings.Contains(string(b), `"num_trades":3`) || !strings.Contains(string(b), `"sharpe_ratio":"1.2"`) {
		t.Fatalf("metrics %s", b)
	}
}
