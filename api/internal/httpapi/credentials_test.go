package httpapi

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"sort"
	"strings"
	"sync"
	"testing"

	"github.com/prometheus/client_golang/prometheus"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/crypto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

// Obviously fake key material, built at runtime (never a real key).
var (
	fakeKey = strings.Repeat("FAKEKEY", 4)
	fakeSec = strings.Repeat("FAKESEC", 6)
)

// pushRecorder wraps the fake engine client and records SetExchangeCredentials.
type pushRecorder struct {
	*grpcclient.Client
	mu    sync.Mutex
	reqs  []*enginepb.SetExchangeCredentialsRequest
	fails error
}

func (p *pushRecorder) SetExchangeCredentials(_ context.Context, r *enginepb.SetExchangeCredentialsRequest) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.reqs = append(p.reqs, &enginepb.SetExchangeCredentialsRequest{
		Exchange: r.GetExchange(), Testnet: r.GetTestnet(), ApiKey: r.GetApiKey(), ApiSecret: r.GetApiSecret(),
	})
	return p.fails
}

func (p *pushRecorder) calls() []*enginepb.SetExchangeCredentialsRequest {
	p.mu.Lock()
	defer p.mu.Unlock()
	return append([]*enginepb.SetExchangeCredentialsRequest(nil), p.reqs...)
}

func (p *pushRecorder) setFail(err error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.fails = err
}

// newCredEnv is newEnv plus a Box and a recording engine.
func newCredEnv(t *testing.T) (*env, *pushRecorder) {
	t.Helper()
	s := testengine.NewStore(t)
	f := testengine.Start(t)
	c, err := grpcclient.Dial(f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	rec := &pushRecorder{Client: c}
	box, err := crypto.NewBox(base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0x5a}, crypto.KeySize)))
	if err != nil {
		t.Fatal(err)
	}
	logs := &syncBuf{}
	log := slog.New(slog.NewJSONHandler(logs, &slog.HandlerOptions{Level: slog.LevelDebug}))
	cfg := config.Config{
		JWTSecret: []byte("0123456789abcdef0123456789abcdef"), CORSOrigin: "http://localhost:5173", DefaultMode: "paper",
	}
	reg := prometheus.NewRegistry()
	tr := grpcclient.NewStatusTracker()
	h := NewRouter(Deps{
		Store: s, Engine: rec, Hub: ws.NewHub(log), Status: tr, Cfg: cfg, Log: log, Metrics: metrics.New(reg), Box: box,
	})
	srv := httptest.NewServer(h)
	t.Cleanup(srv.Close)
	en := &env{t: t, srv: srv, s: s, f: f, status: tr, logs: logs, reg: reg}
	en.user = testengine.SeedUser(t, s, email, password)
	var out loginOut
	en.do("POST", "/api/auth/login", "", `{"email":"`+email+`","password":"`+password+`"}`, http.StatusOK, &out)
	en.token = out.Token
	return en, rec
}

func credBody(exchange, label, key, sec string) string {
	b, _ := json.Marshal(map[string]string{"exchange": exchange, "label": label, "api_key": key, "api_secret": sec})
	return string(b)
}

func noKeyMaterial(t *testing.T, what, s string) {
	t.Helper()
	if strings.Contains(s, fakeKey) || strings.Contains(s, fakeSec) {
		t.Fatalf("%s contains key material: %s", what, s)
	}
}

func TestCredentialsRoutes(t *testing.T) {
	e, rec := newCredEnv(t)

	e.do("GET", "/api/credentials", "", "", http.StatusUnauthorized, nil)
	e.do("POST", "/api/credentials", "", credBody("binance", "main", fakeKey, fakeSec), http.StatusUnauthorized, nil)

	var empty struct {
		Items []store.Credential `json:"items"`
	}
	if b := e.api("GET", "/api/credentials", "", http.StatusOK, &empty); empty.Items == nil || len(empty.Items) != 0 {
		t.Fatalf("empty list %s", b)
	}

	bad := []struct{ name, body string }{
		{"exchange", credBody("kraken", "main", fakeKey, fakeSec)},
		{"empty label", credBody("binance", "", fakeKey, fakeSec)},
		{"long label", credBody("binance", strings.Repeat("x", 101), fakeKey, fakeSec)},
		{"short key", credBody("binance", "main", "FAKE1234567890A", fakeSec)},
		{"long key", credBody("binance", "main", strings.Repeat("K", 257), fakeSec)},
		{"key symbol", credBody("binance", "main", fakeKey+"-", fakeSec)},
		{"short secret", credBody("binance", "main", fakeKey, "S")},
		{"secret symbol", credBody("binance", "main", fakeKey, fakeSec+" ")},
		{"unknown field", `{"exchange":"binance","label":"m","api_key":"` + fakeKey + `","api_secret":"` + fakeSec + `","testnet":false}`},
		{"malformed", `{"exchange":"binance","api_key":"` + fakeKey + `" "api_secret":"` + fakeSec + `"}`},
		{"empty", ""},
	}
	for _, tt := range bad {
		t.Run(tt.name, func(t *testing.T) {
			b := e.api("POST", "/api/credentials", tt.body, http.StatusBadRequest, nil)
			if errCode(t, b) != codeBadRequest {
				t.Fatalf("body %s", b)
			}
			noKeyMaterial(t, "400 body", b)
		})
	}
	if len(rec.calls()) != 0 {
		t.Fatal("pushed on invalid input")
	}

	// 201: Credential only, then pushed to the engine.
	raw := e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusCreated, nil)
	noKeyMaterial(t, "201 body", raw)
	var fields map[string]any
	if err := json.Unmarshal([]byte(raw), &fields); err != nil {
		t.Fatal(err)
	}
	var keys []string
	for k := range fields {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	if fmt.Sprint(keys) != "[created_ms exchange id label testnet]" {
		t.Fatalf("fields %v", keys)
	}
	var c store.Credential
	if err := json.Unmarshal([]byte(raw), &c); err != nil {
		t.Fatal(err)
	}
	if c.Exchange != "binance" || c.Label != "main" || !c.Testnet || c.CreatedMs == 0 {
		t.Fatalf("credential %s", raw)
	}
	calls := rec.calls()
	if len(calls) != 1 || calls[0].GetExchange() != "binance" || !calls[0].GetTestnet() ||
		calls[0].GetApiKey() != fakeKey || calls[0].GetApiSecret() != fakeSec {
		t.Fatalf("push calls %d", len(calls))
	}

	// 409 on duplicate label.
	b := e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusConflict, nil)
	if errCode(t, b) != codeConflict {
		t.Fatalf("409 body %s", b)
	}
	noKeyMaterial(t, "409 body", b)

	// Push failure is logged and not fatal.
	rec.setFail(status.Error(codes.Unavailable, "engine down"))
	var c2 store.Credential
	e.api("POST", "/api/credentials", credBody("binance", "backup", fakeKey+"2", fakeSec+"2"), http.StatusCreated, &c2)
	if len(rec.calls()) != 2 { // the duplicate never pushed
		t.Fatalf("push calls %d", len(rec.calls()))
	}

	var list struct {
		Items []store.Credential `json:"items"`
	}
	raw = e.api("GET", "/api/credentials", "", http.StatusOK, &list)
	noKeyMaterial(t, "list body", raw)
	if len(list.Items) != 2 || list.Items[0].ID != c2.ID || list.Items[1].ID != c.ID {
		t.Fatalf("list %s", raw)
	}

	e.api("DELETE", "/api/credentials/not-a-uuid", "", http.StatusBadRequest, nil)
	e.api("DELETE", "/api/credentials/00000000-0000-0000-0000-000000000001", "", http.StatusNotFound, nil)
	e.do("DELETE", "/api/credentials/"+c.ID.String(), "", "", http.StatusUnauthorized, nil)
	e.api("DELETE", "/api/credentials/"+c.ID.String(), "", http.StatusNoContent, nil)
	e.api("DELETE", "/api/credentials/"+c.ID.String(), "", http.StatusNotFound, nil)
	e.api("GET", "/api/credentials", "", http.StatusOK, &list)
	if len(list.Items) != 1 || list.Items[0].ID != c2.ID {
		t.Fatalf("after delete %+v", list.Items)
	}

	logs := e.logs.String()
	noKeyMaterial(t, "logs", logs)
	if !strings.Contains(logs, "push exchange credentials failed") || !strings.Contains(logs, "pushed exchange credentials to engine") {
		t.Fatalf("push results not logged: %s", logs)
	}
	if !strings.Contains(logs, `"route":"POST /api/credentials"`) {
		t.Fatalf("access log missing: %s", logs)
	}
}

func TestCredentialsWithoutBox(t *testing.T) {
	e := newEnv(t) // no Box configured
	b := e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusInternalServerError, nil)
	noKeyMaterial(t, "500 body", b)
	noKeyMaterial(t, "logs", e.logs.String())
}

func TestValidateCredential(t *testing.T) {
	ok := credentialIn{Exchange: "binance", Label: "ü-label", APIKey: fakeKey, APISecret: fakeSec}
	if err := validateCredential(ok); err != nil {
		t.Fatal(err)
	}
	if err := validateCredential(credentialIn{Exchange: "binance", Label: strings.Repeat("ü", 100), APIKey: fakeKey, APISecret: fakeSec}); err != nil {
		t.Fatalf("100 runes rejected: %v", err)
	}
	for _, s := range []string{fmt.Sprint(ok), fmt.Sprintf("%#v", ok), fmt.Sprintf("%+v", ok)} {
		noKeyMaterial(t, "printed credentialIn", s)
	}
	bad := ok
	bad.APIKey = fakeKey + "!"
	if err := validateCredential(bad); err == nil || strings.Contains(err.Error(), fakeKey) {
		t.Fatalf("err %v", err)
	}
}
