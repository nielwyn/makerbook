package httpapi

import (
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
)

// maxBody is the request body limit.
const maxBody = 1 << 20

type loginIn struct {
	Email    string `json:"email"`
	Password string `json:"password"`
}

type loginOut struct {
	Token     string `json:"token"`
	ExpiresMs int64  `json:"expires_ms"`
}

// strategyIn is the C7 StrategyIn body (mode optional → MAKERBOOK_MODE).
type strategyIn struct {
	Name                string          `json:"name"`
	Kind                string          `json:"kind"`
	Symbol              string          `json:"symbol"`
	Interval            string          `json:"interval"`
	Mode                *string         `json:"mode"`
	Params              json.RawMessage `json:"params"`
	RiskLimits          json.RawMessage `json:"risk_limits"`
	InitialQuoteBalance *Dec            `json:"initial_quote_balance"`
}

// backtestIn is the C7 BacktestIn body.
type backtestIn struct {
	Kind         string          `json:"kind"`
	Symbol       string          `json:"symbol"`
	Interval     string          `json:"interval"`
	Params       json.RawMessage `json:"params"`
	RiskLimits   json.RawMessage `json:"risk_limits"`
	StartMs      *int64          `json:"start_ms"`
	EndMs        *int64          `json:"end_ms"`
	InitialQuote *Dec            `json:"initial_quote"`
	FeeMakerBps  *Dec            `json:"fee_maker_bps"`
	FeeTakerBps  *Dec            `json:"fee_taker_bps"`
	SlippageBps  *Dec            `json:"slippage_bps"`
}

type stopIn struct {
	CancelOpenOrders bool `json:"cancel_open_orders"`
}

type reasonIn struct {
	Reason string `json:"reason"`
}

type haltOut struct {
	CanceledOrders    uint32 `json:"canceled_orders"`
	StoppedStrategies uint32 `json:"stopped_strategies"`
}

type healthOut struct {
	Status string `json:"status"`
	Engine any    `json:"engine"`
	// Venue is "testnet" or "mainnet" (C8 MAKERBOOK_VENUE); the UI shows the real-money banner on
	// mainnet (approved 2026-12-20).
	Venue string `json:"venue"`
	// MainnetCapQuote is the real at-risk cap in USDT (decimal string); only set on mainnet
	// (approved 2026-12-20, mainnet support).
	MainnetCapQuote string `json:"mainnet_cap_quote,omitempty"`
}

// itemsOut is an unpaginated list.
type itemsOut[T any] struct {
	Items []T `json:"items"`
}

// pageOut is a paginated list.
type pageOut[T any] struct {
	Items      []T     `json:"items"`
	NextCursor *string `json:"next_cursor"`
}

func items[T any](v []T) itemsOut[T] {
	if v == nil {
		v = []T{}
	}
	return itemsOut[T]{Items: v}
}

func page[T any](v []T, next *string) pageOut[T] {
	if v == nil {
		v = []T{}
	}
	return pageOut[T]{Items: v, NextCursor: next}
}

// decode reads a ≤ 1 MiB JSON body into dst, rejecting unknown fields and trailing data.
// allowEmpty accepts an empty body (dst unchanged).
func decode(w http.ResponseWriter, r *http.Request, dst any, allowEmpty bool) error {
	dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxBody))
	dec.DisallowUnknownFields()
	if err := dec.Decode(dst); err != nil {
		if errors.Is(err, io.EOF) {
			if allowEmpty {
				return nil
			}
			return errors.New("request body is empty")
		}
		var mbe *http.MaxBytesError
		if errors.As(err, &mbe) {
			return errors.New("request body too large")
		}
		return fmt.Errorf("invalid JSON body: %v", err)
	}
	if dec.More() {
		return errors.New("invalid JSON body: trailing data")
	}
	if _, err := dec.Token(); !errors.Is(err, io.EOF) {
		return errors.New("invalid JSON body: trailing data")
	}
	return nil
}
