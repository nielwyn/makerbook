package grpcclient

import (
	"context"
	"errors"
	"log/slog"
	"sync/atomic"
	"time"

	"github.com/jackc/pgx/v5/pgconn"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

const (
	backoffMin = 250 * time.Millisecond
	backoffMax = 10 * time.Second
)

var badEvents atomic.Uint64

// recorder receives event-consumer metrics; nil (the default) records nothing.
var recorder atomic.Pointer[metrics.Metrics]

// SetMetrics makes the event consumer count persisted events and stream reconnects in m
// (bad events are exported from BadEvents via metrics.SetBadEvents).
func SetMetrics(m *metrics.Metrics) { recorder.Store(m) }

// BadEvents returns how many engine events were skipped because they could not be converted.
func BadEvents() uint64 { return badEvents.Load() }

// backoff is a doubling delay from 250 ms up to 10 s.
type backoff struct{ d time.Duration }

func (b *backoff) reset() { b.d = 0 }

// wait sleeps the next delay; false if ctx ended first.
func (b *backoff) wait(ctx context.Context) bool {
	if b.d == 0 {
		b.d = backoffMin
	} else {
		b.d = min(b.d*2, backoffMax)
	}
	t := time.NewTimer(b.d)
	defer t.Stop()
	select {
	case <-ctx.Done():
		return false
	case <-t.C:
		return true
	}
}

// consumer is the state of RunEventConsumer.
type consumer struct {
	e     Engine
	s     *store.Store
	hub   *ws.Hub
	t     *StatusTracker
	log   *slog.Logger
	run   string
	seq   uint64
	retry backoff
}

// RunEventConsumer streams engine events into the store and broadcasts newly applied ones, until
// ctx ends. It resumes from the newest stored event, reconciles on FAILED_PRECONDITION and
// reconnects with backoff otherwise.
func RunEventConsumer(ctx context.Context, e Engine, s *store.Store, hub *ws.Hub, t *StatusTracker) {
	c := &consumer{e: e, s: s, hub: hub, t: t, log: slog.Default()}
	for {
		run, seq, err := s.ResumePoint(ctx)
		if err == nil {
			c.run, c.seq = run, seq
			break
		}
		c.log.Error("event consumer: resume point", "err", err)
		if !c.retry.wait(ctx) {
			return
		}
	}
	c.retry.reset()
	for first := true; ctx.Err() == nil; first = false {
		if !first {
			recorder.Load().EventStreamReconnect()
		}
		err := c.stream(ctx)
		if ctx.Err() != nil {
			return
		}
		switch status.Code(err) {
		case codes.FailedPrecondition:
			c.log.Warn("event stream lost resume point, reconciling", "run", c.run, "seq", c.seq)
			if !c.reconcile(ctx) && !c.retry.wait(ctx) {
				return
			}
		case codes.Aborted:
			c.log.Info("event stream aborted, resuming", "run", c.run, "seq", c.seq)
		default:
			c.log.Warn("event stream error", "err", err, "run", c.run, "seq", c.seq)
			c.t.disconnected(c.hub)
			if !c.retry.wait(ctx) {
				return
			}
		}
	}
}

// stream runs one StreamEvents call until it fails.
func (c *consumer) stream(ctx context.Context) error {
	sctx, cancel := context.WithCancel(ctx)
	defer cancel()
	st, err := c.e.StreamEvents(sctx, c.run, c.seq)
	if err != nil {
		return err
	}
	for {
		ev, err := st.Recv()
		if err != nil {
			return err
		}
		c.retry.reset()
		if !c.apply(ctx, ev) {
			return ctx.Err()
		}
		c.run, c.seq = ev.GetEngineRunId(), ev.GetSeq()
	}
}

// apply persists one event (retrying DB failures) and broadcasts it if newly applied. Events that
// cannot be converted are logged, counted and skipped. False only if ctx ended.
func (c *consumer) apply(ctx context.Context, ev *enginepb.EngineEvent) bool {
	kind := eventKind(ev)
	if err := validateEvent(ev); err != nil {
		c.skip(ev, kind, err)
		return true
	}
	var b backoff
	for {
		k, data, applied, err := c.s.ApplyEvent(ctx, "", ev)
		if err == nil {
			if applied {
				recorder.Load().EventPersisted(kind)
				c.hub.Broadcast(k, data)
			}
			return true
		}
		if permanentDBError(err) {
			c.skip(ev, kind, err)
			return true
		}
		c.log.Error("apply event failed, retrying", "run", ev.GetEngineRunId(), "seq", ev.GetSeq(), "kind", kind, "err", err)
		if !b.wait(ctx) {
			return false
		}
	}
}

func (c *consumer) skip(ev *enginepb.EngineEvent, kind string, err error) {
	badEvents.Add(1)
	c.log.Error("skipping bad engine event", "run", ev.GetEngineRunId(), "seq", ev.GetSeq(), "kind", kind, "err", err)
}

// permanentDBError: data exceptions (22) and integrity violations (23) never succeed on retry.
func permanentDBError(err error) bool {
	var pg *pgconn.PgError
	return errors.As(err, &pg) && len(pg.Code) == 5 && (pg.Code[:2] == "22" || pg.Code[:2] == "23")
}

// reconcile applies a GetStatus snapshot and moves the resume point to (run, last_seq).
func (c *consumer) reconcile(ctx context.Context) bool {
	cctx, cancel := context.WithTimeout(ctx, statusTimeout)
	st, err := c.e.GetStatus(cctx)
	cancel()
	if err != nil {
		c.log.Warn("reconcile: get status", "err", err)
		c.t.disconnected(c.hub)
		return false
	}
	if err := c.s.Reconcile(ctx, st); err != nil {
		c.log.Error("reconcile: store", "err", err)
		return false
	}
	prev := c.run
	c.run, c.seq = st.GetEngineRunId(), st.GetLastSeq()
	c.t.Set(StatusFromProto(st))
	c.hub.Broadcast("engine_status", c.t.Get())
	c.t.engineRestarted(prev, c.run)
	return true
}
