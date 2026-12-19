package store

import (
	"context"
	"errors"
	"fmt"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// credentialKeyVersion is the key_version of every credential sealed by this build (no rotation).
const credentialKeyVersion = 1

// Credential is the C7 Credential DTO. Key material is never part of it.
type Credential struct {
	ID        uuid.UUID `json:"id"`
	UserID    uuid.UUID `json:"-"`
	Exchange  string    `json:"exchange"`
	Label     string    `json:"label"`
	Testnet   bool      `json:"testnet"`
	CreatedMs int64     `json:"created_ms"`
}

// CredentialCreate is a new credential whose key and secret are already sealed by the caller
// (crypto.Box, aad = ID bytes). The store never sees plaintext keys. testnet is always true.
type CredentialCreate struct {
	ID           uuid.UUID
	UserID       uuid.UUID
	Exchange     string
	Label        string
	APIKeyEnc    []byte
	APISecretEnc []byte
}

// SealedCredential is a stored credential with its sealed key material.
type SealedCredential struct {
	Credential
	APIKeyEnc    []byte
	APISecretEnc []byte
	KeyVersion   int32
}

// String redacts the sealed material so a SealedCredential can be printed safely.
func (c SealedCredential) String() string {
	return fmt.Sprintf("SealedCredential{ID:%s Exchange:%q Label:%q Testnet:%t KeyVersion:%d APIKeyEnc:*** APISecretEnc:***}",
		c.ID, c.Exchange, c.Label, c.Testnet, c.KeyVersion)
}

// GoString redacts for %#v.
func (c SealedCredential) GoString() string { return c.String() }

// InsertCredential stores c with testnet=true and key_version 1. A duplicate (user, exchange,
// label) returns ErrConflict.
func (s *Store) InsertCredential(ctx context.Context, c CredentialCreate) (Credential, error) {
	if c.ID == uuid.Nil {
		return Credential{}, errors.New("insert credential: id required")
	}
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.InsertCredential(ctx, db.InsertCredentialParams{
		ID: c.ID, UserID: c.UserID, Exchange: c.Exchange, Label: c.Label,
		ApiKeyEnc: c.APIKeyEnc, ApiSecretEnc: c.APISecretEnc, KeyVersion: credentialKeyVersion,
	})
	if err != nil {
		return Credential{}, mapErr("insert credential", err)
	}
	return Credential{ID: r.ID, UserID: r.UserID, Exchange: r.Exchange, Label: r.Label, Testnet: r.Testnet, CreatedMs: tsToMs(r.CreatedAt)}, nil
}

// ListCredentials returns the user's credentials, newest first.
func (s *Store) ListCredentials(ctx context.Context, userID uuid.UUID) ([]Credential, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	rows, err := s.q.ListCredentials(ctx, userID)
	if err != nil {
		return nil, mapErr("list credentials", err)
	}
	out := make([]Credential, 0, len(rows))
	for _, r := range rows {
		out = append(out, Credential{ID: r.ID, UserID: r.UserID, Exchange: r.Exchange, Label: r.Label, Testnet: r.Testnet, CreatedMs: tsToMs(r.CreatedAt)})
	}
	return out, nil
}

// DeleteCredential removes the user's credential (ErrNotFound if it does not exist or belongs to
// another user).
func (s *Store) DeleteCredential(ctx context.Context, userID, id uuid.UUID) error {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	n, err := s.q.DeleteCredential(ctx, db.DeleteCredentialParams{UserID: userID, ID: id})
	if err != nil {
		return mapErr("delete credential", err)
	}
	if n == 0 {
		return fmt.Errorf("delete credential: %w", ErrNotFound)
	}
	return nil
}

// NewestCredential returns the user's most recently created credential for exchange
// (ErrNotFound if none).
func (s *Store) NewestCredential(ctx context.Context, userID uuid.UUID, exchange string) (SealedCredential, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.NewestCredential(ctx, db.NewestCredentialParams{UserID: userID, Exchange: exchange})
	if err != nil {
		return SealedCredential{}, mapErr("newest credential", err)
	}
	return SealedCredential{
		Credential: Credential{ID: r.ID, UserID: r.UserID, Exchange: r.Exchange, Label: r.Label, Testnet: r.Testnet, CreatedMs: tsToMs(r.CreatedAt)},
		APIKeyEnc:  r.ApiKeyEnc, APISecretEnc: r.ApiSecretEnc, KeyVersion: r.KeyVersion,
	}, nil
}

// NewestCredentialOwner returns the user owning the most recently created credential for
// exchange (ErrNotFound if none). Used to pick the single user's keys on engine (re)connect.
func (s *Store) NewestCredentialOwner(ctx context.Context, exchange string) (uuid.UUID, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	id, err := s.q.NewestCredentialOwner(ctx, exchange)
	if err != nil {
		return uuid.UUID{}, mapErr("newest credential owner", err)
	}
	return id, nil
}
