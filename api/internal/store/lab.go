package store

import (
	"context"
	"encoding/json"
	"errors"
	"sort"
	"strings"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// Paper strategy lab (GET /api/lab/summary): forward-test results of every strategy since it
// was created, next to buy-and-hold of its symbol over the same period. Read-only; all money
// maths in decimal.

var hundred = decimal.NewFromInt(100)

// BHBuyFee is the Binance spot taker fee (0.1 %) on the one buy of "just holding": the lab's
// buy-and-hold return is (now / start) × (1 − BHBuyFee) − 1. The sell is not charged (it is an
// unrealised comparison).
var BHBuyFee = decimal.RequireFromString("0.001")

// bhStartWindowMs: with no 1m candle covering the strategy's start, a 1m close this close
// before it still counts as the start price.
const bhStartWindowMs = 5 * 60 * 1000

// labPctPlaces is the rounding of every percentage in the lab summary.
const labPctPlaces = 4

// LabFill is a fill that moves a strategy's balances, with its order id (trade count).
type LabFill struct {
	ClientOrderID string
	FillFlow
}

// LabPoint is one point of a strategy's equity curve (daily: the last stored close of each UTC
// day). BHReturnPct is nil while no buy-and-hold start price is known.
type LabPoint struct {
	TsMs        int64            `json:"ts_ms"`
	Equity      decimal.Decimal  `json:"equity"`
	ReturnPct   decimal.Decimal  `json:"return_pct"`
	BHReturnPct *decimal.Decimal `json:"bh_return_pct"`
}

// LabResult is a strategy's forward-test result since its start.
type LabResult struct {
	Equity         decimal.Decimal `json:"equity"`
	ReturnPct      decimal.Decimal `json:"return_pct"`
	MaxDrawdownPct decimal.Decimal `json:"max_drawdown_pct"`
	// Trades counts orders with at least one fill; Fills counts fills.
	Trades      int             `json:"trades"`
	Fills       int             `json:"fills"`
	QuoteQty    decimal.Decimal `json:"quote_qty"`
	BaseQty     decimal.Decimal `json:"base_qty"`
	ExposurePct decimal.Decimal `json:"exposure_pct"`
	// MarkPrice/MarkMs: the latest price used (the "now" price, else the newest fill or close).
	MarkPrice *decimal.Decimal `json:"mark_price"`
	MarkMs    *int64           `json:"mark_ms"`
	// BHStartPrice: the symbol's price at the start (the close of the 1m candle covering it);
	// nil if none. BHStartMs is that price's time; BHApprox is true when it is not from a 1m
	// candle near the start (an older/other-interval close, or the first mark after it).
	BHStartPrice *decimal.Decimal `json:"bh_start_price"`
	BHStartMs    *int64           `json:"bh_start_ms"`
	BHApprox     bool             `json:"bh_approx"`
	// BHReturnPct is the return of buying at BHStartPrice and holding to MarkPrice, after BHBuyFee.
	BHReturnPct *decimal.Decimal `json:"bh_return_pct"`
	Points      []LabPoint       `json:"points"`
}

// LabStrategy is one row of the lab summary.
type LabStrategy struct {
	StrategyID   uuid.UUID       `json:"strategy_id"`
	Name         string          `json:"name"`
	Kind         string          `json:"kind"`
	Symbol       string          `json:"symbol"`
	Interval     string          `json:"interval"`
	Mode         string          `json:"mode"`
	State        string          `json:"state"`
	StateMessage *string         `json:"state_message"`
	Params       json.RawMessage `json:"params"`
	InitialQuote decimal.Decimal `json:"initial_quote"`
	StartMs      int64           `json:"start_ms"`
	LabResult
}

// pctChange is (a / b − 1) × 100, rounded; 0 when b is not positive.
func pctChange(a, b decimal.Decimal) decimal.Decimal {
	if !b.IsPositive() {
		return decimal.Zero
	}
	return a.Div(b).Sub(decimal.NewFromInt(1)).Mul(hundred).Round(labPctPlaces)
}

// LabPrices are the symbol prices ComputeLab compares at. Start is the buy-and-hold start price
// (nil: the first mark is used and the result is approximate); StartApprox marks a Start that is
// not a 1m close near the strategy's start. Now is the latest price (nil: the last mark / fill).
type LabPrices struct {
	Start       *Mark
	StartApprox bool
	Now         *Mark
}

// bhPctChange is the buy-and-hold return in percent: (p / start) × (1 − BHBuyFee) − 1.
func bhPctChange(p, start decimal.Decimal) decimal.Decimal {
	if !start.IsPositive() {
		return decimal.Zero
	}
	return p.Div(start).Mul(decimal.NewFromInt(1).Sub(BHBuyFee)).Sub(decimal.NewFromInt(1)).Mul(hundred).Round(labPctPlaces)
}

// ComputeLab replays fills (oldest first) and daily marks (oldest first, all after startMs) in
// the same QuoteBalance + position accounting as ComputeRiskSeed: equity = quote + base × the
// latest price (fill price or mark), and finally the Now price when given, so Return and Just
// holding are measured at the same price and time. Max drawdown is the largest fall from the
// running peak (≥ the initial quote), over every fill and mark. Points: the start (initial quote,
// 0 %), one per mark, and a final Now point.
func ComputeLab(initialQuote decimal.Decimal, symbol string, startMs int64, fills []LabFill, marks []Mark, prices LabPrices) LabResult {
	quoteAsset, _ := QuoteAsset(symbol)
	baseAsset := strings.TrimSuffix(symbol, quoteAsset)
	quote, qty := initialQuote, decimal.Zero
	var price *decimal.Decimal
	var priceMs *int64
	equity := func() decimal.Decimal {
		if price == nil {
			return quote
		}
		return quote.Add(qty.Mul(*price))
	}
	var bhStart *decimal.Decimal
	var bhStartMs *int64
	bhApprox := false
	if b := prices.Start; b != nil && b.Price.IsPositive() {
		p, ts := b.Price, b.TsMs
		bhStart, bhStartMs, bhApprox = &p, &ts, prices.StartApprox
	} else if len(marks) > 0 && marks[0].Price.IsPositive() {
		p, ts := marks[0].Price, marks[0].TsMs
		bhStart, bhStartMs, bhApprox = &p, &ts, true
	}
	bhPct := func(p decimal.Decimal) *decimal.Decimal {
		if bhStart == nil {
			return nil
		}
		v := bhPctChange(p, *bhStart)
		return &v
	}
	peak, maxDD := initialQuote, decimal.Zero
	observe := func() {
		e := equity()
		if e.GreaterThan(peak) {
			peak = e
		}
		if peak.IsPositive() {
			if dd := peak.Sub(e).Div(peak).Mul(hundred); dd.GreaterThan(maxDD) {
				maxDD = dd
			}
		}
	}
	var zero decimal.Decimal
	points := []LabPoint{{TsMs: startMs, Equity: initialQuote, ReturnPct: zero, BHReturnPct: nil}}
	if bhStart != nil {
		// Bought at the start price: only the buy fee is lost.
		points[0].BHReturnPct = bhPct(*bhStart)
	}
	orders := map[string]bool{}
	i, j := 0, 0
	for i < len(fills) || j < len(marks) {
		// Fills first on equal timestamps (as ComputeRiskSeed).
		if j >= len(marks) || (i < len(fills) && fills[i].TsMs <= marks[j].TsMs) {
			f := fills[i]
			i++
			orders[f.ClientOrderID] = true
			notional := f.Price.Mul(f.Qty)
			if f.Side == "buy" {
				quote, qty = quote.Sub(notional), qty.Add(f.Qty)
			} else {
				quote, qty = quote.Add(notional), qty.Sub(f.Qty)
			}
			switch f.FeeAsset {
			case quoteAsset:
				quote = quote.Sub(f.Fee)
			case baseAsset:
				qty = qty.Sub(f.Fee)
			}
			p, ts := f.Price, f.TsMs
			price, priceMs = &p, &ts
			observe()
			continue
		}
		m := marks[j]
		j++
		p, ts := m.Price, m.TsMs
		price, priceMs = &p, &ts
		observe()
		e := equity()
		points = append(points, LabPoint{TsMs: m.TsMs, Equity: e, ReturnPct: pctChange(e, initialQuote), BHReturnPct: bhPct(m.Price)})
	}
	if n := prices.Now; n != nil && n.Price.IsPositive() {
		p, ts := n.Price, n.TsMs
		price, priceMs = &p, &ts
		observe()
		if len(points) == 1 || ts > points[len(points)-1].TsMs {
			e := equity()
			points = append(points, LabPoint{TsMs: ts, Equity: e, ReturnPct: pctChange(e, initialQuote), BHReturnPct: bhPct(p)})
		}
	}
	e := equity()
	res := LabResult{
		Equity: e, ReturnPct: pctChange(e, initialQuote), MaxDrawdownPct: maxDD.Round(labPctPlaces),
		Trades: len(orders), Fills: len(fills), QuoteQty: quote, BaseQty: qty, ExposurePct: decimal.Zero,
		MarkPrice: price, MarkMs: priceMs, BHStartPrice: bhStart, BHStartMs: bhStartMs, BHApprox: bhApprox, Points: points,
	}
	if price != nil {
		if e.IsPositive() {
			res.ExposurePct = qty.Mul(*price).Div(e).Mul(hundred).Round(labPctPlaces)
		}
		res.BHReturnPct = bhPct(*price)
	}
	return res
}

// LabSummary computes ComputeLab for each of the user's strategies (oldest first), starting at
// the strategy's creation, with daily marks from the stored candles of its symbol up to nowMs.
// The start price is the close of the 1m candle covering the creation time (else the nearest
// 1m close within 5 minutes before it, else the newest close of any interval, marked
// approximate). The "now" price is the newest stored close or the matching entry of live
// (a fresher live mid price per symbol, may be nil), used for both Return and Just holding.
func (s *Store) LabSummary(ctx context.Context, userID uuid.UUID, nowMs int64, live map[string]Mark) ([]LabStrategy, error) {
	sts, err := s.ListStrategies(ctx, userID)
	if err != nil {
		return nil, err
	}
	// Daily marks once per symbol, from its earliest strategy start.
	from := map[string]int64{}
	for _, st := range sts {
		if v, ok := from[st.Symbol]; !ok || st.CreatedMs < v {
			from[st.Symbol] = st.CreatedMs
		}
	}
	symbols := make([]string, 0, len(from))
	for sym := range from {
		symbols = append(symbols, sym)
	}
	sort.Strings(symbols)
	marks := map[string][]Mark{}
	for _, sym := range symbols {
		m, err := s.dailyMarks(ctx, sym, from[sym], nowMs)
		if err != nil {
			return nil, err
		}
		marks[sym] = m
	}
	out := make([]LabStrategy, 0, len(sts))
	for _, st := range sts {
		fills, err := s.labFills(ctx, st.ID)
		if err != nil {
			return nil, err
		}
		prices, err := s.labPrices(ctx, st.Symbol, st.CreatedMs, nowMs, live)
		if err != nil {
			return nil, err
		}
		all := marks[st.Symbol]
		k := sort.Search(len(all), func(i int) bool { return all[i].TsMs > st.CreatedMs })
		out = append(out, LabStrategy{
			StrategyID: st.ID, Name: st.Name, Kind: st.Kind, Symbol: st.Symbol, Interval: st.Interval, Mode: st.Mode,
			State: st.State, StateMessage: st.StateMessage, Params: st.Params, InitialQuote: st.InitialQuoteBalance,
			StartMs:   st.CreatedMs,
			LabResult: ComputeLab(st.InitialQuoteBalance, st.Symbol, st.CreatedMs, fills, all[k:], prices),
		})
	}
	return out, nil
}

// labPrices finds the start and now prices of a symbol (see LabSummary).
func (s *Store) labPrices(ctx context.Context, symbol string, createdMs, nowMs int64, live map[string]Mark) (LabPrices, error) {
	var p LabPrices
	start, err := s.close1mAround(ctx, symbol, createdMs)
	if err != nil {
		return p, err
	}
	if start == nil {
		if start, err = s.closeAtOrBefore(ctx, symbol, createdMs); err != nil {
			return p, err
		}
		p.StartApprox = true
	}
	p.Start = start
	now, err := s.closeAtOrBefore(ctx, symbol, nowMs)
	if err != nil {
		return p, err
	}
	if l, ok := live[symbol]; ok && l.Price.IsPositive() && (now == nil || l.TsMs > now.TsMs) {
		now = &l
	}
	if now != nil && now.TsMs >= createdMs {
		p.Now = now
	}
	return p, nil
}

func (s *Store) close1mAround(ctx context.Context, symbol string, tsMs int64) (*Mark, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.Close1mAround(ctx, db.Close1mAroundParams{Symbol: symbol, Ts: msToTS(tsMs)})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, mapErr("lab 1m start close", err)
	}
	return &Mark{TsMs: tsToMs(r.CloseTime), Price: r.Close}, nil
}

// Backfill1mFrom returns, per symbol that has a starting/running/stopping strategy, the time
// (unix ms) from which the engine should backfill 1m candles: 5 minutes before the earliest
// such strategy's creation, or, when a 1m candle near that start is already stored, the newest
// stored 1m open (so a restart only fetches the gap). The engine caps the reach at 30 days.
func (s *Store) Backfill1mFrom(ctx context.Context) (map[string]int64, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ActiveSymbolStarts(ctx)
	if err != nil {
		return nil, mapErr("active symbol starts", err)
	}
	out := make(map[string]int64, len(rows))
	for _, r := range rows {
		from := tsToMs(r.FirstCreated) - bhStartWindowMs
		if _, err := s.q.Close1mAround(ctx, db.Close1mAroundParams{Symbol: r.Symbol, Ts: r.FirstCreated}); err == nil {
			open, err := s.q.Latest1mOpen(ctx, r.Symbol)
			if err != nil {
				return nil, mapErr("latest 1m open", err)
			}
			from = tsToMs(open)
		} else if !errors.Is(err, pgx.ErrNoRows) {
			return nil, mapErr("1m start candle", err)
		}
		out[r.Symbol] = from
	}
	return out, nil
}

func (s *Store) dailyMarks(ctx context.Context, symbol string, startMs, nowMs int64) ([]Mark, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListDailyLastCloses(ctx, db.ListDailyLastClosesParams{
		Symbol: symbol, StartTime: msToTS(startMs), EndTime: msToTS(nowMs + 1),
	})
	if err != nil {
		return nil, mapErr("lab daily closes", err)
	}
	out := make([]Mark, 0, len(rows))
	for _, r := range rows {
		out = append(out, Mark{TsMs: tsToMs(r.CloseTime), Price: r.Close})
	}
	return out, nil
}

func (s *Store) labFills(ctx context.Context, id uuid.UUID) ([]LabFill, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListLabFills(ctx, uuid.NullUUID{UUID: id, Valid: true})
	if err != nil {
		return nil, mapErr("lab fills", err)
	}
	out := make([]LabFill, 0, len(rows))
	for _, r := range rows {
		out = append(out, LabFill{ClientOrderID: r.ClientOrderID, FillFlow: FillFlow{
			Side: r.Side, Price: r.Price, Qty: r.Qty, Fee: r.Fee, FeeAsset: r.FeeAsset, TsMs: tsToMs(r.Ts),
		}})
	}
	return out, nil
}

func (s *Store) closeAtOrBefore(ctx context.Context, symbol string, tsMs int64) (*Mark, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.LatestCloseAtOrBefore(ctx, db.LatestCloseAtOrBeforeParams{Symbol: symbol, Ts: msToTS(tsMs)})
	if errors.Is(err, pgx.ErrNoRows) {
		return nil, nil
	}
	if err != nil {
		return nil, mapErr("lab start close", err)
	}
	return &Mark{TsMs: tsToMs(r.CloseTime), Price: r.Close}, nil
}

// LatestEngineHalt returns the reason and time of the newest halted engine event; ok is false
// when there is none.
func (s *Store) LatestEngineHalt(ctx context.Context) (reason string, tsMs int64, ok bool, err error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.LatestEngineHalted(ctx)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", 0, false, nil
	}
	if err != nil {
		return "", 0, false, mapErr("latest engine halt", err)
	}
	var p HaltedData
	if err := json.Unmarshal(r.Payload, &p); err != nil {
		return "", 0, false, mapErr("latest engine halt payload", err)
	}
	return p.Reason, tsToMs(r.Ts), true, nil
}
