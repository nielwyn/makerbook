package httpapi

import (
	"context"
	"net/http"

	"github.com/nielwyn/makerbook/api/internal/grpcclient"
)

const defaultReason = "manual"

func (a *api) health(w http.ResponseWriter, _ *http.Request) {
	venue := a.Cfg.Venue
	if venue == "" {
		venue = "testnet"
	}
	out := healthOut{Status: "ok", Engine: a.Status.Get(), Venue: venue}
	if venue == "mainnet" && !a.Cfg.MainnetCapQuote.IsZero() {
		out.MainnetCapQuote = a.Cfg.MainnetCapQuote.String()
	}
	writeJSON(w, http.StatusOK, out)
}

func (a *api) status(w http.ResponseWriter, _ *http.Request) {
	writeJSON(w, http.StatusOK, a.Status.Get())
}

func (a *api) reason(w http.ResponseWriter, r *http.Request) (string, bool) {
	var in reasonIn
	if err := decode(w, r, &in, true); err != nil {
		badRequest(w, err.Error())
		return "", false
	}
	if len(in.Reason) > 500 {
		badRequest(w, "reason must be at most 500 bytes")
		return "", false
	}
	if in.Reason == "" {
		in.Reason = defaultReason
	}
	return in.Reason, true
}

// halt: kill switch. Engine call first (it must stop trading even if the DB is slow), then audit row.
func (a *api) halt(w http.ResponseWriter, r *http.Request) {
	reason, ok := a.reason(w, r)
	if !ok {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), engineCallTimeout)
	defer cancel()
	resp, err := a.Engine.Halt(ctx, reason)
	if err != nil {
		engineError(w, a.Log, r, "halt", err)
		return
	}
	uid := userID(r)
	if err := a.Store.InsertHaltEvent(r.Context(), "halt", reason, &uid); err != nil {
		a.Log.Error("insert halt event", "err", err, "request_id", requestID(r.Context()))
	}
	a.refreshStatus(r.Context())
	writeJSON(w, http.StatusOK, haltOut{CanceledOrders: resp.GetCanceledOrders(), StoppedStrategies: resp.GetStoppedStrategies()})
}

func (a *api) resume(w http.ResponseWriter, r *http.Request) {
	reason, ok := a.reason(w, r)
	if !ok {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), engineCallTimeout)
	defer cancel()
	if err := a.Engine.Resume(ctx, reason); err != nil {
		engineError(w, a.Log, r, "resume", err)
		return
	}
	uid := userID(r)
	if err := a.Store.InsertHaltEvent(r.Context(), "resume", reason, &uid); err != nil {
		a.Log.Error("insert resume event", "err", err, "request_id", requestID(r.Context()))
	}
	a.refreshStatus(r.Context())
	writeJSON(w, http.StatusOK, a.Status.Get())
}

// refreshStatus re-reads GetStatus so halted flips immediately; broadcasts a change.
func (a *api) refreshStatus(ctx context.Context) {
	ctx, cancel := context.WithTimeout(ctx, engineCallTimeout)
	defer cancel()
	st, err := a.Engine.GetStatus(ctx)
	if err != nil {
		return
	}
	s := grpcclient.StatusFromProto(st)
	if a.Status.Set(s) {
		a.Hub.Broadcast("engine_status", s)
	}
}
