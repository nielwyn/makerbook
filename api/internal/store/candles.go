package store

import (
	"context"
	"fmt"
	"math"

	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// Candle mirrors C2 Candle (C7 DTO). Stored candles are always closed.
type Candle struct {
	Symbol      string          `json:"symbol"`
	Interval    string          `json:"interval"`
	OpenTimeMs  int64           `json:"open_time_ms"`
	CloseTimeMs int64           `json:"close_time_ms"`
	Open        decimal.Decimal `json:"open"`
	High        decimal.Decimal `json:"high"`
	Low         decimal.Decimal `json:"low"`
	Close       decimal.Decimal `json:"close"`
	Volume      decimal.Decimal `json:"volume"`
	QuoteVolume decimal.Decimal `json:"quote_volume"`
	Trades      uint64          `json:"trades"`
	Closed      bool            `json:"closed"`
}

// UpsertCandle stores a closed candle (natural key symbol, interval, open_time). Open candles → error.
func (s *Store) UpsertCandle(ctx context.Context, c Candle) error {
	if !c.Closed {
		return fmt.Errorf("upsert candle %s %s %d: candle not closed", c.Symbol, c.Interval, c.OpenTimeMs)
	}
	if c.Trades > math.MaxInt64 {
		return fmt.Errorf("upsert candle: trades overflow")
	}
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	err := s.q.UpsertCandle(ctx, db.UpsertCandleParams{
		Symbol: c.Symbol, Interval: c.Interval, OpenTime: msToTS(c.OpenTimeMs), CloseTime: msToTS(c.CloseTimeMs),
		Open: c.Open, High: c.High, Low: c.Low, Close: c.Close, Volume: c.Volume, QuoteVolume: c.QuoteVolume,
		Trades: int64(c.Trades),
	})
	return mapErr("upsert candle", err)
}

// ListCandles returns candles with startMs ≤ open_time < endMs, oldest first. limit ≤ 0 or > 1000 → 1000.
func (s *Store) ListCandles(ctx context.Context, symbol, interval string, startMs, endMs int64, limit int) ([]Candle, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListCandles(ctx, db.ListCandlesParams{
		Symbol: symbol, Interval: interval, StartTime: msToTS(startMs), EndTime: msToTS(endMs),
		Lim: clampLimit(limit, 1000, 1000),
	})
	if err != nil {
		return nil, mapErr("list candles", err)
	}
	items := make([]Candle, 0, len(rows))
	for _, r := range rows {
		items = append(items, Candle{
			Symbol: r.Symbol, Interval: r.Interval, OpenTimeMs: tsToMs(r.OpenTime), CloseTimeMs: tsToMs(r.CloseTime),
			Open: r.Open, High: r.High, Low: r.Low, Close: r.Close, Volume: r.Volume, QuoteVolume: r.QuoteVolume,
			Trades: uint64(r.Trades), Closed: true,
		})
	}
	return items, nil
}
