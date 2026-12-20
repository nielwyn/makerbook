package httpapi

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"unicode/utf8"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/store"
)

const (
	credLabelMax = 100
	credKeyMin   = 16
	credKeyMax   = 256
)

// credentialIn is the C7 CredentialIn body. SECRET-BEARING: never logged, never echoed in errors.
type credentialIn struct {
	Exchange  string `json:"exchange"`
	Label     string `json:"label"`
	APIKey    string `json:"api_key"`
	APISecret string `json:"api_secret"`
}

// String redacts the key material.
func (c credentialIn) String() string {
	return fmt.Sprintf("credentialIn{Exchange:%q Label:%q APIKey:*** APISecret:***}", c.Exchange, c.Label)
}

// GoString redacts for %#v.
func (c credentialIn) GoString() string { return c.String() }

// keyChars reports whether s is 16..256 ASCII letters/digits. Messages never include s.
func keyChars(name, s string) error {
	if len(s) < credKeyMin || len(s) > credKeyMax {
		return fmt.Errorf("%s must be %d..%d characters", name, credKeyMin, credKeyMax)
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if (c < 'A' || c > 'Z') && (c < 'a' || c > 'z') && (c < '0' || c > '9') {
			return fmt.Errorf("%s must contain only A-Z, a-z and 0-9", name)
		}
	}
	return nil
}

func validateCredential(in credentialIn) error {
	if in.Exchange != "binance" {
		return errors.New(`exchange must be "binance"`)
	}
	if n := utf8.RuneCountInString(in.Label); n < 1 || n > credLabelMax || !utf8.ValidString(in.Label) {
		return fmt.Errorf("label must be 1..%d characters", credLabelMax)
	}
	if err := keyChars("api_key", in.APIKey); err != nil {
		return err
	}
	return keyChars("api_secret", in.APISecret)
}

func (a *api) listCredentials(w http.ResponseWriter, r *http.Request) {
	out, err := a.Store.ListCredentials(r.Context(), userID(r))
	if err != nil {
		internal(w, a.Log, r, "list credentials", err)
		return
	}
	writeJSON(w, http.StatusOK, items(out))
}

// createCredential stores a testnet credential (key and secret sealed separately with AES-256-GCM,
// aad = credential id), then pushes the user's newest credential to the engine. A failed push is
// logged and does not fail the request: the API pushes again on every engine (re)connect. The body
// is never logged and the response never contains key material.
func (a *api) createCredential(w http.ResponseWriter, r *http.Request) {
	if a.Box == nil {
		internal(w, a.Log, r, "create credential", errors.New("no key encryption box configured"))
		return
	}
	var body credentialIn
	if err := decode(w, r, &body, false); err != nil {
		// decode errors may quote body bytes; never echo them for this route.
		badRequest(w, "invalid JSON body")
		return
	}
	if err := validateCredential(body); err != nil {
		badRequest(w, err.Error())
		return
	}
	id := uuid.New()
	key, sec := []byte(body.APIKey), []byte(body.APISecret)
	body.APIKey, body.APISecret = "", ""
	keyEnc, err := a.Box.Seal(key, id[:])
	clear(key)
	if err != nil {
		clear(sec)
		internal(w, a.Log, r, "create credential", err)
		return
	}
	secEnc, err := a.Box.Seal(sec, id[:])
	clear(sec)
	if err != nil {
		internal(w, a.Log, r, "create credential", err)
		return
	}
	uid := userID(r)
	c, err := a.Store.InsertCredential(r.Context(), store.CredentialCreate{
		ID: id, UserID: uid, Exchange: body.Exchange, Label: body.Label, APIKeyEnc: keyEnc, APISecretEnc: secEnc,
	})
	if errors.Is(err, store.ErrConflict) {
		conflict(w, "a credential with this label already exists")
		return
	}
	if err != nil {
		internal(w, a.Log, r, "create credential", err)
		return
	}
	if a.Cfg.IsMainnet() {
		// Mainnet: the engine must accept the key (permission check) or it is not kept.
		if a.Pusher == nil {
			_ = a.Store.DeleteCredential(context.WithoutCancel(r.Context()), uid, id)
			internal(w, a.Log, r, "create credential", errors.New("no credential pusher"))
			return
		}
		if !a.pushMainnetCredential(w, r, uid, id) {
			return
		}
	} else if a.Pusher != nil {
		// Detached from the request so a client disconnect does not abort the push (3 s deadline).
		_ = a.Pusher.Push(context.WithoutCancel(r.Context()), uid)
	}
	writeJSON(w, http.StatusCreated, c)
}

// deleteCredential removes the row → 204. The engine keeps the keys it already holds until it
// restarts or receives the next push (another credential added, or an engine reconnect while one
// remains).
func (a *api) deleteCredential(w http.ResponseWriter, r *http.Request) {
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	if err := a.Store.DeleteCredential(r.Context(), userID(r), id); err != nil {
		storeError(w, a.Log, r, "credential", "delete credential", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}
