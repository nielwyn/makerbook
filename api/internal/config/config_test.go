package config

import (
	"encoding/base64"
	"fmt"
	"strings"
	"testing"
)

const testJWT = "0123456789abcdef0123456789abcdef"

// testKEK is an obviously fake 32-byte key encryption key (all 0x11 bytes).
var testKEK = base64.StdEncoding.EncodeToString([]byte(strings.Repeat("\x11", 32)))

func env(m map[string]string) func(string) string {
	return func(k string) string { return m[k] }
}

func TestLoadDefaults(t *testing.T) {
	c, err := Load(env(map[string]string{
		"MAKERBOOK_DATABASE_URL":       "postgres://x",
		"MAKERBOOK_JWT_SECRET":         testJWT,
		"MAKERBOOK_KEY_ENCRYPTION_KEY": testKEK,
	}))
	if err != nil {
		t.Fatal(err)
	}
	want := Config{APIListen: "127.0.0.1:8080", EngineAddr: "127.0.0.1:50051", DatabaseURL: "postgres://x",
		CORSOrigin: "http://localhost:5173", LogLevel: "info", LogFormat: "json", DefaultMode: "paper", Venue: "testnet"}
	if c.KeyEncryptionKey != testKEK {
		t.Fatal("key encryption key not loaded")
	}
	if string(c.JWTSecret) != testJWT || c.DatabaseURL != want.DatabaseURL || c.BootstrapEmail != "" || c.BootstrapPassword != "" {
		t.Fatalf("got %v", c)
	}
	if fmt.Sprint(c) != fmt.Sprint(want) {
		t.Fatalf("got %v want %v", c, want)
	}
}

func TestLoadOverridesAndErrors(t *testing.T) {
	base := func() map[string]string {
		return map[string]string{"MAKERBOOK_DATABASE_URL": "postgres://x", "MAKERBOOK_JWT_SECRET": testJWT, "MAKERBOOK_KEY_ENCRYPTION_KEY": testKEK}
	}
	tests := []struct {
		name    string
		mut     func(m map[string]string)
		wantErr string
	}{
		{"ok overrides", func(m map[string]string) {
			m["MAKERBOOK_MODE"] = "live"
			m["MAKERBOOK_API_LISTEN"] = ":9000"
			m["MAKERBOOK_BOOTSTRAP_EMAIL"] = "a@b.c"
			m["MAKERBOOK_BOOTSTRAP_PASSWORD"] = "pw"
		}, ""},
		{"missing db", func(m map[string]string) { delete(m, "MAKERBOOK_DATABASE_URL") }, "DATABASE_URL"},
		{"mainnet without allow", func(m map[string]string) { m["MAKERBOOK_VENUE"] = "mainnet" }, "MAKERBOOK_ALLOW_MAINNET=1"},
		{"mainnet allow not 1", func(m map[string]string) {
			m["MAKERBOOK_VENUE"] = "mainnet"
			m["MAKERBOOK_ALLOW_MAINNET"] = "true"
		}, "MAKERBOOK_ALLOW_MAINNET=1"},
		{"bad venue", func(m map[string]string) { m["MAKERBOOK_VENUE"] = "prod" }, "testnet or mainnet"},
		{"missing jwt", func(m map[string]string) { delete(m, "MAKERBOOK_JWT_SECRET") }, "JWT_SECRET is required"},
		{"short jwt", func(m map[string]string) { m["MAKERBOOK_JWT_SECRET"] = "short" }, "at least 32"},
		{"missing kek", func(m map[string]string) { delete(m, "MAKERBOOK_KEY_ENCRYPTION_KEY") }, "KEY_ENCRYPTION_KEY is required"},
		{"kek not base64", func(m map[string]string) { m["MAKERBOOK_KEY_ENCRYPTION_KEY"] = "%%%" }, "must be standard base64"},
		{"kek 16 bytes", func(m map[string]string) {
			m["MAKERBOOK_KEY_ENCRYPTION_KEY"] = base64.StdEncoding.EncodeToString(make([]byte, 16))
		}, "decode to 32 bytes, got 16"},
		{"kek 33 bytes", func(m map[string]string) {
			m["MAKERBOOK_KEY_ENCRYPTION_KEY"] = base64.StdEncoding.EncodeToString(make([]byte, 33))
		}, "decode to 32 bytes, got 33"},
		{"bad mode", func(m map[string]string) { m["MAKERBOOK_MODE"] = "backtest" }, "MAKERBOOK_MODE"},
		{"bad log format", func(m map[string]string) { m["MAKERBOOK_LOG_FORMAT"] = "xml" }, "LOG_FORMAT"},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			m := base()
			tt.mut(m)
			c, err := Load(env(m))
			if tt.wantErr == "" {
				if err != nil {
					t.Fatal(err)
				}
				if c.DefaultMode != "live" || c.APIListen != ":9000" || c.BootstrapEmail != "a@b.c" || c.BootstrapPassword != "pw" {
					t.Fatalf("overrides not applied: %v", c)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tt.wantErr) {
				t.Fatalf("err %v, want containing %q", err, tt.wantErr)
			}
		})
	}
}

func TestStringRedacts(t *testing.T) {
	c := Config{DatabaseURL: "postgres://u:pw@h", JWTSecret: []byte(testJWT), BootstrapPassword: "hunter2", KeyEncryptionKey: testKEK}
	for _, s := range []string{fmt.Sprint(c), fmt.Sprintf("%#v", c), fmt.Sprintf("%+v", c)} {
		if strings.Contains(s, testJWT) || strings.Contains(s, "hunter2") || strings.Contains(s, "pw@h") || strings.Contains(s, testKEK) {
			t.Fatalf("secret leaked: %s", s)
		}
	}
}

func TestIsMainnet(t *testing.T) {
	if (Config{Venue: VenueTestnet}).IsMainnet() || (Config{}).IsMainnet() || !(Config{Venue: VenueMainnet}).IsMainnet() {
		t.Fatal("IsMainnet")
	}
}

func TestVenueOptIn(t *testing.T) {
	tests := []struct {
		venue, allow, want string
	}{
		{"", "", VenueTestnet},
		{"testnet", "", VenueTestnet},
		{"", "1", VenueTestnet},
		{"mainnet", "1", VenueMainnet},
	}
	for _, tt := range tests {
		c, err := Load(env(map[string]string{
			"MAKERBOOK_DATABASE_URL": "postgres://x", "MAKERBOOK_JWT_SECRET": testJWT, "MAKERBOOK_KEY_ENCRYPTION_KEY": testKEK,
			"MAKERBOOK_VENUE": tt.venue, "MAKERBOOK_ALLOW_MAINNET": tt.allow,
		}))
		if err != nil || c.Venue != tt.want {
			t.Fatalf("%+v: venue %q err %v", tt, c.Venue, err)
		}
	}
}

func TestMainnetCapQuote(t *testing.T) {
	tests := []struct {
		in, want string
		bad      bool
	}{
		{"", "25", false}, {"20", "20", false}, {"25", "25", false}, {"12.5", "12.5", false},
		{"0", "", true}, {"-1", "", true}, {"25.01", "", true}, {"abc", "", true},
	}
	for _, tt := range tests {
		c, err := Load(env(map[string]string{
			"MAKERBOOK_DATABASE_URL": "postgres://x", "MAKERBOOK_JWT_SECRET": testJWT, "MAKERBOOK_KEY_ENCRYPTION_KEY": testKEK,
			"MAKERBOOK_MAINNET_MAX_AT_RISK_QUOTE": tt.in,
		}))
		if tt.bad {
			if err == nil {
				t.Fatalf("%q: want error", tt.in)
			}
			continue
		}
		if err != nil || c.MainnetCapQuote.String() != tt.want {
			t.Fatalf("%q: cap %v err %v", tt.in, c.MainnetCapQuote, err)
		}
	}
}
