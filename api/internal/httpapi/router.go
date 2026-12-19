// Package httpapi serves the C7 HTTP API (every route except /api/credentials, step 10).
package httpapi

import (
	"log/slog"
	"net/http"

	"github.com/nielwyn/makerbook/api/internal/auth"
	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/jobs"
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
}

type api struct{ Deps }

// NewRouter builds the handler: recover → request id → access log → CORS → mux (auth per route).
func NewRouter(d Deps) http.Handler {
	if d.Log == nil {
		d.Log = slog.Default()
	}
	a := &api{d}
	mux := http.NewServeMux()
	authed := auth.Middleware(d.Cfg.JWTSecret)
	protect := func(pattern string, h http.HandlerFunc) { mux.Handle(pattern, authed(h)) }

	mux.HandleFunc("POST /api/auth/login", a.login)
	mux.HandleFunc("GET /api/health", a.health)
	var onSub func(symbol, interval string, delta int)
	if d.Markets != nil {
		onSub = d.Markets.Ref
	}
	mux.Handle("GET /api/ws", d.Hub.Handler(d.Cfg.JWTSecret, d.Cfg.CORSOrigin, func() any { return d.Status.Get() }, onSub))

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
	mux.HandleFunc("/", func(w http.ResponseWriter, _ *http.Request) { notFound(w, "route") })

	var h http.Handler = mux
	h = corsMW(d.Cfg.CORSOrigin)(h)
	h = accessLogMW(d.Log)(h)
	h = requestIDMW(h)
	h = recoverMW(d.Log)(h)
	return h
}
