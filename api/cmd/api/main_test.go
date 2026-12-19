package main

import (
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func envMap(m map[string]string) func(string) string { return func(k string) string { return m[k] } }

func TestHealthURL(t *testing.T) {
	tests := []struct {
		name, listen, want string
		wantErr            bool
	}{
		{"default", "", "http://127.0.0.1:8080/api/health", false},
		{"any v4", "0.0.0.0:8080", "http://127.0.0.1:8080/api/health", false},
		{"empty host", ":9000", "http://127.0.0.1:9000/api/health", false},
		{"any v6", "[::]:8081", "http://127.0.0.1:8081/api/health", false},
		{"explicit", "127.0.0.1:7000", "http://127.0.0.1:7000/api/health", false},
		{"bad", "nope", "", true},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			got, err := healthURL(envMap(map[string]string{"MAKERBOOK_API_LISTEN": tt.listen}))
			if (err != nil) != tt.wantErr {
				t.Fatalf("err = %v, wantErr %v", err, tt.wantErr)
			}
			if got != tt.want {
				t.Fatalf("got %q, want %q", got, tt.want)
			}
		})
	}
}

func TestHealthcheck(t *testing.T) {
	tests := []struct {
		name   string
		status int
		want   int
	}{
		{"ok", http.StatusOK, 0},
		{"server error", http.StatusInternalServerError, 1},
		{"not found", http.StatusNotFound, 1},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path != "/api/health" || r.Method != http.MethodGet {
					w.WriteHeader(http.StatusNotFound)
					return
				}
				w.WriteHeader(tt.status)
			}))
			defer srv.Close()
			listen := strings.TrimPrefix(srv.URL, "http://")
			got := healthcheck(envMap(map[string]string{"MAKERBOOK_API_LISTEN": listen}), &http.Client{Timeout: 2 * time.Second})
			if got != tt.want {
				t.Fatalf("exit = %d, want %d", got, tt.want)
			}
		})
	}
	t.Run("unreachable", func(t *testing.T) {
		srv := httptest.NewServer(http.NotFoundHandler())
		listen := strings.TrimPrefix(srv.URL, "http://")
		srv.Close()
		if got := healthcheck(envMap(map[string]string{"MAKERBOOK_API_LISTEN": listen}), &http.Client{Timeout: 2 * time.Second}); got != 1 {
			t.Fatalf("exit = %d, want 1", got)
		}
	})
	t.Run("bad listen", func(t *testing.T) {
		if got := healthcheck(envMap(map[string]string{"MAKERBOOK_API_LISTEN": "nope"}), http.DefaultClient); got != 1 {
			t.Fatalf("exit = %d, want 1", got)
		}
	})
}
