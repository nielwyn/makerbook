//! 100k EMA / RSI updates.
#![allow(missing_docs)]

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion};
use makerbook_indicators::{Ema, Indicator, Rsi};
use rust_decimal::Decimal;

fn inputs() -> Vec<Decimal> {
    (0..100_000i64)
        .map(|i| Decimal::new(2_000_000 + (i * 7919) % 50_000 - 25_000, 2))
        .collect()
}

fn bench(c: &mut Criterion) {
    let xs = inputs();
    c.bench_function("ema21_100k", |b| {
        b.iter(|| {
            let mut e = Ema::new(21).expect("valid period");
            for x in &xs {
                black_box(e.update(*x));
            }
        })
    });
    c.bench_function("rsi14_100k", |b| {
        b.iter(|| {
            let mut r = Rsi::new(14).expect("valid period");
            for x in &xs {
                black_box(r.update(*x));
            }
        })
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
