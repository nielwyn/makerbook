package httpapi

import (
	"encoding/json"
	"testing"
)

func TestDecUnmarshal(t *testing.T) {
	tests := []struct {
		in string
		ok bool
	}{
		{`"10"`, true}, {`"0.001"`, true}, {`"-1.5"`, true},
		{`10`, false}, {`"1e3"`, false}, {`"abc"`, false}, {`""`, false}, {`" 1"`, false}, {`null`, false},
	}
	for _, tt := range tests {
		var d Dec
		if err := json.Unmarshal([]byte(tt.in), &d); (err == nil) != tt.ok {
			t.Errorf("%s: %v", tt.in, err)
		}
	}
}

func TestValidateParams(t *testing.T) {
	tests := []struct {
		kind, raw string
		ok        bool
	}{
		{"dca", `{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}`, true},
		{"dca", `{"quote_amount":"25","every_n_candles":24,"limit_offset_bps":"0"}`, true},
		{"dca", `{"quote_amount":"25","every_n_candles":24,"max_buys":3,"limit_offset_bps":"9999.9"}`, true},
		{"dca", `{"quote_amount":"0","every_n_candles":24,"limit_offset_bps":"5"}`, false},
		{"dca", `{"quote_amount":"25","limit_offset_bps":"5"}`, false},
		{"dca", `{"quote_amount":"25","every_n_candles":1.5,"limit_offset_bps":"5"}`, false},
		{"dca", `{"quote_amount":"25","every_n_candles":1,"limit_offset_bps":"-1"}`, false},
		{"dca", `[]`, false},
		{"ema_cross_rsi", `{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}`, true},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, true},
		{"trend_vol", `{"sma_period":20,"target_vol":"0.05","vol_lookback":5,"band":"0.5"}`, true},
		{"trend_vol", `{"sma_period":400,"target_vol":"2","vol_lookback":365,"band":"0.01"}`, true},
		{"trend_vol", `{"sma_period":19,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":401,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.04","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"2.1","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":4,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.6"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"0.02"}`, true},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"0"}`, true},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"0.2"}`, true},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"0.21"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"-0.01"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":0.02}`, false},
		{"trend_vol", `{"sma_periods":[50,100,200],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, true},
		{"trend_vol", `{"sma_periods":[20,50,100,200,400],"target_vol":"0.4","vol_lookback":30,"band":"0.1","trend_margin":"0.02"}`, true},
		{"trend_vol", `{"sma_period":50,"sma_periods":[50,100],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_periods":[],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_periods":[20,30,40,50,60,70],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_periods":[19,50],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_periods":[50,401],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_periods":[50,50],"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","bogus":1}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30}`, false},
		{"trend_vol", `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1","x":1}`, false},
		{"ema_cross_rsi", `{"fast_period":0,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}`, false},
		{"ema_cross_rsi", `{"fast_period":9,"slow_period":21,"rsi_period":1,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}`, false},
		{"ema_cross_rsi", `{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"101","quote_amount":"100"}`, false},
		{"ema_cross_rsi", `{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"0","rsi_sell_min":"80","quote_amount":"100"}`, false},
		{"ml", `{"model":"x"}`, true},
		{"ml", `"x"`, false},
		{"dca", `null`, false},
	}
	for _, tt := range tests {
		if _, err := validateParams(tt.kind, json.RawMessage(tt.raw)); (err == nil) != tt.ok {
			t.Errorf("%s %s: %v", tt.kind, tt.raw, err)
		}
	}
}

func TestValidateRiskLimits(t *testing.T) {
	good := `{"max_order_quote":"100","max_position_quote":"100","max_daily_loss_quote":"50","max_drawdown_pct":"100","max_open_orders":1}`
	rl, raw, err := validateRiskLimits(json.RawMessage(good))
	if err != nil || rl.MaxOpenOrders != 1 || string(raw) != good {
		t.Fatalf("%+v %s %v", rl, raw, err)
	}
	for _, bad := range []string{
		`{}`, `{"max_order_quote":"100","max_position_quote":"100","max_daily_loss_quote":"0","max_drawdown_pct":"20","max_open_orders":1}`,
		`{"max_order_quote":"100","max_position_quote":"100","max_daily_loss_quote":"5","max_drawdown_pct":"20","max_open_orders":-1}`,
	} {
		if _, _, err := validateRiskLimits(json.RawMessage(bad)); err == nil {
			t.Errorf("accepted %s", bad)
		}
	}
}

func TestValidateBacktestSlippageDefault(t *testing.T) {
	tests := []struct {
		extra, want string
	}{
		{"", "5"}, // non-zero default (review item 16)
		{`,"slippage_bps":"0"`, "0"},
		{`,"slippage_bps":"2.5"`, "2.5"},
	}
	for _, tt := range tests {
		var in backtestIn
		if err := json.Unmarshal([]byte(backtestBody(tt.extra)), &in); err != nil {
			t.Fatalf("%s: %v", tt.extra, err)
		}
		out, err := validateBacktest(in)
		if err != nil {
			t.Fatalf("%s: %v", tt.extra, err)
		}
		if out.SlippageBps.String() != tt.want || out.FeeMakerBps.String() != "10" {
			t.Errorf("%s: slippage %s fee %s", tt.extra, out.SlippageBps, out.FeeMakerBps)
		}
	}
}
