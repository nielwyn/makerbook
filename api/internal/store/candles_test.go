package store

import (
	"context"
	"testing"
)

func TestCandles(t *testing.T) {
	s, _ := testDB(t)
	ctx := context.Background()
	const h = int64(3_600_000)
	for i := int64(0); i < 5; i++ {
		c := Candle{Symbol: "BTCUSDT", Interval: "1h", OpenTimeMs: i * h, CloseTimeMs: (i+1)*h - 1,
			Open: dec("1"), High: dec("2"), Low: dec("0.5"), Close: dec("1.5"), Volume: dec("10"), QuoteVolume: dec("15"),
			Trades: uint64(i), Closed: true}
		if err := s.UpsertCandle(ctx, c); err != nil {
			t.Fatal(err)
		}
	}
	// upsert overwrite
	if err := s.UpsertCandle(ctx, Candle{Symbol: "BTCUSDT", Interval: "1h", OpenTimeMs: 0, CloseTimeMs: h - 1,
		Open: dec("1"), High: dec("3"), Low: dec("0.5"), Close: dec("2.5"), Volume: dec("1"), QuoteVolume: dec("1"), Closed: true}); err != nil {
		t.Fatal(err)
	}
	if err := s.UpsertCandle(ctx, Candle{Symbol: "BTCUSDT", Interval: "1h", Closed: false}); err == nil {
		t.Fatal("open candle accepted")
	}
	got, err := s.ListCandles(ctx, "BTCUSDT", "1h", 0, 4*h, 0)
	if err != nil || len(got) != 4 {
		t.Fatalf("list %d %v", len(got), err)
	}
	if got[0].OpenTimeMs != 0 || !got[0].Close.Equal(dec("2.5")) || !got[0].Closed || got[3].OpenTimeMs != 3*h {
		t.Fatalf("rows %+v", got)
	}
	if got, _ := s.ListCandles(ctx, "BTCUSDT", "1h", h, 5*h, 2); len(got) != 2 || got[0].OpenTimeMs != h {
		t.Fatalf("limit %v", got)
	}
	if got, _ := s.ListCandles(ctx, "BTCUSDT", "4h", 0, 5*h, 0); len(got) != 0 {
		t.Fatal("interval filter")
	}
}
