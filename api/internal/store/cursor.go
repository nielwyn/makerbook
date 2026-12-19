package store

import (
	"encoding/base64"
	"errors"
	"fmt"
	"strconv"
	"strings"

	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgtype"
)

// ErrInvalidCursor means a list cursor is malformed (C7: 400 bad_request).
var ErrInvalidCursor = errors.New("invalid cursor")

// EncodeCursor builds the opaque C7 list cursor: base64url (no padding) of "<ms>:<pk>",
// the (time_ms, primary key) of the last item on a page.
func EncodeCursor(ms int64, pk string) string {
	return base64.RawURLEncoding.EncodeToString([]byte(strconv.FormatInt(ms, 10) + ":" + pk))
}

// DecodeCursor parses a cursor from EncodeCursor. Any malformed input wraps ErrInvalidCursor.
func DecodeCursor(s string) (ms int64, pk string, err error) {
	raw, err := base64.RawURLEncoding.DecodeString(s)
	if err != nil {
		return 0, "", fmt.Errorf("decode cursor: %w", ErrInvalidCursor)
	}
	msPart, pk, ok := strings.Cut(string(raw), ":")
	if !ok || pk == "" {
		return 0, "", fmt.Errorf("decode cursor: %w", ErrInvalidCursor)
	}
	ms, err = strconv.ParseInt(msPart, 10, 64)
	if err != nil || ms < 0 {
		return 0, "", fmt.Errorf("decode cursor: %w", ErrInvalidCursor)
	}
	return ms, pk, nil
}

// textCursor decodes a cursor whose primary key is text (orders.client_order_id).
// "" = first page (NULL bounds).
func textCursor(s string) (pgtype.Timestamptz, pgtype.Text, error) {
	if s == "" {
		return pgtype.Timestamptz{}, pgtype.Text{}, nil
	}
	ms, pk, err := DecodeCursor(s)
	if err != nil {
		return pgtype.Timestamptz{}, pgtype.Text{}, err
	}
	return msToTS(ms), pgtype.Text{String: pk, Valid: true}, nil
}

// int8Cursor decodes a cursor whose primary key is a bigint row id (fills.id).
func int8Cursor(s string) (pgtype.Timestamptz, pgtype.Int8, error) {
	if s == "" {
		return pgtype.Timestamptz{}, pgtype.Int8{}, nil
	}
	ms, pk, err := DecodeCursor(s)
	if err != nil {
		return pgtype.Timestamptz{}, pgtype.Int8{}, err
	}
	id, err := strconv.ParseInt(pk, 10, 64)
	if err != nil {
		return pgtype.Timestamptz{}, pgtype.Int8{}, fmt.Errorf("cursor row id: %w", ErrInvalidCursor)
	}
	return msToTS(ms), pgtype.Int8{Int64: id, Valid: true}, nil
}

// uuidCursor decodes a cursor whose primary key is a UUID (backtest_runs.id).
func uuidCursor(s string) (pgtype.Timestamptz, uuid.NullUUID, error) {
	if s == "" {
		return pgtype.Timestamptz{}, uuid.NullUUID{}, nil
	}
	ms, pk, err := DecodeCursor(s)
	if err != nil {
		return pgtype.Timestamptz{}, uuid.NullUUID{}, err
	}
	id, err := uuid.Parse(pk)
	if err != nil {
		return pgtype.Timestamptz{}, uuid.NullUUID{}, fmt.Errorf("cursor id: %w", ErrInvalidCursor)
	}
	return msToTS(ms), uuid.NullUUID{UUID: id, Valid: true}, nil
}
