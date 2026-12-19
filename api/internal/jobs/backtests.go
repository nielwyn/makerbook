// Package jobs runs queued backtests on the engine, one at a time.
package jobs

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"sync"
	"time"

	"github.com/google/uuid"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

const (
	pollEvery     = time.Second
	progressEvery = time.Second
	finishTimeout = 10 * time.Second
)

// active is a run being executed.
type active struct {
	ctx    context.Context
	cancel context.CancelFunc
	done   chan struct{}
}

// Runner is the single backtest worker.
type Runner struct {
	e    grpcclient.Engine
	s    *store.Store
	hub  *ws.Hub
	log  *slog.Logger
	poll time.Duration

	mu      sync.Mutex // serializes claim+register against Cancel
	running map[uuid.UUID]*active
	metrics *metrics.Metrics // nil = not recorded
}

// SetMetrics makes the runner count runs entering running/done/failed/canceled in m.
// Call before Run.
func (r *Runner) SetMetrics(m *metrics.Metrics) { r.metrics = m }

// NewRunner returns an idle runner; call Run.
func NewRunner(e grpcclient.Engine, s *store.Store, hub *ws.Hub) *Runner {
	return &Runner{e: e, s: s, hub: hub, log: slog.Default(), poll: pollEvery, running: map[uuid.UUID]*active{}}
}

// Run claims and executes queued runs every second until ctx ends.
func (r *Runner) Run(ctx context.Context) {
	tick := time.NewTicker(r.poll)
	defer tick.Stop()
	for {
		for ctx.Err() == nil {
			run, a, ok := r.claim(ctx)
			if !ok {
				break
			}
			r.execute(ctx, run, a)
		}
		select {
		case <-ctx.Done():
			return
		case <-tick.C:
		}
	}
}

func (r *Runner) claim(ctx context.Context) (store.BacktestRun, *active, bool) {
	r.mu.Lock()
	defer r.mu.Unlock()
	run, err := r.s.ClaimQueuedBacktest(ctx)
	if err != nil {
		if !errors.Is(err, store.ErrNotFound) && ctx.Err() == nil {
			r.log.Error("claim backtest", "err", err)
		}
		return store.BacktestRun{}, nil, false
	}
	rctx, cancel := context.WithCancel(ctx)
	a := &active{ctx: rctx, cancel: cancel, done: make(chan struct{})}
	r.running[run.ID] = a
	r.metrics.Backtest("running")
	return run, a, true
}

// Cancel cancels a queued or running run. false = already finished. Missing → store.ErrNotFound.
// For a running run it waits (bounded by ctx) until the run is recorded as canceled.
func (r *Runner) Cancel(ctx context.Context, runID uuid.UUID) (bool, error) {
	r.mu.Lock()
	run, err := r.s.GetBacktestByID(ctx, runID)
	if err != nil {
		r.mu.Unlock()
		return false, err
	}
	cur, err := r.s.CancelQueued(ctx, run.UserID, runID)
	if err == nil {
		r.mu.Unlock()
		r.metrics.Backtest(cur.Status)
		r.hub.Broadcast("backtest_finished", dto.BacktestFinished{RunID: runID.String(), Status: cur.Status})
		return true, nil
	}
	if !errors.Is(err, store.ErrConflict) {
		r.mu.Unlock()
		return false, err
	}
	a, ok := r.running[runID]
	r.mu.Unlock()
	if cur.Status != "running" || !ok {
		return false, nil
	}
	a.cancel()
	select {
	case <-a.done:
	case <-ctx.Done():
	}
	return true, nil
}

// execute runs one claimed backtest to completion and records the outcome.
func (r *Runner) execute(parent context.Context, run store.BacktestRun, a *active) {
	defer func() {
		r.mu.Lock()
		delete(r.running, run.ID)
		r.mu.Unlock()
		a.cancel()
		close(a.done)
	}()
	log := r.log.With("run_id", run.ID.String())
	metrics, runErr := r.stream(a.ctx, run)
	st, msg := "done", (*string)(nil)
	switch {
	case runErr == nil && metrics == nil:
		st, msg = "failed", ptr("engine ended the run without a result")
	case runErr == nil:
	case a.ctx.Err() != nil && parent.Err() == nil:
		st = "canceled"
	case parent.Err() != nil:
		st, msg = "failed", ptr("api shutting down")
	default:
		st, msg = "failed", ptr(errMessage(runErr))
	}
	if st != "done" {
		metrics = nil
	}
	if runErr != nil && st == "failed" {
		log.Warn("backtest failed", "err", runErr)
	}
	fctx, cancel := context.WithTimeout(context.WithoutCancel(parent), finishTimeout)
	defer cancel()
	if _, err := r.s.FinishBacktest(fctx, run.ID, st, metrics, msg); err != nil {
		log.Error("finish backtest", "status", st, "err", err)
		return
	}
	r.metrics.Backtest(st)
	r.hub.Broadcast("backtest_finished", dto.BacktestFinished{RunID: run.ID.String(), Status: st})
}

// stream drives the RunBacktest call; returns the result metrics on a clean end.
func (r *Runner) stream(ctx context.Context, run store.BacktestRun) (*enginepb.BacktestMetrics, error) {
	req, err := buildRequest(run)
	if err != nil {
		return nil, err
	}
	st, err := r.e.RunBacktest(ctx, req)
	if err != nil {
		return nil, err
	}
	var metrics *enginepb.BacktestMetrics
	var last time.Time
	for {
		u, err := st.Recv()
		if errors.Is(err, io.EOF) {
			return metrics, nil
		}
		if err != nil {
			return nil, err
		}
		switch v := u.GetUpdate().(type) {
		case *enginepb.BacktestUpdate_Progress:
			p := v.Progress
			if time.Since(last) < progressEvery && p.GetProcessedCandles() < p.GetTotalCandles() {
				continue
			}
			last = time.Now()
			if err := r.s.UpdateBacktestProgress(ctx, run.ID, p.GetProcessedCandles(), p.GetTotalCandles()); err != nil {
				return nil, storeErr("store progress", err)
			}
			r.hub.Broadcast("backtest_progress", dto.BacktestProgress{
				RunID: run.ID.String(), ProcessedCandles: p.GetProcessedCandles(), TotalCandles: p.GetTotalCandles(),
			})
		case *enginepb.BacktestUpdate_Equity:
			if _, err := r.s.InsertEquity(ctx, run.ID, v.Equity.GetPoints()); err != nil {
				return nil, storeErr("store equity", err)
			}
		case *enginepb.BacktestUpdate_Fill:
			if err := r.s.InsertBacktestFills(ctx, run.ID, []*enginepb.BacktestFill{v.Fill}); err != nil {
				return nil, storeErr("store fill", err)
			}
		case *enginepb.BacktestUpdate_Result:
			if _, err := store.BacktestMetricsFromProto(v.Result); err != nil {
				return nil, &userErr{msg: "engine returned invalid metrics", err: err}
			}
			metrics = v.Result
		}
	}
}

// buildRequest converts a stored run into the engine request.
func buildRequest(run store.BacktestRun) (*enginepb.RunBacktestRequest, error) {
	kind, err := grpcclient.KindFromString(run.Kind)
	if err != nil {
		return nil, &userErr{msg: "invalid strategy kind", err: err}
	}
	iv, err := grpcclient.IntervalFromString(run.Interval)
	if err != nil {
		return nil, &userErr{msg: "invalid interval", err: err}
	}
	var rl store.RiskLimits
	if err := json.Unmarshal(run.RiskLimits, &rl); err != nil {
		return nil, &userErr{msg: "invalid risk limits", err: err}
	}
	return &enginepb.RunBacktestRequest{
		RunId: run.ID.String(), Kind: kind, Symbol: run.Symbol, Interval: iv, ParamsJson: string(run.Params),
		RiskLimits: grpcclient.RiskLimitsToProto(rl), StartMs: run.StartMs, EndMs: run.EndMs,
		InitialQuote: run.InitialQuote.String(), FeeMakerBps: run.FeeMakerBps.String(),
		FeeTakerBps: run.FeeTakerBps.String(), SlippageBps: run.SlippageBps.String(),
	}, nil
}

// userErr carries a user-safe message for a non-gRPC failure.
type userErr struct {
	msg string
	err error
}

func (e *userErr) Error() string { return fmt.Sprintf("%s: %v", e.msg, e.err) }
func (e *userErr) Unwrap() error { return e.err }

func storeErr(op string, err error) error {
	return &userErr{msg: "internal error storing results", err: fmt.Errorf("%s: %w", op, err)}
}

// errMessage is the user-safe failure text (engine messages are user-safe per C4 rule 9).
func errMessage(err error) string {
	var ue *userErr
	if errors.As(err, &ue) {
		return ue.msg
	}
	if s, ok := status.FromError(err); ok {
		return fmt.Sprintf("engine: %s: %s", s.Code(), s.Message())
	}
	return "backtest failed"
}

func ptr[T any](v T) *T { return &v }
