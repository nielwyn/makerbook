package store

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"slices"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// StrategyStatusData is the strategy_status event payload (C2 EventPayload::StrategyStatus).
type StrategyStatusData struct {
	StrategyID uuid.UUID `json:"strategy_id"`
	State      string    `json:"state"`
	Message    *string   `json:"message"`
}

// RiskRejectedData is the risk_rejected event payload.
type RiskRejectedData struct {
	StrategyID uuid.UUID `json:"strategy_id"`
	Signal     Signal    `json:"signal"`
	Reason     string    `json:"reason"`
}

// HaltedData is the halted event payload.
type HaltedData struct {
	Reason         string `json:"reason"`
	CanceledOrders uint32 `json:"canceled_orders"`
}

// ResumedData is the resumed event payload.
type ResumedData struct {
	Reason string `json:"reason"`
}

// decodeEvent converts the oneof into (kind, payload DTO, state-apply func).
func decodeEvent(ev *enginepb.EngineEvent) (string, any, func(context.Context, *db.Queries) error, error) {
	switch e := ev.GetEvent().(type) {
	case *enginepb.EngineEvent_OrderUpdate:
		o, err := OrderFromProto(e.OrderUpdate)
		if err != nil {
			return "", nil, nil, err
		}
		return "order_update", o, func(ctx context.Context, q *db.Queries) error {
			_, err := applyOrder(ctx, q, o)
			return err
		}, nil
	case *enginepb.EngineEvent_Fill:
		f, err := FillFromProto(e.Fill)
		if err != nil {
			return "", nil, nil, err
		}
		return "fill", f, func(ctx context.Context, q *db.Queries) error {
			sid := ptrNullUUID(f.StrategyID)
			if !sid.Valid {
				// C4 §4: a fill of an order no running strategy owns belongs to the order's strategy.
				owner, err := q.GetOrderStrategyID(ctx, f.ClientOrderID)
				if err != nil && !errors.Is(err, pgx.ErrNoRows) {
					return fmt.Errorf("fill owner %s: %w", f.ClientOrderID, err)
				}
				sid = owner
			}
			_, err := q.InsertFill(ctx, db.InsertFillParams{
				ClientOrderID: f.ClientOrderID, FillID: f.FillID, StrategyID: sid, Symbol: f.Symbol,
				Side: f.Side, Price: f.Price, Qty: f.Qty, Fee: f.Fee, FeeAsset: f.FeeAsset, Liquidity: f.Liquidity,
				Mode: f.Mode, Ts: msToTS(f.TsMs),
			})
			if err != nil {
				return fmt.Errorf("insert fill %s/%s: %w", f.ClientOrderID, f.FillID, err)
			}
			return nil
		}, nil
	case *enginepb.EngineEvent_Position:
		p, err := PositionFromProto(e.Position)
		if err != nil {
			return "", nil, nil, err
		}
		return "position", p, func(ctx context.Context, q *db.Queries) error {
			_, err := applyPosition(ctx, q, p)
			return err
		}, nil
	case *enginepb.EngineEvent_StrategyStatus:
		id, err := parseUUID("strategy_status.strategy_id", e.StrategyStatus.GetStrategyId())
		if err != nil {
			return "", nil, nil, err
		}
		state, err := enumReq("strategy_status.state", e.StrategyStatus.GetState())
		if err != nil {
			return "", nil, nil, err
		}
		d := StrategyStatusData{StrategyID: id, State: state, Message: e.StrategyStatus.Message}
		return "strategy_status", d, func(ctx context.Context, q *db.Queries) error {
			_, err := q.SetStrategyState(ctx, db.SetStrategyStateParams{ID: id, State: state, StateMessage: ptrText(d.Message)})
			if err != nil && !errors.Is(err, pgx.ErrNoRows) {
				return fmt.Errorf("set strategy state %s: %w", id, err)
			}
			return nil
		}, nil
	case *enginepb.EngineEvent_Signal:
		sig, err := SignalFromProto(e.Signal)
		if err != nil {
			return "", nil, nil, err
		}
		return "signal", sig, nil, nil
	case *enginepb.EngineEvent_RiskRejected:
		id, err := parseUUID("risk_rejected.strategy_id", e.RiskRejected.GetStrategyId())
		if err != nil {
			return "", nil, nil, err
		}
		sig, err := SignalFromProto(e.RiskRejected.GetSignal())
		if err != nil {
			return "", nil, nil, err
		}
		return "risk_rejected", RiskRejectedData{StrategyID: id, Signal: sig, Reason: e.RiskRejected.GetReason()}, nil, nil
	case *enginepb.EngineEvent_Halted:
		return "halted", HaltedData{Reason: e.Halted.GetReason(), CanceledOrders: e.Halted.GetCanceledOrders()}, nil, nil
	case *enginepb.EngineEvent_Resumed:
		return "resumed", ResumedData{Reason: e.Resumed.GetReason()}, nil, nil
	}
	return "", nil, nil, errors.New("convert event: empty oneof")
}

// ApplyEvent persists one engine event in one transaction (C4 rule 5).
// runID "" falls back to ev.engine_run_id. Returns the C1 kind and the C7 WS data JSON.
// applied=false means (run, seq) was already stored: nothing was changed (replay no-op).
// applied=true with a stale order/position leaves that row as is but still records the event.
func (s *Store) ApplyEvent(ctx context.Context, runID string, ev *enginepb.EngineEvent) (kind string, data json.RawMessage, applied bool, err error) {
	if ev == nil {
		return "", nil, false, errors.New("apply event: nil")
	}
	if runID == "" {
		runID = ev.GetEngineRunId()
	}
	if runID == "" || ev.GetSeq() == 0 {
		return "", nil, false, errors.New("apply event: missing engine_run_id or seq")
	}
	seq, err := u64ToI64("seq", ev.GetSeq())
	if err != nil {
		return "", nil, false, err
	}
	kind, dto, apply, err := decodeEvent(ev)
	if err != nil {
		return "", nil, false, fmt.Errorf("apply event %s/%d: %w", runID, seq, err)
	}
	data, err = json.Marshal(dto)
	if err != nil {
		return "", nil, false, fmt.Errorf("apply event %s/%d: marshal: %w", runID, seq, err)
	}
	err = s.InTx(ctx, func(q *db.Queries) error {
		n, err := q.InsertEngineEvent(ctx, db.InsertEngineEventParams{
			EngineRunID: runID, Seq: seq, Kind: kind, Payload: data, Ts: msToTS(ev.GetTsMs()),
		})
		if err != nil {
			return fmt.Errorf("insert engine event: %w", err)
		}
		if n == 0 {
			return nil
		}
		applied = true
		if apply != nil {
			return apply(ctx, q)
		}
		return nil
	})
	if err != nil {
		return "", nil, false, fmt.Errorf("apply event %s/%d: %w", runID, seq, err)
	}
	return kind, data, applied, nil
}

// EngineRestartedMessage is the state_message Reconcile gives strategies that were starting or
// running when the engine stopped knowing them (an engine restart). It marks them as candidates for
// auto-resume: an owner stop clears the message, an error keeps state=error.
const EngineRestartedMessage = "engine restarted"

// EngineShutdownMessage is the strategy_status message the engine sends with the stopping/stopped
// of each strategy it stops on a graceful shutdown (SIGTERM, e.g. docker restart; must match the
// engine's SHUTDOWN_STOP_MESSAGE). Like EngineRestartedMessage it marks an auto-resume candidate:
// the owner did not stop it.
const EngineShutdownMessage = "engine shutting down"

// IsEngineRestartMark reports whether a stopped strategy's state_message says the engine, not the
// owner, stopped it (EngineRestartedMessage or EngineShutdownMessage).
func IsEngineRestartMark(msg *string) bool {
	return msg != nil && (*msg == EngineRestartedMessage || *msg == EngineShutdownMessage)
}

// engineRestartedWhileStopping is the state_message for strategies that were being stopped when
// the engine restarted: the owner wanted them stopped, so they are never auto-resumed.
const engineRestartedWhileStopping = "engine restarted while stopping"

// Reconcile applies a GetStatus snapshot (C4 rule 4): upsert positions and open orders, sync runtime
// strategy states, stop DB-active strategies the engine does not know. DB-open orders missing from
// the snapshot are only logged.
func (s *Store) Reconcile(ctx context.Context, st *enginepb.GetStatusResponse) error {
	if st == nil {
		return errors.New("reconcile: nil status")
	}
	var missing []string
	err := s.InTx(ctx, func(q *db.Queries) error {
		keep := make([]uuid.UUID, 0, len(st.GetStrategies()))
		seen := map[string]bool{}
		for _, rt := range st.GetStrategies() {
			id, err := parseUUID("strategy_runtime.strategy_id", rt.GetStrategyId())
			if err != nil {
				return err
			}
			if _, err := q.GetStrategyByID(ctx, id); err != nil {
				if errors.Is(err, pgx.ErrNoRows) {
					s.log.Warn("reconcile: engine strategy unknown to db", "strategy_id", id.String())
					continue
				}
				return fmt.Errorf("reconcile strategy %s: %w", id, err)
			}
			keep = append(keep, id)
			if rt.GetPosition() != nil {
				p, err := PositionFromProto(rt.GetPosition())
				if err != nil {
					return err
				}
				if _, err := applyPosition(ctx, q, p); err != nil {
					return err
				}
			}
			for _, po := range rt.GetOpenOrders() {
				o, err := OrderFromProto(po)
				if err != nil {
					return err
				}
				if _, err := applyOrder(ctx, q, o); err != nil {
					return err
				}
				seen[o.ClientOrderID] = true
			}
			if state := EnumString(rt.GetState()); state != "" {
				if _, err := q.SyncStrategyState(ctx, db.SyncStrategyStateParams{ID: id, State: state}); err != nil {
					return fmt.Errorf("reconcile strategy state %s: %w", id, err)
				}
			}
		}
		// Stopping because the engine shut down (its final stopped never arrived): stopped,
		// still marked for auto-resume.
		shutdown := EngineShutdownMessage
		shuttingDown, err := q.ListStrategiesByStateMessage(ctx, db.ListStrategiesByStateMessageParams{State: "stopping", StateMessage: ptrText(&shutdown)})
		if err != nil {
			return fmt.Errorf("reconcile shutdown-stopping strategies: %w", err)
		}
		for _, r := range shuttingDown {
			if slices.Contains(keep, r.ID) {
				continue
			}
			if _, err := q.SetStrategyState(ctx, db.SetStrategyStateParams{ID: r.ID, State: "stopped", StateMessage: ptrText(&shutdown)}); err != nil {
				return fmt.Errorf("reconcile stop shutdown-stopping strategy %s: %w", r.ID, err)
			}
		}
		stopping := engineRestartedWhileStopping
		if _, err := q.StopStoppingStrategiesExcept(ctx, db.StopStoppingStrategiesExceptParams{StateMessage: ptrText(&stopping), Keep: keep}); err != nil {
			return fmt.Errorf("reconcile stop stopping strategies: %w", err)
		}
		msg := EngineRestartedMessage
		if _, err := q.StopActiveStrategiesExcept(ctx, db.StopActiveStrategiesExceptParams{StateMessage: ptrText(&msg), Keep: keep}); err != nil {
			return fmt.Errorf("reconcile stop strategies: %w", err)
		}
		open, err := q.ListOpenOrderIDs(ctx)
		if err != nil {
			return fmt.Errorf("reconcile open orders: %w", err)
		}
		missing = missing[:0]
		for _, id := range open {
			if !seen[id] {
				missing = append(missing, id)
			}
		}
		return nil
	})
	if err != nil {
		return err
	}
	for _, id := range missing {
		s.log.Warn("reconcile: db-open order missing from engine status", "client_order_id", id)
	}
	return nil
}

// ResumePoint returns (engine_run_id, seq) of the newest stored engine event, or ("", 0).
func (s *Store) ResumePoint(ctx context.Context) (runID string, seq uint64, err error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.LastEngineEvent(ctx)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", 0, nil
	}
	if err != nil {
		return "", 0, mapErr("resume point", err)
	}
	return r.EngineRunID, uint64(r.Seq), nil
}

// InsertHaltEvent writes a halt_events audit row. action ∈ {halt, resume}; userID may be nil.
func (s *Store) InsertHaltEvent(ctx context.Context, action, reason string, userID *uuid.UUID) error {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	err := s.q.InsertHaltEvent(ctx, db.InsertHaltEventParams{Action: action, Reason: reason, UserID: ptrNullUUID(userID)})
	return mapErr("insert halt event", err)
}

// LastHaltAction returns the newest halt_events row's action ("halt" | "resume") and reason;
// ("", "", nil) when there is none. The kill switch lives in engine memory, so this is what
// survives an engine restart.
func (s *Store) LastHaltAction(ctx context.Context) (action, reason string, err error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.LatestHaltEvent(ctx)
	if errors.Is(err, pgx.ErrNoRows) {
		return "", "", nil
	}
	if err != nil {
		return "", "", mapErr("last halt action", err)
	}
	return r.Action, r.Reason, nil
}
