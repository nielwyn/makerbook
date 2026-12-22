package grpcclient

import (
	"context"
	"log/slog"
	"strconv"
	"sync"
	"time"

	"github.com/shopspring/decimal"
	"google.golang.org/grpc/metadata"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

// marketRefreshEvery is how often running strategies are re-read from the DB.
const marketRefreshEvery = 10 * time.Second

// backfillFromHeader is the gRPC metadata key asking the engine to backfill 1m candles from a
// time (unix ms); not part of the proto.
const backfillFromHeader = "x-backfill-from-ms"

// liveMidMaxAge is how old a top-of-book mid may be to count as the live price of the lab.
const liveMidMaxAge = time.Minute

// storedInterval is the interval stored for every symbol that has an active strategy, so the lab
// has minute prices whether or not a chart is open.
const storedInterval = "1m"

type market struct{ symbol, interval string }

type liveMid struct {
	price decimal.Decimal
	at    time.Time
}

// MarketManager keeps one engine StreamMarket per (symbol, interval) that has references from WS
// subscribers or running strategies, publishing frames to the hub and storing closed candles.
//
// Every closed candle is stored (UpsertCandle is idempotent). A candle is published only if its
// open_time is >= the last one published for that market, so the engine's backfill and replays
// after a reconnect are stored but never sent to the chart as an older bar.
type MarketManager struct {
	e       Engine
	s       *store.Store
	hub     *ws.Hub
	log     *slog.Logger
	refresh time.Duration

	mu      sync.Mutex
	wsRefs  map[market]int
	dbRefs  map[market]bool
	streams map[market]context.CancelFunc
	wake    chan struct{}
	// lastPub is the open_time_ms of the newest candle published per market; kept across
	// stream restarts (bounded by the valid markets).
	lastPub map[market]int64
	// mids is the newest top-of-book mid per symbol and when it arrived.
	mids map[string]liveMid
	// now is the wall clock (replaced in tests); used only to tell history from live candles.
	now func() time.Time
}

// NewMarketManager returns an idle manager; call Run.
func NewMarketManager(e Engine, s *store.Store, hub *ws.Hub) *MarketManager {
	return &MarketManager{
		e: e, s: s, hub: hub, log: slog.Default(), refresh: marketRefreshEvery,
		wsRefs: map[market]int{}, dbRefs: map[market]bool{}, streams: map[market]context.CancelFunc{},
		wake: make(chan struct{}, 1), lastPub: map[market]int64{}, mids: map[string]liveMid{}, now: time.Now,
	}
}

// Ref adds delta WS references to (symbol, interval). Invalid markets are ignored.
func (m *MarketManager) Ref(symbol, interval string, delta int) {
	if _, err := IntervalFromString(interval); err != nil || !ws.ValidMarket(symbol, interval) {
		return
	}
	k := market{symbol, interval}
	m.mu.Lock()
	m.wsRefs[k] += delta
	if m.wsRefs[k] <= 0 {
		delete(m.wsRefs, k)
	}
	m.mu.Unlock()
	select {
	case m.wake <- struct{}{}:
	default:
	}
}

// Run syncs streams with references until ctx ends, then stops every stream.
func (m *MarketManager) Run(ctx context.Context) {
	tick := time.NewTicker(m.refresh)
	defer tick.Stop()
	m.loadDBRefs(ctx)
	for {
		m.sync(ctx)
		select {
		case <-ctx.Done():
			m.mu.Lock()
			for k, cancel := range m.streams {
				cancel()
				delete(m.streams, k)
			}
			m.mu.Unlock()
			return
		case <-tick.C:
			m.loadDBRefs(ctx)
		case <-m.wake:
		}
	}
}

func (m *MarketManager) loadDBRefs(ctx context.Context) {
	rows, err := m.s.ListActiveMarkets(ctx)
	if err != nil {
		if ctx.Err() == nil {
			m.log.Warn("market manager: list active markets", "err", err)
		}
		return
	}
	refs := make(map[market]bool, len(rows)*2)
	for _, r := range rows {
		refs[market{r.Symbol, r.Interval}] = true
		// One shared 1m stream per symbol (the chart's 1m subscription uses the same key, so
		// candles are stored once; UpsertCandle is idempotent anyway).
		refs[market{r.Symbol, storedInterval}] = true
	}
	m.mu.Lock()
	m.dbRefs = refs
	m.mu.Unlock()
}

// sync starts streams that gained references and cancels those that lost all.
func (m *MarketManager) sync(ctx context.Context) {
	m.mu.Lock()
	defer m.mu.Unlock()
	for k, cancel := range m.streams {
		if m.wsRefs[k] <= 0 && !m.dbRefs[k] {
			cancel()
			delete(m.streams, k)
		}
	}
	want := map[market]bool{}
	for k := range m.wsRefs {
		want[k] = true
	}
	for k := range m.dbRefs {
		want[k] = true
	}
	for k := range want {
		if _, ok := m.streams[k]; ok {
			continue
		}
		iv, err := IntervalFromString(k.interval)
		if err != nil {
			continue
		}
		sctx, cancel := context.WithCancel(ctx)
		m.streams[k] = cancel
		go m.stream(sctx, k, iv)
	}
}

// stream keeps one StreamMarket open (with backoff) until ctx is canceled.
func (m *MarketManager) stream(ctx context.Context, k market, iv enginepb.Interval) {
	var b backoff
	for ctx.Err() == nil {
		err := m.streamOnce(ctx, k, iv, &b)
		if ctx.Err() != nil {
			return
		}
		m.log.Warn("market stream error", "symbol", k.symbol, "interval", k.interval, "err", err)
		if !b.wait(ctx) {
			return
		}
	}
}

func (m *MarketManager) streamOnce(ctx context.Context, k market, iv enginepb.Interval, b *backoff) error {
	if k.interval == storedInterval {
		ctx = m.withBackfill(ctx, k.symbol)
	}
	st, err := m.e.StreamMarket(ctx, k.symbol, iv)
	if err != nil {
		return err
	}
	for {
		u, err := st.Recv()
		if err != nil {
			return err
		}
		b.reset()
		m.handle(ctx, k, u)
	}
}

// withBackfill asks the engine (metadata) to backfill 1m candles since the earliest active
// strategy of the symbol, if it has one. Errors only mean the default backfill is used.
func (m *MarketManager) withBackfill(ctx context.Context, symbol string) context.Context {
	from, err := m.s.Backfill1mFrom(ctx)
	if err != nil {
		if ctx.Err() == nil {
			m.log.Warn("market manager: 1m backfill start", "symbol", symbol, "err", err)
		}
		return ctx
	}
	ms, ok := from[symbol]
	if !ok {
		return ctx
	}
	return metadata.AppendToOutgoingContext(ctx, backfillFromHeader, strconv.FormatInt(ms, 10))
}

// LiveMarks returns the symbols' newest top-of-book mids that are at most a minute old, stamped
// their arrival time (the lab's live "now" price).
func (m *MarketManager) LiveMarks() map[string]store.Mark {
	m.mu.Lock()
	defer m.mu.Unlock()
	out := make(map[string]store.Mark, len(m.mids))
	for sym, v := range m.mids {
		if age := m.now().Sub(v.at); age >= 0 && age <= liveMidMaxAge {
			out[sym] = store.Mark{TsMs: v.at.UnixMilli(), Price: v.price}
		}
	}
	return out
}

func (m *MarketManager) handle(ctx context.Context, k market, u *enginepb.MarketUpdate) {
	switch v := u.GetUpdate().(type) {
	case *enginepb.MarketUpdate_TopOfBook:
		if d, err := store.TopOfBookFromProto(v.TopOfBook); err == nil {
			if d.Bid.Price.IsPositive() && d.Ask.Price.IsPositive() {
				mid := d.Bid.Price.Add(d.Ask.Price).Div(decimal.NewFromInt(2))
				m.mu.Lock()
				m.mids[k.symbol] = liveMid{price: mid, at: m.now()}
				m.mu.Unlock()
			}
			m.hub.PublishMarket(k.symbol, k.interval, "top_of_book", d)
		} else {
			m.log.Warn("bad top_of_book frame", "symbol", k.symbol, "err", err)
		}
	case *enginepb.MarketUpdate_Trade:
		if d, err := store.TradeFromProto(v.Trade); err == nil {
			m.hub.PublishMarket(k.symbol, k.interval, "trade", d)
		} else {
			m.log.Warn("bad trade frame", "symbol", k.symbol, "err", err)
		}
	case *enginepb.MarketUpdate_Candle:
		d, err := store.CandleFromProto(v.Candle)
		if err != nil {
			m.log.Warn("bad candle frame", "symbol", k.symbol, "err", err)
			return
		}
		if !historical(d, m.now()) && m.claimCandle(k, d.OpenTimeMs) {
			m.hub.PublishMarket(k.symbol, k.interval, "candle", d)
		}
		if d.Closed {
			if err := m.s.UpsertCandle(ctx, d); err != nil && ctx.Err() == nil {
				m.log.Error("store candle", "symbol", d.Symbol, "interval", d.Interval, "open_time_ms", d.OpenTimeMs, "err", err)
			}
		}
	}
}

// historical reports whether c is a closed candle that ended more than one full interval before
// now: engine backfill or a replay. History is stored but never broadcast, so a fresh API does not
// flood browsers (256-frame send buffer) with hundreds of old bars on its first stream.
func historical(c store.Candle, now time.Time) bool {
	return c.Closed && c.CloseTimeMs+(c.CloseTimeMs-c.OpenTimeMs+1) < now.UnixMilli()
}

// claimCandle reports whether a candle opening at openTimeMs may be published for k (not older
// than the last published one) and, if so, records it.
func (m *MarketManager) claimCandle(k market, openTimeMs int64) bool {
	m.mu.Lock()
	defer m.mu.Unlock()
	if last, ok := m.lastPub[k]; ok && openTimeMs < last {
		return false
	}
	m.lastPub[k] = openTimeMs
	return true
}
