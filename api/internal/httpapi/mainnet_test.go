package httpapi

import (
	"net/http"
	"strings"
	"testing"

	"github.com/shopspring/decimal"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/testengine"
)

const tvJSON = `{"sma_period":50,"target_vol":"0.4","vol_lookback":30,"band":"0.1"}`

func TestValidateMainnet(t *testing.T) {
	d := decimal.RequireFromString
	tests := []struct {
		kind, symbol, mode, quote, wantErr string
	}{
		{"trend_vol", "BTCUSDT", "live", "25", ""},
		{"trend_vol", "BTCUSDT", "live", "0.5", ""},
		{"dca", "ETHUSDT", "paper", "1000", ""}, // paper unaffected
		{"dca", "BTCUSDT", "live", "10", "only trend_vol"},
		{"ema_cross_rsi", "BTCUSDT", "live", "10", "only trend_vol"},
		{"ml", "BTCUSDT", "live", "10", "only trend_vol"},
		{"trend_vol", "ETHUSDT", "live", "10", "only BTCUSDT"},
		{"trend_vol", "BTCUSDT", "live", "25.01", "at most 25 USDT"},
		{"trend_vol", "BTCUSDT", "live", "1000", "at most 25 USDT"},
	}
	for _, tt := range tests {
		err := validateMainnet(tt.kind, tt.symbol, tt.mode, d(tt.quote), d("25"))
		if tt.wantErr == "" {
			if err != nil {
				t.Errorf("%+v: %v", tt, err)
			}
			continue
		}
		if err == nil || !strings.Contains(err.Error(), tt.wantErr) {
			t.Errorf("%+v: err %v", tt, err)
		}
	}
}

func tvBody(name, quote string) string {
	return `{"name":"` + name + `","kind":"trend_vol","symbol":"BTCUSDT","interval":"1d","mode":"live","params":` + tvJSON +
		`,"risk_limits":` + riskJSON + `,"initial_quote_balance":"` + quote + `"}`
}

func newMainnetEnv(t *testing.T) *env {
	t.Helper()
	s := testengine.NewStore(t)
	f := testengine.Start(t)
	c, err := grpcclient.Dial(f.Addr)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = c.Close() })
	return newEnvVenue(t, s, f, c, "mainnet")
}

func TestMainnetHealthAndStrategyRules(t *testing.T) {
	e := newMainnetEnv(t)
	var h healthOut
	e.do("GET", "/api/health", "", "", http.StatusOK, &h)
	if h.Venue != "mainnet" {
		t.Fatalf("venue %q", h.Venue)
	}
	if h.MainnetCapQuote != "25" {
		t.Fatalf("cap %q", h.MainnetCapQuote)
	}
	// Live DCA, live ETHUSDT and > 25 USDT are refused with friendly 400s.
	body := e.api("POST", "/api/strategies", strings.Replace(strategyBody("dca-live"), `"interval"`, `"mode":"live","interval"`, 1), http.StatusBadRequest, nil)
	if !strings.Contains(body, "only trend_vol") {
		t.Fatal(body)
	}
	body = e.api("POST", "/api/strategies", strings.Replace(tvBody("eth", "10"), "BTCUSDT", "ETHUSDT", 1), http.StatusBadRequest, nil)
	if !strings.Contains(body, "only BTCUSDT") {
		t.Fatal(body)
	}
	body = e.api("POST", "/api/strategies", tvBody("big", "25.5"), http.StatusBadRequest, nil)
	if !strings.Contains(body, "at most 25 USDT") {
		t.Fatal(body)
	}
	// Paper DCA is fine on a mainnet stack.
	e.createStrategy("paper-dca")
	// One live trend_vol starts; a second is refused before reaching the engine.
	var a, b store.Strategy
	e.api("POST", "/api/strategies", tvBody("tv-a", "25"), http.StatusCreated, &a)
	e.api("POST", "/api/strategies", tvBody("tv-b", "10"), http.StatusCreated, &b)
	// Editing to an over-cap balance is refused too.
	e.api("PUT", "/api/strategies/"+b.ID.String(), tvBody("tv-b", "30"), http.StatusBadRequest, nil)
	e.api("POST", "/api/strategies/"+a.ID.String()+"/start", "", http.StatusOK, nil)
	starts := len(e.f.Starts())
	body = e.api("POST", "/api/strategies/"+b.ID.String()+"/start", "", http.StatusConflict, nil)
	if !strings.Contains(body, "another live strategy") {
		t.Fatal(body)
	}
	if len(e.f.Starts()) != starts {
		t.Fatal("second live start reached the engine")
	}
}

func TestTestnetHealthVenue(t *testing.T) {
	e := newEnv(t)
	var h healthOut
	e.do("GET", "/api/health", "", "", http.StatusOK, &h)
	if h.Venue != "testnet" || h.MainnetCapQuote != "" {
		t.Fatalf("venue %q cap %q", h.Venue, h.MainnetCapQuote)
	}
	// Testnet keeps the old rules: a live DCA is fine.
	e.api("POST", "/api/strategies", strings.Replace(strategyBody("dca-live"), `"interval"`, `"mode":"live","interval"`, 1), http.StatusCreated, nil)
}

func TestMainnetCredentialRefusedIsNotKept(t *testing.T) {
	e, f := newCredEnvVenue(t, "mainnet")
	f.SetCredentialsError(status.Error(codes.FailedPrecondition, "unsafe mainnet API key: enableWithdrawals must be false"))
	body := e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusBadRequest, nil)
	if !strings.Contains(body, "enableWithdrawals must be false") || !strings.Contains(body, "not saved") {
		t.Fatal(body)
	}
	noKeyMaterial(t, "response", body)
	var list itemsOut[store.Credential]
	e.api("GET", "/api/credentials", "", http.StatusOK, &list)
	if len(list.Items) != 0 {
		t.Fatalf("refused key kept: %+v", list.Items)
	}
	// Engine down: not kept either.
	f.SetCredentialsError(status.Error(codes.Unavailable, "down"))
	body = e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusServiceUnavailable, nil)
	if errCode(t, body) != codeEngineUnavailable {
		t.Fatal(body)
	}
	e.api("GET", "/api/credentials", "", http.StatusOK, &list)
	if len(list.Items) != 0 {
		t.Fatal("unverified key kept")
	}
	// Accepted: kept.
	f.SetCredentialsError(nil)
	e.api("POST", "/api/credentials", credBody("binance", "main", fakeKey, fakeSec), http.StatusCreated, nil)
	e.api("GET", "/api/credentials", "", http.StatusOK, &list)
	if len(list.Items) != 1 {
		t.Fatalf("got %d", len(list.Items))
	}
	noKeyMaterial(t, "logs", e.logs.String())
}

func TestValidateMainnetLoweredCap(t *testing.T) {
	c := decimal.NewFromInt(20)
	if err := validateMainnet("trend_vol", "BTCUSDT", "live", decimal.RequireFromString("20"), c); err != nil {
		t.Fatal(err)
	}
	err := validateMainnet("trend_vol", "BTCUSDT", "live", decimal.RequireFromString("20.01"), c)
	if err == nil || !strings.Contains(err.Error(), "at most 20 USDT") {
		t.Fatalf("got %v", err)
	}
	a := &api{}
	a.Cfg.MainnetCapQuote = c
	if !a.mainnetCap().Equal(c) || !(&api{}).mainnetCap().Equal(decimal.NewFromInt(25)) {
		t.Fatal("mainnetCap")
	}
}
