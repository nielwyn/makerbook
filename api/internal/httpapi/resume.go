package httpapi

import (
	"context"
	"errors"
	"log/slog"
	"sort"
	"strings"
	"sync"
	"time"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/store"
)

// AutoResumedMessage is the state_message of a strategy the API restarted after an engine restart.
const AutoResumedMessage = "auto-resumed after engine restart"

const (
	// autoResumeWait bounds how long one strategy is retried (live: until the new engine has its
	// credentials and, on mainnet, a verified key; any: while the engine is unreachable).
	autoResumeWait     = 5 * time.Minute
	autoResumeRetryMin = time.Second
	autoResumeRetryMax = 30 * time.Second

	skippedPrefix = store.EngineRestartedMessage + "; not auto-resumed: "
	failedPrefix  = store.EngineRestartedMessage + "; auto-resume failed: "
)

// ResumeResult counts one Resume's outcomes.
type ResumeResult struct{ Started, Skipped, Failed int }

// Resumer restarts, after an engine restart, the strategies that were starting or running when
// the previous engine run ended: Reconcile stopped them with store.EngineRestartedMessage, or the
// engine stopped them itself on a graceful shutdown (store.EngineShutdownMessage). It uses the
// same gates and StartStrategyRequest as POST /strategies/{id}/start. Strategies the owner
// stopped (no message), that were being stopped by the owner, or that ended in error are never
// candidates; nothing starts while the kill switch is recorded as halted. Each engine run is
// handled once; Resume calls are serialized.
type Resumer struct {
	a    *api
	mu   sync.Mutex
	runs map[string]bool

	wait, retryMin, retryMax time.Duration
}

// NewResumer returns a Resumer using d's Store, Engine, Hub, Status, Cfg, Log and Metrics.
func NewResumer(d Deps) *Resumer {
	if d.Log == nil {
		d.Log = slog.Default()
	}
	return &Resumer{
		a: &api{d}, runs: map[string]bool{},
		wait: autoResumeWait, retryMin: autoResumeRetryMin, retryMax: autoResumeRetryMax,
	}
}

// Hook returns a StatusTracker.OnEngineRestart hook running Resume while ctx lives.
func (r *Resumer) Hook(ctx context.Context) func(prevRun, run string) {
	return func(prevRun, run string) {
		if ctx.Err() != nil {
			return
		}
		r.Resume(ctx, prevRun, run)
	}
}

// Resume auto-starts the engine-restart-stopped strategies for engine run run. It does nothing
// when run is empty, equals prevRun or was already handled.
func (r *Resumer) Resume(ctx context.Context, prevRun, run string) ResumeResult {
	var res ResumeResult
	r.mu.Lock()
	defer r.mu.Unlock()
	if run == "" || run == prevRun || r.runs[run] {
		return res
	}
	r.runs[run] = true
	log := r.a.Log.With("engine_run_id", run, "prev_engine_run_id", prevRun)
	cands, err := r.a.Store.ListEngineRestartStopped(ctx)
	if err != nil {
		log.Error("auto-resume: list strategies stopped by the engine restart", "err", err)
		r.a.Metrics.AutoResume("failed")
		res.Failed++
		return res
	}
	if len(cands) == 0 {
		return res
	}
	// Paper first: live strategies may have to wait for the engine's credentials.
	sort.SliceStable(cands, func(i, j int) bool { return cands[i].Mode != "live" && cands[j].Mode == "live" })
	if reason, halted := r.halted(ctx); halted {
		log.Warn("auto-resume: system halted, not starting any strategy", "reason", reason, "strategies", len(cands))
		for _, st := range cands {
			r.skip(ctx, log, st, "system halted", &res)
		}
		return res
	}
	for _, st := range cands {
		r.resumeOne(ctx, log, st, &res)
	}
	log.Info("auto-resume done", "started", res.Started, "skipped", res.Skipped, "failed", res.Failed)
	return res
}

// halted reports whether the kill switch is on (recorded halt, or the engine reports halted).
// An unreadable halt record counts as halted.
func (r *Resumer) halted(ctx context.Context) (string, bool) {
	action, reason, err := r.a.Store.LastHaltAction(ctx)
	if err != nil {
		return "halt record unreadable: " + err.Error(), true
	}
	if action == "halt" {
		return reason, true
	}
	if r.a.Status.Get().Halted {
		return "engine reports halted", true
	}
	return "", false
}

func (r *Resumer) resumeOne(ctx context.Context, log *slog.Logger, st store.Strategy, res *ResumeResult) {
	log = log.With("strategy_id", st.ID.String(), "mode", st.Mode)
	deadline := time.Now().Add(r.wait)
	delay := r.retryMin
	for {
		cur, err := r.a.Store.GetStrategyByID(ctx, st.ID)
		if err != nil {
			r.fail(ctx, log, st, "read strategy: "+err.Error(), res)
			return
		}
		if cur.State != "stopped" || !store.IsEngineRestartMark(cur.StateMessage) {
			log.Info("auto-resume: strategy changed since the engine restart, leaving it", "state", cur.State)
			r.a.Metrics.AutoResume("skipped")
			res.Skipped++
			return
		}
		if reason, halted := r.halted(ctx); halted {
			log.Warn("auto-resume: system halted", "reason", reason)
			r.skip(ctx, log, cur, "system halted", res)
			return
		}
		if err := r.a.checkStart(ctx, cur); err != nil {
			var ref *startRefusal
			if errors.As(err, &ref) {
				r.skip(ctx, log, cur, ref.msg, res)
			} else {
				r.fail(ctx, log, cur, err.Error(), res)
			}
			return
		}
		req, err := r.a.startRequest(ctx, cur)
		if err != nil {
			r.fail(ctx, log, cur, "build start request: "+err.Error(), res)
			return
		}
		cctx, cancel := context.WithTimeout(ctx, startCallTimeout)
		resp, err := r.a.Engine.StartStrategy(cctx, req)
		cancel()
		if err == nil {
			r.started(ctx, log, cur, store.EnumString(resp.GetState()), res)
			return
		}
		if ctx.Err() != nil {
			return
		}
		s, _ := status.FromError(err)
		switch {
		case s.Code() == codes.AlreadyExists:
			log.Info("auto-resume: engine already runs the strategy")
			r.a.Metrics.AutoResume("skipped")
			res.Skipped++
			return
		case s.Code() == codes.FailedPrecondition && strings.Contains(s.Message(), "halted"):
			r.skip(ctx, log, cur, "system halted", res)
			return
		case retryable(cur, s) && time.Now().Add(delay).Before(deadline):
			log.Info("auto-resume: engine not ready, retrying", "in", delay.String(), "code", s.Code().String(), "msg", s.Message())
			if !sleepCtx(ctx, delay) {
				return
			}
			delay = min(delay*2, r.retryMax)
		default:
			r.fail(ctx, log, cur, s.Code().String()+": "+s.Message(), res)
			return
		}
	}
}

// retryable: an unreachable engine, or (live) an engine still waiting for its credentials / key
// verification. "live mode is disabled" never heals by waiting.
func retryable(st store.Strategy, s *status.Status) bool {
	switch s.Code() {
	case codes.Unavailable, codes.DeadlineExceeded:
		return true
	case codes.FailedPrecondition:
		return st.Mode == "live" && !strings.Contains(s.Message(), "live mode is disabled")
	}
	return false
}

func (r *Resumer) started(ctx context.Context, log *slog.Logger, st store.Strategy, state string, res *ResumeResult) {
	if state == "" {
		r.fail(ctx, log, st, "engine returned unspecified strategy state", res)
		return
	}
	msg := AutoResumedMessage
	if _, err := r.a.Store.SetStrategyState(ctx, st.ID, state, &msg); err != nil {
		log.Error("auto-resume: strategy started but its state was not stored", "err", err)
	}
	r.broadcast(st, state, msg)
	log.Info("auto-resumed strategy after engine restart", "state", state)
	r.a.Metrics.AutoResume("started")
	res.Started++
}

func (r *Resumer) skip(ctx context.Context, log *slog.Logger, st store.Strategy, reason string, res *ResumeResult) {
	log.Warn("auto-resume skipped", "strategy_id", st.ID.String(), "reason", reason)
	r.mark(ctx, log, st, skippedPrefix+reason)
	r.a.Metrics.AutoResume("skipped")
	res.Skipped++
}

func (r *Resumer) fail(ctx context.Context, log *slog.Logger, st store.Strategy, reason string, res *ResumeResult) {
	log.Error("auto-resume failed", "strategy_id", st.ID.String(), "reason", reason)
	r.mark(ctx, log, st, failedPrefix+reason)
	r.a.Metrics.AutoResume("failed")
	res.Failed++
}

// mark replaces the engine-restart/shutdown message (so the strategy is no candidate any more)
// and broadcasts the reason. A strategy the owner changed meanwhile is left alone.
func (r *Resumer) mark(ctx context.Context, log *slog.Logger, st store.Strategy, msg string) {
	if !store.IsEngineRestartMark(st.StateMessage) {
		return
	}
	ok, err := r.a.Store.ReplaceStrategyMessage(ctx, st.ID, "stopped", *st.StateMessage, msg)
	if err != nil {
		log.Error("auto-resume: store reason", "strategy_id", st.ID.String(), "err", err)
		return
	}
	if ok {
		r.broadcast(st, "stopped", msg)
	}
}

func (r *Resumer) broadcast(st store.Strategy, state, msg string) {
	if r.a.Hub != nil {
		r.a.Hub.Broadcast("strategy_status", store.StrategyStatusData{StrategyID: st.ID, State: state, Message: &msg})
	}
}

// sleepCtx sleeps d; false if ctx ended first.
func sleepCtx(ctx context.Context, d time.Duration) bool {
	t := time.NewTimer(d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-t.C:
		return true
	}
}
