//! Offline batch runner over makerbook_backtest (not part of the repo build).
//! usage: bt-harness DATA_DIR JOBS.jsonl OUT.jsonl
//! Each job line: {"name","kind":"dca"|"ema_cross_rsi","interval":"1h","params":{..},
//!   "start_ms","end_ms","initial_quote":"1000000","maker_bps":"10","taker_bps":"10","slippage_bps":"3"}
//! All jobs must share one [start_ms,end_ms) window per file (loaded once).
use std::io::Write;
use std::path::Path;

use makerbook_backtest::{default_rules, load_1m, run_backtest_with_strategy, BacktestRequest};
use makerbook_domain::{
    Candle, Decimal, FeeSchedule, Fill, Interval, RiskLimits, Side, Signal, StrategyId,
    StrategyKind, Symbol,
};
use makerbook_strategy::{build_strategy, Strategy, StrategyContext};
use serde::Deserialize;

#[derive(Deserialize)]
struct Job {
    name: String,
    kind: StrategyKind,
    interval: Interval,
    params: serde_json::Value,
    start_ms: i64,
    end_ms: i64,
    initial_quote: Decimal,
    maker_bps: Decimal,
    taker_bps: Decimal,
    slippage_bps: Decimal,
}

struct Counting {
    inner: Box<dyn Strategy>,
    buy_signals: u32,
    sell_signals: u32,
    signals: Vec<(i64, Side, Option<Decimal>)>,
}
impl Strategy for Counting {
    fn id(&self) -> StrategyId { self.inner.id() }
    fn kind(&self) -> StrategyKind { self.inner.kind() }
    fn symbol(&self) -> &Symbol { self.inner.symbol() }
    fn interval(&self) -> Interval { self.inner.interval() }
    fn warmup_candles(&self) -> usize { self.inner.warmup_candles() }
    fn on_candle(&mut self, c: &Candle, ctx: &StrategyContext<'_>) -> Vec<Signal> {
        let s = self.inner.on_candle(c, ctx);
        for x in &s {
            match x.side { Side::Buy => self.buy_signals += 1, Side::Sell => self.sell_signals += 1 }
            self.signals.push((x.ts_ms, x.side, x.limit_price));
        }
        s
    }
    fn on_fill(&mut self, f: &Fill) { self.inner.on_fill(f) }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = Path::new(&a[1]);
    let jobs: Vec<Job> = std::fs::read_to_string(&a[2]).unwrap().lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap()).collect();
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[3]).unwrap());
    let sym = Symbol::parse("BTCUSDT").unwrap();
    let (s0, e0) = (jobs[0].start_ms, jobs[0].end_ms);
    let candles = load_1m(data, &sym, s0, e0).unwrap();
    eprintln!("loaded {} 1m candles", candles.len());
    let huge = Decimal::from(1_000_000_000_000i64);
    for j in &jobs {
        assert!(j.start_ms == s0 && j.end_ms == e0, "one window per file");
        let id: StrategyId = "01234567-89ab-cdef-0123-456789abcdef".parse().unwrap();
        let params_json = j.params.to_string();
        let inner = build_strategy(id, j.kind, sym.clone(), j.interval, &params_json).unwrap();
        let mut strat = Counting { inner, buy_signals: 0, sell_signals: 0, signals: vec![] };
        let req = BacktestRequest {
            run_id: id, kind: j.kind, symbol: sym.clone(), interval: j.interval,
            params_json,
            risk_limits: RiskLimits { max_order_quote: huge, max_position_quote: huge,
                max_daily_loss_quote: huge, max_drawdown_pct: Decimal::ONE_HUNDRED, max_open_orders: 10 },
            start_ms: j.start_ms, end_ms: j.end_ms, initial_quote: j.initial_quote,
            fees: FeeSchedule { maker_bps: j.maker_bps, taker_bps: j.taker_bps },
            slippage_bps: j.slippage_bps, rules: default_rules(sym.clone()),
        };
        let t = std::time::Instant::now();
        let rep = run_backtest_with_strategy(&req, &mut strat, &candles, &mut |_| {}, &|| false).unwrap();
        // daily-sampled equity (last point of each UTC day) keeps output small
        let mut daily: Vec<(i64, Decimal)> = Vec::new();
        for p in &rep.equity {
            let d = p.ts_ms.div_euclid(86_400_000);
            match daily.last_mut() { Some(l) if l.0 == d => l.1 = p.equity, _ => daily.push((d, p.equity)) }
        }
        let fills: Vec<_> = rep.fills.iter().map(|f| serde_json::json!({
            "ts": f.ts_ms, "side": f.side, "price": f.price, "qty": f.qty, "fee": f.fee, "liq": f.liquidity })).collect();
        let sigs: Vec<_> = strat.signals.iter().map(|(t, s, p)| serde_json::json!([t, s, p])).collect();
        let rec = serde_json::json!({
            "name": j.name, "metrics": rep.metrics, "rejected": rep.rejected_signals, "gaps": rep.data_gaps,
            "buy_signals": strat.buy_signals, "sell_signals": strat.sell_signals,
            "fills": fills, "signals": sigs,
            "equity_daily": daily.iter().map(|(d, e)| serde_json::json!([d, e])).collect::<Vec<_>>(),
            "final_equity_exact": rep.equity.last().map(|p| p.equity),
        });
        writeln!(out, "{rec}").unwrap();
        out.flush().unwrap();
        eprintln!("{} done in {:.1}s, fills {}", j.name, t.elapsed().as_secs_f64(), rep.fills.len());
    }
}
