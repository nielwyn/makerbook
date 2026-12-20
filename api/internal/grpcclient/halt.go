package grpcclient

import (
	"context"
	"log/slog"
	"time"
)

// haltRestoreTimeout bounds the lookup + GetStatus + Halt of one restore.
const haltRestoreTimeout = 5 * time.Second

// HaltRecord reports the last recorded kill-switch action (store.Store implements it).
type HaltRecord interface {
	LastHaltAction(ctx context.Context) (action, reason string, err error)
}

// RestoreHalt re-asserts the kill switch on the engine when the last recorded action is
// "halt" and the engine is not halted (the engine keeps the flag in memory only, so an engine
// restart would otherwise silently resume trading). Returns whether Halt was sent.
func RestoreHalt(ctx context.Context, e Engine, rec HaltRecord, log *slog.Logger) (bool, error) {
	if log == nil {
		log = slog.Default()
	}
	ctx, cancel := context.WithTimeout(ctx, haltRestoreTimeout)
	defer cancel()
	action, reason, err := rec.LastHaltAction(ctx)
	if err != nil {
		log.Error("restore halt: read last halt action", "err", err)
		return false, err
	}
	if action != "halt" {
		return false, nil
	}
	st, err := e.GetStatus(ctx)
	if err != nil {
		log.Error("restore halt: engine status", "err", err)
		return false, err
	}
	if st.GetHalted() {
		return false, nil
	}
	if _, err := e.Halt(ctx, "restored after engine restart: "+reason); err != nil {
		log.Error("restore halt: engine halt failed", "err", err)
		return false, err
	}
	log.Warn("engine was halted before it restarted; halt re-sent", "reason", reason)
	return true, nil
}

// HaltRestoreHook returns a StatusTracker.OnConnect hook running RestoreHalt while ctx lives.
func HaltRestoreHook(ctx context.Context, e Engine, rec HaltRecord, log *slog.Logger) func() {
	return func() {
		if ctx.Err() != nil {
			return
		}
		_, _ = RestoreHalt(ctx, e, rec, log)
	}
}
