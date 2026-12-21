package store

import (
	"context"
	"encoding/json"
	"errors"
	"testing"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/enginepb"
)

func TestStrategyCRUD(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "a@b.c")
	other := seedUser(t, pool, "x@y.z")
	st := seedStrategy(t, s, user, "s1")
	if st.State != "stopped" || st.Mode != "paper" || !st.InitialQuoteBalance.Equal(dec("1000")) || st.CreatedMs == 0 {
		t.Fatalf("created %+v", st)
	}
	b, _ := json.Marshal(st)
	var m map[string]any
	_ = json.Unmarshal(b, &m)
	for _, k := range []string{"id", "name", "kind", "symbol", "interval", "mode", "params", "risk_limits", "initial_quote_balance", "state", "state_message", "created_ms", "updated_ms"} {
		if _, ok := m[k]; !ok {
			t.Errorf("json missing %s: %s", k, b)
		}
	}
	if m["initial_quote_balance"] != "1000" || m["state_message"] != nil {
		t.Errorf("json %s", b)
	}
	if _, err := s.CreateStrategy(ctx, user, StrategyIn{Name: "s1", Kind: "dca", Symbol: "BTCUSDT", Interval: "1h",
		RiskLimits: []byte(riskJSON), InitialQuoteBalance: dec("1")}); !errors.Is(err, ErrConflict) {
		t.Fatalf("dup name: %v", err)
	}
	list, err := s.ListStrategies(ctx, user)
	if err != nil || len(list) != 1 {
		t.Fatalf("list %v %v", list, err)
	}
	if l, _ := s.ListStrategies(ctx, other); len(l) != 0 {
		t.Fatal("other user sees strategy")
	}
	if _, err := s.GetStrategy(ctx, other, st.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("other get: %v", err)
	}
	if _, err := s.GetStrategyByID(ctx, st.ID); err != nil {
		t.Fatal(err)
	}

	in := StrategyIn{Name: "renamed", Kind: "dca", Symbol: "ETHUSDT", Interval: "4h", Mode: "paper",
		Params: []byte(`{"a":1}`), RiskLimits: []byte(riskJSON), InitialQuoteBalance: dec("500")}
	up, err := s.UpdateStrategy(ctx, user, st.ID, in)
	if err != nil || up.Name != "renamed" || up.Symbol != "ETHUSDT" || !up.InitialQuoteBalance.Equal(dec("500")) {
		t.Fatalf("update %+v %v", up, err)
	}
	if _, err := s.UpdateStrategy(ctx, user, uuid.New(), in); !errors.Is(err, ErrNotFound) {
		t.Fatalf("update missing: %v", err)
	}
	seedStrategy(t, s, user, "s2")
	in.Name = "s2"
	if _, err := s.UpdateStrategy(ctx, user, st.ID, in); !errors.Is(err, ErrConflict) {
		t.Fatalf("update dup name: %v", err)
	}
	in.Name = "renamed"

	msg := "boot"
	run, err := s.SetStrategyState(ctx, st.ID, "running", &msg)
	if err != nil || run.State != "running" || *run.StateMessage != "boot" {
		t.Fatalf("set state %+v %v", run, err)
	}
	if _, err := s.UpdateStrategy(ctx, user, st.ID, in); !errors.Is(err, ErrConflict) {
		t.Fatalf("update running: %v", err)
	}
	if err := s.DeleteStrategy(ctx, user, st.ID); !errors.Is(err, ErrConflict) {
		t.Fatalf("delete running: %v", err)
	}
	if _, err := s.SetStrategyState(ctx, st.ID, "stopped", nil); err != nil {
		t.Fatal(err)
	}
	if err := s.DeleteStrategy(ctx, other, st.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("delete other: %v", err)
	}
	if err := s.DeleteStrategy(ctx, user, st.ID); err != nil {
		t.Fatal(err)
	}
	if err := s.DeleteStrategy(ctx, user, st.ID); !errors.Is(err, ErrNotFound) {
		t.Fatalf("delete twice: %v", err)
	}
	if _, err := s.SetStrategyState(ctx, uuid.New(), "stopped", nil); !errors.Is(err, ErrNotFound) {
		t.Fatalf("set state missing: %v", err)
	}
}

func TestListActiveMarkets(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "markets@example.com")
	a := seedStrategy(t, s, user, "a")
	seedStrategy(t, s, user, "b") // stopped: not listed
	got, err := s.ListActiveMarkets(ctx)
	if err != nil || len(got) != 0 {
		t.Fatalf("empty: %v %v", got, err)
	}
	if _, err := s.SetStrategyState(ctx, a.ID, "running", nil); err != nil {
		t.Fatal(err)
	}
	got, err = s.ListActiveMarkets(ctx)
	if err != nil || len(got) != 1 || got[0] != (Market{Symbol: "BTCUSDT", Interval: "1h"}) {
		t.Fatalf("running: %v %v", got, err)
	}
}

// Reconcile marks only starting/running strategies as auto-resume candidates; a strategy being
// stopped gets a different message. ReplaceStrategyMessage changes only a still-matching row.
func TestEngineRestartStoppedCandidates(t *testing.T) {
	s, pool := testDB(t)
	ctx := context.Background()
	user := seedUser(t, pool, "resume@example.com")
	run := seedStrategy(t, s, user, "run")
	stopping := seedStrategy(t, s, user, "stopping")
	idle := seedStrategy(t, s, user, "idle")
	for id, st := range map[uuid.UUID]string{run.ID: "running", stopping.ID: "stopping"} {
		if _, err := s.SetStrategyState(ctx, id, st, nil); err != nil {
			t.Fatal(err)
		}
	}
	if err := s.Reconcile(ctx, &enginepb.GetStatusResponse{EngineRunId: "r2"}); err != nil {
		t.Fatal(err)
	}
	got, err := s.ListEngineRestartStopped(ctx)
	if err != nil || len(got) != 1 || got[0].ID != run.ID {
		t.Fatalf("candidates %+v %v", got, err)
	}
	if st, _ := s.GetStrategy(ctx, user, stopping.ID); st.State != "stopped" || st.StateMessage == nil || *st.StateMessage != engineRestartedWhileStopping {
		t.Fatalf("stopping %+v", st)
	}
	if ok, err := s.ReplaceStrategyMessage(ctx, idle.ID, "stopped", EngineRestartedMessage, "x"); err != nil || ok {
		t.Fatalf("idle replaced: %v %v", ok, err)
	}
	if ok, err := s.ReplaceStrategyMessage(ctx, run.ID, "stopped", EngineRestartedMessage, "x"); err != nil || !ok {
		t.Fatalf("run not replaced: %v %v", ok, err)
	}
	if got, _ := s.ListEngineRestartStopped(ctx); len(got) != 0 {
		t.Fatalf("still candidates %+v", got)
	}
	// Stopped by the engine's graceful shutdown: a candidate too; an owner stop (no message) and
	// an error are not.
	shut := seedStrategy(t, s, user, "shut")
	owner := seedStrategy(t, s, user, "owner")
	errored := seedStrategy(t, s, user, "errored")
	msg := EngineShutdownMessage
	for id, st := range map[uuid.UUID]string{shut.ID: "stopped", owner.ID: "stopped", errored.ID: "error"} {
		m := &msg
		if id == owner.ID {
			m = nil
		}
		if _, err := s.SetStrategyState(ctx, id, st, m); err != nil {
			t.Fatal(err)
		}
	}
	got, err = s.ListEngineRestartStopped(ctx)
	if err != nil || len(got) != 1 || got[0].ID != shut.ID {
		t.Fatalf("shutdown candidates %+v %v", got, err)
	}
	whileStopping := engineRestartedWhileStopping
	if !IsEngineRestartMark(got[0].StateMessage) || IsEngineRestartMark(nil) || IsEngineRestartMark(&whileStopping) {
		t.Fatal("IsEngineRestartMark")
	}
}
