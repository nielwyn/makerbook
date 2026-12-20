# Strategy research summary — 2026-12-20

**Verdict: no strategy beat buy-and-hold BTC out-of-sample after costs. No finalist → hidden holdout (2025-07..2026-11) not used; it stays untouched for a future candidate.**

Protocol: testing/research/PROTOCOL.md (pre-registered). OOS = walk-forward 2022-01..2025-06. B&H: CAGR ≈ +26.8%, Sharpe 0.71, maxDD 67.4%.

| Family | Configs | Best OOS result | Why it fails |
|---|---|---|---|
| Trend / momentum (trend.md) | 72 + 32 robustness | Trend filter × vol target: CAGR +27.3%, Sharpe 0.91, maxDD 38.5%, 127 trades, robust 100%, p=0.47 | Sharpe +0.20 (needs +0.25); return beat not significant |
| Calendar / mean reversion (meanrev.md) | 214 | Vol target: +29.2%, 0.80, 54.5%, p=0.39 | small edge, not significant; calendar effects eaten by costs |
| External signals (external.md) | 125 (+590 neighbours) | Funding crowd-exit: +19.5%, 0.60 | below B&H; funding adds nothing over trend; robustness 0–33% |
| Earlier EMA×RSI / DCA study (../review/2026-12-21-backtest.md) | 462 | — | below B&H OOS; 1m strongly negative |

**The one consistent finding:** trend filters (+ volatility targeting) keep roughly B&H's return while cutting the worst drawdown from ~67% to ~33–39%, robust to ±20% parameter changes and 2× costs. That is a risk reducer, not extra profit. Caveat: OOS covers one bear + one bull cycle.

Next options (owner decides): (1) adopt the trend×vol-target rule as a "B&H with crash protection" bot (paper first); (2) run it once on the holdout as an informational check (pre-declared, no re-tuning) before paper trading; (3) research other markets/assets (needs new data) — costs and efficiency of BTCUSDT make retail-scale edges unlikely.
