package metrics

import (
	"context"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"github.com/prometheus/client_golang/prometheus"
)

func scrape(t *testing.T, reg *prometheus.Registry) string {
	t.Helper()
	rec := httptest.NewRecorder()
	Handler(reg).ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/metrics", nil))
	if rec.Code != http.StatusOK {
		t.Fatalf("scrape status %d", rec.Code)
	}
	return rec.Body.String()
}

func TestHTTPMiddlewareLabelsByPattern(t *testing.T) {
	reg := prometheus.NewRegistry()
	m := New(reg)
	mux := http.NewServeMux()
	for _, p := range []string{"GET /api/strategies/{id}", "POST /api/strategies/{id}/start"} {
		mux.Handle(p, m.HTTPMiddleware(p, http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
			if r.PathValue("id") == "missing" {
				http.Error(w, "nope", http.StatusNotFound)
				return
			}
			_, _ = w.Write([]byte("ok"))
		})))
	}
	srv := httptest.NewServer(mux)
	defer srv.Close()
	for _, tc := range []struct{ method, path string }{
		{http.MethodGet, "/api/strategies/0190a1b2-c3d4-7e5f-8a9b-000000000001"},
		{http.MethodGet, "/api/strategies/0190a1b2-c3d4-7e5f-8a9b-000000000002"},
		{http.MethodGet, "/api/strategies/missing"},
		{http.MethodPost, "/api/strategies/0190a1b2-c3d4-7e5f-8a9b-000000000003/start"},
	} {
		req, _ := http.NewRequest(tc.method, srv.URL+tc.path, nil)
		resp, err := http.DefaultClient.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		_, _ = io.Copy(io.Discard, resp.Body)
		_ = resp.Body.Close()
	}
	out := scrape(t, reg)
	for _, want := range []string{
		`makerbook_api_http_requests_total{method="GET",route="GET /api/strategies/{id}",status="200"} 2`,
		`makerbook_api_http_requests_total{method="GET",route="GET /api/strategies/{id}",status="404"} 1`,
		`makerbook_api_http_requests_total{method="POST",route="POST /api/strategies/{id}/start",status="200"} 1`,
		`makerbook_api_http_request_duration_seconds_count{route="GET /api/strategies/{id}"} 3`,
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q in\n%s", want, out)
		}
	}
	for _, raw := range []string{"0190a1b2", "missing"} {
		if strings.Contains(out, raw) {
			t.Errorf("raw path value %q leaked into labels", raw)
		}
	}
}

func TestCountersAndSources(t *testing.T) {
	reg := prometheus.NewRegistry()
	m := New(reg)
	out := scrape(t, reg)
	for _, want := range []string{
		"makerbook_api_engine_connected 0",
		"makerbook_api_ws_clients 0",
		"makerbook_api_bad_events_total 0",
		"makerbook_api_event_stream_reconnects_total 0",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q", want)
		}
	}
	m.SetEngineConnected(func() bool { return true })
	m.SetWSClients(func() int { return 3 })
	m.SetBadEvents(func() uint64 { return 7 })
	m.EventStreamReconnect()
	m.EventPersisted("fill")
	m.EventPersisted("fill")
	m.EventPersisted("")
	m.Backtest("done")
	m.Backtest("running")
	m.AutoResume("failed")
	out = scrape(t, reg)
	for _, want := range []string{
		"makerbook_api_engine_connected 1",
		"makerbook_api_ws_clients 3",
		"makerbook_api_bad_events_total 7",
		"makerbook_api_event_stream_reconnects_total 1",
		`makerbook_api_events_persisted_total{kind="fill"} 2`,
		`makerbook_api_backtests_total{status="done"} 1`,
		`makerbook_api_backtests_total{status="running"} 1`,
		`makerbook_api_strategy_auto_resume_total{result="failed"} 1`,
	} {
		if !strings.Contains(out, want) {
			t.Errorf("missing %q in\n%s", want, out)
		}
	}
	if strings.Contains(out, `kind=""`) {
		t.Error("empty kind label recorded")
	}
}

func TestNilMetricsIsNoop(t *testing.T) {
	var m *Metrics
	m.SetEngineConnected(func() bool { return true })
	m.SetWSClients(func() int { return 1 })
	m.SetBadEvents(func() uint64 { return 1 })
	m.EventStreamReconnect()
	m.EventPersisted("fill")
	m.Backtest("done")
	m.AutoResume("failed")
	h := http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) { w.WriteHeader(http.StatusTeapot) })
	rec := httptest.NewRecorder()
	m.HTTPMiddleware("GET /x", h).ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/x", nil))
	if rec.Code != http.StatusTeapot {
		t.Fatalf("code %d", rec.Code)
	}
}

func TestServe(t *testing.T) {
	reg := prometheus.NewRegistry()
	New(reg)
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serve(ctx, ln, reg) }()
	base := "http://" + ln.Addr().String()
	resp, err := http.Get(base + "/metrics")
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(resp.Body)
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !strings.Contains(string(body), "makerbook_api_ws_clients") {
		t.Fatalf("status %d body %s", resp.StatusCode, body)
	}
	resp, err = http.Get(base + "/other")
	if err != nil {
		t.Fatal(err)
	}
	_ = resp.Body.Close()
	if resp.StatusCode != http.StatusNotFound {
		t.Fatalf("other path status %d", resp.StatusCode)
	}
	cancel()
	select {
	case err := <-done:
		if err != nil {
			t.Fatalf("serve returned %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("serve did not stop")
	}

	// Serve: busy address → error; free address → stops on ctx.
	busy, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = busy.Close() }()
	if err := Serve(context.Background(), busy.Addr().String(), reg); err == nil {
		t.Fatal("expected bind error")
	}
	ctx2, cancel2 := context.WithCancel(context.Background())
	cancel2()
	if err := Serve(ctx2, "127.0.0.1:0", reg); err != nil {
		t.Fatalf("Serve after cancel: %v", err)
	}
}
