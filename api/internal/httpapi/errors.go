package httpapi

import (
	"encoding/json"
	"errors"
	"log/slog"
	"net/http"

	"google.golang.org/grpc/codes"
	"google.golang.org/grpc/status"

	"github.com/nielwyn/makerbook/api/internal/store"
)

// C7 error codes.
const (
	codeBadRequest        = "bad_request"
	codeUnauthorized      = "unauthorized"
	codeNotFound          = "not_found"
	codeConflict          = "conflict"
	codeEngineUnavailable = "engine_unavailable"
	codeInternal          = "internal"
)

type errorBody struct {
	Error struct {
		Code    string `json:"code"`
		Message string `json:"message"`
	} `json:"error"`
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func writeError(w http.ResponseWriter, status int, code, msg string) {
	var b errorBody
	b.Error.Code, b.Error.Message = code, msg
	writeJSON(w, status, b)
}

func badRequest(w http.ResponseWriter, msg string) {
	writeError(w, http.StatusBadRequest, codeBadRequest, msg)
}

func invalidCursor(w http.ResponseWriter) {
	writeError(w, http.StatusBadRequest, codeBadRequest, "invalid cursor")
}

func notFound(w http.ResponseWriter, what string) {
	writeError(w, http.StatusNotFound, codeNotFound, what+" not found")
}

func conflict(w http.ResponseWriter, msg string) {
	writeError(w, http.StatusConflict, codeConflict, msg)
}

func internal(w http.ResponseWriter, log *slog.Logger, r *http.Request, op string, err error) {
	log.Error("request failed", "op", op, "err", err, "request_id", requestID(r.Context()))
	writeError(w, http.StatusInternalServerError, codeInternal, "internal error")
}

// storeError maps store sentinels to C7 responses; anything else is a logged 500.
func storeError(w http.ResponseWriter, log *slog.Logger, r *http.Request, what, op string, err error) {
	switch {
	case errors.Is(err, store.ErrNotFound):
		notFound(w, what)
	case errors.Is(err, store.ErrConflict):
		conflict(w, what+" conflicts with its current state")
	default:
		internal(w, log, r, op, err)
	}
}

// engineError maps gRPC status codes to C7 responses (engine messages are user-safe, C4 rule 9).
func engineError(w http.ResponseWriter, log *slog.Logger, r *http.Request, op string, err error) {
	s, _ := status.FromError(err)
	switch s.Code() {
	case codes.InvalidArgument:
		badRequest(w, s.Message())
	case codes.NotFound:
		writeError(w, http.StatusNotFound, codeNotFound, s.Message())
	case codes.FailedPrecondition, codes.AlreadyExists:
		conflict(w, s.Message())
	case codes.Unavailable, codes.DeadlineExceeded, codes.Canceled:
		log.Warn("engine unavailable", "op", op, "err", err, "request_id", requestID(r.Context()))
		writeError(w, http.StatusServiceUnavailable, codeEngineUnavailable, "engine unavailable")
	default:
		internal(w, log, r, op, err)
	}
}
