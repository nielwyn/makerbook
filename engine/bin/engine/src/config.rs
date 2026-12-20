//! Engine configuration from `MAKERBOOK_*` environment variables (C8).

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{bail, Context};
use makerbook_domain::{Decimal, FeeSchedule};

const DEFAULT_LISTEN: &str = "127.0.0.1:50051";
const DEFAULT_FEE_BPS: &str = "10";
const DEFAULT_DATA_DIR: &str = "./data";
const DEFAULT_EVENT_BUFFER: usize = 10_000;
const DEFAULT_BACKFILL_CANDLES: u16 = 500;
/// Backtest taker slippage when RunBacktestRequest.slippage_bps is empty: 5 bps. A constant,
/// not an env var (C8 lists no such variable).
pub const DEFAULT_BACKTEST_SLIPPAGE_BPS: Decimal = Decimal::from_parts(5, 0, 0, false, 0);
/// Upper bound of MAKERBOOK_BACKFILL_CANDLES (one Binance klines request).
pub const MAX_BACKFILL_CANDLES: u16 = 1000;
/// Default [`EngineConfig::max_tob_age_ms`].
pub const DEFAULT_MAX_TOB_AGE_MS: i64 = 30_000;
/// Default [`EngineConfig::order_ttl_candles`].
pub const DEFAULT_ORDER_TTL_CANDLES: u32 = 5;

/// Runtime configuration of the engine.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// gRPC listen address (MAKERBOOK_ENGINE_LISTEN).
    pub listen: SocketAddr,
    /// Live gate: `--live` flag AND MAKERBOOK_LIVE_ENABLED=true.
    pub live_enabled: bool,
    /// Default fees (MAKERBOOK_FEE_MAKER_BPS / MAKERBOOK_FEE_TAKER_BPS).
    pub fees: FeeSchedule,
    /// Historical data root (MAKERBOOK_DATA_DIR).
    pub data_dir: PathBuf,
    /// Number of events kept for StreamEvents resume (MAKERBOOK_EVENT_BUFFER).
    pub event_buffer: usize,
    /// Closed candles sent first on every StreamMarket (MAKERBOOK_BACKFILL_CANDLES, 0 = off).
    pub backfill_candles: u16,
    /// New entry (buy) orders are refused when the top of book is older than this
    /// (default 30 s; no env var, C8 unchanged).
    pub max_tob_age_ms: i64,
    /// A resting (limit) order still open this many closed candles of its strategy's interval
    /// after it was placed is canceled, and the strategy decides again (0 = never; default 5;
    /// no env var, C8 unchanged).
    pub order_ttl_candles: u32,
}

impl EngineConfig {
    /// Reads the process environment. `live_flag` = whether `--live` was passed.
    pub fn from_env(live_flag: bool) -> anyhow::Result<Self> {
        Self::from_lookup(live_flag, |k| std::env::var(k).ok())
    }

    /// Like [`EngineConfig::from_env`] with an injectable lookup (tests).
    pub fn from_lookup(
        live_flag: bool,
        get: impl Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        let listen_s = get("MAKERBOOK_ENGINE_LISTEN").unwrap_or_else(|| DEFAULT_LISTEN.into());
        let listen: SocketAddr = listen_s
            .parse()
            .with_context(|| format!("MAKERBOOK_ENGINE_LISTEN: invalid address {listen_s:?}"))?;
        let live_env = match get("MAKERBOOK_LIVE_ENABLED").as_deref().map(str::trim) {
            None | Some("") | Some("false") | Some("0") => false,
            Some("true") | Some("1") => true,
            Some(other) => bail!("MAKERBOOK_LIVE_ENABLED: expected true|false, got {other:?}"),
        };
        let fee = |name: &str| -> anyhow::Result<Decimal> {
            let s = get(name).unwrap_or_else(|| DEFAULT_FEE_BPS.into());
            let d = Decimal::from_str_exact(s.trim())
                .map_err(|_| anyhow::anyhow!("{name}: invalid decimal {s:?}"))?;
            if d < Decimal::ZERO {
                bail!("{name}: must be >= 0, got {d}");
            }
            Ok(d)
        };
        let fees = FeeSchedule {
            maker_bps: fee("MAKERBOOK_FEE_MAKER_BPS")?,
            taker_bps: fee("MAKERBOOK_FEE_TAKER_BPS")?,
        };
        let data_dir =
            PathBuf::from(get("MAKERBOOK_DATA_DIR").unwrap_or_else(|| DEFAULT_DATA_DIR.into()));
        let event_buffer = match get("MAKERBOOK_EVENT_BUFFER") {
            None => DEFAULT_EVENT_BUFFER,
            Some(s) => {
                let n: usize = s
                    .trim()
                    .parse()
                    .with_context(|| format!("MAKERBOOK_EVENT_BUFFER: invalid number {s:?}"))?;
                if n == 0 {
                    bail!("MAKERBOOK_EVENT_BUFFER must be >= 1");
                }
                n
            }
        };
        let backfill_candles = match get("MAKERBOOK_BACKFILL_CANDLES").as_deref().map(str::trim) {
            None | Some("") => DEFAULT_BACKFILL_CANDLES,
            Some(s) => {
                let n: u16 = s
                    .parse()
                    .with_context(|| format!("MAKERBOOK_BACKFILL_CANDLES: invalid number {s:?}"))?;
                if n > MAX_BACKFILL_CANDLES {
                    bail!("MAKERBOOK_BACKFILL_CANDLES must be <= {MAX_BACKFILL_CANDLES}, got {n}");
                }
                n
            }
        };
        Ok(Self {
            listen,
            live_enabled: live_flag && live_env,
            fees,
            data_dir,
            event_buffer,
            backfill_candles,
            max_tob_age_ms: DEFAULT_MAX_TOB_AGE_MS,
            order_ttl_candles: DEFAULT_ORDER_TTL_CANDLES,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use std::collections::BTreeMap;

    fn cfg(live: bool, vars: &[(&str, &str)]) -> anyhow::Result<EngineConfig> {
        let m: BTreeMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        EngineConfig::from_lookup(live, |k| m.get(k).cloned())
    }

    #[test]
    fn defaults() {
        let c = cfg(false, &[]).unwrap();
        assert_eq!(c.listen.to_string(), "127.0.0.1:50051");
        assert!(!c.live_enabled);
        assert_eq!(c.fees.maker_bps, dec!(10));
        assert_eq!(c.fees.taker_bps, dec!(10));
        assert_eq!(c.data_dir, PathBuf::from("./data"));
        assert_eq!(c.event_buffer, 10_000);
        assert_eq!(c.backfill_candles, 500);
    }

    #[test]
    fn backfill_candles_range() {
        let n = |v: &str| cfg(false, &[("MAKERBOOK_BACKFILL_CANDLES", v)]);
        assert_eq!(n("0").unwrap().backfill_candles, 0);
        assert_eq!(n(" 1000 ").unwrap().backfill_candles, 1000);
        assert_eq!(n("").unwrap().backfill_candles, 500);
        assert!(n("1001").is_err());
        assert!(n("-1").is_err());
        assert!(n("many").is_err());
    }

    #[test]
    fn live_gate_needs_flag_and_env() {
        assert!(!cfg(true, &[]).unwrap().live_enabled);
        assert!(
            !cfg(false, &[("MAKERBOOK_LIVE_ENABLED", "true")])
                .unwrap()
                .live_enabled
        );
        assert!(
            !cfg(true, &[("MAKERBOOK_LIVE_ENABLED", "false")])
                .unwrap()
                .live_enabled
        );
        assert!(
            cfg(true, &[("MAKERBOOK_LIVE_ENABLED", "true")])
                .unwrap()
                .live_enabled
        );
        assert!(cfg(true, &[("MAKERBOOK_LIVE_ENABLED", "yes")]).is_err());
    }

    #[test]
    fn overrides_and_errors() {
        let c = cfg(
            false,
            &[
                ("MAKERBOOK_ENGINE_LISTEN", "0.0.0.0:6000"),
                ("MAKERBOOK_FEE_MAKER_BPS", "7.5"),
                ("MAKERBOOK_FEE_TAKER_BPS", "10.0"),
                ("MAKERBOOK_DATA_DIR", "/tmp/x"),
                ("MAKERBOOK_EVENT_BUFFER", "5"),
            ],
        )
        .unwrap();
        assert_eq!(c.listen.port(), 6000);
        assert_eq!(c.fees.maker_bps, dec!(7.5));
        assert_eq!(c.event_buffer, 5);
        assert!(cfg(false, &[("MAKERBOOK_FEE_MAKER_BPS", "ten")]).is_err());
        assert!(cfg(false, &[("MAKERBOOK_FEE_TAKER_BPS", "-1")]).is_err());
        assert!(cfg(false, &[("MAKERBOOK_ENGINE_LISTEN", "nope")]).is_err());
        assert!(cfg(false, &[("MAKERBOOK_EVENT_BUFFER", "0")]).is_err());
    }
}
