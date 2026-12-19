// Package crypto seals exchange credentials at rest with AES-256-GCM (MAKERBOOK_KEY_ENCRYPTION_KEY).
package crypto

import (
	"crypto/aes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/base64"
	"errors"
	"fmt"
)

const (
	// KeySize is the AES-256 key length in bytes.
	KeySize = 32
	// NonceSize is the GCM nonce length prepended to every sealed value.
	NonceSize = 12
	// Overhead is the bytes Seal adds to the plaintext: nonce + GCM tag.
	Overhead = NonceSize + 16
)

// ErrOpen means a sealed value could not be authenticated (wrong key, wrong aad or tampered).
var ErrOpen = errors.New("crypto: cannot open sealed value")

// Box seals and opens values with one AES-256-GCM key. Safe for concurrent use. It never prints
// its key.
type Box struct {
	aead cipher.AEAD
}

// NewBox builds a Box from a standard base64 key that must decode to exactly 32 bytes.
func NewBox(keyB64 string) (*Box, error) {
	key, err := base64.StdEncoding.DecodeString(keyB64)
	if err != nil {
		return nil, errors.New("crypto: key is not valid base64")
	}
	defer clear(key)
	if len(key) != KeySize {
		return nil, fmt.Errorf("crypto: key must be %d bytes, got %d", KeySize, len(key))
	}
	block, err := aes.NewCipher(key)
	if err != nil {
		return nil, fmt.Errorf("crypto: new cipher: %w", err)
	}
	aead, err := cipher.NewGCMWithNonceSize(block, NonceSize)
	if err != nil {
		return nil, fmt.Errorf("crypto: new gcm: %w", err)
	}
	return &Box{aead: aead}, nil
}

// String redacts the box so it can be printed safely.
func (b *Box) String() string { return "crypto.Box{***}" }

// GoString redacts the box for %#v.
func (b *Box) GoString() string { return b.String() }

// Seal returns nonce(12, crypto/rand) || ciphertext || tag, authenticating aad.
func (b *Box) Seal(plaintext, aad []byte) ([]byte, error) {
	out := make([]byte, NonceSize, NonceSize+len(plaintext)+b.aead.Overhead())
	if _, err := rand.Read(out); err != nil {
		return nil, fmt.Errorf("crypto: nonce: %w", err)
	}
	return b.aead.Seal(out, out[:NonceSize], plaintext, aad), nil
}

// Open reverses Seal. Any authentication failure returns ErrOpen (no detail, no key bytes).
func (b *Box) Open(sealed, aad []byte) ([]byte, error) {
	if len(sealed) < Overhead {
		return nil, ErrOpen
	}
	pt, err := b.aead.Open(nil, sealed[:NonceSize], sealed[NonceSize:], aad)
	if err != nil {
		return nil, ErrOpen
	}
	return pt, nil
}
