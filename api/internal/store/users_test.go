package store

import (
	"context"
	"errors"
	"testing"

	"github.com/nielwyn/makerbook/api/internal/auth"
)

func TestBootstrapAndUserByEmail(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	if err := s.EnsureBootstrapUser(ctx, "", "x"); err == nil {
		t.Fatal("empty email accepted")
	}
	if err := s.EnsureBootstrapUser(ctx, "Admin@Example.com", "pw1"); err != nil {
		t.Fatal(err)
	}
	if err := s.EnsureBootstrapUser(ctx, "second@example.com", "pw2"); err != nil {
		t.Fatal(err)
	}
	if n := count(t, pool, "SELECT count(*) FROM users"); n != 1 {
		t.Fatalf("users %d", n)
	}
	u, err := s.UserByEmail(ctx, "admin@example.com")
	if err != nil || u.Email != "Admin@Example.com" || !auth.CheckPassword(u.PasswordHash, "pw1") {
		t.Fatalf("user %+v %v", u, err)
	}
	if _, err := s.UserByEmail(ctx, "second@example.com"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("second: %v", err)
	}
	if a, r, err := s.LastHaltAction(ctx); err != nil || a != "" || r != "" {
		t.Fatalf("no halt yet: %q %q %v", a, r, err)
	}
	if err := s.InsertHaltEvent(ctx, "halt", "test", &u.ID); err != nil {
		t.Fatal(err)
	}
	if a, r, err := s.LastHaltAction(ctx); err != nil || a != "halt" || r != "test" {
		t.Fatalf("after halt: %q %q %v", a, r, err)
	}
	if err := s.InsertHaltEvent(ctx, "resume", "test", nil); err != nil {
		t.Fatal(err)
	}
	if a, _, err := s.LastHaltAction(ctx); err != nil || a != "resume" {
		t.Fatalf("after resume: %q %v", a, err)
	}
	if err := s.InsertHaltEvent(ctx, "bogus", "test", nil); err == nil {
		t.Fatal("bad action accepted")
	}
	if n := count(t, pool, "SELECT count(*) FROM halt_events"); n != 2 {
		t.Fatalf("halt_events %d", n)
	}
}
