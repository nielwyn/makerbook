//! DCA replay over the synthetic 3-day fixture, plus the fixture generator.
//!
//! Regenerate the fixture with `MAKERBOOK_REGEN_FIXTURES=1 cargo test -p makerbook-backtest --test replay`.

use std::io::Write;
use std::path::PathBuf;

use makerbook_backtest::{
    default_rules, read_month_zip, run_backtest, BacktestReport, BacktestRequest, BacktestUpdate,
};
use makerbook_domain::{
    Candle, Decimal, FeeSchedule, Interval, Liquidity, RiskLimits, Side, StrategyKind, Symbol,
};
use rust_decimal_macros::dec;

const JAN_2024: i64 = 1_704_067_200_000;
const MINUTES: i64 = 3 * 24 * 60;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/BTCUSDT-1m-2024-01.zip")
}

fn cents(v: i64) -> String {
    format!("{}.{:02}", v / 100, v % 100)
}

/// Deterministic synthetic 1m klines: a triangle wave (12 h period) plus hashed noise.
fn fixture_csv() -> String {
    let price = |i: i64| -> i64 {
        let tri = ((i % 720) - 360).abs() - 180; // -180..180
        4_200_000 + 200 * tri + (i * 7919) % 2000 - 1000
    };
    let mut out = String::new();
    let mut prev_close = price(0);
    for i in 0..MINUTES {
        let open = prev_close;
        let close = price(i);
        let high = open.max(close) + (i * 31) % 500;
        let low = open.min(close) - (i * 17) % 500;
        let t = JAN_2024 + i * 60_000;
        out.push_str(&format!(
            "{t},{},{},{},{},1.23456000,{},{},{},0.6,{},0\n",
            cents(open),
            cents(high),
            cents(low),
            cents(close),
            t + 59_999,
            cents(close * 123_456 / 100_000),
            100 + i % 50,
            cents(close * 6 / 10),
        ));
        prev_close = close;
    }
    out
}

fn fixture_zip_bytes() -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    w.start_file("BTCUSDT-1m-2024-01.csv", opts).expect("start");
    w.write_all(fixture_csv().as_bytes()).expect("write");
    w.finish().expect("finish").into_inner()
}

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").expect("valid")
}

#[test]
fn fixture_matches_generator() {
    let bytes = fixture_zip_bytes();
    if std::env::var_os("MAKERBOOK_REGEN_FIXTURES").is_some() {
        std::fs::write(fixture_path(), &bytes).expect("write fixture");
    }
    let dir = tempfile::tempdir().expect("tmp");
    let p = dir.path().join("gen.zip");
    std::fs::write(&p, &bytes).expect("write");
    let generated = read_month_zip(&p, &btc()).expect("read generated");
    let committed = read_month_zip(&fixture_path(), &btc()).expect("read fixture");
    assert_eq!(generated, committed);
    assert_eq!(committed.len() as i64, MINUTES);
}

fn request() -> BacktestRequest {
    BacktestRequest {
        run_id: "0f0e0d0c-0b0a-4908-8706-050403020100"
            .parse()
            .expect("uuid"),
        kind: StrategyKind::Dca,
        symbol: btc(),
        interval: Interval::H1,
        params_json:
            r#"{"quote_amount":"100","every_n_candles":6,"max_buys":null,"limit_offset_bps":"5"}"#
                .into(),
        risk_limits: RiskLimits {
            max_order_quote: dec!(100),
            max_position_quote: dec!(5000),
            max_daily_loss_quote: dec!(500),
            max_drawdown_pct: dec!(50),
            max_open_orders: 2,
        },
        start_ms: JAN_2024,
        end_ms: JAN_2024 + MINUTES * 60_000,
        initial_quote: dec!(10000),
        fees: FeeSchedule {
            maker_bps: dec!(7.5),
            taker_bps: dec!(10),
        },
        slippage_bps: dec!(2),
        rules: default_rules(btc()),
        guards: Default::default(),
    }
}

/// Independent re-implementation of DCA + resting LimitMaker fills for this fixture.
fn expected_fills(c: &[Candle]) -> Vec<(i64, Decimal)> {
    let rules = default_rules(btc());
    let mut out = Vec::new();
    let mut open: Option<(Decimal, bool)> = None; // (limit, seen first eligible candle)
    for (hour, chunk) in c.chunks(60).enumerate() {
        for m in chunk {
            if let Some((limit, seen)) = open {
                if !seen && limit >= m.open {
                    open = None; // would immediately match → expired
                } else if m.low < limit {
                    out.push((m.close_time_ms, limit));
                    open = None;
                } else {
                    open = Some((limit, true));
                }
            }
        }
        if hour % 6 == 0 && open.is_none() {
            let close = chunk[59].close;
            let limit = rules.round_price(close * (Decimal::ONE - dec!(0.0005)), Side::Buy);
            open = Some((limit, false));
        }
    }
    out
}

fn run(req: &BacktestRequest, candles: &[Candle]) -> (BacktestReport, Vec<BacktestUpdate>) {
    let mut updates = Vec::new();
    let rep = run_backtest(req, candles, &mut |u| updates.push(u), &|| false).expect("run");
    (rep, updates)
}

#[test]
fn dca_replay() {
    let candles = read_month_zip(&fixture_path(), &btc()).expect("fixture");
    let req = request();
    let (rep, updates) = run(&req, &candles);

    let expected = expected_fills(&candles);
    assert!(expected.len() >= 3, "fixture should produce several buys");
    let got: Vec<(i64, Decimal)> = rep.fills.iter().map(|f| (f.ts_ms, f.price)).collect();
    assert_eq!(got, expected);
    for f in &rep.fills {
        assert_eq!(f.side, Side::Buy);
        assert_eq!(f.liquidity, Liquidity::Maker);
        // Buy fee in the base asset, like live Binance spot without BNB.
        assert_eq!(f.fee, f.qty * dec!(7.5) / dec!(10000));
        assert_eq!(f.fee_asset, "BTC");
    }

    // One equity point per 1h candle.
    assert_eq!(rep.equity.len(), 72);
    assert_eq!(rep.data_gaps, 0);

    // Position and balance consistent with the fills.
    let qty: Decimal = rep.fills.iter().map(|f| f.qty - f.fee).sum();
    let spent: Decimal = rep.fills.iter().map(|f| f.price * f.qty).sum();
    let last_close = candles.last().expect("candles").close;
    let final_equity = req.initial_quote - spent + qty * last_close;
    assert_eq!(rep.equity.last().expect("equity").equity, final_equity);
    assert_eq!(
        rep.metrics.final_equity,
        final_equity
            .round_dp_with_strategy(8, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
    );
    assert_eq!(rep.metrics.num_trades as usize, rep.fills.len());

    // Updates mirror the report.
    let fills: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            BacktestUpdate::Fill { seq, fill } => Some((*seq, fill.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(fills.len(), rep.fills.len());
    for (i, (seq, f)) in fills.iter().enumerate() {
        assert_eq!(*seq as usize, i);
        assert_eq!(*f, rep.fills[i]);
    }
    let eq: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            BacktestUpdate::Equity(v) => Some(v.clone()),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(eq, rep.equity);
    assert_eq!(
        updates
            .iter()
            .filter(|u| matches!(u, BacktestUpdate::Progress { .. }))
            .count(),
        100
    );
}

#[test]
fn ema_cross_rsi_fills_on_fixture() {
    let candles = read_month_zip(&fixture_path(), &btc()).expect("fixture");
    let mut req = request();
    req.kind = StrategyKind::EmaCrossRsi;
    req.interval = Interval::M15;
    req.params_json = r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#.into();
    let (rep, _) = run(&req, &candles);
    assert!(
        !rep.fills.is_empty(),
        "EmaCrossRsi should fill at least once"
    );
    let buys = rep.fills.iter().filter(|f| f.side == Side::Buy).count();
    assert!(buys >= 1);
    for f in rep.fills.iter().filter(|f| f.side == Side::Buy) {
        assert_eq!(f.liquidity, Liquidity::Maker);
    }
}
