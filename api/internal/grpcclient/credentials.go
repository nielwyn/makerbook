package grpcclient

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"sync"
	"time"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/crypto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
)

const (
	// credentialsExchange is the only exchange with credentials (C1, schema CHECK).
	credentialsExchange = "binance"
	// credentialsTimeout bounds one SetExchangeCredentials call.
	credentialsTimeout = 3 * time.Second
)

// PushCredentials decrypts the user's newest binance credential and sends it to the engine via
// SetExchangeCredentials (testnet always true, 3 s deadline). No credential → an error wrapping
// store.ErrNotFound. Errors never contain key material; plaintext byte slices are zeroed after use
// (the request's strings cannot be, they are dropped right after the call).
func PushCredentials(ctx context.Context, e Engine, s *store.Store, box *crypto.Box, userID uuid.UUID) error {
	if box == nil {
		return errors.New("push credentials: no encryption box")
	}
	c, err := s.NewestCredential(ctx, userID, credentialsExchange)
	if err != nil {
		return fmt.Errorf("push credentials: %w", err)
	}
	if !c.Testnet {
		return errors.New("push credentials: refusing non-testnet credential")
	}
	key, err := box.Open(c.APIKeyEnc, c.ID[:])
	if err != nil {
		return fmt.Errorf("push credentials %s: decrypt api key: %w", c.ID, err)
	}
	defer clear(key)
	sec, err := box.Open(c.APISecretEnc, c.ID[:])
	if err != nil {
		return fmt.Errorf("push credentials %s: decrypt api secret: %w", c.ID, err)
	}
	defer clear(sec)
	req := &enginepb.SetExchangeCredentialsRequest{
		Exchange: credentialsExchange, Testnet: true, ApiKey: string(key), ApiSecret: string(sec),
	}
	cctx, cancel := context.WithTimeout(ctx, credentialsTimeout)
	defer cancel()
	err = e.SetExchangeCredentials(cctx, req)
	req.ApiKey, req.ApiSecret = "", ""
	if err != nil {
		return fmt.Errorf("push credentials %s: %w", c.ID, err)
	}
	return nil
}

// CredentialPusher pushes the newest binance credential (of the user who stored it last: the
// single/bootstrap user) to the engine. Pushes are serialized. Safe for concurrent use.
type CredentialPusher struct {
	e   Engine
	s   *store.Store
	box *crypto.Box
	log *slog.Logger
	mu  sync.Mutex
}

// NewCredentialPusher returns a pusher logging to log (nil = slog.Default()).
func NewCredentialPusher(e Engine, s *store.Store, box *crypto.Box, log *slog.Logger) *CredentialPusher {
	if log == nil {
		log = slog.Default()
	}
	return &CredentialPusher{e: e, s: s, box: box, log: log}
}

// Push pushes the newest credential of userID, or (uuid.Nil) of whoever stored the newest one.
// Failures are logged without key material and returned; none stored is logged at debug and
// returns an error wrapping store.ErrNotFound.
func (p *CredentialPusher) Push(ctx context.Context, userID uuid.UUID) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if userID == uuid.Nil {
		owner, err := p.s.NewestCredentialOwner(ctx, credentialsExchange)
		if err != nil {
			p.logResult(err)
			return fmt.Errorf("push credentials: %w", err)
		}
		userID = owner
	}
	err := PushCredentials(ctx, p.e, p.s, p.box, userID)
	p.logResult(err)
	return err
}

func (p *CredentialPusher) logResult(err error) {
	switch {
	case err == nil:
		p.log.Info("pushed exchange credentials to engine", "exchange", credentialsExchange, "testnet", true)
	case errors.Is(err, store.ErrNotFound):
		p.log.Debug("no exchange credentials to push")
	default:
		// err is built from ids, sentinels and engine status messages only (never key bytes).
		p.log.Warn("push exchange credentials failed", "err", err)
	}
}

// Hook returns a StatusTracker.OnConnect hook that pushes the newest credential while ctx lives.
func (p *CredentialPusher) Hook(ctx context.Context) func() {
	return func() {
		if ctx.Err() != nil {
			return
		}
		_ = p.Push(ctx, uuid.Nil)
	}
}
