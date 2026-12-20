//! The trading venue (approved 2026-12-20): Binance spot **testnet** (default) or **mainnet**.
//!
//! This is the ONLY module that names the mainnet trading hosts (01 §9 safety greps check that).
//! Mainnet needs BOTH `MAKERBOOK_VENUE=mainnet` and `MAKERBOOK_ALLOW_MAINNET=1`; the
//! [`MainnetOptIn`] token proving that can only be built by [`Venue::from_lookup`], and the
//! trading client only accepts the mainnet hosts when its config carries it.
//!
//! Also here: the mainnet API-key permission check ([`ApiRestrictions`], from the signed,
//! read-only `GET /sapi/v1/account/apiRestrictions`). The key must not be able to move funds
//! out, so the bot can never do more than trade spot.
//!
//! Hosts as documented by Binance (spot API docs, checked 2026-12-20): REST
//! `https://api.binance.com`, market streams `wss://stream.binance.com:9443`, WebSocket API
//! (user-data stream via `userDataStream.subscribe.signature`) `wss://ws-api.binance.com:443/ws-api/v3`.

use serde::Deserialize;

use crate::MarketError;

/// Env var selecting the venue: `testnet` (default) or `mainnet`.
pub const ENV_VENUE: &str = "MAKERBOOK_VENUE";
/// Second opt-in for mainnet: must be exactly `1`.
pub const ENV_ALLOW_MAINNET: &str = "MAKERBOOK_ALLOW_MAINNET";

/// Mainnet REST base (signed trading + the permission check).
pub(crate) const MAINNET_REST_URL: &str = "https://api.binance.com";
/// Mainnet market-data stream base.
pub(crate) const MAINNET_WS_URL: &str = "wss://stream.binance.com:9443";
/// Mainnet WebSocket API (user-data stream).
pub(crate) const MAINNET_WS_API_URL: &str = "wss://ws-api.binance.com:443/ws-api/v3";
/// Hosts the trading client may talk to on mainnet.
pub(crate) const MAINNET_HOSTS: [&str; 3] = [
    "api.binance.com",
    "stream.binance.com",
    "ws-api.binance.com",
];
/// Signed, read-only: the API key's permissions.
pub(crate) const API_RESTRICTIONS_PATH: &str = "/sapi/v1/account/apiRestrictions";

/// Proof that both mainnet opt-in variables were set. Only [`Venue::from_lookup`] builds one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainnetOptIn(());

/// Where live orders go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Venue {
    /// Binance spot testnet (default; no real money).
    #[default]
    Testnet,
    /// Binance spot mainnet: REAL MONEY. Only with both opt-in variables.
    Mainnet(MainnetOptIn),
}

impl Venue {
    /// Reads [`ENV_VENUE`] / [`ENV_ALLOW_MAINNET`] from the process environment.
    pub fn from_env() -> Result<Self, MarketError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Unset/empty/`testnet` → testnet. `mainnet` → mainnet only if [`ENV_ALLOW_MAINNET`] is
    /// exactly `1`, else an error (the engine refuses to start). Anything else → error.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, MarketError> {
        let venue = get(ENV_VENUE).unwrap_or_default();
        match venue.trim() {
            "" | "testnet" => Ok(Self::Testnet),
            "mainnet" => match get(ENV_ALLOW_MAINNET).as_deref().map(str::trim) {
                Some("1") => Ok(Self::Mainnet(MainnetOptIn(()))),
                _ => Err(MarketError::Config(format!(
                    "{ENV_VENUE}=mainnet (REAL MONEY) also needs {ENV_ALLOW_MAINNET}=1; refusing to start"
                ))),
            },
            other => Err(MarketError::Config(format!(
                "{ENV_VENUE}: expected testnet|mainnet, got {other:?}"
            ))),
        }
    }

    /// True for mainnet.
    pub fn is_mainnet(self) -> bool {
        matches!(self, Self::Mainnet(_))
    }

    /// `testnet` or `mainnet` (logs, metrics labels, UI).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Testnet => "testnet",
            Self::Mainnet(_) => "mainnet",
        }
    }
}

/// Response of `GET /sapi/v1/account/apiRestrictions` (the fields we check; others ignored).
/// A missing field fails to decode, so an unknown shape is refused, never assumed safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiRestrictions {
    /// The key only works from whitelisted IPs.
    pub ip_restrict: bool,
    /// Key may move funds off the exchange: must be false.
    pub enable_withdrawals: bool,
    /// Key may move funds between accounts: must be false.
    pub enable_internal_transfer: bool,
    /// Key may move funds between wallets: must be false (absent = false).
    #[serde(default)]
    pub permits_universal_transfer: bool,
    /// Margin: must be false.
    pub enable_margin: bool,
    /// Futures: must be false.
    pub enable_futures: bool,
    /// Spot trading: must be true.
    pub enable_spot_and_margin_trading: bool,
}

impl ApiRestrictions {
    /// Parses the endpoint's JSON body.
    pub fn parse(body: &str) -> Result<Self, MarketError> {
        serde_json::from_str(body)
            .map_err(|e| MarketError::Config(format!("apiRestrictions: unexpected response: {e}")))
    }

    /// Ok only for a spot-trade-only, IP-restricted key. Err lists every failed rule.
    pub fn check(&self) -> Result<(), String> {
        let rules = [
            (!self.enable_withdrawals, "enableWithdrawals must be false"),
            (
                !self.enable_internal_transfer,
                "enableInternalTransfer must be false",
            ),
            (
                !self.permits_universal_transfer,
                "permitsUniversalTransfer must be false",
            ),
            (!self.enable_margin, "enableMargin must be false"),
            (!self.enable_futures, "enableFutures must be false"),
            (
                self.enable_spot_and_margin_trading,
                "enableSpotAndMarginTrading must be true",
            ),
            (
                self.ip_restrict,
                "ipRestrict must be true (restrict the key to your IP)",
            ),
        ];
        let failed: Vec<&str> = rules
            .iter()
            .filter(|(ok, _)| !ok)
            .map(|(_, msg)| *msg)
            .collect();
        if failed.is_empty() {
            Ok(())
        } else {
            Err(format!("unsafe mainnet API key: {}", failed.join("; ")))
        }
    }
}

/// A venue that can report its API key's permissions. The default answers Unsupported
/// (testnet, fakes); the mainnet client implements it with [`API_RESTRICTIONS_PATH`].
#[async_trait::async_trait]
pub trait KeyPermissionSource: Send + Sync {
    /// The key's permissions.
    async fn api_restrictions(&self) -> Result<ApiRestrictions, makerbook_domain::ExchangeError> {
        Err(makerbook_domain::ExchangeError::Unsupported(
            "apiRestrictions",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn venue(vars: &[(&str, &str)]) -> Result<Venue, MarketError> {
        let m: BTreeMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Venue::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn venue_opt_in_matrix() {
        assert_eq!(venue(&[]).unwrap(), Venue::Testnet);
        assert_eq!(venue(&[(ENV_VENUE, "")]).unwrap(), Venue::Testnet);
        assert_eq!(venue(&[(ENV_VENUE, "testnet")]).unwrap(), Venue::Testnet);
        // The allow flag alone never selects mainnet.
        assert_eq!(venue(&[(ENV_ALLOW_MAINNET, "1")]).unwrap(), Venue::Testnet);
        assert_eq!(
            venue(&[(ENV_VENUE, "testnet"), (ENV_ALLOW_MAINNET, "1")]).unwrap(),
            Venue::Testnet
        );
        // Mainnet without (or with a wrong) allow flag: refused.
        for allow in [
            None,
            Some(""),
            Some("0"),
            Some("true"),
            Some("yes"),
            Some("11"),
        ] {
            let mut vars = vec![(ENV_VENUE, "mainnet")];
            if let Some(a) = allow {
                vars.push((ENV_ALLOW_MAINNET, a));
            }
            let e = venue(&vars).unwrap_err().to_string();
            assert!(e.contains("MAKERBOOK_ALLOW_MAINNET=1"), "{allow:?}: {e}");
        }
        let v = venue(&[(ENV_VENUE, "mainnet"), (ENV_ALLOW_MAINNET, "1")]).unwrap();
        assert!(v.is_mainnet());
        assert_eq!(v.as_str(), "mainnet");
        assert_eq!(Venue::Testnet.as_str(), "testnet");
        assert!(!Venue::default().is_mainnet());
        assert!(venue(&[(ENV_VENUE, "MAINNET"), (ENV_ALLOW_MAINNET, "1")]).is_err());
        assert!(venue(&[(ENV_VENUE, "prod")]).is_err());
        let _ = Venue::from_env();
    }

    const SAFE: &str = r#"{"ipRestrict":true,"createTime":1623840271000,"enableReading":true,
        "enableWithdrawals":false,"enableInternalTransfer":false,"enableMargin":false,
        "enableFutures":false,"permitsUniversalTransfer":false,"enableVanillaOptions":false,
        "enableFixApiTrade":false,"enableFixReadOnly":true,"enableSpotAndMarginTrading":true,
        "enablePortfolioMarginTrading":false}"#;

    #[test]
    fn safe_key_passes() {
        let r = ApiRestrictions::parse(SAFE).unwrap();
        assert!(r.ip_restrict && r.enable_spot_and_margin_trading);
        assert_eq!(r.check(), Ok(()));
    }

    #[test]
    fn every_unsafe_flag_is_refused() {
        let cases = [
            (
                r#""enableWithdrawals":false"#,
                r#""enableWithdrawals":true"#,
                "enableWithdrawals",
            ),
            (
                r#""enableInternalTransfer":false"#,
                r#""enableInternalTransfer":true"#,
                "enableInternalTransfer",
            ),
            (
                r#""permitsUniversalTransfer":false"#,
                r#""permitsUniversalTransfer":true"#,
                "permitsUniversalTransfer",
            ),
            (
                r#""enableMargin":false"#,
                r#""enableMargin":true"#,
                "enableMargin",
            ),
            (
                r#""enableFutures":false"#,
                r#""enableFutures":true"#,
                "enableFutures",
            ),
            (
                r#""enableSpotAndMarginTrading":true"#,
                r#""enableSpotAndMarginTrading":false"#,
                "enableSpotAndMarginTrading",
            ),
            (
                r#""ipRestrict":true"#,
                r#""ipRestrict":false"#,
                "ipRestrict",
            ),
        ];
        for (from, to, name) in cases {
            let body = SAFE.replace(from, to);
            assert_ne!(body, SAFE, "{name}: replacement did not apply");
            let err = ApiRestrictions::parse(&body).unwrap().check().unwrap_err();
            assert!(err.contains(name), "{name}: {err}");
            assert!(err.starts_with("unsafe mainnet API key"));
        }
    }

    #[test]
    fn several_failures_are_all_listed() {
        let body = SAFE
            .replace(r#""ipRestrict":true"#, r#""ipRestrict":false"#)
            .replace(r#""enableFutures":false"#, r#""enableFutures":true"#);
        let err = ApiRestrictions::parse(&body).unwrap().check().unwrap_err();
        assert!(err.contains("ipRestrict") && err.contains("enableFutures"));
    }

    #[test]
    fn missing_or_bad_fields_are_refused() {
        // A required flag missing → decode error, never "assumed off".
        let body = SAFE.replace(r#""enableWithdrawals":false,"#, "");
        assert!(ApiRestrictions::parse(&body).is_err());
        assert!(ApiRestrictions::parse("{}").is_err());
        assert!(ApiRestrictions::parse("not json").is_err());
        assert!(ApiRestrictions::parse(r#"{"code":-2015,"msg":"Invalid API-key"}"#).is_err());
        // permitsUniversalTransfer is optional (absent = false).
        let body = SAFE.replace(r#""permitsUniversalTransfer":false,"#, "");
        assert_eq!(ApiRestrictions::parse(&body).unwrap().check(), Ok(()));
    }

    #[test]
    fn hosts_match_urls() {
        for url in [MAINNET_REST_URL, MAINNET_WS_URL, MAINNET_WS_API_URL] {
            let h = reqwest::Url::parse(url).unwrap();
            assert!(MAINNET_HOSTS.contains(&h.host_str().unwrap()), "{url}");
        }
        assert!(API_RESTRICTIONS_PATH.starts_with("/sapi/"));
    }
}
