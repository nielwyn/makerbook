// Package ws fans engine events, market data and backtest progress out to browser WebSocket
// connections (C7 WS frames).
package ws

import (
	"encoding/json"
	"log/slog"
	"sync"
)

// sendBuffer is the per-connection outbound queue; a full queue disconnects the client.
const sendBuffer = 256

// Frame is the C7 WS frame.
type Frame struct {
	Type string `json:"type"`
	Data any    `json:"data"`
}

type marketKey struct{ symbol, interval string }

// Hub tracks live connections and their market subscriptions.
type Hub struct {
	log   *slog.Logger
	mu    sync.Mutex
	conns map[*conn]struct{}
}

// NewHub returns an empty hub. log nil → slog.Default().
func NewHub(log *slog.Logger) *Hub {
	if log == nil {
		log = slog.Default()
	}
	return &Hub{log: log, conns: map[*conn]struct{}{}}
}

func (h *Hub) encode(msgType string, data any) ([]byte, bool) {
	b, err := json.Marshal(Frame{Type: msgType, Data: data})
	if err != nil {
		h.log.Error("ws encode frame", "type", msgType, "err", err)
		return nil, false
	}
	return b, true
}

// Broadcast sends a frame to every connection.
func (h *Hub) Broadcast(msgType string, data any) {
	b, ok := h.encode(msgType, data)
	if !ok {
		return
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	for c := range h.conns {
		h.enqueueLocked(c, b)
	}
}

// PublishMarket sends a market frame to connections subscribed to (symbol, interval).
func (h *Hub) PublishMarket(symbol, interval, msgType string, data any) {
	b, ok := h.encode(msgType, data)
	if !ok {
		return
	}
	k := marketKey{symbol, interval}
	h.mu.Lock()
	defer h.mu.Unlock()
	for c := range h.conns {
		if c.subs[k] {
			h.enqueueLocked(c, b)
		}
	}
}

// enqueueLocked queues b or drops the slow connection. Caller holds h.mu.
func (h *Hub) enqueueLocked(c *conn, b []byte) {
	select {
	case c.send <- b:
	default:
		h.log.Warn("ws slow consumer, disconnecting", "conn", c.id)
		delete(h.conns, c)
		c.closeSlow()
	}
}

// add registers c, queueing first (if any) atomically so no frame can precede it.
func (h *Hub) add(c *conn, first []byte) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if first != nil {
		c.send <- first
	}
	h.conns[c] = struct{}{}
}

// Clients returns the number of connected browser WebSockets (makerbook_api_ws_clients).
func (h *Hub) Clients() int { return h.count() }

func (h *Hub) remove(c *conn) {
	h.mu.Lock()
	defer h.mu.Unlock()
	delete(h.conns, c)
}

// subscribe flips a subscription; reports whether it changed.
func (h *Hub) subscribe(c *conn, k marketKey, on bool) bool {
	h.mu.Lock()
	defer h.mu.Unlock()
	if c.subs[k] == on {
		return false
	}
	if on {
		c.subs[k] = true
	} else {
		delete(c.subs, k)
	}
	return true
}

// takeSubs clears and returns a connection's subscriptions.
func (h *Hub) takeSubs(c *conn) []marketKey {
	h.mu.Lock()
	defer h.mu.Unlock()
	out := make([]marketKey, 0, len(c.subs))
	for k := range c.subs {
		out = append(out, k)
	}
	c.subs = map[marketKey]bool{}
	return out
}

// count returns the number of live connections.
func (h *Hub) count() int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return len(h.conns)
}
