// Package httpapi serves the C7 HTTP API.
package httpapi

import (
	"log/slog"
	"net/http"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/crypto"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/jobs"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

// Deps are the router's collaborators.
type Deps struct {
	Store   *store.Store
	Engine  grpcclient.Engine
	Hub     *ws.Hub
	Status  *grpcclient.StatusTracker
	Markets *grpcclient.MarketManager
	Jobs    *jobs.Runner
	Cfg     config.Config
	Log     *slog.Logger
	// Metrics records per-route request counts and durations; nil = off.
	Metrics *metrics.Metrics
	// Box seals exchange credentials; nil makes POST /api/credentials fail with 500.
	Box *crypto.Box
	// Pusher pushes credentials to the engine after a create; nil = built from Engine, Store, Box.
	Pusher *grpcclient.CredentialPusher
}

type api struct{ Deps }

// NewRouter builds the handler: recover → request id → access log → CORS → mux (auth per route).
func NewRouter(d Deps) http.Handler {
	if d.Log == nil {
		d.Log = slog.Default()
	}
	if d.Pusher == nil && d.Box != nil {
		d.Pusher = grpcclient.NewCredentialPusher(d.Engine, d.Store, d.Box, d.Log)
	}
	a := &api{d}
	mux := http.NewServeMux()
	authed := auth.Middleware(d.Cfg.JWTSecret)
	// Every route is labelled with its own pattern (never the raw path); metrics wrap auth so
	// 401s are counted too.
	handle := func(pattern string, h http.Handler) { mux.Handle(pattern, d.Metrics.HTTPMiddleware(pattern, h)) }
	protect := func(pattern string, h http.HandlerFunc) { handle(pattern, authed(h)) }

	handle("POST /api/auth/login", http.HandlerFunc(a.login))
	handle("GET /api/health", http.HandlerFunc(a.health))
	var onSub func(symbol, interval string, delta int)
	if d.Markets != nil {
		onSub = d.Markets.Ref
	}
	handle("GET /api/ws", d.Hub.Handler(d.Cfg.JWTSecret, d.Cfg.CORSOrigin, func() any { return d.Status.Get() }, onSub))

	protect("GET /api/status", a.status)
	protect("GET /api/strategies", a.listStrategies)
	protect("POST /api/strategies", a.createStrategy)
	protect("GET /api/strategies/{id}", a.getStrategy)
	protect("PUT /api/strategies/{id}", a.updateStrategy)
	protect("DELETE /api/strategies/{id}", a.deleteStrategy)
	protect("POST /api/strategies/{id}/start", a.startStrategy)
	protect("POST /api/strategies/{id}/stop", a.stopStrategy)
	protect("GET /api/orders", a.listOrders)
	protect("GET /api/fills", a.listFills)
	protect("GET /api/positions", a.listPositions)
	protect("GET /api/candles", a.listCandles)
	protect("POST /api/backtests", a.createBacktest)
	protect("GET /api/backtests", a.listBacktests)
	protect("GET /api/backtests/{id}", a.getBacktest)
	protect("GET /api/backtests/{id}/equity", a.backtestEquity)
	protect("GET /api/backtests/{id}/fills", a.backtestFills)
	protect("POST /api/backtests/{id}/cancel", a.cancelBacktest)
	protect("POST /api/halt", a.halt)
	protect("POST /api/resume", a.resume)
	protect("GET /api/credentials", a.listCredentials)
	protect("POST /api/credentials", a.createCredential)
	protect("DELETE /api/credentials/{id}", a.deleteCredential)
	protect("GET /api/lab/summary", a.labSummary)
	handle("/", http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { notFound(w, "route") }))

	var h http.Handler = mux
	h = corsMW(d.Cfg.CORSOrigin)(h)
	h = accessLogMW(d.Log)(h)
	h = requestIDMW(h)
	h = recoverMW(d.Log)(h)
	return h
}
