// Package metrics holds the API's Prometheus collectors and serves them on a separate
// listener (MAKERBOOK_METRICS_LISTEN).
//
// Floats in this package are metric values (seconds, counts), never money. Labels are bounded:
// route = ServeMux pattern (never the raw path), C1 event kinds, backtest statuses,
// auto-resume results.
// Every method is safe on a nil *Metrics (no-op), so instrumented code needs no nil checks.
package metrics

import (
	"bufio"
	"context"
	"errors"
	"net"
	"net/http"
	"strconv"
	"sync/atomic"
	"time"

	"github.com/prometheus/client_golang/prometheus"
	"github.com/prometheus/client_golang/prometheus/promhttp"
)

// Metrics are the API collectors.
type Metrics struct {
	httpRequests     *prometheus.CounterVec
	httpDuration     *prometheus.HistogramVec
	streamReconnects prometheus.Counter
	backtests        *prometheus.CounterVec
	eventsPersisted  *prometheus.CounterVec
	autoResume       *prometheus.CounterVec

	engineConnected atomic.Pointer[func() bool]
	wsClients       atomic.Pointer[func() int]
	badEvents       atomic.Pointer[func() uint64]
}

// New registers every API metric in reg.
func New(reg prometheus.Registerer) *Metrics {
	m := &Metrics{
		httpRequests: prometheus.NewCounterVec(prometheus.CounterOpts{
			Name: "makerbook_api_http_requests_total",
			Help: "HTTP requests by route pattern, method and status.",
		}, []string{"route", "method", "status"}),
		httpDuration: prometheus.NewHistogramVec(prometheus.HistogramOpts{
			Name:    "makerbook_api_http_request_duration_seconds",
			Help:    "HTTP request duration by route pattern (WebSocket upgrades excluded).",
			Buckets: []float64{0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1, 2.5, 5, 10},
		}, []string{"route"}),
		streamReconnects: prometheus.NewCounter(prometheus.CounterOpts{
			Name: "makerbook_api_event_stream_reconnects_total",
			Help: "Engine StreamEvents re-subscriptions.",
		}),
		backtests: prometheus.NewCounterVec(prometheus.CounterOpts{
			Name: "makerbook_api_backtests_total",
			Help: "Backtest runs entering a status (running, done, failed, canceled).",
		}, []string{"status"}),
		eventsPersisted: prometheus.NewCounterVec(prometheus.CounterOpts{
			Name: "makerbook_api_events_persisted_total",
			Help: "Engine events newly persisted, by kind.",
		}, []string{"kind"}),
		autoResume: prometheus.NewCounterVec(prometheus.CounterOpts{
			Name: "makerbook_api_strategy_auto_resume_total",
			Help: "Strategies considered for auto-resume after an engine restart, by result (started, skipped, failed).",
		}, []string{"result"}),
	}
	reg.MustRegister(
		m.httpRequests, m.httpDuration, m.streamReconnects, m.backtests, m.eventsPersisted, m.autoResume,
		prometheus.NewGaugeFunc(prometheus.GaugeOpts{
			Name: "makerbook_api_engine_connected",
			Help: "1 when the engine is reachable.",
		}, func() float64 {
			if f := m.engineConnected.Load(); f != nil && (*f)() {
				return 1
			}
			return 0
		}),
		prometheus.NewGaugeFunc(prometheus.GaugeOpts{
			Name: "makerbook_api_ws_clients",
			Help: "Connected browser WebSocket clients.",
		}, func() float64 {
			if f := m.wsClients.Load(); f != nil {
				return float64((*f)())
			}
			return 0
		}),
		prometheus.NewCounterFunc(prometheus.CounterOpts{
			Name: "makerbook_api_bad_events_total",
			Help: "Engine events skipped because they could not be converted or stored.",
		}, func() float64 {
			if f := m.badEvents.Load(); f != nil {
				return float64((*f)())
			}
			return 0
		}),
	)
	return m
}

// SetEngineConnected sets the source of makerbook_api_engine_connected (read at scrape time).
func (m *Metrics) SetEngineConnected(f func() bool) {
	if m != nil && f != nil {
		m.engineConnected.Store(&f)
	}
}

// SetWSClients sets the source of makerbook_api_ws_clients (read at scrape time).
func (m *Metrics) SetWSClients(f func() int) {
	if m != nil && f != nil {
		m.wsClients.Store(&f)
	}
}

// SetBadEvents sets the source of makerbook_api_bad_events_total (read at scrape time).
func (m *Metrics) SetBadEvents(f func() uint64) {
	if m != nil && f != nil {
		m.badEvents.Store(&f)
	}
}

// EventStreamReconnect counts one StreamEvents re-subscription.
func (m *Metrics) EventStreamReconnect() {
	if m != nil {
		m.streamReconnects.Inc()
	}
}

// EventPersisted counts one newly persisted engine event of a C1 kind.
func (m *Metrics) EventPersisted(kind string) {
	if m != nil && kind != "" {
		m.eventsPersisted.WithLabelValues(kind).Inc()
	}
}

// AutoResume counts one strategy auto-resume outcome: started, skipped or failed.
func (m *Metrics) AutoResume(result string) {
	if m != nil && result != "" {
		m.autoResume.WithLabelValues(result).Inc()
	}
}

// Backtest counts a run entering status (a C1 backtest status).
func (m *Metrics) Backtest(status string) {
	if m != nil && status != "" {
		m.backtests.WithLabelValues(status).Inc()
	}
}

// HTTPMiddleware records requests and durations of one route under its ServeMux pattern.
// A nil *Metrics returns next unchanged.
func (m *Metrics) HTTPMiddleware(pattern string, next http.Handler) http.Handler {
	if m == nil {
		return next
	}
	dur := m.httpDuration.WithLabelValues(pattern)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		start := time.Now()
		sw := &statusWriter{ResponseWriter: w}
		defer func() {
			st := sw.status
			if st == 0 {
				st = http.StatusOK
			}
			m.httpRequests.WithLabelValues(pattern, r.Method, strconv.Itoa(st)).Inc()
			// Long-lived WebSocket connections would swamp the latency histogram.
			if st != http.StatusSwitchingProtocols {
				dur.Observe(time.Since(start).Seconds())
			}
		}()
		next.ServeHTTP(sw, r)
	})
}

// statusWriter records the status; it passes through Flush and Hijack (WebSockets).
type statusWriter struct {
	http.ResponseWriter
	status int
}

func (w *statusWriter) WriteHeader(code int) {
	if w.status == 0 {
		w.status = code
	}
	w.ResponseWriter.WriteHeader(code)
}

func (w *statusWriter) Write(b []byte) (int, error) {
	if w.status == 0 {
		w.status = http.StatusOK
	}
	return w.ResponseWriter.Write(b)
}

func (w *statusWriter) Flush() {
	if f, ok := w.ResponseWriter.(http.Flusher); ok {
		f.Flush()
	}
}

func (w *statusWriter) Hijack() (net.Conn, *bufio.ReadWriter, error) {
	h, ok := w.ResponseWriter.(http.Hijacker)
	if !ok {
		return nil, nil, errors.New("hijack not supported")
	}
	if w.status == 0 {
		w.status = http.StatusSwitchingProtocols
	}
	return h.Hijack()
}

func (w *statusWriter) Unwrap() http.ResponseWriter { return w.ResponseWriter }

// Handler serves reg in the Prometheus text format.
func Handler(reg *prometheus.Registry) http.Handler {
	mux := http.NewServeMux()
	mux.Handle("GET /metrics", promhttp.HandlerFor(reg, promhttp.HandlerOpts{}))
	return mux
}

// Serve exposes GET /metrics for reg on addr until ctx ends (then shuts down, returning nil).
func Serve(ctx context.Context, addr string, reg *prometheus.Registry) error {
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		return err
	}
	return serve(ctx, ln, reg)
}

func serve(ctx context.Context, ln net.Listener, reg *prometheus.Registry) error {
	srv := &http.Server{Handler: Handler(reg), ReadHeaderTimeout: 5 * time.Second}
	errc := make(chan error, 1)
	go func() { errc <- srv.Serve(ln) }()
	select {
	case err := <-errc:
		return err
	case <-ctx.Done():
	}
	sctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	if err := srv.Shutdown(sctx); err != nil {
		return err
	}
	if err := <-errc; err != nil && !errors.Is(err, http.ErrServerClosed) {
		return err
	}
	return nil
}
