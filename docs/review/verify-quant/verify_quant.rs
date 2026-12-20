//! Verification-only tests (scratch worktree, never committed).

use std::io::Write;
use std::path::PathBuf;

use makerbook_backtest::{
    default_rules, read_month_zip, run_backtest_with_strategy, BacktestReport, BacktestRequest,
};
use makerbook_domain::{
    Candle, Decimal, FeeSchedule, Fill, Interval, RiskLimits, Side, Signal, StrategyId,
    StrategyKind, Symbol,
};
use makerbook_strategy::{build_strategy, Strategy, StrategyContext};
use rust_decimal_macros::dec;

const JAN_2024: i64 = 1_704_067_200_000;
const DAY: i64 = 86_400_000;

fn btc() -> Symbol {
    Symbol::parse("BTCUSDT").expect("valid")
}

fn candles() -> Vec<Candle> {
    let p = std::env::var("VQ_DATA").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/BTCUSDT-1m-2024-01.zip")
    });
    read_month_zip(&p, &btc()).expect("data")
}

fn id() -> StrategyId {
    "11111111-2222-4333-8444-555555555555".parse().expect("uuid")
}

const EMA: &str = r#"{"fast_period":9,"slow_period":21,"rsi_period":14,"rsi_buy_max":"70","rsi_sell_min":"80","quote_amount":"100"}"#;
const DCA: &str = r#"{"quote_amount":"25","every_n_candles":24,"max_buys":null,"limit_offset_bps":"5"}"#;

fn loose() -> RiskLimits {
    RiskLimits {
        max_order_quote: dec!(100),
        max_position_quote: dec!(100000),
        max_daily_loss_quote: dec!(1000000),
        max_drawdown_pct: dec!(100),
        max_open_orders: 3,
    }
}

fn req(
    kind: StrategyKind,
    interval: Interval,
    params: &str,
    fee: Decimal,
    slip: Decimal,
    end_ms: i64,
    limits: RiskLimits,
) -> BacktestRequest {
    BacktestRequest {
        run_id: id(),
        kind,
        symbol: btc(),
        interval,
        params_json: params.into(),
        risk_limits: limits,
        start_ms: JAN_2024,
        end_ms,
        initial_quote: dec!(10000),
        fees: FeeSchedule {
            maker_bps: fee,
            taker_bps: fee,
        },
        slippage_bps: slip,
        rules: default_rules(btc()),
    }
}

struct Counting {
    inner: Box<dyn Strategy>,
    buys: u32,
    sells: u32,
}

impl Strategy for Counting {
    fn id(&self) -> StrategyId {
        self.inner.id()
    }
    fn kind(&self) -> StrategyKind {
        self.inner.kind()
    }
    fn symbol(&self) -> &Symbol {
        self.inner.symbol()
    }
    fn interval(&self) -> Interval {
        self.inner.interval()
    }
    fn warmup_candles(&self) -> usize {
        self.inner.warmup_candles()
    }
    fn on_candle(&mut self, c: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        let s = self.inner.on_candle(c, ctx);
        for x in &s {
            match x.side {
                Side::Buy => self.buys += 1,
                Side::Sell => self.sells += 1,
            }
        }
        s
    }
    fn on_fill(&mut self, f: &Fill) {
        self.inner.on_fill(f)
    }
}

fn run(r: &BacktestRequest, c: &[Candle]) -> (BacktestReport, u32, u32) {
    let inner = build_strategy(r.run_id, r.kind, r.symbol.clone(), r.interval, &r.params_json)
        .expect("strategy");
    let mut s = Counting {
        inner,
        buys: 0,
        sells: 0,
    };
    let rep = run_backtest_with_strategy(r, &mut s, c, &mut |_| {}, &|| false).expect("run");
    (rep, s.buys, s.sells)
}

/// Changing every candle at/after T must not change anything that happened before T.
#[test]
fn perturbing_the_future_does_not_change_the_past() {
    let base = candles();
    let end = JAN_2024 + 31 * DAY;
    let t = JAN_2024 + 15 * DAY + 7 * 3_600_000 + 13 * 60_000; // mid-candle for 1h/15m too
    let perturbed: Vec<Candle> = base
        .iter()
        .map(|c| {
            if c.open_time_ms < t {
                return c.clone();
            }
            let mut c = c.clone();
            // invert and crash the future: a peek would change past decisions
            let k = dec!(0.6);
            let (h, l) = (c.high * k, c.low * k);
            c.open *= k;
            c.close = l;
            c.high = h;
            c.low = l * dec!(0.99);
            c
        })
        .collect();
    for (kind, iv, p) in [
        (StrategyKind::EmaCrossRsi, Interval::M1, EMA),
        (StrategyKind::EmaCrossRsi, Interval::M15, EMA),
        (StrategyKind::EmaCrossRsi, Interval::H1, EMA),
        (StrategyKind::Dca, Interval::H1, DCA),
        (StrategyKind::Dca, Interval::M1, DCA),
    ] {
        let r = req(kind, iv, p, dec!(10), dec!(2), end, loose());
        let (a, ..) = run(&r, &base);
        let (b, ..) = run(&r, &perturbed);
        let fa: Vec<_> = a.fills.iter().filter(|f| f.ts_ms < t).collect();
        let fb: Vec<_> = b.fills.iter().filter(|f| f.ts_ms < t).collect();
        let ea: Vec<_> = a.equity.iter().filter(|e| e.ts_ms < t).collect();
        let eb: Vec<_> = b.equity.iter().filter(|e| e.ts_ms < t).collect();
        assert!(!fa.is_empty(), "{kind:?} {iv:?} no fills before T");
        assert_eq!(fa, fb, "{kind:?} {iv:?} fills before T changed");
        assert_eq!(ea, eb, "{kind:?} {iv:?} equity before T changed");
        // and the future really differs (the test is not vacuous)
        assert_ne!(a.fills.len() + a.equity.len(), 0);
        assert_ne!(a.metrics.final_equity, b.metrics.final_equity, "{kind:?} {iv:?}");
        println!(
            "LOOKAHEAD-OK {kind:?} {iv:?}: {} fills / {} equity pts before T identical",
            fa.len(),
            ea.len()
        );
    }
}

/// Exports fills for offline analysis, and signal vs fill counts.
#[test]
fn export_fills_for_analysis() {
    let Ok(out) = std::env::var("VQ_OUT") else {
        return;
    };
    let c = candles();
    let end = c.last().expect("data").open_time_ms + 1;
    let mut summary = std::fs::File::create(format!("{out}/summary.tsv")).expect("summary");
    writeln!(
        summary,
        "scenario\tbuy_signals\tsell_signals\tbuy_fills\tsell_fills\trejected\ttrades\tfees\tfinal_equity\treturn_pct\tbh_pct\tmax_dd\twin_rate\tsharpe"
    )
    .expect("w");
    let mut fills = std::fs::File::create(format!("{out}/fills.tsv")).expect("fills");
    writeln!(fills, "scenario\tts_ms\tside\tprice\tqty\tfee\tliq").expect("w");
    for (name, kind, iv, p) in [
        ("ema_1m", StrategyKind::EmaCrossRsi, Interval::M1, EMA),
        ("ema_5m", StrategyKind::EmaCrossRsi, Interval::M5, EMA),
        ("ema_15m", StrategyKind::EmaCrossRsi, Interval::M15, EMA),
        ("ema_1h", StrategyKind::EmaCrossRsi, Interval::H1, EMA),
        ("ema_4h", StrategyKind::EmaCrossRsi, Interval::H4, EMA),
        ("dca_1h", StrategyKind::Dca, Interval::H1, DCA),
        ("dca_1m", StrategyKind::Dca, Interval::M1, DCA),
    ] {
        for (fee, slip) in [(dec!(0), dec!(0)), (dec!(10), dec!(0)), (dec!(10), dec!(5))] {
            let sc = format!("{name}_f{fee}_s{slip}");
            let r = req(kind, iv, p, fee, slip, end, loose());
            let (rep, b, s) = run(&r, &c);
            let bf = rep.fills.iter().filter(|f| f.side == Side::Buy).count();
            let sf = rep.fills.len() - bf;
            let m = &rep.metrics;
            writeln!(
                summary,
                "{sc}\t{b}\t{s}\t{bf}\t{sf}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                rep.rejected_signals,
                m.num_trades,
                m.fees_paid,
                m.final_equity,
                m.total_return_pct,
                m.buy_hold_return_pct,
                m.max_drawdown_pct,
                m.win_rate_pct,
                m.sharpe_ratio
            )
            .expect("w");
            for f in &rep.fills {
                writeln!(
                    fills,
                    "{sc}\t{}\t{:?}\t{}\t{}\t{}\t{:?}",
                    f.ts_ms, f.side, f.price, f.qty, f.fee, f.liquidity
                )
                .expect("w");
            }
        }
    }
}

/// After a risk breach the backtest keeps running: buys blocked forever, sells allowed,
/// unlike live where the strategy is stopped (fail()) and the position is left as is.
#[test]
fn breach_in_backtest_blocks_buys_but_keeps_running() {
    let c = candles();
    let end = c.last().expect("data").open_time_ms + 1;
    let mut tight = loose();
    tight.max_drawdown_pct = dec!(0.01);
    let r = req(
        StrategyKind::EmaCrossRsi,
        Interval::M1,
        EMA,
        dec!(10),
        dec!(0),
        end,
        tight,
    );
    let (rep, b, _) = run(&r, &c);
    let buys = rep.fills.iter().filter(|f| f.side == Side::Buy).count();
    let (rep2, ..) = run(
        &req(
            StrategyKind::EmaCrossRsi,
            Interval::M1,
            EMA,
            dec!(10),
            dec!(0),
            end,
            loose(),
        ),
        &c,
    );
    let buys2 = rep2.fills.iter().filter(|f| f.side == Side::Buy).count();
    println!(
        "BREACH: tight dd -> buy signals {b}, buy fills {buys}, rejected {}; loose -> buy fills {buys2}; equity points tight {} (run continues to end)",
        rep.rejected_signals,
        rep.equity.len()
    );
    assert!(buys < buys2);
    assert!(rep.rejected_signals > 0);
}

struct Recording {
    inner: Box<dyn Strategy>,
    sig: Vec<(i64, Decimal, String)>,
}

impl Strategy for Recording {
    fn id(&self) -> StrategyId {
        self.inner.id()
    }
    fn kind(&self) -> StrategyKind {
        self.inner.kind()
    }
    fn symbol(&self) -> &Symbol {
        self.inner.symbol()
    }
    fn interval(&self) -> Interval {
        self.inner.interval()
    }
    fn warmup_candles(&self) -> usize {
        self.inner.warmup_candles()
    }
    fn on_candle(&mut self, c: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        let s = self.inner.on_candle(c, ctx);
        for x in &s {
            self.sig.push((x.ts_ms, c.close, format!("{:?}", x.side)));
        }
        s
    }
    fn on_fill(&mut self, f: &Fill) {
        self.inner.on_fill(f)
    }
}

#[test]
fn export_signals() {
    let Ok(out) = std::env::var("VQ_OUT") else {
        return;
    };
    let c = candles();
    let end = c.last().expect("data").open_time_ms + 1;
    let mut f = std::fs::File::create(format!("{out}/signals.tsv")).expect("f");
    writeln!(f, "scenario\tts_ms\tclose\tside").expect("w");
    for (name, iv) in [("ema_1m", Interval::M1), ("ema_5m", Interval::M5), ("ema_15m", Interval::M15)] {
        let r = req(StrategyKind::EmaCrossRsi, iv, EMA, dec!(10), dec!(5), end, loose());
        let inner = build_strategy(r.run_id, r.kind, r.symbol.clone(), r.interval, &r.params_json)
            .expect("s");
        let mut s = Recording { inner, sig: Vec::new() };
        run_backtest_with_strategy(&r, &mut s, &c, &mut |_| {}, &|| false).expect("run");
        for (ts, close, side) in &s.sig {
            writeln!(f, "{name}\t{ts}\t{close}\t{side}").expect("w");
        }
    }
}
