package httpapi

import (
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"strconv"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/store"
)

const (
	defaultLimit = 100
	maxLimit     = 500
)

// pageParams parses ?limit (default 100, clamped to 500) and the opaque ?cursor ("" = first
// page). The cursor is only checked for shape here; the store rejects a wrong key type.
func pageParams(q url.Values) (int, string, error) {
	limit := defaultLimit
	if v := q.Get("limit"); v != "" {
		n, err := strconv.Atoi(v)
		if err != nil || n < 1 {
			return 0, "", fmt.Errorf("invalid limit %q", v)
		}
		limit = min(n, maxLimit)
	}
	cursor := q.Get("cursor")
	if cursor != "" {
		if _, _, err := store.DecodeCursor(cursor); err != nil {
			return 0, "", err
		}
	}
	return limit, cursor, nil
}

// pageError answers a bad page parameter with 400 bad_request (C7); an invalid cursor gets a
// fixed message so the cursor is never echoed back.
func pageError(w http.ResponseWriter, err error) {
	if errors.Is(err, store.ErrInvalidCursor) {
		invalidCursor(w)
		return
	}
	badRequest(w, err.Error())
}

func optInt64(q url.Values, name string) (*int64, error) {
	v := q.Get(name)
	if v == "" {
		return nil, nil
	}
	n, err := strconv.ParseInt(v, 10, 64)
	if err != nil {
		return nil, fmt.Errorf("invalid %s %q", name, v)
	}
	return &n, nil
}

func optUUID(q url.Values, name string) (*uuid.UUID, error) {
	v := q.Get(name)
	if v == "" {
		return nil, nil
	}
	id, err := uuid.Parse(v)
	if err != nil {
		return nil, fmt.Errorf("invalid %s", name)
	}
	return &id, nil
}

func (a *api) listOrders(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	limit, cursor, err := pageParams(q)
	if err != nil {
		pageError(w, err)
		return
	}
	sid, err := optUUID(q, "strategy_id")
	if err != nil {
		badRequest(w, err.Error())
		return
	}
	st := q.Get("status")
	if st != "" && !orderStatuses[st] {
		badRequest(w, fmt.Sprintf("invalid status %q", st))
		return
	}
	out, next, err := a.Store.ListOrders(r.Context(), userID(r), store.OrderFilter{StrategyID: sid, Status: st, Limit: limit, Cursor: cursor})
	if errors.Is(err, store.ErrInvalidCursor) {
		invalidCursor(w)
		return
	}
	if err != nil {
		internal(w, a.Log, r, "list orders", err)
		return
	}
	writeJSON(w, http.StatusOK, page(out, next))
}

func (a *api) listFills(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	limit, cursor, err := pageParams(q)
	if err != nil {
		pageError(w, err)
		return
	}
	sid, err := optUUID(q, "strategy_id")
	if err != nil {
		badRequest(w, err.Error())
		return
	}
	out, next, err := a.Store.ListFills(r.Context(), userID(r), store.FillFilter{StrategyID: sid, Limit: limit, Cursor: cursor})
	if errors.Is(err, store.ErrInvalidCursor) {
		invalidCursor(w)
		return
	}
	if err != nil {
		internal(w, a.Log, r, "list fills", err)
		return
	}
	writeJSON(w, http.StatusOK, page(out, next))
}
