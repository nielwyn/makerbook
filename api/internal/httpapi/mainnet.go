package httpapi

import (
	"context"
	"errors"
	"fmt"
	"net/http"

	"github.com/google/uuid"
	"github.com/shopspring/decimal"
	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"
)

// Mainnet (REAL MONEY) rules, approved 2026-12-20 ("yes, approve real money with $25 cap"). The
// engine enforces the same rules authoritatively (engine/bin/engine/src/mainnet.rs); the API
// checks them first so the UI gets friendly errors.
const (
	// mainnetKind is the only strategy kind allowed live on mainnet.
	mainnetKind = "trend_vol"
	// mainnetSymbol is the only symbol allowed live on mainnet.
	mainnetSymbol = "BTCUSDT"
)

// mainnetMaxQuote is the compiled cap: 25 USDT at risk across all strategies.
var mainnetMaxQuote = decimal.NewFromInt(25)

// mainnetCap is the effective cap: the configured (lowered) one, else the compiled 25.
func (a *api) mainnetCap() decimal.Decimal {
	if c := a.Cfg.MainnetCapQuote; c.IsPositive() && !c.GreaterThan(mainnetMaxQuote) {
		return c
	}
	return mainnetMaxQuote
}

// validateMainnet checks a live strategy against the mainnet rules. Paper is unaffected.
func validateMainnet(kind, symbol, mode string, initialQuote, capQuote decimal.Decimal) error {
	if mode != "live" {
		return nil
	}
	if kind != mainnetKind {
		return fmt.Errorf("mainnet (real money): only %s strategies may run live", mainnetKind)
	}
	if symbol != mainnetSymbol {
		return fmt.Errorf("mainnet (real money): only %s may run live", mainnetSymbol)
	}
	if initialQuote.GreaterThan(capQuote) {
		return fmt.Errorf("mainnet (real money): initial_quote_balance must be at most %s USDT", capQuote)
	}
	return nil
}

// liveStrategyActive reports whether another (than except) live strategy of the user is active.
func (a *api) liveStrategyActive(ctx context.Context, userID, except uuid.UUID) (bool, error) {
	all, err := a.Store.ListStrategies(ctx, userID)
	if err != nil {
		return false, err
	}
	for _, s := range all {
		if s.ID == except || s.Mode != "live" {
			continue
		}
		switch s.State {
		case "starting", "running", "stopping":
			return true, nil
		}
	}
	return false, nil
}

// pushMainnetCredential pushes the just-stored credential synchronously; the engine checks the
// key's permissions. On refusal the row is deleted and the reason returned to the user, so an
// unsafe key is never kept. Returns false when it wrote the error response.
func (a *api) pushMainnetCredential(w http.ResponseWriter, r *http.Request, userID, credID uuid.UUID) bool {
	ctx := context.WithoutCancel(r.Context())
	err := a.Pusher.Push(ctx, userID)
	if err == nil {
		return true
	}
	if derr := a.Store.DeleteCredential(ctx, userID, credID); derr != nil {
		a.Log.Error("delete refused mainnet credential", "err", derr, "request_id", requestID(r.Context()))
	}
	var gs interface{ GRPCStatus() *status.Status }
	code, msg := codes.Unknown, ""
	if errors.As(err, &gs) {
		code, msg = gs.GRPCStatus().Code(), gs.GRPCStatus().Message()
	}
	switch code {
	case codes.FailedPrecondition, codes.InvalidArgument:
		badRequest(w, "key refused, not saved: "+msg+
			" (create a key with only spot trading enabled; withdrawals must be off; restrict it to your IP)")
	default:
		writeError(w, http.StatusServiceUnavailable, codeEngineUnavailable,
			"engine could not verify the key; not saved, try again")
	}
	return false
}
