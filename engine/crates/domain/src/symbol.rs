//! Spot trading symbols.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::DomainError;

/// Uppercase spot symbol, e.g. BTCUSDT. Serializes as the plain string "BTCUSDT".
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Symbol {
    base: String,
    quote: String,
}

/// Quote assets recognised by `Symbol::parse`, checked as suffixes in this order.
pub const KNOWN_QUOTES: &[&str] = &["USDT", "USDC", "FDUSD", "BTC", "ETH", "BNB"];

fn valid_asset(s: &str) -> bool {
    (2..=10).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

impl Symbol {
    /// base and quote must each match ^[A-Z0-9]{2,10}$.
    pub fn new(base: &str, quote: &str) -> Result<Self, DomainError> {
        if valid_asset(base) && valid_asset(quote) {
            Ok(Symbol {
                base: base.to_string(),
                quote: quote.to_string(),
            })
        } else {
            Err(DomainError::InvalidSymbol(format!("{base}{quote}")))
        }
    }

    /// Splits on the first KNOWN_QUOTES suffix that leaves a valid base.
    pub fn parse(s: &str) -> Result<Self, DomainError> {
        for quote in KNOWN_QUOTES {
            if let Some(base) = s.strip_suffix(quote) {
                if let Ok(sym) = Symbol::new(base, quote) {
                    return Ok(sym);
                }
            }
        }
        Err(DomainError::InvalidSymbol(s.to_string()))
    }

    /// The base asset, e.g. "BTC".
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The quote asset, e.g. "USDT".
    pub fn quote(&self) -> &str {
        &self.quote
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.base, self.quote)
    }
}

impl FromStr for Symbol {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Symbol::parse(s)
    }
}

impl Serialize for Symbol {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Symbol {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Symbol::parse(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_splits_known_quotes() {
        let s = Symbol::parse("BTCUSDT").unwrap();
        assert_eq!((s.base(), s.quote()), ("BTC", "USDT"));
        let s = Symbol::parse("ETHBTC").unwrap();
        assert_eq!((s.base(), s.quote()), ("ETH", "BTC"));
        let s = Symbol::parse("USDCUSDT").unwrap();
        assert_eq!((s.base(), s.quote()), ("USDC", "USDT"));
        assert_eq!("BTCUSDT".parse::<Symbol>().unwrap(), s_btc());
    }

    fn s_btc() -> Symbol {
        Symbol::new("BTC", "USDT").unwrap()
    }

    #[test]
    fn parse_rejects_bad_input() {
        for bad in ["btcusdt", "BTC-USDT", "USDT", "XYZ", "", "BTCusdt"] {
            assert!(
                matches!(Symbol::parse(bad), Err(DomainError::InvalidSymbol(_))),
                "{bad} should be rejected"
            );
        }
    }

    #[test]
    fn new_validates_assets() {
        assert!(Symbol::new("BTC", "USDT").is_ok());
        assert!(Symbol::new("B", "USDT").is_err());
        assert!(Symbol::new("btc", "USDT").is_err());
        assert!(Symbol::new("ABCDEFGHIJK", "USDT").is_err());
        assert!(Symbol::new("BTC", "").is_err());
    }

    #[test]
    fn display_and_serde_are_plain_string() {
        let s = s_btc();
        assert_eq!(s.to_string(), "BTCUSDT");
        assert_eq!(serde_json::to_string(&s).unwrap(), "\"BTCUSDT\"");
        assert_eq!(serde_json::from_str::<Symbol>("\"BTCUSDT\"").unwrap(), s);
        assert!(serde_json::from_str::<Symbol>("\"btc-usdt\"").is_err());
    }
}
