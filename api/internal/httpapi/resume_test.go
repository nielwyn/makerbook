package httpapi

import (
	"context"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

// newResumer builds a Resumer on e's store, fake engine and status tracker, with fast retries.
func newResumer(t *testing.T, e *env) *Resumer {
	t.Helper()
	c, err := grpcclient.Dial(e.f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	log := slog.New(slog.NewJSONHandler(e.logs, nil))
	r := NewResumer(Deps{
		Store: e.s, Engine: c, Hub: ws.NewHub(log), Status: e.status, Log: log,
		Cfg: config.Config{DefaultMode: "paper"}, Metrics: metrics.New(prometheus.NewRegistry()),
	})
	r.retryMin, r.retryMax, r.wait = 5*time.Millisecond, 20*time.Millisecond, 2*time.Second
	return r
}

func (e *env) start(st store.Strategy) {
	e.t.Helper()
	e.api("POST", "/api/strategies/"+st.ID.String()+"/start", "", http.StatusOK, nil)
}

// restartEngine simulates what the event consumer does after an engine restart: reconcile with
// the new run's (empty) status. Returns the new run id.
func (e *env) restartEngine() string {
	e.t.Helper()
	run := e.f.Restart()
	if err := e.s.Reconcile(context.Background(), &enginepb.GetStatusResponse{EngineRunId: run}); err != nil {
		e.t.Fatal(err)
	}
	return run
}

func (e *env) strategy(id uuid.UUID) store.Strategy {
	e.t.Helper()
	st, err := e.s.GetStrategy(context.Background(), e.user, id)
	if err != nil {
		e.t.Fatal(err)
	}
	return st
}

func msgOf(st store.Strategy) string {
	if st.StateMessage == nil {
		return ""
	}
	return *st.StateMessage
}

func startsOf(f interface {
	Starts() []*enginepb.StartStrategyRequest
}, id uuid.UUID) int {
	n := 0
	for _, r := range f.Starts() {
		if r.GetStrategyId() == id.String() {
			n++
		}
	}
	return n
}

// End to end: the event consumer's reconcile after an engine restart fires the hook, which
// starts the strategy exactly once through the normal start path.
func TestAutoResumeAfterEngineRestart(t *testing.T) {
	e := newEnv(t)
	r := newResumer(t, e)
	st := e.createStrategy("runner")
	e.start(st)

	c, err := grpcclient.Dial(e.f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	hookCtx, cancelHook := context.WithCancel(context.Background())
	defer cancelHook()
	var mu sync.Mutex
	var results []ResumeResult
	e.status.OnEngineRestart(func(prev, run string) {
		res := r.Resume(hookCtx, prev, run)
		mu.Lock()
		results = append(results, res)
		mu.Unlock()
	})
	e.f.Emit(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_StrategyStatus{StrategyStatus: &enginepb.StrategyStatus{
		StrategyId: st.ID.String(), State: enginepb.StrategyState_STRATEGY_STATE_RUNNING,
	}}})
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	go func() { grpcclient.RunEventConsumer(ctx, c, e.s, ws.NewHub(slog.Default()), e.status); close(done) }()
	t.Cleanup(func() { cancel(); <-done })
	waitFor(t, "first event persisted", func() bool {
		run, _, _ := e.s.ResumePoint(context.Background())
		return run == e.f.RunID()
	})

	newRun := e.f.Restart()
	waitFor(t, "auto-resume", func() bool {
		mu.Lock()
		defer mu.Unlock()
		return len(results) == 1
	})
	if got := results[0]; got != (ResumeResult{Started: 1}) {
		t.Fatalf("result %+v", got)
	}
	got := e.strategy(st.ID)
	if got.State != "running" || msgOf(got) != AutoResumedMessage || startsOf(e.f, st.ID) != 2 {
		t.Fatalf("after resume %+v starts %d", got, startsOf(e.f, st.ID))
	}
	last := e.f.Starts()[len(e.f.Starts())-1]
	if last.DayStartEquity == nil || last.PeakEquity == nil || last.GetInitialQuoteBalance() != "1000" {
		t.Fatalf("start request not built by the normal path: %v", last)
	}
	// Same run again (a reconnect without restart) → nothing.
	if res := r.Resume(context.Background(), "x", newRun); res != (ResumeResult{}) || startsOf(e.f, st.ID) != 2 {
		t.Fatalf("second resume %+v", res)
	}
	if res := r.Resume(context.Background(), newRun, newRun); res != (ResumeResult{}) {
		t.Fatalf("same-run resume %+v", res)
	}
}

func TestAutoResumeSkipsOwnerStoppedAndErrored(t *testing.T) {
	e := newEnv(t)
	r := newResumer(t, e)
	run := e.createStrategy("run")
	stopped := e.createStrategy("stopped")
	errored := e.createStrategy("errored")
	stopping := e.createStrategy("stopping")
	never := e.createStrategy("never")
	for _, st := range []store.Strategy{run, stopped, errored, stopping} {
		e.start(st)
	}
	e.api("POST", "/api/strategies/"+stopped.ID.String()+"/stop", "", http.StatusOK, nil)
	ctx := context.Background()
	if _, err := e.s.SetStrategyState(ctx, errored.ID, "error", ptr("boom")); err != nil {
		t.Fatal(err)
	}
	if _, err := e.s.SetStrategyState(ctx, stopping.ID, "stopping", nil); err != nil {
		t.Fatal(err)
	}
	before := len(e.f.Starts())
	newRun := e.restartEngine()
	if res := r.Resume(ctx, "old", newRun); res != (ResumeResult{Started: 1}) {
		t.Fatalf("result %+v", res)
	}
	if len(e.f.Starts()) != before+1 || startsOf(e.f, run.ID) != 2 {
		t.Fatalf("starts %d (before %d)", len(e.f.Starts()), before)
	}
	for _, st := range []store.Strategy{stopped, errored, stopping, never} {
		if startsOf(e.f, st.ID) > 1 || (st.ID == never.ID && startsOf(e.f, st.ID) != 0) {
			t.Fatalf("%s auto-started", st.Name)
		}
	}
	if got := e.strategy(errored.ID); got.State != "error" {
		t.Fatalf("errored %+v", got)
	}
	if got := e.strategy(stopped.ID); got.State != "stopped" || msgOf(got) != "" {
		t.Fatalf("owner-stopped %+v", got)
	}
}

// docker restart: the engine stops its strategies itself on SIGTERM (stopping/stopped with
// store.EngineShutdownMessage) before the new run starts. Those are resumed; an owner stop is not.
func TestAutoResumeAfterGracefulShutdown(t *testing.T) {
	e := newEnv(t)
	r := newResumer(t, e)
	shut := e.createStrategy("shut")
	halfway := e.createStrategy("halfway")
	owner := e.createStrategy("owner")
	for _, st := range []store.Strategy{shut, halfway, owner} {
		e.start(st)
	}
	e.api("POST", "/api/strategies/"+owner.ID.String()+"/stop", "", http.StatusOK, nil)
	ctx := context.Background()
	status := func(id uuid.UUID, state enginepb.StrategyState, msg *string) *enginepb.EngineEvent {
		return e.f.Emit(&enginepb.EngineEvent{Event: &enginepb.EngineEvent_StrategyStatus{StrategyStatus: &enginepb.StrategyStatus{
			StrategyId: id.String(), State: state, Message: msg,
		}}})
	}
	shutdown := ptr(store.EngineShutdownMessage)
	evs := []*enginepb.EngineEvent{
		status(shut.ID, enginepb.StrategyState_STRATEGY_STATE_STOPPING, shutdown),
		status(shut.ID, enginepb.StrategyState_STRATEGY_STATE_STOPPED, shutdown),
		// Its final stopped never reached the API.
		status(halfway.ID, enginepb.StrategyState_STRATEGY_STATE_STOPPING, shutdown),
	}
	for _, ev := range evs {
		if _, _, _, err := e.s.ApplyEvent(ctx, e.f.RunID(), ev); err != nil {
			t.Fatal(err)
		}
	}
	if got := e.strategy(shut.ID); got.State != "stopped" || msgOf(got) != store.EngineShutdownMessage {
		t.Fatalf("shutdown-stopped %+v", got)
	}
	newRun := e.restartEngine()
	if got := e.strategy(halfway.ID); got.State != "stopped" || msgOf(got) != store.EngineShutdownMessage {
		t.Fatalf("shutdown-stopping after reconcile %+v", got)
	}
	if res := r.Resume(ctx, "old", newRun); res != (ResumeResult{Started: 2}) {
		t.Fatalf("result %+v", res)
	}
	for _, st := range []store.Strategy{shut, halfway} {
		if got := e.strategy(st.ID); got.State != "running" || msgOf(got) != AutoResumedMessage || startsOf(e.f, st.ID) != 2 {
			t.Fatalf("%s after resume %+v starts %d", st.Name, got, startsOf(e.f, st.ID))
		}
	}
	if got := e.strategy(owner.ID); got.State != "stopped" || msgOf(got) != "" || startsOf(e.f, owner.ID) != 1 {
		t.Fatalf("owner-stopped %+v starts %d", got, startsOf(e.f, owner.ID))
	}
}

func TestAutoResumeNothingWhileHalted(t *testing.T) {
	e := newEnv(t)
	r := newResumer(t, e)
	a, b := e.createStrategy("a"), e.createStrategy("b")
	e.start(a)
	e.start(b)
	ctx := context.Background()
	if err := e.s.InsertHaltEvent(ctx, "halt", "panic button", &e.user); err != nil {
		t.Fatal(err)
	}
	before := len(e.f.Starts())
	newRun := e.restartEngine()
	if res := r.Resume(ctx, "old", newRun); res != (ResumeResult{Skipped: 2}) {
		t.Fatalf("result %+v", res)
	}
	if len(e.f.Starts()) != before {
		t.Fatal("started while halted")
	}
	got := e.strategy(a.ID)
	if got.State != "stopped" || !strings.Contains(msgOf(got), "not auto-resumed: system halted") {
		t.Fatalf("halted reason %+v", got)
	}
	if !strings.Contains(e.logs.String(), "system halted") {
		t.Fatal("halt skip not logged")
	}
	// Not a candidate any more: a later restart (after the owner resumed) leaves it stopped.
	if err := e.s.InsertHaltEvent(ctx, "resume", "ok", &e.user); err != nil {
		t.Fatal(err)
	}
	if res := r.Resume(ctx, newRun, e.restartEngine()); res != (ResumeResult{}) || len(e.f.Starts()) != before {
		t.Fatalf("after resume %+v", res)
	}
}

func TestAutoResumeLiveWaitsForReadiness(t *testing.T) {
	e := newEnv(t)
	r := newResumer(t, e)
	live := strings.Replace(strategyBody("live"), `"interval":"1m"`, `"interval":"1m","mode":"live"`, 1)
	var st store.Strategy
	e.api("POST", "/api/strategies", live, http.StatusCreated, &st)
	e.start(st)
	newRun := e.restartEngine()
	var mu sync.Mutex
	calls := 0
	e.f.StartFunc = func(*enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
		mu.Lock()
		defer mu.Unlock()
		calls++
		if calls <= 2 {
			return nil, status.Error(codes.FailedPrecondition, "no testnet credentials")
		}
		return &enginepb.StartStrategyResponse{State: enginepb.StrategyState_STRATEGY_STATE_RUNNING}, nil
	}
	if res := r.Resume(context.Background(), "old", newRun); res != (ResumeResult{Started: 1}) {
		t.Fatalf("result %+v", res)
	}
	if got := e.strategy(st.ID); got.State != "running" || msgOf(got) != AutoResumedMessage || calls != 3 {
		t.Fatalf("live %+v calls %d", got, calls)
	}

	// Never ready within the bound → failed, recorded, not retried forever.
	e.start2(st)
	r.wait = 50 * time.Millisecond
	e.f.StartFunc = func(*enginepb.StartStrategyRequest) (*enginepb.StartStrategyResponse, error) {
		return nil, status.Error(codes.FailedPrecondition, "mainnet API key not verified: pending")
	}
	if res := r.Resume(context.Background(), newRun, e.restartEngine()); res != (ResumeResult{Failed: 1}) {
		t.Fatalf("timeout result %+v", res)
	}
	if got := e.strategy(st.ID); got.State != "stopped" || !strings.Contains(msgOf(got), "auto-resume failed") {
		t.Fatalf("timeout %+v", got)
	}

	// Paper never waits on FAILED_PRECONDITION.
	p := e.createStrategy("paper")
	e.start2(p)
	n := len(e.f.Starts())
	if res := r.Resume(context.Background(), "x", e.restartEngine()); res != (ResumeResult{Failed: 1}) || len(e.f.Starts()) != n+1 {
		t.Fatalf("paper result %+v", res)
	}
}

// start2 marks st running in the DB (as a successful start would) without calling the engine.
func (e *env) start2(st store.Strategy) {
	e.t.Helper()
	if _, err := e.s.SetStrategyState(context.Background(), st.ID, "running", nil); err != nil {
		e.t.Fatal(err)
	}
}

func ptr[T any](v T) *T { return &v }
