package httpapi

import (
	"net/http"
	"strings"
	"time"

	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/store"
)

// Key check states in the lab health strip.
const (
	keyCheckNotApplicable = "not_applicable" // testnet: no permission endpoint, no check
	keyCheckNoKey         = "no_key"         // mainnet, no stored credential
	keyCheckFailed        = "failed"         // the engine reported a failed check
	keyCheckOK            = "ok"             // mainnet key stored, no failure reported
)

// keyCheckHaltPrefix starts the engine's halt reason when the hourly mainnet key check fails.
const keyCheckHaltPrefix = "mainnet key check failed"

type keyCheckOut struct {
	Status  string  `json:"status"`
	Message *string `json:"message"`
}

type labHealthOut struct {
	Engine dto.EngineStatus `json:"engine"`
	Venue  string           `json:"venue"`
	// LatestCandleMs: newest stored close over the strategies' symbols (nil: none).
	LatestCandleMs *int64      `json:"latest_candle_ms"`
	KeyCheck       keyCheckOut `json:"key_check"`
}

type labSummaryOut struct {
	GeneratedMs int64               `json:"generated_ms"`
	Health      labHealthOut        `json:"health"`
	Items       []store.LabStrategy `json:"items"`
}

// labSummary: GET /api/lab/summary — forward-test results of every strategy vs buy-and-hold,
// plus a health strip (engine, venue, data age, key check). Read-only.
func (a *api) labSummary(w http.ResponseWriter, r *http.Request) {
	uid := userID(r)
	now := time.Now().UnixMilli()
	var live map[string]store.Mark
	if a.Markets != nil {
		live = a.Markets.LiveMarks()
	}
	items, err := a.Store.LabSummary(r.Context(), uid, now, live)
	if err != nil {
		internal(w, a.Log, r, "lab summary", err)
		return
	}
	venue := a.Cfg.Venue
	if venue == "" {
		venue = "testnet"
	}
	st := a.Status.Get()
	h := labHealthOut{Engine: st, Venue: venue, KeyCheck: keyCheckOut{Status: keyCheckNotApplicable}}
	for _, it := range items {
		if it.MarkMs != nil && (h.LatestCandleMs == nil || *it.MarkMs > *h.LatestCandleMs) {
			v := *it.MarkMs
			h.LatestCandleMs = &v
		}
	}
	if venue == "mainnet" {
		kc, err := a.keyCheck(r, st.Halted, items)
		if err != nil {
			internal(w, a.Log, r, "lab key check", err)
			return
		}
		h.KeyCheck = kc
	}
	writeJSON(w, http.StatusOK, labSummaryOut{GeneratedMs: now, Health: h, Items: items})
}

// keyCheck derives the mainnet key state from what the API can see: a stored credential, the
// engine's halt reason (the hourly check halts on failure) and live strategies' messages.
func (a *api) keyCheck(r *http.Request, halted bool, items []store.LabStrategy) (keyCheckOut, error) {
	creds, err := a.Store.ListCredentials(r.Context(), userID(r))
	if err != nil {
		return keyCheckOut{}, err
	}
	if len(creds) == 0 {
		return keyCheckOut{Status: keyCheckNoKey}, nil
	}
	if halted {
		reason, _, ok, err := a.Store.LatestEngineHalt(r.Context())
		if err != nil {
			return keyCheckOut{}, err
		}
		if ok && strings.HasPrefix(reason, keyCheckHaltPrefix) {
			return keyCheckOut{Status: keyCheckFailed, Message: &reason}, nil
		}
	}
	for _, it := range items {
		if it.Mode == "live" && it.StateMessage != nil && strings.Contains(*it.StateMessage, "API key not verified") {
			m := *it.StateMessage
			return keyCheckOut{Status: keyCheckFailed, Message: &m}, nil
		}
	}
	return keyCheckOut{Status: keyCheckOK}, nil
}
