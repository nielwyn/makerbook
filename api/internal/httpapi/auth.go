package httpapi

import (
	"errors"
	"net/http"
	"time"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/store"
)

const badLogin = "invalid email or password"

// dummyHash keeps unknown-user logins as slow as wrong-password ones.
var dummyHash, _ = auth.HashPassword("makerbook-timing-equalizer")

func (a *api) login(w http.ResponseWriter, r *http.Request) {
	var in loginIn
	if err := decode(w, r, &in, false); err != nil {
		badRequest(w, err.Error())
		return
	}
	if in.Email == "" || in.Password == "" {
		badRequest(w, "email and password are required")
		return
	}
	u, err := a.Store.UserByEmail(r.Context(), in.Email)
	if err != nil && !errors.Is(err, store.ErrNotFound) {
		internal(w, a.Log, r, "login", err)
		return
	}
	hash := dummyHash
	if err == nil {
		hash = u.PasswordHash
	}
	if !auth.CheckPassword(hash, in.Password) || err != nil {
		writeError(w, http.StatusUnauthorized, codeUnauthorized, badLogin)
		return
	}
	tok, exp, err := auth.IssueToken(a.Cfg.JWTSecret, u.ID, time.Now())
	if err != nil {
		internal(w, a.Log, r, "issue token", err)
		return
	}
	writeJSON(w, http.StatusOK, loginOut{Token: tok, ExpiresMs: exp.UnixMilli()})
}

// userID returns the authenticated user (always set behind auth.Middleware).
func userID(r *http.Request) uuid.UUID {
	id, _ := auth.UserID(r.Context())
	return id
}

// pathID parses the {id} path value; false after writing 400.
func pathID(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		badRequest(w, "invalid id")
		return uuid.UUID{}, false
	}
	return id, true
}
