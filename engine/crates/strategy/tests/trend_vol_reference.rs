//! trend_vol target exposures match the research reference (signals.py w_trendvol), generated
//! by tests/fixtures/gen_trend_vol.py on a fixed synthetic daily series.

use std::str::FromStr;

use makerbook_domain::{Decimal, Interval, TrendVolParams};
use makerbook_strategy::TrendVolSignal;

const FIXTURE: &str = include_str!("fixtures/trend_vol_reference.json");

/// Python float repr → Decimal (handles exponents like 1e-05).
fn dec(s: &str) -> Decimal {
    Decimal::from_str(s)
        .or_else(|_| Decimal::from_scientific(s))
        .unwrap_or_else(|e| panic!("{s}: {e}"))
}

#[test]
fn exposures_match_python_reference() {
    let v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let closes: Vec<Decimal> = v["closes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Decimal::from_str_exact(c.as_str().unwrap()).unwrap())
        .collect();
    let tol = Decimal::new(1, 9);
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for case in cases {
        let params = TrendVolParams {
            sma_period: case["sma_period"].as_u64().unwrap() as u32,
            target_vol: dec(case["target_vol"].as_str().unwrap()),
            vol_lookback: case["vol_lookback"].as_u64().unwrap() as u32,
            band: dec(case["band"].as_str().unwrap()),
            trend_margin: Decimal::ZERO,
            sma_periods: None,
        };
        let raw = case["raw"].as_array().unwrap();
        let held = case["held"].as_array().unwrap();
        assert_eq!(raw.len(), closes.len());
        let mut sig = TrendVolSignal::new(&params, Interval::D1).unwrap();
        let mut fractional = 0;
        for (j, c) in closes.iter().enumerate() {
            let (r, h) = sig.update(*c);
            let (pr, ph) = (
                dec(raw[j].as_str().unwrap()),
                dec(held[j].as_str().unwrap()),
            );
            assert!(
                (r - pr).abs() <= tol,
                "{params:?} day {j}: raw {r} vs python {pr}"
            );
            assert!(
                (h - ph).abs() <= tol,
                "{params:?} day {j}: held {h} vs python {ph}"
            );
            if h > Decimal::ZERO && h < Decimal::ONE {
                fractional += 1;
            }
        }
        if params.sma_period == 50 {
            assert!(fractional > 50, "fixture exercises fractional exposure");
        }
    }
}
