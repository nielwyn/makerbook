package httpapi

import (
	"context"
	"net/http"
	"strings"
	"testing"

	"github.com/google/uuid"

	"github.com/nielwyn/makerbook/api/internal/dto"
	"github.com/nielwyn/makerbook/api/internal/enginepb"
	"github.com/nielwyn/makerbook/api/internal/store"
)

func TestLabSummary(t *testing.T) {
	e := newEnv(t)
	e.do("GET", "/api/lab/summary", "", "", http.StatusUnauthorized, nil)
	var out labSummaryOut
	raw := e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if len(out.Items) != 0 || out.Items == nil || out.Health.Venue != "testnet" ||
		out.Health.KeyCheck.Status != keyCheckNotApplicable || out.Health.LatestCandleMs != nil {
		t.Fatalf("empty summary %s", raw)
	}
	st := e.createStrategy("lab-x")
	ctx := context.Background()
	c, err := store.CandleFromProto(&enginepb.Candle{Symbol: "BTCUSDT", Interval: enginepb.Interval_INTERVAL_1M,
		OpenTimeMs: st.CreatedMs + 60_000, CloseTimeMs: st.CreatedMs + 119_999, Open: "1", High: "2", Low: "0.5",
		Close: "1.5", Volume: "3", QuoteVolume: "4", Trades: 1, Closed: true})
	if err != nil {
		t.Fatal(err)
	}
	// The candle closes after now: not in the summary yet (only closes up to now count).
	if err := e.s.UpsertCandle(ctx, c); err != nil {
		t.Fatal(err)
	}
	raw = e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if len(out.Items) != 1 || out.Items[0].Name != "lab-x" || out.Items[0].StartMs != st.CreatedMs ||
		!strings.Contains(raw, `"return_pct":"0"`) || !strings.Contains(raw, `"equity":"1000"`) ||
		!strings.Contains(raw, `"bh_return_pct":null`) || len(out.Items[0].Points) != 1 {
		t.Fatalf("summary %s", raw)
	}
}

func TestLabKeyCheckMainnet(t *testing.T) {
	e := newMainnetEnv(t)
	var out labSummaryOut
	e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if out.Health.Venue != "mainnet" || out.Health.KeyCheck.Status != keyCheckNoKey {
		t.Fatalf("no key: %+v", out.Health)
	}
	if _, err := e.s.InsertCredential(context.Background(), store.CredentialCreate{
		ID: uuid.New(), UserID: e.user, Exchange: "binance", Label: "k", APIKeyEnc: make([]byte, 40), APISecretEnc: make([]byte, 40),
	}); err != nil {
		t.Fatal(err)
	}
	e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if out.Health.KeyCheck.Status != keyCheckOK || out.Health.KeyCheck.Message != nil {
		t.Fatalf("ok: %+v", out.Health.KeyCheck)
	}
	// Engine halted by a failed hourly key check → failed with the reason.
	if _, _, _, err := e.s.ApplyEvent(context.Background(), "run-k", &enginepb.EngineEvent{Seq: 1,
		Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{Reason: "mainnet key check failed: not IP-restricted"}}}); err != nil {
		t.Fatal(err)
	}
	e.status.Set(dto.EngineStatus{Connected: true, Halted: true})
	e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if out.Health.KeyCheck.Status != keyCheckFailed || out.Health.KeyCheck.Message == nil ||
		!strings.Contains(*out.Health.KeyCheck.Message, "not IP-restricted") || !out.Health.Engine.Halted {
		t.Fatalf("failed: %+v", out.Health)
	}
	// A halt for another reason does not count as a key failure.
	if _, _, _, err := e.s.ApplyEvent(context.Background(), "run-k", &enginepb.EngineEvent{Seq: 2,
		Event: &enginepb.EngineEvent_Halted{Halted: &enginepb.Halted{Reason: "manual"}}}); err != nil {
		t.Fatal(err)
	}
	e.api("GET", "/api/lab/summary", "", http.StatusOK, &out)
	if out.Health.KeyCheck.Status != keyCheckOK {
		t.Fatalf("manual halt: %+v", out.Health.KeyCheck)
	}
}
