package store

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"sort"

	"github.com/google/uuid"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// Strategy mirrors the C7 Strategy DTO.
type Strategy struct {
	ID                  uuid.UUID       `json:"id"`
	UserID              uuid.UUID       `json:"-"`
	Name                string          `json:"name"`
	Kind                string          `json:"kind"`
	Symbol              string          `json:"symbol"`
	Interval            string          `json:"interval"`
	Mode                string          `json:"mode"`
	Params              json.RawMessage `json:"params"`
	RiskLimits          json.RawMessage `json:"risk_limits"`
	InitialQuoteBalance decimal.Decimal `json:"initial_quote_balance"`
	State               string          `json:"state"`
	StateMessage        *string         `json:"state_message"`
	CreatedMs           int64           `json:"created_ms"`
	UpdatedMs           int64           `json:"updated_ms"`
}

// StrategyIn mirrors the C7 StrategyIn DTO. Validation of params/risk_limits is the caller's job.
type StrategyIn struct {
	Name                string          `json:"name"`
	Kind                string          `json:"kind"`
	Symbol              string          `json:"symbol"`
	Interval            string          `json:"interval"`
	Mode                string          `json:"mode"`
	Params              json.RawMessage `json:"params"`
	RiskLimits          json.RawMessage `json:"risk_limits"`
	InitialQuoteBalance decimal.Decimal `json:"initial_quote_balance"`
}

func strategyFromDB(r db.Strategy) Strategy {
	return Strategy{
		ID: r.ID, UserID: r.UserID, Name: r.Name, Kind: r.Kind, Symbol: r.Symbol, Interval: r.Interval, Mode: r.Mode,
		Params: json.RawMessage(r.Params), RiskLimits: json.RawMessage(r.RiskLimits),
		InitialQuoteBalance: r.InitialQuoteBalance, State: r.State, StateMessage: textPtr(r.StateMessage),
		CreatedMs: tsToMs(r.CreatedAt), UpdatedMs: tsToMs(r.UpdatedAt),
	}
}

func jsonOr(raw json.RawMessage, def string) []byte {
	if len(raw) == 0 {
		return []byte(def)
	}
	return raw
}

// ListStrategies returns the user's strategies, oldest first.
func (s *Store) ListStrategies(ctx context.Context, userID uuid.UUID) ([]Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListStrategies(ctx, userID)
	if err != nil {
		return nil, mapErr("list strategies", err)
	}
	items := make([]Strategy, 0, len(rows))
	for _, r := range rows {
		items = append(items, strategyFromDB(r))
	}
	return items, nil
}

// GetStrategy returns one of the user's strategies (ErrNotFound otherwise).
func (s *Store) GetStrategy(ctx context.Context, userID, id uuid.UUID) (Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetStrategy(ctx, db.GetStrategyParams{ID: id, UserID: userID})
	if err != nil {
		return Strategy{}, mapErr("get strategy", err)
	}
	return strategyFromDB(r), nil
}

// GetStrategyByID returns a strategy regardless of owner (engine-side flows).
func (s *Store) GetStrategyByID(ctx context.Context, id uuid.UUID) (Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetStrategyByID(ctx, id)
	if err != nil {
		return Strategy{}, mapErr("get strategy", err)
	}
	return strategyFromDB(r), nil
}

// CreateStrategy inserts a stopped strategy. Duplicate name for the user → ErrConflict.
func (s *Store) CreateStrategy(ctx context.Context, userID uuid.UUID, in StrategyIn) (Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	mode := in.Mode
	if mode == "" {
		mode = "paper"
	}
	r, err := s.q.CreateStrategy(ctx, db.CreateStrategyParams{
		UserID: userID, Name: in.Name, Kind: in.Kind, Symbol: in.Symbol, Interval: in.Interval, Mode: mode,
		Params: jsonOr(in.Params, "{}"), RiskLimits: jsonOr(in.RiskLimits, "null"), InitialQuoteBalance: in.InitialQuoteBalance,
	})
	if err != nil {
		return Strategy{}, mapErr("create strategy", err)
	}
	return strategyFromDB(r), nil
}

// UpdateStrategy replaces a stopped strategy's definition.
// Missing → ErrNotFound; not stopped or duplicate name → ErrConflict.
func (s *Store) UpdateStrategy(ctx context.Context, userID, id uuid.UUID, in StrategyIn) (Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	mode := in.Mode
	if mode == "" {
		mode = "paper"
	}
	r, err := s.q.UpdateStrategy(ctx, db.UpdateStrategyParams{
		ID: id, UserID: userID, Name: in.Name, Kind: in.Kind, Symbol: in.Symbol, Interval: in.Interval, Mode: mode,
		Params: jsonOr(in.Params, "{}"), RiskLimits: jsonOr(in.RiskLimits, "null"), InitialQuoteBalance: in.InitialQuoteBalance,
	})
	if err != nil {
		err = mapErr("update strategy", err)
		if errors.Is(err, ErrNotFound) {
			return Strategy{}, s.notStoppedOrMissing(ctx, userID, id)
		}
		return Strategy{}, err
	}
	return strategyFromDB(r), nil
}

// DeleteStrategy deletes a stopped strategy. Missing → ErrNotFound; not stopped → ErrConflict.
func (s *Store) DeleteStrategy(ctx context.Context, userID, id uuid.UUID) error {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.DeleteStrategy(ctx, db.DeleteStrategyParams{ID: id, UserID: userID})
	if err != nil {
		return mapErr("delete strategy", err)
	}
	if n == 0 {
		return s.notStoppedOrMissing(ctx, userID, id)
	}
	return nil
}

func (s *Store) notStoppedOrMissing(ctx context.Context, userID, id uuid.UUID) error {
	if _, err := s.q.GetStrategy(ctx, db.GetStrategyParams{ID: id, UserID: userID}); err != nil {
		return mapErr("get strategy", err)
	}
	return fmt.Errorf("strategy %s not stopped: %w", id, ErrConflict)
}

// SetStrategyState sets state and state_message (nil clears it). Missing → ErrNotFound.
func (s *Store) SetStrategyState(ctx context.Context, id uuid.UUID, state string, message *string) (Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.SetStrategyState(ctx, db.SetStrategyStateParams{ID: id, State: state, StateMessage: ptrText(message)})
	if err != nil {
		return Strategy{}, mapErr("set strategy state", err)
	}
	return strategyFromDB(r), nil
}

// Market is one (symbol, interval) pair.
type Market struct {
	Symbol   string
	Interval string
}

// ListActiveMarkets returns the distinct (symbol, interval) pairs of strategies that are starting,
// running or stopping, across all users (market-stream refcounts).
func (s *Store) ListActiveMarkets(ctx context.Context) ([]Market, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListActiveMarkets(ctx)
	if err != nil {
		return nil, mapErr("list active markets", err)
	}
	out := make([]Market, 0, len(rows))
	for _, r := range rows {
		out = append(out, Market{Symbol: r.Symbol, Interval: r.Interval})
	}
	return out, nil
}

// ListEngineRestartStopped returns every strategy (all users) the engine, not the owner, stopped
// while it was starting or running: Reconcile after an engine restart (state_message
// EngineRestartedMessage) or the engine's graceful shutdown (EngineShutdownMessage). State
// stopped, oldest first.
func (s *Store) ListEngineRestartStopped(ctx context.Context) ([]Strategy, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	var out []Strategy
	for _, msg := range []string{EngineRestartedMessage, EngineShutdownMessage} {
		rows, err := s.q.ListStrategiesByStateMessage(ctx, db.ListStrategiesByStateMessageParams{State: "stopped", StateMessage: ptrText(&msg)})
		if err != nil {
			return nil, mapErr("list engine-restart stopped strategies", err)
		}
		for _, r := range rows {
			out = append(out, strategyFromDB(r))
		}
	}
	sort.SliceStable(out, func(i, j int) bool {
		if out[i].CreatedMs != out[j].CreatedMs {
			return out[i].CreatedMs < out[j].CreatedMs
		}
		return out[i].ID.String() < out[j].ID.String()
	})
	return out, nil
}

// ReplaceStrategyMessage sets state_message to newMessage only while the strategy is still in
// state with state_message oldMessage (so a concurrent owner action is never overwritten).
// Reports whether the row changed.
func (s *Store) ReplaceStrategyMessage(ctx context.Context, id uuid.UUID, state, oldMessage, newMessage string) (bool, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.ReplaceStrategyMessage(ctx, db.ReplaceStrategyMessageParams{
		ID: id, State: state, OldMessage: ptrText(&oldMessage), NewMessage: ptrText(&newMessage),
	})
	if err != nil {
		return false, mapErr("replace strategy message", err)
	}
	return n > 0, nil
}
