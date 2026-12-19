package store

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"fmt"
	"strings"
	"testing"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"

	"github.com/nielwyn/makerbook/api/internal/crypto"
)

// fakeMaterial returns obviously fake key material (repeated "FAKE" + a tag), never a real key.
func fakeMaterial(tag string) []byte {
	return []byte(strings.Repeat("FAKE", 5) + tag)
}

func testBox(t *testing.T) *crypto.Box {
	t.Helper()
	b, err := crypto.NewBox(base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{0x42}, crypto.KeySize)))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func seedUserRow(t *testing.T, pool *pgxpool.Pool, email string) uuid.UUID {
	t.Helper()
	var id uuid.UUID
	if err := pool.QueryRow(context.Background(),
		"INSERT INTO users (email, password_hash) VALUES ($1, 'x') RETURNING id", email).Scan(&id); err != nil {
		t.Fatal(err)
	}
	return id
}

func sealedCreate(t *testing.T, box *crypto.Box, user uuid.UUID, label string) (CredentialCreate, []byte, []byte) {
	t.Helper()
	id := uuid.New()
	k, sec := fakeMaterial("K"+label), fakeMaterial("S"+label)
	ke, err := box.Seal(k, id[:])
	if err != nil {
		t.Fatal(err)
	}
	se, err := box.Seal(sec, id[:])
	if err != nil {
		t.Fatal(err)
	}
	return CredentialCreate{ID: id, UserID: user, Exchange: "binance", Label: label, APIKeyEnc: ke, APISecretEnc: se}, k, sec
}

func TestCredentialsCRUD(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	box := testBox(t)
	u1 := seedUserRow(t, pool, "one@example.com")
	u2 := seedUserRow(t, pool, "two@example.com")

	if _, err := s.NewestCredential(ctx, u1, "binance"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("newest on empty: %v", err)
	}
	if _, err := s.NewestCredentialOwner(ctx, "binance"); !errors.Is(err, ErrNotFound) {
		t.Fatalf("owner on empty: %v", err)
	}
	if _, err := s.InsertCredential(ctx, CredentialCreate{UserID: u1, Exchange: "binance", Label: "x"}); err == nil {
		t.Fatal("nil id accepted")
	}

	c1, k1, s1 := sealedCreate(t, box, u1, "first")
	got1, err := s.InsertCredential(ctx, c1)
	if err != nil {
		t.Fatal(err)
	}
	if got1.ID != c1.ID || got1.UserID != u1 || got1.Exchange != "binance" || got1.Label != "first" || !got1.Testnet || got1.CreatedMs == 0 {
		t.Fatalf("inserted %+v", got1)
	}
	dup, _, _ := sealedCreate(t, box, u1, "first")
	if _, err := s.InsertCredential(ctx, dup); !errors.Is(err, ErrConflict) {
		t.Fatalf("duplicate label: %v", err)
	}
	other, _, _ := sealedCreate(t, box, u2, "first") // same label, other user: fine
	if _, err := s.InsertCredential(ctx, other); err != nil {
		t.Fatal(err)
	}
	c2, k2, s2 := sealedCreate(t, box, u1, "second")
	if _, err := s.InsertCredential(ctx, c2); err != nil {
		t.Fatal(err)
	}
	// Force a deterministic order: c1 older than c2.
	if _, err := pool.Exec(ctx, "UPDATE exchange_credentials SET created_at = now() - interval '1 hour' WHERE id = $1", c1.ID); err != nil {
		t.Fatal(err)
	}

	// Ciphertext in DB never equals or contains the plaintext; testnet true; key_version 1.
	rows, err := pool.Query(ctx, "SELECT id, testnet, key_version, api_key_enc, api_secret_enc FROM exchange_credentials WHERE user_id = $1", u1)
	if err != nil {
		t.Fatal(err)
	}
	plain := map[uuid.UUID][2][]byte{c1.ID: {k1, s1}, c2.ID: {k2, s2}}
	n := 0
	for rows.Next() {
		var id uuid.UUID
		var testnet bool
		var kv int32
		var ke, se []byte
		if err := rows.Scan(&id, &testnet, &kv, &ke, &se); err != nil {
			t.Fatal(err)
		}
		p := plain[id]
		if !testnet || kv != 1 {
			t.Fatalf("row %s testnet=%t key_version=%d", id, testnet, kv)
		}
		if bytes.Contains(ke, p[0]) || bytes.Contains(se, p[1]) || bytes.Equal(ke, se) {
			t.Fatalf("row %s stores plaintext", id)
		}
		n++
	}
	rows.Close()
	if n != 2 {
		t.Fatalf("rows %d", n)
	}

	list, err := s.ListCredentials(ctx, u1)
	if err != nil {
		t.Fatal(err)
	}
	if len(list) != 2 || list[0].ID != c2.ID || list[1].ID != c1.ID {
		t.Fatalf("list %+v", list)
	}
	if l2, err := s.ListCredentials(ctx, u2); err != nil || len(l2) != 1 {
		t.Fatalf("list u2 %+v %v", l2, err)
	}

	newest, err := s.NewestCredential(ctx, u1, "binance")
	if err != nil {
		t.Fatal(err)
	}
	if newest.ID != c2.ID || newest.KeyVersion != 1 || !newest.Testnet {
		t.Fatalf("newest %v", newest)
	}
	pk, err := box.Open(newest.APIKeyEnc, newest.ID[:])
	if err != nil || !bytes.Equal(pk, k2) {
		t.Fatalf("open key: %v", err)
	}
	ps, err := box.Open(newest.APISecretEnc, newest.ID[:])
	if err != nil || !bytes.Equal(ps, s2) {
		t.Fatalf("open secret: %v", err)
	}
	for _, out := range []string{fmt.Sprint(newest), fmt.Sprintf("%#v", newest), fmt.Sprintf("%+v", newest)} {
		if strings.Contains(out, string(newest.APIKeyEnc)) || !strings.Contains(out, "***") {
			t.Fatalf("sealed bytes printed: %s", out)
		}
	}
	owner, err := s.NewestCredentialOwner(ctx, "binance")
	if err != nil || owner != u1 {
		t.Fatalf("owner %s %v", owner, err)
	}

	if err := s.DeleteCredential(ctx, u2, c2.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("delete by other user: %v", err)
	}
	if err := s.DeleteCredential(ctx, u1, c2.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.DeleteCredential(ctx, u1, c2.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("second delete: %v", err)
	}
	if newest, err := s.NewestCredential(ctx, u1, "binance"); err != nil || newest.ID != c1.ID {
		t.Fatalf("newest after delete %v %v", newest, err)
	}
}

func TestCredentialsTestnetAlwaysTrue(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	box := testBox(t)
	u := seedUserRow(t, pool, "one@example.com")
	c, _, _ := sealedCreate(t, box, u, "main")
	if _, err := s.InsertCredential(ctx, c); err != nil {
		t.Fatal(err)
	}
	// The schema refuses mainnet rows outright.
	_, err := pool.Exec(ctx, `INSERT INTO exchange_credentials (user_id, exchange, label, testnet, api_key_enc, api_secret_enc)
		VALUES ($1, 'binance', 'mainnet', false, $2, $3)`, u, c.APIKeyEnc, c.APISecretEnc)
	if err == nil {
		t.Fatal("testnet=false row accepted")
	}
	if _, err := pool.Exec(ctx, "UPDATE exchange_credentials SET testnet = false"); err == nil {
		t.Fatal("testnet flipped to false")
	}
	if n := count(t, pool, "SELECT count(*) FROM exchange_credentials WHERE testnet"); n != 1 {
		t.Fatalf("testnet rows %d", n)
	}
}
