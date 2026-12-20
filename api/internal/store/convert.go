package store

import (
	"encoding/json"
	"fmt"
	"math"
	"regexp"
	"strings"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgtype"
	"github.com/shopspring/decimal"
	"google.golang.org/protobuf/reflect/protoreflect"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

// EnumString maps a proto enum value to its C1 string: drop the enum-name prefix, lowercase.
// *_UNSPECIFIED (0) and unknown numbers map to "".
func EnumString(v protoreflect.Enum) string {
	if v == nil || v.Number() == 0 {
		return ""
	}
	values := v.Descriptor().Values()
	val := values.ByNumber(v.Number())
	zero := values.ByNumber(0)
	if val == nil || zero == nil {
		return ""
	}
	prefix := strings.TrimSuffix(string(zero.Name()), "UNSPECIFIED")
	return strings.ToLower(strings.TrimPrefix(string(val.Name()), prefix))
}

// enumReq is EnumString but errors on unspecified/unknown values.
func enumReq(field string, v protoreflect.Enum) (string, error) {
	s := EnumString(v)
	if s == "" {
		return "", fmt.Errorf("convert %s: unspecified enum", field)
	}
	return s, nil
}

// msToTS converts epoch milliseconds to a timestamptz.
func msToTS(ms int64) pgtype.Timestamptz {
	return pgtype.Timestamptz{Time: time.UnixMilli(ms).UTC(), Valid: true}
}

// tsToMs converts a timestamptz to epoch milliseconds (0 if NULL).
func tsToMs(t pgtype.Timestamptz) int64 {
	if !t.Valid {
		return 0
	}
	return t.Time.UnixMilli()
}

// tsToMsPtr converts a nullable timestamptz to *ms.
func tsToMsPtr(t pgtype.Timestamptz) *int64 {
	if !t.Valid {
		return nil
	}
	ms := t.Time.UnixMilli()
	return &ms
}

// parseDec parses a proto decimal string; invalid or empty → error, never zero.
func parseDec(field, s string) (decimal.Decimal, error) {
	d, err := decimal.NewFromString(s)
	if err != nil {
		return decimal.Decimal{}, fmt.Errorf("convert %s: invalid decimal %q", field, s)
	}
	return d, nil
}

// parseOptDec parses an optional proto decimal string.
func parseOptDec(field string, s *string) (*decimal.Decimal, error) {
	if s == nil {
		return nil, nil
	}
	d, err := parseDec(field, *s)
	if err != nil {
		return nil, err
	}
	return &d, nil
}

// parseUUID parses a UUID string from the engine.
func parseUUID(field, s string) (uuid.UUID, error) {
	id, err := uuid.Parse(s)
	if err != nil {
		return uuid.UUID{}, fmt.Errorf("convert %s: invalid uuid %q", field, s)
	}
	return id, nil
}

// parseOptUUID parses an optional UUID string.
func parseOptUUID(field string, s *string) (*uuid.UUID, error) {
	if s == nil {
		return nil, nil
	}
	id, err := parseUUID(field, *s)
	if err != nil {
		return nil, err
	}
	return &id, nil
}

func textPtr(t pgtype.Text) *string {
	if !t.Valid {
		return nil
	}
	s := t.String
	return &s
}

func ptrText(s *string) pgtype.Text {
	if s == nil {
		return pgtype.Text{}
	}
	return pgtype.Text{String: *s, Valid: true}
}

func nullDecPtr(d decimal.NullDecimal) *decimal.Decimal {
	if !d.Valid {
		return nil
	}
	v := d.Decimal
	return &v
}

func ptrNullDec(d *decimal.Decimal) decimal.NullDecimal {
	if d == nil {
		return decimal.NullDecimal{}
	}
	return decimal.NullDecimal{Decimal: *d, Valid: true}
}

func nullUUIDPtr(u uuid.NullUUID) *uuid.UUID {
	if !u.Valid {
		return nil
	}
	v := u.UUID
	return &v
}

func ptrNullUUID(u *uuid.UUID) uuid.NullUUID {
	if u == nil {
		return uuid.NullUUID{}
	}
	return uuid.NullUUID{UUID: *u, Valid: true}
}

// knownQuotes are the C2 Symbol::parse quote suffixes, in order.
var knownQuotes = []string{"USDT", "USDC", "FDUSD", "BTC", "ETH", "BNB"}

var assetRE = regexp.MustCompile(`^[A-Z0-9]{2,10}$`)

// QuoteAsset returns the quote asset of a symbol using the C2 Symbol::parse rule.
func QuoteAsset(symbol string) (string, error) {
	for _, q := range knownQuotes {
		if base, ok := strings.CutSuffix(symbol, q); ok && assetRE.MatchString(base) {
			return q, nil
		}
	}
	return "", fmt.Errorf("convert symbol: unknown quote asset in %q", symbol)
}

// ---------------------------------------------------------------- DTOs (C2 serde shapes, C7)

// BookLevel is one price level.
type BookLevel struct {
	Price decimal.Decimal `json:"price"`
	Qty   decimal.Decimal `json:"qty"`
}

// TopOfBook mirrors C2 TopOfBook.
type TopOfBook struct {
	Symbol string    `json:"symbol"`
	Bid    BookLevel `json:"bid"`
	Ask    BookLevel `json:"ask"`
	TsMs   int64     `json:"ts_ms"`
}

// Trade mirrors C2 Trade.
type Trade struct {
	Symbol       string          `json:"symbol"`
	TradeID      uint64          `json:"trade_id"`
	Price        decimal.Decimal `json:"price"`
	Qty          decimal.Decimal `json:"qty"`
	TsMs         int64           `json:"ts_ms"`
	BuyerIsMaker bool            `json:"buyer_is_maker"`
}

// RiskLimits mirrors C2 RiskLimits.
type RiskLimits struct {
	MaxOrderQuote     decimal.Decimal `json:"max_order_quote"`
	MaxPositionQuote  decimal.Decimal `json:"max_position_quote"`
	MaxDailyLossQuote decimal.Decimal `json:"max_daily_loss_quote"`
	MaxDrawdownPct    decimal.Decimal `json:"max_drawdown_pct"`
	MaxOpenOrders     uint32          `json:"max_open_orders"`
}

// SignalSize mirrors C2 SignalSize: {"base_qty":"x"} | {"quote_amount":"x"} | "close_position".
type SignalSize struct {
	BaseQty       *decimal.Decimal
	QuoteAmount   *decimal.Decimal
	ClosePosition bool
}

// MarshalJSON writes the serde externally-tagged form.
func (z SignalSize) MarshalJSON() ([]byte, error) {
	switch {
	case z.BaseQty != nil:
		return json.Marshal(map[string]decimal.Decimal{"base_qty": *z.BaseQty})
	case z.QuoteAmount != nil:
		return json.Marshal(map[string]decimal.Decimal{"quote_amount": *z.QuoteAmount})
	case z.ClosePosition:
		return []byte(`"close_position"`), nil
	}
	return nil, fmt.Errorf("signal size: empty")
}

// Signal mirrors C2 Signal.
type Signal struct {
	StrategyID uuid.UUID        `json:"strategy_id"`
	Symbol     string           `json:"symbol"`
	Side       string           `json:"side"`
	Size       SignalSize       `json:"size"`
	LimitPrice *decimal.Decimal `json:"limit_price"`
	Urgency    string           `json:"urgency"`
	Reason     string           `json:"reason"`
	TsMs       int64            `json:"ts_ms"`
}

// BacktestMetrics mirrors C2 BacktestMetrics (stored in backtest_runs.metrics).
type BacktestMetrics struct {
	InitialEquity    decimal.Decimal `json:"initial_equity"`
	FinalEquity      decimal.Decimal `json:"final_equity"`
	TotalReturnPct   decimal.Decimal `json:"total_return_pct"`
	BuyHoldReturnPct decimal.Decimal `json:"buy_hold_return_pct"`
	MaxDrawdownPct   decimal.Decimal `json:"max_drawdown_pct"`
	SharpeRatio      decimal.Decimal `json:"sharpe_ratio"`
	NumTrades        uint32          `json:"num_trades"`
	WinRatePct       decimal.Decimal `json:"win_rate_pct"`
	FeesPaid         decimal.Decimal `json:"fees_paid"`
	ExposurePct      decimal.Decimal `json:"exposure_pct"`
}

// EquityPoint mirrors C2 EquityPoint.
type EquityPoint struct {
	TsMs   int64           `json:"ts_ms"`
	Equity decimal.Decimal `json:"equity"`
}

// ---------------------------------------------------------------- proto → DTO

// OrderFromProto converts and validates an engine Order.
func OrderFromProto(p *enginepb.Order) (Order, error) {
	if p == nil {
		return Order{}, fmt.Errorf("convert order: nil")
	}
	var o Order
	var err error
	o.ClientOrderID = p.GetClientOrderId()
	if o.ClientOrderID == "" {
		return Order{}, fmt.Errorf("convert order: empty client_order_id")
	}
	o.ExchangeOrderID = p.ExchangeOrderId
	if o.StrategyID, err = parseOptUUID("order.strategy_id", p.StrategyId); err != nil {
		return Order{}, err
	}
	o.Symbol = p.GetSymbol()
	if o.Side, err = enumReq("order.side", p.GetSide()); err != nil {
		return Order{}, err
	}
	if o.OrderType, err = enumReq("order.order_type", p.GetOrderType()); err != nil {
		return Order{}, err
	}
	if o.TimeInForce, err = enumReq("order.time_in_force", p.GetTimeInForce()); err != nil {
		return Order{}, err
	}
	if o.Price, err = parseOptDec("order.price", p.Price); err != nil {
		return Order{}, err
	}
	if o.Qty, err = parseDec("order.qty", p.GetQty()); err != nil {
		return Order{}, err
	}
	if o.FilledQty, err = parseDec("order.filled_qty", p.GetFilledQty()); err != nil {
		return Order{}, err
	}
	if o.AvgFillPrice, err = parseOptDec("order.avg_fill_price", p.AvgFillPrice); err != nil {
		return Order{}, err
	}
	if o.Status, err = enumReq("order.status", p.GetStatus()); err != nil {
		return Order{}, err
	}
	if o.Mode, err = enumReq("order.mode", p.GetMode()); err != nil {
		return Order{}, err
	}
	o.RejectReason = p.RejectReason
	o.CreatedMs = p.GetCreatedMs()
	o.UpdatedMs = p.GetUpdatedMs()
	return o, nil
}

// FillFromProto converts and validates an engine Fill.
func FillFromProto(p *enginepb.Fill) (Fill, error) {
	if p == nil {
		return Fill{}, fmt.Errorf("convert fill: nil")
	}
	var f Fill
	var err error
	f.FillID = p.GetFillId()
	f.ClientOrderID = p.GetClientOrderId()
	if f.FillID == "" || f.ClientOrderID == "" {
		return Fill{}, fmt.Errorf("convert fill: empty fill_id or client_order_id")
	}
	if f.StrategyID, err = parseOptUUID("fill.strategy_id", p.StrategyId); err != nil {
		return Fill{}, err
	}
	f.Symbol = p.GetSymbol()
	if f.Side, err = enumReq("fill.side", p.GetSide()); err != nil {
		return Fill{}, err
	}
	if f.Price, err = parseDec("fill.price", p.GetPrice()); err != nil {
		return Fill{}, err
	}
	if f.Qty, err = parseDec("fill.qty", p.GetQty()); err != nil {
		return Fill{}, err
	}
	if f.Fee, err = parseDec("fill.fee", p.GetFee()); err != nil {
		return Fill{}, err
	}
	f.FeeAsset = p.GetFeeAsset()
	if f.Liquidity, err = enumReq("fill.liquidity", p.GetLiquidity()); err != nil {
		return Fill{}, err
	}
	if f.Mode, err = enumReq("fill.mode", p.GetMode()); err != nil {
		return Fill{}, err
	}
	f.TsMs = p.GetTsMs()
	return f, nil
}

// PositionFromProto converts and validates an engine Position.
func PositionFromProto(p *enginepb.Position) (Position, error) {
	if p == nil {
		return Position{}, fmt.Errorf("convert position: nil")
	}
	var o Position
	var err error
	if o.StrategyID, err = parseUUID("position.strategy_id", p.GetStrategyId()); err != nil {
		return Position{}, err
	}
	o.Symbol = p.GetSymbol()
	if o.Qty, err = parseDec("position.qty", p.GetQty()); err != nil {
		return Position{}, err
	}
	if o.AvgEntryPrice, err = parseDec("position.avg_entry_price", p.GetAvgEntryPrice()); err != nil {
		return Position{}, err
	}
	if o.RealizedPnl, err = parseDec("position.realized_pnl", p.GetRealizedPnl()); err != nil {
		return Position{}, err
	}
	if o.FeesPaidQuote, err = parseDec("position.fees_paid_quote", p.GetFeesPaidQuote()); err != nil {
		return Position{}, err
	}
	o.OtherFees = make(map[string]decimal.Decimal, len(p.GetOtherFees()))
	for asset, v := range p.GetOtherFees() {
		if !assetRE.MatchString(asset) {
			return Position{}, fmt.Errorf("convert position.other_fees: invalid asset %q", asset)
		}
		if o.OtherFees[asset], err = parseDec("position.other_fees", v); err != nil {
			return Position{}, err
		}
	}
	o.UpdatedMs = p.GetUpdatedMs()
	return o, nil
}

// SignalFromProto converts and validates an engine Signal.
func SignalFromProto(p *enginepb.Signal) (Signal, error) {
	if p == nil {
		return Signal{}, fmt.Errorf("convert signal: nil")
	}
	var s Signal
	var err error
	if s.StrategyID, err = parseUUID("signal.strategy_id", p.GetStrategyId()); err != nil {
		return Signal{}, err
	}
	s.Symbol = p.GetSymbol()
	if s.Side, err = enumReq("signal.side", p.GetSide()); err != nil {
		return Signal{}, err
	}
	switch z := p.GetSize().(type) {
	case *enginepb.Signal_BaseQty:
		d, err := parseDec("signal.base_qty", z.BaseQty)
		if err != nil {
			return Signal{}, err
		}
		s.Size.BaseQty = &d
	case *enginepb.Signal_QuoteAmount:
		d, err := parseDec("signal.quote_amount", z.QuoteAmount)
		if err != nil {
			return Signal{}, err
		}
		s.Size.QuoteAmount = &d
	case *enginepb.Signal_ClosePosition:
		s.Size.ClosePosition = true
	default:
		return Signal{}, fmt.Errorf("convert signal: missing size")
	}
	if s.LimitPrice, err = parseOptDec("signal.limit_price", p.LimitPrice); err != nil {
		return Signal{}, err
	}
	if s.Urgency, err = enumReq("signal.urgency", p.GetUrgency()); err != nil {
		return Signal{}, err
	}
	s.Reason = p.GetReason()
	s.TsMs = p.GetTsMs()
	return s, nil
}

// CandleFromProto converts and validates an engine Candle.
func CandleFromProto(p *enginepb.Candle) (Candle, error) {
	if p == nil {
		return Candle{}, fmt.Errorf("convert candle: nil")
	}
	c := Candle{Symbol: p.GetSymbol(), OpenTimeMs: p.GetOpenTimeMs(), CloseTimeMs: p.GetCloseTimeMs(),
		Trades: p.GetTrades(), Closed: p.GetClosed()}
	var err error
	if c.Interval, err = enumReq("candle.interval", p.GetInterval()); err != nil {
		return Candle{}, err
	}
	for _, f := range []struct {
		name string
		src  string
		dst  *decimal.Decimal
	}{
		{"candle.open", p.GetOpen(), &c.Open}, {"candle.high", p.GetHigh(), &c.High},
		{"candle.low", p.GetLow(), &c.Low}, {"candle.close", p.GetClose(), &c.Close},
		{"candle.volume", p.GetVolume(), &c.Volume}, {"candle.quote_volume", p.GetQuoteVolume(), &c.QuoteVolume},
	} {
		if *f.dst, err = parseDec(f.name, f.src); err != nil {
			return Candle{}, err
		}
	}
	return c, nil
}

// TradeFromProto converts and validates an engine Trade.
func TradeFromProto(p *enginepb.Trade) (Trade, error) {
	if p == nil {
		return Trade{}, fmt.Errorf("convert trade: nil")
	}
	t := Trade{Symbol: p.GetSymbol(), TradeID: p.GetTradeId(), TsMs: p.GetTsMs(), BuyerIsMaker: p.GetBuyerIsMaker()}
	var err error
	if t.Price, err = parseDec("trade.price", p.GetPrice()); err != nil {
		return Trade{}, err
	}
	if t.Qty, err = parseDec("trade.qty", p.GetQty()); err != nil {
		return Trade{}, err
	}
	return t, nil
}

// TopOfBookFromProto converts and validates an engine TopOfBook.
func TopOfBookFromProto(p *enginepb.TopOfBook) (TopOfBook, error) {
	if p == nil {
		return TopOfBook{}, fmt.Errorf("convert top_of_book: nil")
	}
	t := TopOfBook{Symbol: p.GetSymbol(), TsMs: p.GetTsMs()}
	var err error
	if t.Bid.Price, err = parseDec("top_of_book.bid_price", p.GetBidPrice()); err != nil {
		return TopOfBook{}, err
	}
	if t.Bid.Qty, err = parseDec("top_of_book.bid_qty", p.GetBidQty()); err != nil {
		return TopOfBook{}, err
	}
	if t.Ask.Price, err = parseDec("top_of_book.ask_price", p.GetAskPrice()); err != nil {
		return TopOfBook{}, err
	}
	if t.Ask.Qty, err = parseDec("top_of_book.ask_qty", p.GetAskQty()); err != nil {
		return TopOfBook{}, err
	}
	return t, nil
}

// BacktestMetricsFromProto converts and validates engine BacktestMetrics.
func BacktestMetricsFromProto(p *enginepb.BacktestMetrics) (BacktestMetrics, error) {
	if p == nil {
		return BacktestMetrics{}, fmt.Errorf("convert metrics: nil")
	}
	m := BacktestMetrics{NumTrades: p.GetNumTrades()}
	var err error
	for _, f := range []struct {
		name string
		src  string
		dst  *decimal.Decimal
	}{
		{"metrics.initial_equity", p.GetInitialEquity(), &m.InitialEquity},
		{"metrics.final_equity", p.GetFinalEquity(), &m.FinalEquity},
		{"metrics.total_return_pct", p.GetTotalReturnPct(), &m.TotalReturnPct},
		{"metrics.buy_hold_return_pct", p.GetBuyHoldReturnPct(), &m.BuyHoldReturnPct},
		{"metrics.max_drawdown_pct", p.GetMaxDrawdownPct(), &m.MaxDrawdownPct},
		{"metrics.sharpe_ratio", p.GetSharpeRatio(), &m.SharpeRatio},
		{"metrics.win_rate_pct", p.GetWinRatePct(), &m.WinRatePct},
		{"metrics.fees_paid", p.GetFeesPaid(), &m.FeesPaid},
		{"metrics.exposure_pct", p.GetExposurePct(), &m.ExposurePct},
	} {
		if *f.dst, err = parseDec(f.name, f.src); err != nil {
			return BacktestMetrics{}, err
		}
	}
	return m, nil
}

// u64ToI64 converts a uint64 counter to a bigint column value.
func u64ToI64(field string, v uint64) (int64, error) {
	if v > math.MaxInt64 {
		return 0, fmt.Errorf("convert %s: %d overflows bigint", field, v)
	}
	return int64(v), nil
}
