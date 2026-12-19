package grpcclient

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"log/slog"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/google/uuid"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/crypto"
	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
)

// Obviously fake key material, built at runtime (never a real key).
var (
	fakeAPIKey    = strings.Repeat("FAKEKEY", 4)
	fakeAPISecret = strings.Repeat("FAKESEC", 6)
)

// lockedBuf is a goroutine-safe log sink.
type lockedBuf struct {
	mu sync.Mutex
	b  bytes.Buffer
}

func (l *lockedBuf) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.Write(p)
}

func (l *lockedBuf) String() string {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.b.String()
}

func newBox(t *testing.T, fill byte) *crypto.Box {
	t.Helper()
	b, err := crypto.NewBox(base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{fill}, crypto.KeySize)))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

// storeCredential seals and inserts a credential the way the HTTP handler does.
func storeCredential(t *testing.T, s *store.Store, box *crypto.Box, user uuid.UUID, label, key, sec string) uuid.UUID {
	t.Helper()
	id := uuid.New()
	ke, err := box.Seal([]byte(key), id[:])
	if err != nil {
		t.Fatal(err)
	}
	se, err := box.Seal([]byte(sec), id[:])
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.InsertCredential(context.Background(), store.CredentialCreate{
		ID: id, UserID: user, Exchange: "binance", Label: label, APIKeyEnc: ke, APISecretEnc: se,
	}); err != nil {
		t.Fatal(err)
	}
	return id
}

func noSecrets(t *testing.T, what, s string) {
	t.Helper()
	if strings.Contains(s, fakeAPIKey) || strings.Contains(s, fakeAPISecret) {
		t.Fatalf("%s contains key material: %s", what, s)
	}
}

func TestPushCredentials(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	box := newBox(t, 0x21)
	user := testengine.SeedUser(t, s, "u@example.com", "pw-123456")
	ctx := context.Background()

	if err := PushCredentials(ctx, c, s, box, user); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("no credential: %v", err)
	}
	if err := PushCredentials(ctx, c, s, nil, user); err == nil {
		t.Fatal("nil box accepted")
	}
	storeCredential(t, s, box, user, "new", fakeAPIKey, fakeAPISecret)

	if err := PushCredentials(ctx, c, s, box, user); err != nil {
		t.Fatal(err)
	}
	got := f.CredentialsCalls()
	if len(got) != 1 {
		t.Fatalf("pushes %d", len(got))
	}
	p := got[0]
	if p.Exchange != "binance" || !p.Testnet || p.APIKey != fakeAPIKey || p.APISecret != fakeAPISecret {
		t.Fatalf("push %v (key/secret match: %t/%t)", p, p.APIKey == fakeAPIKey, p.APISecret == fakeAPISecret)
	}
	noSecrets(t, "recorded call", fmt.Sprintf("%v %+v %#v", p, p, p))
	if p.Deadline <= 0 || p.Deadline > credentialsTimeout {
		t.Fatalf("deadline %v", p.Deadline)
	}

	// Another user's credentials are not pushed.
	other := uuid.New()
	if err := PushCredentials(ctx, c, s, box, other); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("other user: %v", err)
	}

	// Engine failure: wrapped, carries the status code, no key material.
	f.SetCredentialsError(status.Error(codes.InvalidArgument, "testnet must be true"))
	err := PushCredentials(ctx, c, s, box, user)
	if status.Code(errors.Unwrap(err)) != codes.InvalidArgument {
		t.Fatalf("engine error %v", err)
	}
	noSecrets(t, "engine error", err.Error())

	// Wrong box: decrypt fails, nothing pushed, no key material.
	f.SetCredentialsError(nil)
	n := len(f.CredentialsCalls())
	err = PushCredentials(ctx, c, s, newBox(t, 0x22), user)
	if !errors.Is(err, crypto.ErrOpen) || len(f.CredentialsCalls()) != n {
		t.Fatalf("wrong box: %v pushes %d", err, len(f.CredentialsCalls()))
	}
	noSecrets(t, "decrypt error", err.Error())
}

func TestClientSetExchangeCredentialsRecordedByFake(t *testing.T) {
	f, c := dialFake(t)
	err := c.SetExchangeCredentials(context.Background(), &enginepb.SetExchangeCredentialsRequest{Exchange: "binance", Testnet: true, ApiKey: fakeAPIKey, ApiSecret: fakeAPISecret})
	if err != nil {
		t.Fatal(err)
	}
	if calls := f.CredentialsCalls(); len(calls) != 1 || calls[0].Exchange != "binance" || !calls[0].Testnet {
		t.Fatalf("calls %v", calls)
	}
	f.SetCredentialsError(status.Error(codes.Unavailable, "down"))
	err = c.SetExchangeCredentials(context.Background(), &enginepb.SetExchangeCredentialsRequest{Exchange: "binance", Testnet: true})
	if status.Code(err) != codes.Unavailable || len(f.CredentialsCalls()) != 2 {
		t.Fatalf("err %v", err)
	}
}

func TestStatusTrackerOnConnect(t *testing.T) {
	tr := NewStatusTracker()
	fired := make(chan struct{}, 10)
	tr.OnConnect(func() { fired <- struct{}{} })
	run := func(s string) *string { return &s }
	expect := func(want bool) {
		t.Helper()
		select {
		case <-fired:
			if !want {
				t.Fatal("hook fired unexpectedly")
			}
		case <-time.After(100 * time.Millisecond):
			if want {
				t.Fatal("hook did not fire")
			}
		}
	}
	tr.Set(dto.EngineStatus{Connected: true, EngineRunID: run("a")})
	expect(true)
	tr.Set(dto.EngineStatus{Connected: true, EngineRunID: run("a"), Halted: true}) // same run
	expect(false)
	tr.Set(dto.EngineStatus{Connected: true, EngineRunID: run("b"), Halted: true}) // restart
	expect(true)
	tr.SetDisconnected()
	expect(false)
	tr.Set(dto.EngineStatus{Connected: true, EngineRunID: run("b"), Halted: true}) // reconnect
	expect(true)
	tr.Set(dto.EngineStatus{Connected: false})
	expect(false)
}

func TestCredentialPusherOnConnectAndReconnect(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	box := newBox(t, 0x31)
	user := testengine.SeedUser(t, s, "u@example.com", "pw-123456")
	logs := &lockedBuf{}
	log := slog.New(slog.NewJSONHandler(logs, &slog.HandlerOptions{Level: slog.LevelDebug}))
	p := NewCredentialPusher(c, s, box, log)

	// Nothing stored yet: Push is a logged no-op.
	if err := p.Push(context.Background(), uuid.Nil); !errors.Is(err, store.ErrNotFound) {
		t.Fatalf("empty push: %v", err)
	}
	storeCredential(t, s, box, user, "main", fakeAPIKey, fakeAPISecret)

	// Push after create (what POST /api/credentials does).
	if err := p.Push(context.Background(), user); err != nil {
		t.Fatal(err)
	}
	if len(f.CredentialsCalls()) != 1 {
		t.Fatalf("pushes %d", len(f.CredentialsCalls()))
	}

	tr := NewStatusTracker()
	w := newWSClient(t, func() any { return tr.Get() }, nil)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	tr.OnConnect(p.Hook(ctx))
	go runStatusPoller(ctx, c, tr, w.hub, 20*time.Millisecond)
	waitFor(t, "push on connect", func() bool { return len(f.CredentialsCalls()) == 2 })

	f.Restart() // new engine run id → push again
	waitFor(t, "push on engine restart", func() bool { return len(f.CredentialsCalls()) == 3 })

	f.SetStatus(nil, status.Error(codes.Unavailable, "down"))
	waitFor(t, "disconnect", func() bool { return !tr.Get().Connected })
	f.SetStatus(nil, nil)
	waitFor(t, "push on reconnect", func() bool { return len(f.CredentialsCalls()) == 4 })
	for _, push := range f.CredentialsCalls() {
		if push.APIKey != fakeAPIKey || push.APISecret != fakeAPISecret || !push.Testnet {
			t.Fatal("wrong credential pushed")
		}
	}
	cancel()
	noSecrets(t, "logs", logs.String())
	if !strings.Contains(logs.String(), "pushed exchange credentials to engine") {
		t.Fatalf("push not logged: %s", logs.String())
	}
}

func TestCredentialPusherDecryptFailureLoggedWithoutSecrets(t *testing.T) {
	s := testengine.NewStore(t)
	f, c := dialFake(t)
	user := testengine.SeedUser(t, s, "u@example.com", "pw-123456")
	storeCredential(t, s, newBox(t, 0x41), user, "main", fakeAPIKey, fakeAPISecret)
	logs := &lockedBuf{}
	log := slog.New(slog.NewJSONHandler(logs, &slog.HandlerOptions{Level: slog.LevelDebug}))
	p := NewCredentialPusher(c, s, newBox(t, 0x42), log) // wrong key

	err := p.Push(context.Background(), uuid.Nil)
	if !errors.Is(err, crypto.ErrOpen) {
		t.Fatalf("err %v", err)
	}
	if len(f.CredentialsCalls()) != 0 {
		t.Fatal("pushed despite decrypt failure")
	}
	out := logs.String()
	if !strings.Contains(out, "push exchange credentials failed") || !strings.Contains(out, "decrypt api key") {
		t.Fatalf("failure not logged: %s", out)
	}
	noSecrets(t, "logs", out)
}
