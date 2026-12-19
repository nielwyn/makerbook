package store

import (
	"context"
	"errors"
	"fmt"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// User is a login account. PasswordHash is never serialized.
type User struct {
	ID           uuid.UUID `json:"id"`
	Email        string    `json:"email"`
	PasswordHash string    `json:"-"`
	CreatedMs    int64     `json:"created_ms"`
}

// UserByEmail looks a user up case-insensitively (ErrNotFound if none).
func (s *Store) UserByEmail(ctx context.Context, email string) (User, error) {
	ctx, cancel := withDeadline(ctx)
	defer cancel()
	r, err := s.q.GetUserByEmail(ctx, email)
	if err != nil {
		return User{}, mapErr("user by email", err)
	}
	return User{ID: r.ID, Email: r.Email, PasswordHash: r.PasswordHash, CreatedMs: tsToMs(r.CreatedAt)}, nil
}

// EnsureBootstrapUser creates the user only if the users table is empty.
func (s *Store) EnsureBootstrapUser(ctx context.Context, email, password string) error {
	if email == "" || password == "" {
		return errors.New("bootstrap user: email and password required")
	}
	hash, err := auth.HashPassword(password)
	if err != nil {
		return fmt.Errorf("bootstrap user: %w", err)
	}
	return s.InTx(ctx, func(q *db.Queries) error {
		_, err := q.InsertUserIfNone(ctx, db.InsertUserIfNoneParams{Email: email, PasswordHash: hash})
		return mapErr("bootstrap user", err)
	})
}
