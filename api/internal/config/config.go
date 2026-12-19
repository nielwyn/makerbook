// Package config loads the API configuration from MAKERBOOK_* environment variables (C8).
package config

import (
	"encoding/base64"
	"errors"
	"fmt"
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
}

// String redacts secrets so a Config can be printed safely.
func (c Config) String() string {
	return fmt.Sprintf("Config{APIListen:%q EngineAddr:%q DatabaseURL:*** CORSOrigin:%q LogLevel:%q LogFormat:%q DefaultMode:%q JWTSecret:*** BootstrapEmail:%q BootstrapPassword:*** KeyEncryptionKey:***}",
		c.APIListen, c.EngineAddr, c.CORSOrigin, c.LogLevel, c.LogFormat, c.DefaultMode, c.BootstrapEmail)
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
	switch c.DefaultMode {
	case "paper", "live":
	default:
		return Config{}, fmt.Errorf("config: MAKERBOOK_MODE must be paper or live, got %q", c.DefaultMode)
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
