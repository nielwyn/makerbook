package ws

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/coder/websocket"
	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/auth"
)

var secret = []byte("0123456789abcdef0123456789abcdef")

type subLog struct {
	mu  sync.Mutex
	got map[string]int
}

func (s *subLog) on(symbol, interval string, delta int) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.got[symbol+"/"+interval] += delta
}

func (s *subLog) get(k string) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	return s.got[k]
}

func newServer(t *testing.T) (*Hub, *httptest.Server, *subLog) {
	t.Helper()
	h := NewHub(nil)
	subs := &subLog{got: map[string]int{}}
	srv := httptest.NewServer(h.Handler(secret, "http://localhost:5173", func() any {
		return map[string]bool{"connected": true}
	}, subs.on))
	t.Cleanup(srv.Close)
	return h, srv, subs
}

func token(t *testing.T) string {
	t.Helper()
	tok, _, err := auth.IssueToken(secret, uuid.New(), time.Now())
	if err != nil {
		t.Fatal(err)
	}
	return tok
}

func dial(t *testing.T, srv *httptest.Server, tok string) *websocket.Conn {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	c, _, err := websocket.Dial(ctx, "ws"+strings.TrimPrefix(srv.URL, "http")+"/?token="+tok, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.CloseNow() })
	return c
}

func read(t *testing.T, c *websocket.Conn) Frame {
	t.Helper()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	_, b, err := c.Read(ctx)
	if err != nil {
		t.Fatal(err)
	}
	var f Frame
	if err := json.Unmarshal(b, &f); err != nil {
		t.Fatal(err)
	}
	return f
}

func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timeout waiting for %s", what)
		}
		time.Sleep(5 * time.Millisecond)
	}
}

func TestHandlerRejectsBadToken(t *testing.T) {
	_, srv, _ := newServer(t)
	for _, tok := range []string{"", "garbage"} {
		resp, err := http.Get(srv.URL + "/?token=" + tok)
		if err != nil {
			t.Fatal(err)
		}
		_ = resp.Body.Close()
		if resp.StatusCode != http.StatusUnauthorized {
			t.Errorf("token %q: status %d", tok, resp.StatusCode)
		}
	}
}

func TestEngineStatusOnConnectAndBroadcast(t *testing.T) {
	h, srv, _ := newServer(t)
	c := dial(t, srv, token(t))
	if f := read(t, c); f.Type != "engine_status" {
		t.Fatalf("first frame %q", f.Type)
	}
	waitFor(t, "registration", func() bool { return h.count() == 1 })
	if n := h.Clients(); n != 1 {
		t.Fatalf("Clients() = %d", n)
	}
	h.Broadcast("halted", map[string]any{"reason": "x", "canceled_orders": 1})
	if f := read(t, c); f.Type != "halted" {
		t.Fatalf("frame %q", f.Type)
	}
}

func TestMarketSubscriptionFilter(t *testing.T) {
	h, srv, subs := newServer(t)
	a := dial(t, srv, token(t))
	b := dial(t, srv, token(t))
	read(t, a)
	read(t, b)
	ctx := context.Background()
	sub := `{"type":"subscribe_market","data":{"symbol":"BTCUSDT","interval":"1m"}}`
	if err := a.Write(ctx, websocket.MessageText, []byte(sub)); err != nil {
		t.Fatal(err)
	}
	// Invalid ones are ignored.
	_ = a.Write(ctx, websocket.MessageText, []byte(`{"type":"subscribe_market","data":{"symbol":"btc","interval":"2m"}}`))
	_ = a.Write(ctx, websocket.MessageText, []byte(sub)) // duplicate: no extra ref
	waitFor(t, "subscription", func() bool { return subs.get("BTCUSDT/1m") == 1 })
	h.PublishMarket("BTCUSDT", "1m", "trade", map[string]string{"price": "1"})
	h.PublishMarket("ETHUSDT", "1m", "trade", map[string]string{"price": "2"})
	h.Broadcast("resumed", map[string]string{"reason": "ok"})
	if f := read(t, a); f.Type != "trade" {
		t.Fatalf("a got %q", f.Type)
	}
	if f := read(t, a); f.Type != "resumed" {
		t.Fatalf("a got %q (ETH frame leaked?)", f.Type)
	}
	if f := read(t, b); f.Type != "resumed" {
		t.Fatalf("b got %q (unsubscribed market leaked)", f.Type)
	}
	_ = a.Write(ctx, websocket.MessageText, []byte(`{"type":"unsubscribe_market","data":{"symbol":"BTCUSDT","interval":"1m"}}`))
	waitFor(t, "unsubscribe", func() bool { return subs.get("BTCUSDT/1m") == 0 })
	// Disconnect releases remaining refs.
	_ = a.Write(ctx, websocket.MessageText, []byte(sub))
	waitFor(t, "resubscribe", func() bool { return subs.get("BTCUSDT/1m") == 1 })
	_ = a.Close(websocket.StatusNormalClosure, "")
	waitFor(t, "release on close", func() bool { return subs.get("BTCUSDT/1m") == 0 })
}

func TestSlowConsumerDisconnected(t *testing.T) {
	h, srv, _ := newServer(t)
	c := dial(t, srv, token(t))
	waitFor(t, "registration", func() bool { return h.count() == 1 })
	big := strings.Repeat("x", 64<<10)
	// The client never reads: socket buffers fill, then the 256-frame queue, then the hub drops it.
	for i := 0; i < 2000 && h.count() == 1; i++ {
		h.Broadcast("signal", big)
	}
	waitFor(t, "slow consumer removed", func() bool { return h.count() == 0 })
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	for {
		if _, _, err := c.Read(ctx); err != nil {
			return // closed (policy violation or hard close after write timeout)
		}
	}
}

func TestValidMarket(t *testing.T) {
	tests := []struct {
		s, i string
		ok   bool
	}{
		{"BTCUSDT", "1m", true}, {"ETHUSDT", "1d", true}, {"BTCUSDT", "2m", false},
		{"btcusdt", "1m", false}, {"BTCXYZ", "1m", false}, {"", "1m", false},
	}
	for _, tt := range tests {
		if got := ValidMarket(tt.s, tt.i); got != tt.ok {
			t.Errorf("%s %s: %v", tt.s, tt.i, got)
		}
	}
}
