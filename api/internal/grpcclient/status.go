package grpcclient

import (
	"context"
	"log/slog"
	"sync"
	"time"

	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

const (
	statusEvery   = 5 * time.Second
	statusTimeout = 2 * time.Second
)

// StatusTracker holds the latest EngineStatus. Safe for concurrent use.
type StatusTracker struct {
	mu sync.Mutex
	st dto.EngineStatus
}

// NewStatusTracker starts disconnected.
func NewStatusTracker() *StatusTracker { return &StatusTracker{} }

// Get returns the current status.
func (t *StatusTracker) Get() dto.EngineStatus {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.st
}

// Set stores st and reports whether it changed.
func (t *StatusTracker) Set(st dto.EngineStatus) bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.st.Equal(st) {
		return false
	}
	t.st = st
	return true
}

// SetDisconnected marks the engine unreachable, keeping the last known run info. Reports change.
func (t *StatusTracker) SetDisconnected() bool {
	t.mu.Lock()
	defer t.mu.Unlock()
	if !t.st.Connected {
		return false
	}
	t.st.Connected = false
	return true
}

// update stores st and broadcasts engine_status when it changed.
func (t *StatusTracker) update(hub *ws.Hub, st dto.EngineStatus) {
	if t.Set(st) {
		hub.Broadcast("engine_status", st)
	}
}

// disconnected marks the engine down and broadcasts when that is a change.
func (t *StatusTracker) disconnected(hub *ws.Hub) {
	if t.SetDisconnected() {
		hub.Broadcast("engine_status", t.Get())
	}
}

// RunStatusPoller polls GetStatus every 5 s (2 s deadline) until ctx ends, broadcasting changes.
func RunStatusPoller(ctx context.Context, e Engine, t *StatusTracker, hub *ws.Hub) {
	runStatusPoller(ctx, e, t, hub, statusEvery)
}

func runStatusPoller(ctx context.Context, e Engine, t *StatusTracker, hub *ws.Hub, every time.Duration) {
	tick := time.NewTicker(every)
	defer tick.Stop()
	for {
		pollStatus(ctx, e, t, hub)
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
	}
}

func pollStatus(ctx context.Context, e Engine, t *StatusTracker, hub *ws.Hub) {
	cctx, cancel := context.WithTimeout(ctx, statusTimeout)
	defer cancel()
	st, err := e.GetStatus(cctx)
	if err != nil {
		if ctx.Err() == nil {
			slog.Debug("engine status poll failed", "err", err)
			t.disconnected(hub)
		}
		return
	}
	t.update(hub, StatusFromProto(st))
}
