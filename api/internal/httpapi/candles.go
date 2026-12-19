package httpapi

import (
	"fmt"
	"net/http"
)

// maxCandles is the C7 cap of GET /api/candles.
const maxCandles = 1000

// listCandles: ?symbol&interval&start_ms&end_ms (all required), oldest first, at most 1000.
func (a *api) listCandles(w http.ResponseWriter, r *http.Request) {
	q := r.URL.Query()
	symbol, interval := q.Get("symbol"), q.Get("interval")
	if !validSymbol(symbol) {
		badRequest(w, fmt.Sprintf("invalid symbol %q", symbol))
		return
	}
	if !c1Intervals[interval] {
		badRequest(w, fmt.Sprintf("invalid interval %q", interval))
		return
	}
	start, err := optInt64(q, "start_ms")
	if err != nil {
		badRequest(w, err.Error())
		return
	}
	end, err := optInt64(q, "end_ms")
	if err != nil {
		badRequest(w, err.Error())
		return
	}
	if start == nil || end == nil || *start >= *end {
		badRequest(w, "start_ms and end_ms are required, start_ms < end_ms")
		return
	}
	out, err := a.Store.ListCandles(r.Context(), symbol, interval, *start, *end, maxCandles)
	if err != nil {
		internal(w, a.Log, r, "list candles", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}
