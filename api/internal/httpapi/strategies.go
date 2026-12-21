package httpapi

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"time"

	"github.com/google/uuid"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/store"
)

// engineCallTimeout bounds control calls to the engine.
const engineCallTimeout = 5 * time.Second

// startCallTimeout bounds StartStrategy. A live start after an engine restart builds the testnet
// venue, subscribes the user stream and reconciles 24 h of orders/fills over signed REST calls:
// ~5 s measured on testnet, so the 5 s control deadline canceled it mid-launch.
const startCallTimeout = 30 * time.Second

func (a *api) listStrategies(w http.ResponseWriter, r *http.Request) {
	out, err := a.Store.ListStrategies(r.Context(), userID(r))
	if err != nil {
		internal(w, a.Log, r, "list strategies", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}

func (a *api) decodeStrategy(w http.ResponseWriter, r *http.Request) (store.StrategyIn, bool) {
	var body strategyIn
	if err := decode(w, r, &body, false); err != nil {
		badRequest(w, err.Error())
		return store.StrategyIn{}, false
	}
	in, err := validateStrategy(body, a.Cfg.DefaultMode)
	if err != nil {
		badRequest(w, err.Error())
		return store.StrategyIn{}, false
	}
	if a.Cfg.IsMainnet() {
		if err := validateMainnet(in.Kind, in.Symbol, in.Mode, in.InitialQuoteBalance, a.mainnetCap()); err != nil {
			badRequest(w, err.Error())
			return store.StrategyIn{}, false
		}
	}
	return in, true
}

func (a *api) createStrategy(w http.ResponseWriter, r *http.Request) {
	in, ok := a.decodeStrategy(w, r)
	if !ok {
		return
	}
	st, err := a.Store.CreateStrategy(r.Context(), userID(r), in)
	if errors.Is(err, store.ErrConflict) {
		conflict(w, "a strategy with this name already exists")
		return
	}
	if err != nil {
		internal(w, a.Log, r, "create strategy", err)
		return
	}
	writeJSON(w, http.StatusCreated, st)
}

func (a *api) getStrategy(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	st, err := a.Store.GetStrategy(r.Context(), userID(r), id)
	if err != nil {
		storeError(w, a.Log, r, "strategy", "get strategy", err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}

func (a *api) updateStrategy(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	in, ok := a.decodeStrategy(w, r)
	if !ok {
		return
	}
	st, err := a.Store.UpdateStrategy(r.Context(), userID(r), id, in)
	if errors.Is(err, store.ErrConflict) {
		conflict(w, "strategy must be stopped and its name unique")
		return
	}
	if err != nil {
		storeError(w, a.Log, r, "strategy", "update strategy", err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}

func (a *api) deleteStrategy(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	err := a.Store.DeleteStrategy(r.Context(), userID(r), id)
	if errors.Is(err, store.ErrConflict) {
		conflict(w, "strategy must be stopped")
		return
	}
	if err != nil {
		storeError(w, a.Log, r, "strategy", "delete strategy", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// startRequest builds StartStrategy from the stored definition and its DB-restored state.
func (a *api) startRequest(ctx context.Context, st store.Strategy) (*enginepb.StartStrategyRequest, error) {
	kind, err := grpcclient.KindFromString(st.Kind)
	if err != nil {
		return nil, err
	}
	iv, err := grpcclient.IntervalFromString(st.Interval)
	if err != nil {
		return nil, err
	}
	mode, err := grpcclient.ModeFromString(st.Mode)
	if err != nil {
		return nil, err
	}
	var rl store.RiskLimits
	if err := json.Unmarshal(st.RiskLimits, &rl); err != nil {
		return nil, err
	}
	qb, err := a.Store.QuoteBalance(ctx, st.ID)
	if err != nil {
		return nil, err
	}
	req := &enginepb.StartStrategyRequest{
		StrategyId: st.ID.String(), Kind: kind, Symbol: st.Symbol, Interval: iv, Mode: mode,
		ParamsJson: string(st.Params), RiskLimits: grpcclient.RiskLimitsToProto(rl), InitialQuoteBalance: qb.String(),
	}
	// Restart-safe risk state from the DB (approved 2026-12-20).
	seed, err := a.Store.RiskSeed(ctx, st.ID, time.Now().UnixMilli())
	if err != nil {
		return nil, err
	}
	dayStart, peak := seed.DayStartEquity.String(), seed.PeakEquity.String()
	req.DayStartEquity, req.PeakEquity = &dayStart, &peak
	pos, err := a.Store.GetPosition(ctx, st.ID, st.Symbol)
	switch {
	case err == nil:
		req.InitialPosition = grpcclient.PositionToProto(pos)
	case !errors.Is(err, store.ErrNotFound):
		return nil, err
	}
	if mode == enginepb.Mode_MODE_LIVE {
		// F1 + C4 §4: the engine owns these again after a restart (ignored in paper).
		ids, err := a.Store.OwnedClientOrderIDs(ctx, st.ID)
		if err != nil {
			return nil, err
		}
		req.OwnedClientOrderIds = ids
	}
	return req, nil
}

// startRefusal is a start gate refusing a start: 400 when badRequest, else 409.
type startRefusal struct {
	badRequest bool
	msg        string
}

func (e *startRefusal) Error() string { return e.msg }

// checkStart runs the API start gates shared by POST /strategies/{id}/start and auto-resume:
// state stopped|error, engine not halted, and on mainnet the live kind/symbol/cap and
// one-live-strategy rules. A refusal is a *startRefusal; other errors are store failures.
func (a *api) checkStart(ctx context.Context, st store.Strategy) error {
	if st.State != "stopped" && st.State != "error" {
		return &startRefusal{msg: "strategy is " + st.State}
	}
	if a.Status.Get().Halted {
		return &startRefusal{msg: "engine is halted"}
	}
	if a.Cfg.IsMainnet() && st.Mode == "live" {
		if err := validateMainnet(st.Kind, st.Symbol, st.Mode, st.InitialQuoteBalance, a.mainnetCap()); err != nil {
			return &startRefusal{badRequest: true, msg: err.Error()}
		}
		busy, err := a.liveStrategyActive(ctx, st.UserID, st.ID)
		if err != nil {
			return err
		}
		if busy {
			return &startRefusal{msg: "mainnet (real money): another live strategy is already running (only one allowed)"}
		}
	}
	return nil
}

func (a *api) startStrategy(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	st, err := a.Store.GetStrategy(r.Context(), userID(r), id)
	if err != nil {
		storeError(w, a.Log, r, "strategy", "get strategy", err)
		return
	}
	if err := a.checkStart(r.Context(), st); err != nil {
		var ref *startRefusal
		switch {
		case !errors.As(err, &ref):
			internal(w, a.Log, r, "list strategies", err)
		case ref.badRequest:
			badRequest(w, ref.msg)
		default:
			conflict(w, ref.msg)
		}
		return
	}
	req, err := a.startRequest(r.Context(), st)
	if err != nil {
		internal(w, a.Log, r, "build start request", err)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), startCallTimeout)
	defer cancel()
	resp, err := a.Engine.StartStrategy(ctx, req)
	if err != nil {
		engineError(w, a.Log, r, "start strategy", err)
		return
	}
	a.setState(w, r, id, resp.GetState())
}

func (a *api) stopStrategy(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	var in stopIn
	if err := decode(w, r, &in, true); err != nil {
		badRequest(w, err.Error())
		return
	}
	if _, err := a.Store.GetStrategy(r.Context(), userID(r), id); err != nil {
		storeError(w, a.Log, r, "strategy", "get strategy", err)
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), engineCallTimeout)
	defer cancel()
	resp, err := a.Engine.StopStrategy(ctx, &enginepb.StopStrategyRequest{StrategyId: id.String(), CancelOpenOrders: in.CancelOpenOrders})
	if status.Code(err) == codes.NotFound {
		// The engine does not run it (e.g. engine restarted): the DB row is simply stopped.
		a.setState(w, r, id, enginepb.StrategyState_STRATEGY_STATE_STOPPED)
		return
	}
	if err != nil {
		engineError(w, a.Log, r, "stop strategy", err)
		return
	}
	a.setState(w, r, id, resp.GetState())
}

// setState stores the engine-reported state and writes the strategy.
func (a *api) setState(w http.ResponseWriter, r *http.Request, id uuid.UUID, s enginepb.StrategyState) {
	state := store.EnumString(s)
	if state == "" {
		internal(w, a.Log, r, "engine state", errors.New("engine returned unspecified strategy state"))
		return
	}
	st, err := a.Store.SetStrategyState(r.Context(), id, state, nil)
	if err != nil {
		storeError(w, a.Log, r, "strategy", "set strategy state", err)
		return
	}
	writeJSON(w, http.StatusOK, st)
}
