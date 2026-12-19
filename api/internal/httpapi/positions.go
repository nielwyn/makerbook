package httpapi

import "net/http"

func (a *api) listPositions(w http.ResponseWriter, r *http.Request) {
	out, err := a.Store.ListPositions(r.Context(), userID(r))
	if err != nil {
		internal(w, a.Log, r, "list positions", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}
