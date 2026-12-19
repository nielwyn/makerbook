package httpapi

import (
	"context"
	"errors"
	"net/http"

	"github.com/nielwyn/makerbook/api/internal/store"
)

func (a *api) createBacktest(w http.ResponseWriter, r *http.Request) {
	var body backtestIn
	if err := decode(w, r, &body, false); err != nil {
		badRequest(w, err.Error())
		return
	}
	in, err := validateBacktest(body)
	if err != nil {
		badRequest(w, err.Error())
		return
	}
	run, err := a.Store.CreateBacktest(r.Context(), userID(r), in)
	if err != nil {
		internal(w, a.Log, r, "create backtest", err)
		return
	}
	writeJSON(w, http.StatusAccepted, run)
}

func (a *api) listBacktests(w http.ResponseWriter, r *http.Request) {
	limit, cursor, err := pageParams(r.URL.Query())
	if err != nil {
		pageError(w, err)
		return
	}
	out, next, err := a.Store.ListBacktests(r.Context(), userID(r), limit, cursor)
	if errors.Is(err, store.ErrInvalidCursor) {
		invalidCursor(w)
		return
	}
	if err != nil {
		internal(w, a.Log, r, "list backtests", err)
		return
	}
	writeJSON(w, http.StatusOK, page(out, next))
}

// ownedRun loads the user's run from {id}; false after writing the error.
func (a *api) ownedRun(w http.ResponseWriter, r *http.Request) (store.BacktestRun, bool) {
	id, ok := pathID(w, r)
	if !ok {
		return store.BacktestRun{}, false
	}
	run, err := a.Store.GetBacktest(r.Context(), userID(r), id)
	if err != nil {
		storeError(w, a.Log, r, "backtest", "get backtest", err)
		return store.BacktestRun{}, false
	}
	return run, true
}

func (a *api) getBacktest(w http.ResponseWriter, r *http.Request) {
	if run, ok := a.ownedRun(w, r); ok {
		writeJSON(w, http.StatusOK, run)
	}
}

func (a *api) backtestEquity(w http.ResponseWriter, r *http.Request) {
	run, ok := a.ownedRun(w, r)
	if !ok {
		return
	}
	out, err := a.Store.ListEquity(r.Context(), userID(r), run.ID)
	if err != nil {
		internal(w, a.Log, r, "list equity", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}

func (a *api) backtestFills(w http.ResponseWriter, r *http.Request) {
	run, ok := a.ownedRun(w, r)
	if !ok {
		return
	}
	out, err := a.Store.ListBacktestFills(r.Context(), userID(r), run.ID)
	if err != nil {
		internal(w, a.Log, r, "list backtest fills", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}

func (a *api) cancelBacktest(w http.ResponseWriter, r *http.Request) {
	run, ok := a.ownedRun(w, r)
	if !ok {
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), engineCallTimeout)
	defer cancel()
	canceled, err := a.Jobs.Cancel(ctx, run.ID)
	if errors.Is(err, store.ErrNotFound) {
		notFound(w, "backtest")
		return
	}
	if err != nil {
		internal(w, a.Log, r, "cancel backtest", err)
		return
	}
	if !canceled {
		conflict(w, "backtest already finished")
		return
	}
	if run, ok = a.ownedRun(w, r); ok {
		writeJSON(w, http.StatusOK, run)
	}
}
