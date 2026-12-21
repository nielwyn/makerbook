// Package config loads the API configuration from MAKERBOOK_* environment variables (C8).
package config

import (
	"encoding/base64"
	"errors"
	"fmt"
	"strings"

	"github.com/shopspring/decimal"
)

// Config is the API process configuration.
type Config struct {
	APIListen         string
	EngineAddr        string
	DatabaseURL       string
	CORSOrigin        string
	LogLevel          string
	LogFormat         string
	DefaultMode       string
	JWTSecret         []byte
	BootstrapEmail    string
	BootstrapPassword string
	// KeyEncryptionKey is MAKERBOOK_KEY_ENCRYPTION_KEY: standard base64 of exactly 32 bytes
	// (AES-256-GCM key for exchange credentials). Required.
	KeyEncryptionKey string
	// Venue is MAKERBOOK_VENUE: "testnet" (default) or "mainnet" (approved 2026-12-20; REAL MONEY,
	// also needs MAKERBOOK_ALLOW_MAINNET=1). On mainnet the API adds the mainnet strategy checks
	// and the UI shows the real-money banner. The engine enforces the same rules on its own.
	Venue string
	// MainnetCapQuote is MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE, same rule as the engine: optional
	// decimal, 0 < v <= 25 (the compiled cap), default 25. Shown by GET /api/health on mainnet.
	MainnetCapQuote decimal.Decimal
}

// MaxMainnetCapQuote is the engine's compiled mainnet cap (USDT at risk).
var MaxMainnetCapQuote = decimal.NewFromInt(25)

func parseMainnetCap(s string) (decimal.Decimal, error) {
	s = strings.TrimSpace(s)
	if s == "" {
		return MaxMainnetCapQuote, nil
	}
	d, err := decimal.NewFromString(s)
	if err != nil {
		return decimal.Decimal{}, fmt.Errorf("config: MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE: invalid decimal %q", s)
	}
	if !d.IsPositive() || d.GreaterThan(MaxMainnetCapQuote) {
		return decimal.Decimal{}, fmt.Errorf("config: MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE must be > 0 and <= %s (compiled cap), got %s", MaxMainnetCapQuote, d)
	}
	return d, nil
}

// IsMainnet reports whether the API serves a mainnet (real money) stack.
func (c Config) IsMainnet() bool { return c.Venue == VenueMainnet }

// Venues (C8 MAKERBOOK_VENUE).
const (
	VenueTestnet = "testnet"
	VenueMainnet = "mainnet"
)

// String redacts secrets so a Config can be printed safely.
func (c Config) String() string {
	return fmt.Sprintf("Config{APIListen:%q EngineAddr:%q DatabaseURL:*** CORSOrigin:%q LogLevel:%q LogFormat:%q DefaultMode:%q JWTSecret:*** BootstrapEmail:%q BootstrapPassword:*** KeyEncryptionKey:*** Venue:%q}",
		c.APIListen, c.EngineAddr, c.CORSOrigin, c.LogLevel, c.LogFormat, c.DefaultMode, c.BootstrapEmail, c.Venue)
}

// GoString redacts secrets for %#v.
func (c Config) GoString() string { return c.String() }

// keyEncryptionKeySize is the decoded length of MAKERBOOK_KEY_ENCRYPTION_KEY in bytes.
const keyEncryptionKeySize = 32

// minJWTSecret is the minimum length of MAKERBOOK_JWT_SECRET in bytes.
const minJWTSecret = 32

// Load reads the configuration via getenv, applying the C8 defaults.
func Load(getenv func(string) string) (Config, error) {
	get := func(name, def string) string {
		if v := getenv(name); v != "" {
			return v
		}
		return def
	}
	c := Config{
		APIListen:         get("MAKERBOOK_API_LISTEN", "127.0.0.1:8080"),
		EngineAddr:        get("MAKERBOOK_ENGINE_ADDR", "127.0.0.1:50051"),
		DatabaseURL:       getenv("MAKERBOOK_DATABASE_URL"),
		CORSOrigin:        get("MAKERBOOK_CORS_ORIGIN", "http://localhost:5173"),
		LogLevel:          get("MAKERBOOK_LOG", "info"),
		LogFormat:         get("MAKERBOOK_LOG_FORMAT", "json"),
		DefaultMode:       get("MAKERBOOK_MODE", "paper"),
		JWTSecret:         []byte(getenv("MAKERBOOK_JWT_SECRET")),
		BootstrapEmail:    getenv("MAKERBOOK_BOOTSTRAP_EMAIL"),
		BootstrapPassword: getenv("MAKERBOOK_BOOTSTRAP_PASSWORD"),
		KeyEncryptionKey:  getenv("MAKERBOOK_KEY_ENCRYPTION_KEY"),
		Venue:             get("MAKERBOOK_VENUE", VenueTestnet),
	}
	if c.DatabaseURL == "" {
		return Config{}, errors.New("config: MAKERBOOK_DATABASE_URL is required")
	}
	if len(c.JWTSecret) == 0 {
		return Config{}, errors.New("config: MAKERBOOK_JWT_SECRET is required")
	}
	if len(c.JWTSecret) < minJWTSecret {
		return Config{}, fmt.Errorf("config: MAKERBOOK_JWT_SECRET must be at least %d bytes", minJWTSecret)
	}
	if c.KeyEncryptionKey == "" {
		return Config{}, errors.New("config: MAKERBOOK_KEY_ENCRYPTION_KEY is required")
	}
	if err := checkKeyEncryptionKey(c.KeyEncryptionKey); err != nil {
		return Config{}, err
	}
	var err error
	if c.MainnetCapQuote, err = parseMainnetCap(getenv("MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE")); err != nil {
		return Config{}, err
	}
	switch c.DefaultMode {
	case "paper", "live":
	default:
		return Config{}, fmt.Errorf("config: MAKERBOOK_MODE must be paper or live, got %q", c.DefaultMode)
	}
	switch c.Venue {
	case VenueTestnet:
	case VenueMainnet:
		if getenv("MAKERBOOK_ALLOW_MAINNET") != "1" {
			return Config{}, errors.New("config: MAKERBOOK_VENUE=mainnet (REAL MONEY) also needs MAKERBOOK_ALLOW_MAINNET=1")
		}
	default:
		return Config{}, fmt.Errorf("config: MAKERBOOK_VENUE must be testnet or mainnet, got %q", c.Venue)
	}
	switch c.LogFormat {
	case "json", "text":
	default:
		return Config{}, fmt.Errorf("config: MAKERBOOK_LOG_FORMAT must be json or text, got %q", c.LogFormat)
	}
	return c, nil
}

// checkKeyEncryptionKey validates the key shape without echoing it.
func checkKeyEncryptionKey(keyB64 string) error {
	key, err := base64.StdEncoding.DecodeString(keyB64)
	if err != nil {
		return errors.New("config: MAKERBOOK_KEY_ENCRYPTION_KEY must be standard base64")
	}
	n := len(key)
	clear(key)
	if n != keyEncryptionKeySize {
		return fmt.Errorf("config: MAKERBOOK_KEY_ENCRYPTION_KEY must decode to %d bytes, got %d", keyEncryptionKeySize, n)
	}
	return nil
}
