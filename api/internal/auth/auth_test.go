package auth

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/golang-jwt/jwt/v5"
	"github.com/google/uuid"
)

var secret = []byte("test-secret-test-secret-test-secret!")

func TestHashCheckPassword(t *testing.T) {
	h, err := HashPassword("correct horse")
	if err != nil {
		t.Fatal(err)
	}
	if !strings.HasPrefix(h, "$2a$12$") {
		t.Fatalf("unexpected cost/prefix: %s", h[:7])
	}
	if !CheckPassword(h, "correct horse") {
		t.Fatal("right password rejected")
	}
	if CheckPassword(h, "wrong") || CheckPassword("garbage", "correct horse") {
		t.Fatal("wrong password accepted")
	}
}

func TestTokens(t *testing.T) {
	now := time.Unix(1_700_000_000, 0)
	id := uuid.New()
	tok, exp, err := IssueToken(secret, id, now)
	if err != nil {
		t.Fatal(err)
	}
	if !exp.Equal(now.Add(12 * time.Hour)) {
		t.Fatalf("exp %v", exp)
	}
	none, _ := jwt.NewWithClaims(jwt.SigningMethodNone, jwt.RegisteredClaims{
		Subject: id.String(), ExpiresAt: jwt.NewNumericDate(now.Add(time.Hour)),
	}).SignedString(jwt.UnsafeAllowNoneSignatureType)
	hs512, _ := jwt.NewWithClaims(jwt.SigningMethodHS512, jwt.RegisteredClaims{
		Subject: id.String(), ExpiresAt: jwt.NewNumericDate(now.Add(time.Hour)),
	}).SignedString(secret)
	noExp, _ := jwt.NewWithClaims(jwt.SigningMethodHS256, jwt.RegisteredClaims{Subject: id.String()}).SignedString(secret)
	tests := []struct {
		name   string
		secret []byte
		token  string
		at     time.Time
		ok     bool
	}{
		{"round trip", secret, tok, now.Add(time.Hour), true},
		{"expired", secret, tok, now.Add(13 * time.Hour), false},
		{"wrong secret", []byte("another-secret-another-secret-xx"), tok, now, false},
		{"alg none", secret, none, now, false},
		{"alg hs512", secret, hs512, now, false},
		{"no exp", secret, noExp, now, false},
		{"garbage", secret, "not.a.jwt", now, false},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got, err := VerifyToken(tt.secret, tt.token, tt.at)
			if tt.ok {
				if err != nil || got != id {
					t.Fatalf("got %v %v", got, err)
				}
			} else if err == nil {
				t.Fatal("expected error")
			}
		})
	}
}

func TestMiddleware(t *testing.T) {
	id := uuid.New()
	tok, _, err := IssueToken(secret, id, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	h := Middleware(secret)(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		got, ok := UserID(r.Context())
		if !ok || got != id {
			t.Errorf("user id %v %v", got, ok)
		}
		w.WriteHeader(http.StatusNoContent)
	}))
	tests := []struct {
		name   string
		header string
		code   int
	}{
		{"ok", "Bearer " + tok, http.StatusNoContent},
		{"missing", "", http.StatusUnauthorized},
		{"wrong scheme", "Basic " + tok, http.StatusUnauthorized},
		{"bad token", "Bearer nope", http.StatusUnauthorized},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			req := httptest.NewRequest(http.MethodGet, "/api/x", nil)
			if tt.header != "" {
				req.Header.Set("Authorization", tt.header)
			}
			rec := httptest.NewRecorder()
			h.ServeHTTP(rec, req)
			if rec.Code != tt.code {
				t.Fatalf("code %d", rec.Code)
			}
			if tt.code == http.StatusUnauthorized {
				var body struct {
					Error struct{ Code, Message string } `json:"error"`
				}
				if err := json.Unmarshal(rec.Body.Bytes(), &body); err != nil || body.Error.Code != "unauthorized" || body.Error.Message == "" {
					t.Fatalf("body %q err %v", rec.Body.String(), err)
				}
				if ct := rec.Header().Get("Content-Type"); ct != "application/json" {
					t.Fatalf("content-type %q", ct)
				}
			}
		})
	}
}

func TestUserIDMissing(t *testing.T) {
	if _, ok := UserID(httptest.NewRequest(http.MethodGet, "/", nil).Context()); ok {
		t.Fatal("expected no user id")
	}
}
