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
	mu        sync.Mutex
	st        dto.EngineStatus
	onConnect []func()
	onRestart []func(prevRun, run string)
}

// OnEngineRestart registers fn to run (in its own goroutine) after the event consumer reconciled
// the store with a GetStatus snapshot of an engine run other than the one it was following
// (prevRun "" = none known). By then strategies the new engine does not run are stopped in the DB.
// Used to auto-resume strategies.
func (t *StatusTracker) OnEngineRestart(fn func(prevRun, run string)) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.onRestart = append(t.onRestart, fn)
}

// engineRestarted fires the OnEngineRestart hooks when run differs from prevRun.
func (t *StatusTracker) engineRestarted(prevRun, run string) {
	if run == "" || prevRun == run {
		return
	}
	t.mu.Lock()
	hooks := append([]func(string, string){}, t.onRestart...)
	t.mu.Unlock()
	for _, fn := range hooks {
		go fn(prevRun, run)
	}
}

// OnConnect registers fn to run (in its own goroutine) every time the engine becomes connected:
// a transition from disconnected to connected, or a new engine_run_id while connected (an engine
// restart that the poller saw without a disconnect in between). Used to push credentials.
func (t *StatusTracker) OnConnect(fn func()) {
	t.mu.Lock()
	defer t.mu.Unlock()
	t.onConnect = append(t.onConnect, fn)
}

// NewStatusTracker starts disconnected.
func NewStatusTracker() *StatusTracker { return &StatusTracker{} }

// Get returns the current status.
func (t *StatusTracker) Get() dto.EngineStatus {
	t.mu.Lock()
	defer t.mu.Unlock()
	return t.st
}

// Set stores st and reports whether it changed. A (re)connect fires the OnConnect hooks.
func (t *StatusTracker) Set(st dto.EngineStatus) bool {
	t.mu.Lock()
	if t.st.Equal(st) {
		t.mu.Unlock()
		return false
	}
	connected := st.Connected && (!t.st.Connected || !sameRun(t.st.EngineRunID, st.EngineRunID))
	t.st = st
	var hooks []func()
	if connected {
		hooks = append(hooks, t.onConnect...)
	}
	t.mu.Unlock()
	for _, fn := range hooks {
		go fn()
	}
	return true
}

func sameRun(a, b *string) bool {
	if a == nil || b == nil {
		return a == b
	}
	return *a == *b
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
