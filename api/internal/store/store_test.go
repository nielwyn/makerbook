package store

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
	"github.com/shopspring/decimal"

	"github.com/nielwyn/makerbook/api/internal/store/db"
)

// testDB returns a Store on a fresh, migrated schema; dropped on cleanup.
func testDB(t *testing.T) (*Store, *pgxpool.Pool) {
	t.Helper()
	raw := os.Getenv("MAKERBOOK_TEST_DATABASE_URL")
	if raw == "" {
		t.Skip("MAKERBOOK_TEST_DATABASE_URL unset")
	}
	ctx := context.Background()
	admin, err := NewPool(ctx, raw)
	if err != nil {
		t.Fatal(err)
	}
	schema := "t_" + strings.ReplaceAll(uuid.NewString(), "-", "")
	if _, err := admin.Exec(ctx, "CREATE SCHEMA "+schema); err != nil {
		t.Fatal(err)
	}
	u, err := url.Parse(raw)
	if err != nil {
		t.Fatal(err)
	}
	qv := u.Query()
	qv.Set("search_path", schema)
	u.RawQuery = qv.Encode()
	pool, err := NewPool(ctx, u.String())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		pool.Close()
		_, _ = admin.Exec(context.Background(), "DROP SCHEMA "+schema+" CASCADE")
		admin.Close()
	})
	if err := Migrate(ctx, pool); err != nil {
		t.Fatal(err)
	}
	return New(pool), pool
}

func dec(s string) decimal.Decimal { return decimal.RequireFromString(s) }

// seedUser inserts a user directly.
func seedUser(t *testing.T, pool *pgxpool.Pool, email string) uuid.UUID {
	t.Helper()
	var id uuid.UUID
	if err := pool.QueryRow(context.Background(),
		"INSERT INTO users (email, password_hash) VALUES ($1, 'x') RETURNING id", email).Scan(&id); err != nil {
		t.Fatal(err)
	}
	return id
}

const riskJSON = `{"max_order_quote":"100","max_position_quote":"1000","max_daily_loss_quote":"50","max_drawdown_pct":"20","max_open_orders":3}`

func seedStrategy(t *testing.T, s *Store, user uuid.UUID, name string) Strategy {
	t.Helper()
	st, err := s.CreateStrategy(context.Background(), user, StrategyIn{
		Name: name, Kind: "dca", Symbol: "BTCUSDT", Interval: "1h", Mode: "paper",
		Params:              []byte(`{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}`),
		RiskLimits:          []byte(riskJSON),
		InitialQuoteBalance: dec("1000"),
	})
	if err != nil {
		t.Fatal(err)
	}
	return st
}

func TestMigrateFreshAndIdempotent(t *testing.T) {
	s, pool := testDB(t)
	if err := Migrate(context.Background(), pool); err != nil {
		t.Fatalf("second migrate: %v", err)
	}
	var n int
	if err := pool.QueryRow(context.Background(), "SELECT count(*) FROM engine_events").Scan(&n); err != nil || n != 0 {
		t.Fatalf("engine_events: %d %v", n, err)
	}
	// decimal round trip through pgxdecimal
	var d decimal.Decimal
	if err := pool.QueryRow(context.Background(), "SELECT '64250.123456789012345678'::numeric(38,18)").Scan(&d); err != nil {
		t.Fatal(err)
	}
	if !d.Equal(dec("64250.123456789012345678")) {
		t.Fatalf("decimal %s", d)
	}
	_ = s
}

func TestInTxRollback(t *testing.T) {
	s, pool := testDB(t)
	sentinel := errors.New("boom")
	err := s.InTx(context.Background(), func(q *db.Queries) error {
		if _, err := q.InsertUserIfNone(context.Background(), db.InsertUserIfNoneParams{Email: "a@b.c", PasswordHash: "x"}); err != nil {
			return err
		}
		return sentinel
	})
	if !errors.Is(err, sentinel) {
		t.Fatalf("err %v", err)
	}
	var n int
	_ = pool.QueryRow(context.Background(), "SELECT count(*) FROM users").Scan(&n)
	if n != 0 {
		t.Fatalf("rollback failed, %d users", n)
	}
}

func TestNewPoolBadURL(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 2*time.Second)
	defer cancel()
	if _, err := NewPool(ctx, "::not a url"); err == nil {
		t.Fatal("expected error")
	}
}

func TestMapErr(t *testing.T) {
	if mapErr("x", nil) != nil {
		t.Fatal("nil")
	}
	if err := mapErr("x", fmt.Errorf("wrap: %w", errors.New("other"))); errors.Is(err, ErrNotFound) || errors.Is(err, ErrConflict) {
		t.Fatal("unexpected sentinel")
	}
}
