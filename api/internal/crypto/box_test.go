package crypto

import (
	"bytes"
	"encoding/base64"
	"errors"
	"fmt"
	"strings"
	"testing"
)

func testKey(fill byte, n int) string {
	return base64.StdEncoding.EncodeToString(bytes.Repeat([]byte{fill}, n))
}

func newTestBox(t *testing.T) *Box {
	t.Helper()
	b, err := NewBox(testKey(7, KeySize))
	if err != nil {
		t.Fatal(err)
	}
	return b
}

func TestNewBox(t *testing.T) {
	tests := []struct {
		name    string
		key     string
		wantErr string
	}{
		{"ok", testKey(1, 32), ""},
		{"short", testKey(1, 16), "must be 32 bytes, got 16"},
		{"long", testKey(1, 33), "must be 32 bytes, got 33"},
		{"empty", "", "must be 32 bytes, got 0"},
		{"not base64", "!!not-base64!!", "not valid base64"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			b, err := NewBox(tt.key)
			if tt.wantErr == "" {
				if err != nil || b == nil {
					t.Fatalf("box %v err %v", b, err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tt.wantErr) {
				t.Fatalf("err %v, want %q", err, tt.wantErr)
			}
		})
	}
}

func TestSealOpenRoundTrip(t *testing.T) {
	b := newTestBox(t)
	aad := []byte("0123456789abcdef")
	for _, pt := range [][]byte{[]byte("FAKEFAKEFAKEFAKEFAKE"), {}, bytes.Repeat([]byte("z"), 256)} {
		sealed, err := b.Seal(pt, aad)
		if err != nil {
			t.Fatal(err)
		}
		if len(sealed) != len(pt)+Overhead {
			t.Fatalf("sealed len %d want %d", len(sealed), len(pt)+Overhead)
		}
		if len(pt) > 0 && bytes.Contains(sealed, pt) {
			t.Fatal("plaintext visible in sealed value")
		}
		got, err := b.Open(sealed, aad)
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Equal(got, pt) {
			t.Fatalf("round trip %q want %q", got, pt)
		}
	}
}

func TestOpenRejects(t *testing.T) {
	b := newTestBox(t)
	aad := []byte("credential-id-01")
	sealed, err := b.Seal([]byte("FAKEFAKEFAKEFAKEFAKE"), aad)
	if err != nil {
		t.Fatal(err)
	}
	other, err := NewBox(testKey(9, KeySize))
	if err != nil {
		t.Fatal(err)
	}
	tamper := func(i int) []byte {
		c := append([]byte(nil), sealed...)
		c[i] ^= 0x01
		return c
	}
	tests := []struct {
		name   string
		box    *Box
		sealed []byte
		aad    []byte
	}{
		{"wrong aad", b, sealed, []byte("credential-id-02")},
		{"nil aad", b, sealed, nil},
		{"tampered nonce", b, tamper(0), aad},
		{"tampered ciphertext", b, tamper(NonceSize + 1), aad},
		{"tampered tag", b, tamper(len(sealed) - 1), aad},
		{"truncated", b, sealed[:Overhead-1], aad},
		{"wrong key", other, sealed, aad},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			pt, err := tt.box.Open(tt.sealed, tt.aad)
			if !errors.Is(err, ErrOpen) || pt != nil {
				t.Fatalf("open = %q, %v; want ErrOpen", pt, err)
			}
		})
	}
}

func TestSealNonceDiffers(t *testing.T) {
	b := newTestBox(t)
	seen := map[string]bool{}
	for range 64 {
		s, err := b.Seal([]byte("same plaintext"), []byte("aad"))
		if err != nil {
			t.Fatal(err)
		}
		n := string(s[:NonceSize])
		if seen[n] {
			t.Fatal("nonce reused")
		}
		seen[n] = true
	}
}

func TestBoxStringRedacts(t *testing.T) {
	b := newTestBox(t)
	for _, s := range []string{fmt.Sprint(b), fmt.Sprintf("%v", b), fmt.Sprintf("%#v", b), fmt.Sprintf("%+v", b)} {
		if s != "crypto.Box{***}" {
			t.Fatalf("printed %q", s)
		}
	}
}
