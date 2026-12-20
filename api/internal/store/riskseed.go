package store

import (
	"context"
	"strings"

	"github.com/google/uuid"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

const dayMs = 86_400_000

// FillFlow is the part of a fill that moves a strategy's balances.
type FillFlow struct {
	Side     string
	Price    decimal.Decimal
	Qty      decimal.Decimal
	Fee      decimal.Decimal
	FeeAsset string
	TsMs     int64
}

// Mark is a price observation (a candle close).
type Mark struct {
	TsMs  int64
	Price decimal.Decimal
}

// RiskSeed is StartStrategyRequest.day_start_equity / peak_equity (approved 2026-12-20).
type RiskSeed struct {
	DayStartEquity decimal.Decimal
	PeakEquity     decimal.Decimal
}

// ComputeRiskSeed replays a strategy's fills (oldest first) and marks (oldest first) in the
// QuoteBalance + position accounting the engine starts from: quote = initial + sells − buys −
// quote-asset fees; base qty = buys − sells − base-asset fees (third-asset fees are not
// converted, as in QuoteBalance). Equity = quote + qty × the latest price (fill price or mark).
// DayStartEquity = equity from everything before the UTC day containing nowMs; PeakEquity = the
// highest equity after any fill or mark up to nowMs (at least the initial quote).
func ComputeRiskSeed(initialQuote decimal.Decimal, symbol string, fills []FillFlow, marks []Mark, nowMs int64) RiskSeed {
	quoteAsset, _ := QuoteAsset(symbol)
	baseAsset := strings.TrimSuffix(symbol, quoteAsset)
	dayStart := nowMs - ((nowMs%dayMs)+dayMs)%dayMs
	quote, qty, price := initialQuote, decimal.Zero, decimal.Zero
	equity := func() decimal.Decimal { return quote.Add(qty.Mul(price)) }
	seed := RiskSeed{DayStartEquity: initialQuote, PeakEquity: initialQuote}
	dayTaken := false
	takeDay := func(ts int64) {
		if !dayTaken && ts >= dayStart {
			seed.DayStartEquity = equity()
			dayTaken = true
		}
	}
	i, j := 0, 0
	for i < len(fills) || j < len(marks) {
		// Fills first on equal timestamps.
		useFill := j >= len(marks) || (i < len(fills) && fills[i].TsMs <= marks[j].TsMs)
		var ts int64
		if useFill {
			ts = fills[i].TsMs
		} else {
			ts = marks[j].TsMs
		}
		if ts > nowMs {
			break
		}
		takeDay(ts)
		if useFill {
			f := fills[i]
			i++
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
			price = f.Price
		} else {
			price = marks[j].Price
			j++
		}
		if e := equity(); e.GreaterThan(seed.PeakEquity) {
			seed.PeakEquity = e
		}
	}
	takeDay(dayStart)
	return seed
}

// RiskSeed computes ComputeRiskSeed from the DB: the strategy's fills, and closes of its
// symbol/interval candles from its first fill until nowMs.
func (s *Store) RiskSeed(ctx context.Context, strategyID uuid.UUID, nowMs int64) (RiskSeed, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	st, err := s.q.GetStrategyByID(ctx, strategyID)
	if err != nil {
		return RiskSeed{}, mapErr("risk seed strategy", err)
	}
	rows, err := s.q.ListStrategyFillFlows(ctx, uuid.NullUUID{UUID: strategyID, Valid: true})
	if err != nil {
		return RiskSeed{}, mapErr("risk seed fills", err)
	}
	fills := make([]FillFlow, 0, len(rows))
	for _, r := range rows {
		fills = append(fills, FillFlow{Side: r.Side, Price: r.Price, Qty: r.Qty, Fee: r.Fee, FeeAsset: r.FeeAsset, TsMs: tsToMs(r.Ts)})
	}
	var marks []Mark
	if len(fills) > 0 {
		cs, err := s.q.ListCandleCloses(ctx, db.ListCandleClosesParams{
			Symbol: st.Symbol, Interval: st.Interval, StartTime: msToTS(fills[0].TsMs), EndTime: msToTS(nowMs + 1),
		})
		if err != nil {
			return RiskSeed{}, mapErr("risk seed candles", err)
		}
		marks = make([]Mark, 0, len(cs))
		for _, c := range cs {
			marks = append(marks, Mark{TsMs: tsToMs(c.CloseTime), Price: c.Close})
		}
	}
	return ComputeRiskSeed(st.InitialQuoteBalance, st.Symbol, fills, marks, nowMs), nil
}
