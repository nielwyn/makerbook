//! Mainnet (REAL MONEY) guards, approved 2026-12-20 ("yes, approve real money with $25 cap").
//!
//! Compiled-in, not configurable upward:
//! - [`MAINNET_MAX_AT_RISK_QUOTE`] = 25 USDT at risk across ALL live strategies (position value
//!   at mark + open buy order notional, plus the new buy); a buy that would exceed it is refused.
//! - Only [`MAINNET_KIND`] on [`MAINNET_SYMBOL`], `initial_quote_balance` <= the cap, and at most
//!   one live strategy at a time.
//! - The API key must be spot-trade-only and IP-restricted ([`check_key`]); re-checked every
//!   [`KEY_RECHECK_EVERY`], a failure halts the engine.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use makerbook_domain::{Decimal, StrategyId, StrategyKind, Symbol};
use makerbook_market::KeyPermissionSource;
use tonic::Status;

/// Hard cap of quote (USDT) at risk on mainnet, across all strategies.
pub const MAINNET_MAX_AT_RISK_QUOTE: Decimal = Decimal::from_parts(25, 0, 0, false, 0);
/// The only strategy kind allowed live on mainnet.
pub const MAINNET_KIND: StrategyKind = StrategyKind::TrendVol;
/// The only symbol allowed live on mainnet.
pub const MAINNET_SYMBOL: &str = "BTCUSDT";
/// How often the key permissions are re-checked while on mainnet.
pub const KEY_RECHECK_EVERY: Duration = Duration::from_secs(3600);

/// Refuses a live mainnet start unless kind/symbol/balance are within the approval and no other
/// live strategy is active.
pub fn check_start(
    kind: StrategyKind,
    symbol: &Symbol,
    initial_quote_balance: Decimal,
    cap: Decimal,
    other_live_active: bool,
) -> Result<(), Status> {
    if kind != MAINNET_KIND {
        return Err(Status::failed_precondition(format!(
            "mainnet: only {} strategies may trade live (got {})",
            MAINNET_KIND.as_str(),
            kind.as_str()
        )));
    }
    if symbol.to_string() != MAINNET_SYMBOL {
        return Err(Status::failed_precondition(format!(
            "mainnet: only {MAINNET_SYMBOL} may trade live (got {symbol})"
        )));
    }
    if initial_quote_balance > cap {
        return Err(Status::failed_precondition(format!(
            "mainnet: initial_quote_balance {initial_quote_balance} exceeds the {cap} USDT cap"
        )));
    }
    if other_live_active {
        return Err(Status::failed_precondition(
            "mainnet: another live strategy is already running (only one allowed)",
        ));
    }
    Ok(())
}

/// Quote at risk of one strategy: position value at `mark` + open buy order notional.
pub fn at_risk(position_qty: Decimal, mark: Decimal, open_buy_notional: Decimal) -> Decimal {
    position_qty.max(Decimal::ZERO) * mark + open_buy_notional
}

/// Refuses a buy of `new_buy_notional` when `current_total` + it exceeds `cap`.
pub fn check_order(
    current_total: Decimal,
    new_buy_notional: Decimal,
    cap: Decimal,
) -> Result<(), String> {
    let after = current_total + new_buy_notional;
    if after > cap {
        return Err(format!(
            "mainnet cap: {after} USDT would be at risk (now {current_total} + order {new_buy_notional}), max {cap}"
        ));
    }
    Ok(())
}

/// Per-strategy quote at risk on mainnet, shared by all live strategy tasks.
#[derive(Debug, Default)]
pub struct AtRiskBook {
    inner: Mutex<BTreeMap<StrategyId, Decimal>>,
}

impl AtRiskBook {
    /// Empty book.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `id`'s current quote at risk.
    pub fn set(&self, id: StrategyId, v: Decimal) {
        self.lock().insert(id, v);
    }

    /// Forgets `id` (strategy stopped and flat, or never started).
    pub fn remove(&self, id: StrategyId) {
        self.lock().remove(&id);
    }

    /// Sum over every strategy except `id`.
    pub fn others(&self, id: StrategyId) -> Decimal {
        self.lock()
            .iter()
            .filter(|(k, _)| **k != id)
            .map(|(_, v)| *v)
            .sum()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<StrategyId, Decimal>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Ok only when the venue reports a spot-trade-only, IP-restricted key. The error is shown to
/// the user (never contains key material).
pub async fn check_key(ex: &dyn KeyPermissionSource) -> Result<(), String> {
    match ex.api_restrictions().await {
        Ok(r) => r.check(),
        Err(e) => Err(format!(
            "could not verify the mainnet API key permissions: {e}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use makerbook_domain::ExchangeError;
    use makerbook_market::ApiRestrictions;
    use rust_decimal_macros::dec;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").unwrap()
    }

    #[test]
    fn cap_is_25() {
        assert_eq!(MAINNET_MAX_AT_RISK_QUOTE, dec!(25));
    }

    #[test]
    fn start_gate() {
        let cap = dec!(25);
        assert!(check_start(StrategyKind::TrendVol, &btc(), dec!(25), cap, false).is_ok());
        assert!(check_start(StrategyKind::TrendVol, &btc(), dec!(0), cap, false).is_ok());
        for k in [
            StrategyKind::Dca,
            StrategyKind::EmaCrossRsi,
            StrategyKind::Ml,
        ] {
            let e = check_start(k, &btc(), dec!(10), cap, false).unwrap_err();
            assert!(e.message().contains("trend_vol"), "{}", e.message());
        }
        let eth = Symbol::parse("ETHUSDT").unwrap();
        let e = check_start(StrategyKind::TrendVol, &eth, dec!(10), cap, false).unwrap_err();
        assert!(e.message().contains("BTCUSDT"));
        let e = check_start(StrategyKind::TrendVol, &btc(), dec!(25.01), cap, false).unwrap_err();
        assert!(e.message().contains("cap"));
        // A lower env cap applies.
        assert!(check_start(StrategyKind::TrendVol, &btc(), dec!(11), dec!(10), false).is_err());
        let e = check_start(StrategyKind::TrendVol, &btc(), dec!(10), cap, true).unwrap_err();
        assert!(e.message().contains("another live strategy"));
    }

    #[test]
    fn order_cap() {
        let cap = dec!(25);
        assert!(check_order(dec!(0), dec!(25), cap).is_ok());
        assert!(check_order(dec!(10), dec!(15), cap).is_ok());
        let e = check_order(dec!(10), dec!(15.01), cap).unwrap_err();
        assert!(e.contains("max 25"), "{e}");
        assert!(check_order(dec!(26), dec!(0.01), cap).is_err());
        assert_eq!(at_risk(dec!(0.0002), dec!(100000), dec!(3)), dec!(23));
        assert_eq!(at_risk(dec!(-1), dec!(100), dec!(0)), dec!(0));
    }

    #[test]
    fn book_sums_others() {
        let b = AtRiskBook::new();
        let a: StrategyId = "0190a1b2-c3d4-7e5f-8a9b-000000000001".parse().unwrap();
        let c: StrategyId = "0190a1b2-c3d4-7e5f-8a9b-000000000002".parse().unwrap();
        b.set(a, dec!(10));
        b.set(c, dec!(7));
        assert_eq!(b.others(a), dec!(7));
        assert_eq!(b.others(c), dec!(10));
        b.remove(c);
        assert_eq!(b.others(a), dec!(0));
    }

    struct Fake(Result<ApiRestrictions, ExchangeError>);

    #[async_trait::async_trait]
    impl KeyPermissionSource for Fake {
        async fn api_restrictions(&self) -> Result<ApiRestrictions, ExchangeError> {
            self.0.clone()
        }
    }

    struct Unsupported;
    impl KeyPermissionSource for Unsupported {}

    pub(crate) fn safe() -> ApiRestrictions {
        ApiRestrictions {
            ip_restrict: true,
            enable_withdrawals: false,
            enable_internal_transfer: false,
            permits_universal_transfer: false,
            enable_margin: false,
            enable_futures: false,
            enable_spot_and_margin_trading: true,
        }
    }

    #[tokio::test]
    async fn key_check() {
        assert_eq!(check_key(&Fake(Ok(safe()))).await, Ok(()));
        let mut r = safe();
        r.enable_withdrawals = true;
        assert!(check_key(&Fake(Ok(r)))
            .await
            .unwrap_err()
            .contains("enableWithdrawals"));
        let e = check_key(&Fake(Err(ExchangeError::Timeout)))
            .await
            .unwrap_err();
        assert!(e.contains("could not verify"));
        assert!(check_key(&Unsupported).await.is_err());
    }
}
