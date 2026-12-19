package ws

import (
	"context"
	"encoding/json"
	"net/http"
	"net/url"
	"regexp"
	"sync"
	"sync/atomic"
	"time"

	"github.com/coder/websocket"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/store"
)

const (
	writeTimeout = 5 * time.Second
	readLimit    = 4096
)

// pingEvery is the keepalive period (a var so tests can shorten it).
var pingEvery = 30 * time.Second

var (
	symbolRE  = regexp.MustCompile(`^[A-Z0-9]{4,20}$`)
	intervals = map[string]bool{"1m": true, "5m": true, "15m": true, "1h": true, "4h": true, "1d": true}
	connSeq   atomic.Uint64
)

const unauthorizedBody = `{"error":{"code":"unauthorized","message":"unauthorized"}}` + "\n"

type conn struct {
	id     uint64
	send   chan []byte
	subs   map[marketKey]bool // guarded by Hub.mu
	ws     *websocket.Conn
	cancel context.CancelFunc
	once   sync.Once
}

// closeSlow disconnects a client whose send buffer is full. Never blocks.
func (c *conn) closeSlow() {
	c.once.Do(func() {
		go func() {
			_ = c.ws.Close(websocket.StatusPolicyViolation, "slow consumer")
			c.cancel()
		}()
	})
}

type clientMsg struct {
	Type string `json:"type"`
	Data struct {
		Symbol   string `json:"symbol"`
		Interval string `json:"interval"`
	} `json:"data"`
}

// ValidMarket reports whether (symbol, interval) is a valid market subscription.
func ValidMarket(symbol, interval string) bool {
	if !symbolRE.MatchString(symbol) || !intervals[interval] {
		return false
	}
	_, err := store.QuoteAsset(symbol)
	return err == nil
}

// Handler serves GET /api/ws?token=<jwt>. The token is checked before the upgrade (401 JSON on
// failure). status() is sent as engine_status on connect. onSub (may be nil) gets +1/-1 for every
// market subscription change, including the implicit unsubscribes when the connection ends.
func (h *Hub) Handler(secret []byte, origin string, status func() any, onSub func(symbol, interval string, delta int)) http.Handler {
	var patterns []string
	if u, err := url.Parse(origin); err == nil && u.Host != "" {
		patterns = []string{u.Host}
	}
	if onSub == nil {
		onSub = func(string, string, int) {}
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		uid, err := auth.VerifyToken(secret, r.URL.Query().Get("token"), time.Now())
		if err != nil {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusUnauthorized)
			_, _ = w.Write([]byte(unauthorizedBody))
			return
		}
		wsc, err := websocket.Accept(w, r, &websocket.AcceptOptions{OriginPatterns: patterns})
		if err != nil {
			h.log.Warn("ws accept failed", "err", err)
			return // Accept already wrote the HTTP error
		}
		wsc.SetReadLimit(readLimit)
		ctx, cancel := context.WithCancel(auth.WithUserID(r.Context(), uid))
		defer cancel()
		c := &conn{id: connSeq.Add(1), send: make(chan []byte, sendBuffer), subs: map[marketKey]bool{}, ws: wsc, cancel: cancel}
		first, _ := h.encode("engine_status", status())
		h.add(c, first)
		h.log.Debug("ws connected", "conn", c.id)
		defer func() {
			h.remove(c)
			for _, k := range h.takeSubs(c) {
				onSub(k.symbol, k.interval, -1)
			}
			_ = wsc.CloseNow()
			h.log.Debug("ws disconnected", "conn", c.id)
		}()
		go c.writeLoop(ctx)
		h.readLoop(ctx, c, onSub)
	})
}

func (c *conn) writeLoop(ctx context.Context) {
	defer c.cancel()
	ping := time.NewTicker(pingEvery)
	defer ping.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case b := <-c.send:
			wctx, cancel := context.WithTimeout(ctx, writeTimeout)
			err := c.ws.Write(wctx, websocket.MessageText, b)
			cancel()
			if err != nil {
				return
			}
		case <-ping.C:
			pctx, cancel := context.WithTimeout(ctx, writeTimeout)
			err := c.ws.Ping(pctx)
			cancel()
			if err != nil {
				return
			}
		}
	}
}

func (h *Hub) readLoop(ctx context.Context, c *conn, onSub func(symbol, interval string, delta int)) {
	for {
		typ, b, err := c.ws.Read(ctx)
		if err != nil {
			return
		}
		if typ != websocket.MessageText {
			continue
		}
		var m clientMsg
		if err := json.Unmarshal(b, &m); err != nil {
			h.log.Debug("ws bad client frame", "conn", c.id)
			continue
		}
		on := false
		switch m.Type {
		case "subscribe_market":
			on = true
		case "unsubscribe_market":
		default:
			h.log.Debug("ws unknown client frame", "conn", c.id, "type", m.Type)
			continue
		}
		if !ValidMarket(m.Data.Symbol, m.Data.Interval) {
			h.log.Debug("ws invalid market", "conn", c.id)
			continue
		}
		k := marketKey{m.Data.Symbol, m.Data.Interval}
		if h.subscribe(c, k, on) {
			if on {
				onSub(k.symbol, k.interval, 1)
			} else {
				onSub(k.symbol, k.interval, -1)
			}
		}
	}
}
