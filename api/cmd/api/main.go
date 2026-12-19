// Command makerbook-api is the makerbook HTTP/WS API: auth, strategies, backtest jobs, engine
// event persistence and fan-out. It is the only Postgres client.
package main

import (
	"context"
	"errors"
	"log/slog"
	"net/http"
	"os"
	"os/signal"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/nielwyn/makerbook/api/internal/config"
	"github.com/nielwyn/makerbook/api/internal/grpcclient"
	"github.com/nielwyn/makerbook/api/internal/httpapi"
	"github.com/nielwyn/makerbook/api/internal/jobs"
	"github.com/nielwyn/makerbook/api/internal/store"
	"github.com/nielwyn/makerbook/api/internal/ws"
)

func main() {
	if err := run(); err != nil {
		slog.Error("makerbook-api failed", "err", err)
		os.Exit(1)
	}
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

	var wg sync.WaitGroup
	for _, fn := range []func(){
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
		Handler: httpapi.NewRouter(httpapi.Deps{
			Store: s, Engine: engine, Hub: hub, Status: tracker, Markets: markets, Jobs: runner, Cfg: cfg, Log: log,
		}),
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
