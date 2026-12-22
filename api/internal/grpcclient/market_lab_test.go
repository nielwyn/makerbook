package grpcclient

import (
	"context"
	"strconv"
	"testing"
	"time"

	"github.com/shopspring/decimal"
	"google.golang.org/grpc/metadata"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/testengine"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

// A running strategy on a 1d interval still gets a 1m stream (stored regardless of any chart),
// and that stream asks the engine to backfill since the strategy's start.
func TestMarketManagerStores1mForRunningSymbols(t *testing.T) {
	s := testengine.NewStore(t)
	_, c := dialFake(t)
	_, st := seedRunning(t, s)
	m := NewMarketManager(c, s, ws.NewHub(nil))
	m.refresh = 20 * time.Millisecond
	m.loadDBRefs(context.Background())
	m.mu.Lock()
	has1m := m.dbRefs[market{"BTCUSDT", "1m"}]
	m.mu.Unlock()
	if !has1m {
		t.Fatal("no 1m ref for the running strategy's symbol")
	}
	ctx := m.withBackfill(context.Background(), "BTCUSDT")
	md, _ := metadata.FromOutgoingContext(ctx)
	got := md.Get(backfillFromHeader)
	want := strconv.FormatInt(st.CreatedMs-5*60_000, 10)
	if len(got) != 1 || got[0] != want {
		t.Fatalf("header %v, want %s", got, want)
	}
	if md := metadata.ValueFromIncomingContext(m.withBackfill(context.Background(), "ETHUSDT"), backfillFromHeader); len(md) != 0 {
		t.Fatalf("no strategy, no header: %v", md)
	}
}

func TestMarketManagerLiveMarks(t *testing.T) {
	s := testengine.NewStore(t)
	m := NewMarketManager(nil, s, ws.NewHub(nil))
	now := time.UnixMilli(1_000_000)
	m.now = func() time.Time { return now }
	tob := func(bid, ask string) *enginepb.MarketUpdate {
		return &enginepb.MarketUpdate{Update: &enginepb.MarketUpdate_TopOfBook{TopOfBook: &enginepb.TopOfBook{
			Symbol: "BTCUSDT", BidPrice: bid, BidQty: "1", AskPrice: ask, AskQty: "1", TsMs: 1,
		}}}
	}
	m.handle(context.Background(), market{"BTCUSDT", "1m"}, tob("100", "101"))
	got := m.LiveMarks()["BTCUSDT"]
	if !got.Price.Equal(decimal.RequireFromString("100.5")) || got.TsMs != 1_000_000 {
		t.Fatalf("mid %+v", got)
	}
	now = now.Add(2 * time.Minute)
	if _, ok := m.LiveMarks()["BTCUSDT"]; ok {
		t.Fatal("a stale mid must not be used")
	}
}
