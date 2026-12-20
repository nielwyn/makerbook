package grpcclient

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"
)

// fakeHaltRecord is an in-memory HaltRecord.
type fakeHaltRecord struct {
	mu             sync.Mutex
	action, reason string
	err            error
}

func (f *fakeHaltRecord) LastHaltAction(context.Context) (string, string, error) {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.action, f.reason, f.err
}

func (f *fakeHaltRecord) set(action, reason string) {
	f.mu.Lock()
	defer f.mu.Unlock()
	f.action, f.reason = action, reason
}

func TestRestoreHalt(t *testing.T) {
	f, c := dialFake(t)
	ctx := context.Background()
	rec := &fakeHaltRecord{}
	cases := []struct {
		name       string
		action     string
		halted     bool
		recErr     error
		wantSent   bool
		wantErr    bool
		wantHalts  int
		wantReason string
	}{
		{name: "nothing recorded", wantHalts: 0},
		{name: "last action resume", action: "resume", wantHalts: 0},
		{name: "already halted", action: "halt", halted: true, wantHalts: 0},
		{name: "store error", action: "halt", recErr: errors.New("db down"), wantErr: true, wantHalts: 0},
		{name: "halt lost on restart", action: "halt", wantSent: true, wantHalts: 1, wantReason: "restored after engine restart: panic button"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			before := len(f.Halts())
			rec.mu.Lock()
			rec.action, rec.reason, rec.err = tc.action, "panic button", tc.recErr
			rec.mu.Unlock()
			f.SetHalted(tc.halted)
			sent, err := RestoreHalt(ctx, c, rec, nil)
			if sent != tc.wantSent || (err != nil) != tc.wantErr {
				t.Fatalf("sent %v err %v", sent, err)
			}
			halts := f.Halts()[before:]
			if len(halts) != tc.wantHalts {
				t.Fatalf("halts %v", halts)
			}
			if tc.wantReason != "" && halts[0] != tc.wantReason {
				t.Fatalf("reason %q", halts[0])
			}
		})
	}
}

// The hook re-halts an engine that restarted while halted (new run id = OnConnect).
func TestHaltRestoreHookOnEngineRestart(t *testing.T) {
	f, c := dialFake(t)
	rec := &fakeHaltRecord{}
	rec.set("halt", "operator")
	tr := NewStatusTracker()
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr.OnConnect(HaltRestoreHook(ctx, c, rec, nil))
	go runStatusPoller(ctx, c, tr, w.hub, 20*time.Millisecond)
	waitFor(t, "halt on connect", func() bool { return len(f.Halts()) == 1 })
	f.Restart() // engine restart clears the in-memory flag
	waitFor(t, "halt re-sent after restart", func() bool { return len(f.Halts()) == 2 })
	rec.set("resume", "operator")
	f.Restart()
	time.Sleep(100 * time.Millisecond)
	if n := len(f.Halts()); n != 2 {
		t.Fatalf("halt sent after resume: %d", n)
	}
}
