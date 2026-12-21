// Command makerbook-api is the makerbook HTTP/WS API: auth, strategies, backtest jobs, engine
// event persistence and fan-out. It is the only Postgres client.
package main

import (
	"context"
	"errors"
	"fmt"
	"log/slog"
	"net"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/google/uuid"
	"github.com/prometheus/client_golang/prometheus"

	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/crypto"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/httpapi"
	"github.com/nielwyn/makerbook/api/internal/jobs"
	"github.com/nielwyn/makerbook/api/internal/metrics"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

func main() {
	// --healthcheck: probe this API's own /api/health and exit 0/1. Used by the container
	// HEALTHCHECK (distroless has no curl/wget).
	if len(os.Args) == 2 && os.Args[1] == "--healthcheck" {
		os.Exit(healthcheck(os.Getenv, &http.Client{Timeout: 3 * time.Second}))
	}
	if err := run(); err != nil {
		slog.Error("makerbook-api failed", "err", err)
		os.Exit(1)
	}
}

// healthURL derives the local health URL from MAKERBOOK_API_LISTEN (C8 default 127.0.0.1:8080).
// An unspecified host (0.0.0.0, ::, empty) is probed on 127.0.0.1.
func healthURL(getenv func(string) string) (string, error) {
	listen := strings.TrimSpace(getenv("MAKERBOOK_API_LISTEN"))
	if listen == "" {
		listen = "127.0.0.1:8080"
	}
	host, port, err := net.SplitHostPort(listen)
	if err != nil {
		return "", fmt.Errorf("healthcheck: MAKERBOOK_API_LISTEN %q: %w", listen, err)
	}
	if ip := net.ParseIP(host); host == "" || (ip != nil && ip.IsUnspecified()) {
		host = "127.0.0.1"
	}
	return "http://" + net.JoinHostPort(host, port) + "/api/health", nil
}

// healthcheck GETs /api/health and returns the process exit code: 0 on HTTP 2xx, else 1.
func healthcheck(getenv func(string) string, client *http.Client) int {
	url, err := healthURL(getenv)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	resp, err := client.Get(url)
	if err != nil {
		fmt.Fprintln(os.Stderr, "healthcheck:", err)
		return 1
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode < 200 || resp.StatusCode > 299 {
		fmt.Fprintln(os.Stderr, "healthcheck: status", resp.StatusCode)
		return 1
	}
	return 0
}

func newLogger(cfg config.Config) *slog.Logger {
	var lvl slog.Level
	if err := lvl.UnmarshalText([]byte(strings.ToUpper(cfg.LogLevel))); err != nil {
		lvl = slog.LevelInfo
	}
	opts := &slog.HandlerOptions{Level: lvl}
	if cfg.LogFormat == "text" {
		return slog.New(slog.NewTextHandler(os.Stderr, opts))
	}
	return slog.New(slog.NewJSONHandler(os.Stderr, opts))
}

func run() error {
	cfg, err := config.Load(os.Getenv)
	if err != nil {
		return err
	}
	log := newLogger(cfg)
	slog.SetDefault(log)
	box, err := crypto.NewBox(cfg.KeyEncryptionKey)
	if err != nil {
		return err
	}

	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()

	pool, err := store.NewPool(ctx, cfg.DatabaseURL)
	if err != nil {
		return err
	}
	defer pool.Close()
	if err := store.Migrate(ctx, pool); err != nil {
		return err
	}
	s := store.New(pool)
	if cfg.BootstrapEmail != "" && cfg.BootstrapPassword != "" {
		if err := s.EnsureBootstrapUser(ctx, cfg.BootstrapEmail, cfg.BootstrapPassword); err != nil {
			return err
		}
	}
	if n, err := s.FailRunningOnStartup(ctx); err != nil {
		return err
	} else if n > 0 {
		log.Warn("marked interrupted backtests failed", "count", n)
	}

	engine, err := grpcclient.Dial(cfg.EngineAddr)
	if err != nil {
		return err
	}
	defer func() { _ = engine.Close() }()

	hub := ws.NewHub(log)
	tracker := grpcclient.NewStatusTracker()
	markets := grpcclient.NewMarketManager(engine, s, hub)
	runner := jobs.NewRunner(engine, s, hub)
	// Testnet credentials: pushed at startup, after every create and on every engine (re)connect.
	pusher := grpcclient.NewCredentialPusher(engine, s, box, log)
	tracker.OnConnect(pusher.Hook(ctx))
	// The kill switch lives in engine memory: re-assert a recorded halt after an engine restart.
	tracker.OnConnect(grpcclient.HaltRestoreHook(ctx, engine, s, log))

	// Prometheus metrics on their own listener (MAKERBOOK_METRICS_LISTEN, unset = off).
	reg := prometheus.NewRegistry()
	m := metrics.New(reg)
	m.SetEngineConnected(func() bool { return tracker.Get().Connected })
	m.SetWSClients(hub.Clients)
	m.SetBadEvents(grpcclient.BadEvents)
	grpcclient.SetMetrics(m)
	runner.SetMetrics(m)
	metricsAddr := strings.TrimSpace(os.Getenv("MAKERBOOK_METRICS_LISTEN"))

	var wg sync.WaitGroup
	if metricsAddr != "" {
		wg.Add(1)
		go func() {
			defer wg.Done()
			log.Info("metrics listening", "addr", metricsAddr)
			if err := metrics.Serve(ctx, metricsAddr, reg); err != nil {
				log.Error("metrics listener failed", "addr", metricsAddr, "err", err)
			}
		}()
	}
	deps := httpapi.Deps{
		Store: s, Engine: engine, Hub: hub, Status: tracker, Markets: markets, Jobs: runner, Cfg: cfg, Log: log,
		Metrics: m, Box: box, Pusher: pusher,
	}
	// After an engine restart, re-start the strategies that were running and the owner did not stop.
	tracker.OnEngineRestart(httpapi.NewResumer(deps).Hook(ctx))
	for _, fn := range []func(){
		func() { _ = pusher.Push(ctx, uuid.Nil) },
		func() { grpcclient.RunEventConsumer(ctx, engine, s, hub, tracker) },
		func() { markets.Run(ctx) },
		func() { grpcclient.RunStatusPoller(ctx, engine, tracker, hub) },
		func() { runner.Run(ctx) },
	} {
		wg.Add(1)
		go func() { defer wg.Done(); fn() }()
	}

	srv := &http.Server{
		Addr:              cfg.APIListen,
		ReadHeaderTimeout: 10 * time.Second,
		Handler:           httpapi.NewRouter(deps),
	}
	errc := make(chan error, 1)
	go func() {
		log.Info("makerbook-api listening", "addr", cfg.APIListen, "engine", cfg.EngineAddr)
		errc <- srv.ListenAndServe()
	}()

	select {
	case err := <-errc:
		if !errors.Is(err, http.ErrServerClosed) {
			stop()
			wg.Wait()
			return err
		}
	case <-ctx.Done():
	}
	log.Info("shutting down")
	sctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	err = srv.Shutdown(sctx)
	stop()
	wg.Wait()
	if err != nil {
		return err
	}
	log.Info("stopped")
	return nil
}
