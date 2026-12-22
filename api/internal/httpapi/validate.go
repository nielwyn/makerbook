package httpapi

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"regexp"
	"strings"
	"unicode/utf8"

	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store"
)

// Dec is a decimal that must arrive as a JSON string (C7: decimals = strings).
type Dec struct{ decimal.Decimal }

// UnmarshalJSON accepts only a quoted plain decimal.
func (d *Dec) UnmarshalJSON(b []byte) error {
	var s string
	if len(b) == 0 || b[0] != '"' {
		return errors.New("decimal must be a JSON string")
	}
	if err := json.Unmarshal(b, &s); err != nil {
		return err
	}
	v, err := decimal.NewFromString(s)
	if err != nil || strings.ContainsAny(s, "eE") || strings.TrimSpace(s) != s {
		return fmt.Errorf("invalid decimal %q", s)
	}
	d.Decimal = v
	return nil
}

var (
	symbolRE      = regexp.MustCompile(`^[A-Z0-9]{4,20}$`)
	c1Intervals   = set("1m", "5m", "15m", "1h", "4h", "1d")
	c1Kinds       = set("dca", "ema_cross_rsi", "ml", "trend_vol")
	strategyModes = set("paper", "live")
	orderStatuses = set("pending_new", "new", "partially_filled", "filled", "canceled", "rejected", "expired")
	tenThousand   = decimal.NewFromInt(10_000)
	hundred       = decimal.NewFromInt(100)
)

func set(v ...string) map[string]bool {
	m := make(map[string]bool, len(v))
	for _, s := range v {
		m[s] = true
	}
	return m
}

func validSymbol(s string) bool {
	if !symbolRE.MatchString(s) {
		return false
	}
	_, err := store.QuoteAsset(s)
	return err == nil
}

// strictUnmarshal decodes raw into dst with unknown fields rejected (serde deny_unknown_fields).
func strictUnmarshal(raw json.RawMessage, dst any) error {
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.DisallowUnknownFields()
	if err := dec.Decode(dst); err != nil {
		return err
	}
	if dec.More() {
		return errors.New("trailing data")
	}
	return nil
}

func positive(name string, d *Dec) error {
	if d == nil {
		return fmt.Errorf("%s is required", name)
	}
	if !d.IsPositive() {
		return fmt.Errorf("%s must be > 0", name)
	}
	return nil
}

func compact(raw json.RawMessage) (json.RawMessage, error) {
	var buf bytes.Buffer
	if err := json.Compact(&buf, raw); err != nil {
		return nil, err
	}
	return buf.Bytes(), nil
}

// dcaParams mirrors C2 DcaParams.
type dcaParams struct {
	QuoteAmount    *Dec    `json:"quote_amount"`
	EveryNCandles  *uint32 `json:"every_n_candles"`
	MaxBuys        *uint32 `json:"max_buys"`
	LimitOffsetBps *Dec    `json:"limit_offset_bps"`
}

// validate ports DcaParams::validate: quote_amount > 0; every_n_candles >= 1; max_buys != Some(0);
// 0 <= limit_offset_bps < 10_000.
func (p dcaParams) validate() error {
	if err := positive("params.quote_amount", p.QuoteAmount); err != nil {
		return err
	}
	if p.EveryNCandles == nil || *p.EveryNCandles < 1 {
		return errors.New("params.every_n_candles must be >= 1")
	}
	if p.MaxBuys != nil && *p.MaxBuys == 0 {
		return errors.New("params.max_buys must be null or >= 1")
	}
	if p.LimitOffsetBps == nil {
		return errors.New("params.limit_offset_bps is required")
	}
	if p.LimitOffsetBps.IsNegative() || p.LimitOffsetBps.GreaterThanOrEqual(tenThousand) {
		return errors.New("params.limit_offset_bps must be >= 0 and < 10000")
	}
	return nil
}

// emaCrossRsiParams mirrors C2 EmaCrossRsiParams.
type emaCrossRsiParams struct {
	FastPeriod  *uint32 `json:"fast_period"`
	SlowPeriod  *uint32 `json:"slow_period"`
	RsiPeriod   *uint32 `json:"rsi_period"`
	RsiBuyMax   *Dec    `json:"rsi_buy_max"`
	RsiSellMin  *Dec    `json:"rsi_sell_min"`
	QuoteAmount *Dec    `json:"quote_amount"`
}

// validate ports EmaCrossRsiParams::validate: 1 <= fast < slow; rsi_period >= 2;
// 0 < rsi_buy_max < rsi_sell_min <= 100; quote_amount > 0.
func (p emaCrossRsiParams) validate() error {
	if p.FastPeriod == nil || p.SlowPeriod == nil || p.RsiPeriod == nil {
		return errors.New("params.fast_period, slow_period and rsi_period are required")
	}
	if *p.FastPeriod < 1 || *p.FastPeriod >= *p.SlowPeriod {
		return errors.New("params require 1 <= fast_period < slow_period")
	}
	if *p.RsiPeriod < 2 {
		return errors.New("params.rsi_period must be >= 2")
	}
	if p.RsiBuyMax == nil || p.RsiSellMin == nil {
		return errors.New("params.rsi_buy_max and rsi_sell_min are required")
	}
	if !p.RsiBuyMax.IsPositive() || !p.RsiBuyMax.LessThan(p.RsiSellMin.Decimal) || p.RsiSellMin.GreaterThan(hundred) {
		return errors.New("params require 0 < rsi_buy_max < rsi_sell_min <= 100")
	}
	return positive("params.quote_amount", p.QuoteAmount)
}

// trendVolParams mirrors C2 TrendVolParams (approved 2026-12-20).
type trendVolParams struct {
	SmaPeriod   *uint32 `json:"sma_period"`
	TargetVol   *Dec    `json:"target_vol"`
	VolLookback *uint32 `json:"vol_lookback"`
	Band        *Dec    `json:"band"`
	// Optional (approved 2026-12-22; defaults keep the prior behaviour).
	TrendMargin *Dec     `json:"trend_margin"`
	SmaPeriods  []uint32 `json:"sma_periods"`
}

var (
	maxTrendMargin = decimal.New(2, -1)
	minTargetVol   = decimal.New(5, -2)
	maxTargetVol   = decimal.NewFromInt(2)
	maxBand        = decimal.New(5, -1)
)

// validate ports TrendVolParams::validate: 20 <= sma_period <= 400; 0.05 <= target_vol <= 2;
// 5 <= vol_lookback <= 365; 0 < band <= 0.5; 0 <= trend_margin <= 0.2; sma_periods (optional,
// replaces sma_period) has 1 to 5 distinct entries in [20, 400].
func (p trendVolParams) validate() error {
	if p.SmaPeriods == nil {
		if p.SmaPeriod == nil || *p.SmaPeriod < 20 || *p.SmaPeriod > 400 {
			return errors.New("params.sma_period must be in [20, 400]")
		}
	} else {
		if p.SmaPeriod != nil {
			return errors.New("params.sma_period and sma_periods are mutually exclusive")
		}
		if len(p.SmaPeriods) < 1 || len(p.SmaPeriods) > 5 {
			return errors.New("params.sma_periods must have 1 to 5 entries")
		}
		seen := map[uint32]bool{}
		for _, v := range p.SmaPeriods {
			if v < 20 || v > 400 {
				return errors.New("params.sma_periods entries must be in [20, 400]")
			}
			if seen[v] {
				return errors.New("params.sma_periods entries must be distinct")
			}
			seen[v] = true
		}
	}
	if p.TrendMargin != nil && (p.TrendMargin.IsNegative() || p.TrendMargin.GreaterThan(maxTrendMargin)) {
		return errors.New("params.trend_margin must be in [0, 0.2]")
	}
	if p.TargetVol == nil || p.TargetVol.LessThan(minTargetVol) || p.TargetVol.GreaterThan(maxTargetVol) {
		return errors.New("params.target_vol must be in [0.05, 2]")
	}
	if p.VolLookback == nil || *p.VolLookback < 5 || *p.VolLookback > 365 {
		return errors.New("params.vol_lookback must be in [5, 365]")
	}
	if p.Band == nil || !p.Band.IsPositive() || p.Band.GreaterThan(maxBand) {
		return errors.New("params.band must be in (0, 0.5]")
	}
	return nil
}

// validateParams checks params against the kind's C2 struct and returns them compacted.
// ml params are defined by step 11: only a JSON object is required here.
func validateParams(kind string, raw json.RawMessage) (json.RawMessage, error) {
	if len(bytes.TrimSpace(raw)) == 0 || bytes.Equal(bytes.TrimSpace(raw), []byte("null")) {
		return nil, errors.New("params is required")
	}
	var err error
	switch kind {
	case "dca":
		var p dcaParams
		if err = strictUnmarshal(raw, &p); err == nil {
			err = p.validate()
		}
	case "ema_cross_rsi":
		var p emaCrossRsiParams
		if err = strictUnmarshal(raw, &p); err == nil {
			err = p.validate()
		}
	case "trend_vol":
		var p trendVolParams
		if err = strictUnmarshal(raw, &p); err == nil {
			err = p.validate()
		}
	case "ml":
		var m map[string]json.RawMessage
		err = json.Unmarshal(raw, &m)
	default:
		return nil, fmt.Errorf("invalid kind %q", kind)
	}
	if err != nil {
		return nil, fmt.Errorf("invalid params: %v", err)
	}
	return compact(raw)
}

// riskIn mirrors C2 RiskLimits for strict decoding.
type riskIn struct {
	MaxOrderQuote     *Dec    `json:"max_order_quote"`
	MaxPositionQuote  *Dec    `json:"max_position_quote"`
	MaxDailyLossQuote *Dec    `json:"max_daily_loss_quote"`
	MaxDrawdownPct    *Dec    `json:"max_drawdown_pct"`
	MaxOpenOrders     *uint32 `json:"max_open_orders"`
}

// validateRiskLimits ports RiskLimits::validate: all amounts > 0; 0 < max_drawdown_pct <= 100;
// max_open_orders >= 1; max_order_quote <= max_position_quote.
func validateRiskLimits(raw json.RawMessage) (store.RiskLimits, json.RawMessage, error) {
	if len(bytes.TrimSpace(raw)) == 0 {
		return store.RiskLimits{}, nil, errors.New("risk_limits is required")
	}
	var in riskIn
	if err := strictUnmarshal(raw, &in); err != nil {
		return store.RiskLimits{}, nil, fmt.Errorf("invalid risk_limits: %v", err)
	}
	for _, f := range []struct {
		name string
		d    *Dec
	}{
		{"max_order_quote", in.MaxOrderQuote}, {"max_position_quote", in.MaxPositionQuote},
		{"max_daily_loss_quote", in.MaxDailyLossQuote}, {"max_drawdown_pct", in.MaxDrawdownPct},
	} {
		if err := positive("risk_limits."+f.name, f.d); err != nil {
			return store.RiskLimits{}, nil, err
		}
	}
	if in.MaxDrawdownPct.GreaterThan(hundred) {
		return store.RiskLimits{}, nil, errors.New("risk_limits.max_drawdown_pct must be <= 100")
	}
	if in.MaxOpenOrders == nil || *in.MaxOpenOrders < 1 {
		return store.RiskLimits{}, nil, errors.New("risk_limits.max_open_orders must be >= 1")
	}
	if in.MaxOrderQuote.GreaterThan(in.MaxPositionQuote.Decimal) {
		return store.RiskLimits{}, nil, errors.New("risk_limits.max_order_quote must be <= max_position_quote")
	}
	rl := store.RiskLimits{
		MaxOrderQuote: in.MaxOrderQuote.Decimal, MaxPositionQuote: in.MaxPositionQuote.Decimal,
		MaxDailyLossQuote: in.MaxDailyLossQuote.Decimal, MaxDrawdownPct: in.MaxDrawdownPct.Decimal,
		MaxOpenOrders: *in.MaxOpenOrders,
	}
	c, err := compact(raw)
	return rl, c, err
}

// validateMarket checks kind, symbol and interval.
func validateMarket(kind, symbol, interval string) error {
	if !c1Kinds[kind] {
		return fmt.Errorf("invalid kind %q", kind)
	}
	if !validSymbol(symbol) {
		return fmt.Errorf("invalid symbol %q", symbol)
	}
	if !c1Intervals[interval] {
		return fmt.Errorf("invalid interval %q", interval)
	}
	return nil
}

// validateStrategy turns a StrategyIn body into a store.StrategyIn.
func validateStrategy(in strategyIn, defaultMode string) (store.StrategyIn, error) {
	n := utf8.RuneCountInString(in.Name)
	if strings.TrimSpace(in.Name) == "" || n > 100 {
		return store.StrategyIn{}, errors.New("name must be 1..100 characters")
	}
	if err := validateMarket(in.Kind, in.Symbol, in.Interval); err != nil {
		return store.StrategyIn{}, err
	}
	mode := defaultMode
	if in.Mode != nil {
		mode = *in.Mode
	}
	if !strategyModes[mode] {
		return store.StrategyIn{}, fmt.Errorf("invalid mode %q (paper|live)", mode)
	}
	params, err := validateParams(in.Kind, in.Params)
	if err != nil {
		return store.StrategyIn{}, err
	}
	_, risk, err := validateRiskLimits(in.RiskLimits)
	if err != nil {
		return store.StrategyIn{}, err
	}
	if err := positive("initial_quote_balance", in.InitialQuoteBalance); err != nil {
		return store.StrategyIn{}, err
	}
	return store.StrategyIn{
		Name: in.Name, Kind: in.Kind, Symbol: in.Symbol, Interval: in.Interval, Mode: mode,
		Params: params, RiskLimits: risk, InitialQuoteBalance: in.InitialQuoteBalance.Decimal,
	}, nil
}

// Default backtest costs when BacktestIn omits them: the C8 engine defaults (the API process does
// not read the engine's MAKERBOOK_FEE_* variables) and the engine's 5 bps backtest slippage
// (engine config DEFAULT_BACKTEST_SLIPPAGE_BPS). Zero slippage hides crash conditions.
var (
	defaultFeeBps      = decimal.NewFromInt(10)
	defaultSlippageBps = decimal.NewFromInt(5)
)

func bps(name string, d *Dec, def decimal.Decimal) (decimal.Decimal, error) {
	if d == nil {
		return def, nil
	}
	if d.IsNegative() || d.GreaterThanOrEqual(tenThousand) {
		return decimal.Decimal{}, fmt.Errorf("%s must be >= 0 and < 10000", name)
	}
	return d.Decimal, nil
}

// validateBacktest turns a BacktestIn body into a store.BacktestCreate.
func validateBacktest(in backtestIn) (store.BacktestCreate, error) {
	if err := validateMarket(in.Kind, in.Symbol, in.Interval); err != nil {
		return store.BacktestCreate{}, err
	}
	params, err := validateParams(in.Kind, in.Params)
	if err != nil {
		return store.BacktestCreate{}, err
	}
	_, risk, err := validateRiskLimits(in.RiskLimits)
	if err != nil {
		return store.BacktestCreate{}, err
	}
	if in.StartMs == nil || in.EndMs == nil {
		return store.BacktestCreate{}, errors.New("start_ms and end_ms are required")
	}
	if *in.StartMs < 0 || *in.StartMs >= *in.EndMs {
		return store.BacktestCreate{}, errors.New("require 0 <= start_ms < end_ms")
	}
	if err := positive("initial_quote", in.InitialQuote); err != nil {
		return store.BacktestCreate{}, err
	}
	out := store.BacktestCreate{
		Kind: in.Kind, Symbol: in.Symbol, Interval: in.Interval, Params: params, RiskLimits: risk,
		StartMs: *in.StartMs, EndMs: *in.EndMs, InitialQuote: in.InitialQuote.Decimal,
	}
	if out.FeeMakerBps, err = bps("fee_maker_bps", in.FeeMakerBps, defaultFeeBps); err != nil {
		return store.BacktestCreate{}, err
	}
	if out.FeeTakerBps, err = bps("fee_taker_bps", in.FeeTakerBps, defaultFeeBps); err != nil {
		return store.BacktestCreate{}, err
	}
	if out.SlippageBps, err = bps("slippage_bps", in.SlippageBps, defaultSlippageBps); err != nil {
		return store.BacktestCreate{}, err
	}
	return out, nil
}
