# trend_vol literature review (2026-12-21)

Scope: web review (about 20 searches, 6 page reads: Rozario et al. full text, Man Group, Zarattini et al. abstract; other items from search-result summaries only, flagged "snippet"). Rule under review: close > SMA50 (daily UTC) x min(1, 0.4 / 30d realized vol, annualized x365.25), long-only spot, rebalance when |target-current| >= 0.10 or target hits 0/1. No backtests were run; no data after 2025-06-30 was used.

## Verdict: KEEP as a paper-first, tiny-size risk reducer; do not expect it to beat buy-and-hold
- The rule matches mainstream practice (slow trend gate + vol scaling). Published evidence supports trend rules on crypto as drawdown/risk reducers; return and Sharpe edge over B&H is reported by some, contested or parameter-fragile in others. This agrees with our SUMMARY.md and holdout (+7.6% vs B&H -44.6%, crash protection only).
- Concern A (signal): binary SMA gate with no hysteresis and a single lookback (SMA50). The 0.10 band does NOT damp SMA flips, because a target going to 0 or 1 bypasses it. One retail backtest claims BTC closed above its 200d SMA 36 times since 2014 and fell back below within 30 days in 25 of them (unverified source).
- Concern B (account size): at $20, a 0.10 step is ~$2, below the ~$5 min notional. Verify the order path skips/aggregates sub-minimum orders instead of rejecting repeatedly.
- Concern C (regime): all evidence is one-to-two cycles; the effect is bull-market dependent. No live track record of a comparable simple rule beating B&H was found.
- No finding says the rule is wrong. Nothing proves it persists.

## 1. Trend / TSMOM on BTC and crypto: persistence or decay?
- Rozario, Garg, et al., "A Decade of Evidence of Trend Following Investing in Cryptocurrencies", 2020, https://arxiv.org/abs/2009.12155 (full text read). Tested SMA/EMA/DEMA crossovers on hourly BTC (Bitstamp, 2011-2019), walk-forward (optimize 1y, trade next 1y): 255% annualized, but costs ignored, parameters unstable (optimal windows 200-1000h, no trend), recent 1-year slices often Sharpe <1 or negative, authors say sample too small. Takeaway: strong headline, weak robustness evidence; pre-2020.
- Han, Kang, Ryu, "Time-series and cross-sectional momentum in the cryptocurrency market", https://acfr.aut.ac.nz/__data/assets/pdf_file/0009/918729/Time_Series_and_Cross_Sectional_Momentum_in_the_Cryptocurrency_Market_with_IA.pdf (snippet). TSMOM strong, concentrated in bullish states.
- Fieberg, Liedtke, Poddig, Walker, Zaremba, "A Trend Factor for the Cross-Section of Cryptocurrency Returns", JFQA 2025, https://jfqa.org/wp-content/uploads/2024/09/24955-trend-factor-cross-section-crypto-returns.pdf (snippet). Cross-sectional trend factor (>3000 coins) robust to subperiods and costs; cross-sectional, not our single-asset rule.
- Zarattini, Pagani, Barbon, "Catching Crypto Trends", SFI RP 25-80, 2025, https://abarbon.com/papers/catching-crypto-trends (abstract only; the PDF was blocked). Ensemble of Donchian trend models + vol sizing, top-20 coins, net Sharpe >1.5, alpha 10.8% vs BTC, survivorship-free 2015-2025. Rotation across coins likely drives much of it; BTC-alone results not on the page.
- Multi-coin TSMOM 2020-Oct 2025 (8 coins, ~32%/yr, TSMOM beats cross-sectional): https://link.springer.com/article/10.1007/s11408-025-00474-9 (snippet; verify before citing).
- Hurst, Ooi, Pedersen, "A Century of Evidence on Trend-Following Investing", AQR 2017, https://www.aqr.com/insights/research/journal-article/a-century-of-evidence-on-trend-following-investing. Persistence across 67 markets since 1880 (not crypto).
- Takeaway: effect appears present post-2020 in published work but with bull dependence, crash risk, and no clean BTC-only post-2020 OOS paper. Decay is plausible (more participants, ETFs) but not demonstrated.

## 2. Volatility targeting
- Moreira, Muir, "Volatility-Managed Portfolios", J. Finance 2017, https://www.nber.org/papers/22208. Inverse-variance scaling lifts factor Sharpe (equities).
- Cederburg, O'Doherty, Wang, Yan, JFE 2020, https://www.lehigh.edu/~xuy219/research/COWY.pdf (snippet). Real-time implementable versions win in 53 of 103 strategies, lose in 50; Sharpe gain not reliable. Counter: DeMiguel, Martin-Utrera, Uppal, J. Finance 2024.
- Man Group, "Crypto: too hot to handle?", https://www.man.com/insights/crypto-too-hot-to-handle (citing Harvey et al. 2018): scaling improves vol-of-vol and left tail. Man, "In crypto we trend", https://www.man.com/insights/in-crypto-we-trend (read): MA crossover (e.g. 200d vs 50d) and breakout, vol-scaled exposure, costs included; scaling also lowers turnover costs in stress; no BTC-only B&H numbers given.
- arXiv 2603.23480 (2026), https://arxiv.org/pdf/2603.23480 (snippet): plain 20%-target benchmark had lower Sortino (1.96) than B&H (2.47); main effect is lower drawdown, muted upside.
- Settings seen: targets 10-40% (Man 10%, Zarattini 25%, ours 40%), lookbacks 30-90d (Zarattini 90d). Ours is the most aggressive target and a short window; a 40% target on BTC (annual vol typically 50-65%) means full exposure whenever vol <= 40%.
- Takeaway: vol targeting reduces risk; benefit to Sharpe is regime- and sample-dependent.

## 3. Pitfalls of this rule type
- Whipsaw filters: extent (e.g. close >2% beyond MA) and time (2-3 closes) filters reduce false flips but add lag and can cut gains; none eliminates whipsaws. StockCharts/Hill 2018 https://www.stockcharts.com/articles/arthurhill/2018/10/systemtrader---reducing-moving-average-whipsaws-with-smoothing-and-quantifying-filters-.html ; https://www.dummies.com/article/business-careers-money/personal-finance/investing/general-investing/filter-out-whipsaws-from-your-trading-decisions-189994 (practitioner sources, not peer-reviewed).
- Our band: applies to target changes below 0/1 only. In a sideways market SMA flips remain full-size (0 <-> vol-scaled). Dev OOS had 127 trades; holdout 38 trades in 17 months.
- Lag: inherent; faster SMA = more whipsaw, slower = later exits. No clean evidence which is better (Q6).
- Daily-close timestamp: 00:00 UTC is a convention, not a market close. Volatility/liquidity vary by hour and weekday: Hansen, Kim, Kimbrough, arXiv 2109.12142, https://arxiv.org/abs/2109.12142 (weekday higher, weekend lower); Baur et al., Finance Research Letters 2019, https://econpapers.repec.org/RePEc:eee:finlet:v:31:y:2019:i:c:p:78-92 (time-specific anomalies do not persist). At $20 slippage is negligible; the real risk is parameter luck in the chosen cut-off hour. Cheap robustness check: same rule at 08:00 / 12:00 UTC daily bars.
- Close vs next-open: research assumed next-open; live sends market order just after the close. Equivalent, no look-ahead.

## 4. $20 on Binance spot
- Filters LOT_SIZE (minQty/stepSize), NOTIONAL (min; applyMinToMarket), MARKET_LOT_SIZE: https://developers.binance.com/docs/binance-spot-api-docs/testnet/filters ; https://sammchardy.github.io/binance-order-filters . Exact BTCUSDT values were not verified live; read exchangeInfo (min notional commonly ~5 USDT).
- A 10-25% rebalance of $20 is $2-5: often below min notional. Effective band should be >= ~1.2 x min_notional / equity (~0.30 at $20). Skipped trades mean exposure only approximates target. Dust: step ~1e-5 BTC is fine; residue <$1.
- Fees ~0.1% taker per side (BNB discount may apply; verify). Costs were tested to 2x in our research and the strategy still ended positive in holdout.

## 5. Contradictions with common practice
- No hysteresis/confirmation on the trend gate; single lookback and single vol window (Zarattini et al., Man, Bitwise use multiple lookbacks/ensembles). Optimal windows in Rozario et al. are unstable, which argues against betting on one SMA length.
- 40% target + 30d window is aggressive/reactive compared with 10-25% targets and 90d windows in the cited work (our risk preference; flag only).
- Annualization 365.25 for a 24/7 asset: correct. Long-only, no leverage: conservative, fine.

## 6. SMA length (20/50/100/200) and SMA vs EMA vs ensembles
- No source found that shows longer beats shorter out-of-sample for BTC. Evidence is mixed and sample-specific.
- Grayscale, "The Trend Is Your Friend", 2023, https://research.grayscale.com/reports/the-trend-is-your-friend-managing-bitcoins-volatility-with-momentum-signals (snippet; page blocked): 20d/100d crossover Sharpe 1.7 vs 1.3 B&H (2012-2023); 2020-2023 better risk-adjusted but lower total return. Vendor with an interest.
- Cointelegraph, "Bitcoin trading momentum strategies with different moving averages", https://cointelegraph.com/news/bitcoin-trading-momentum-strategies-with-different-moving-averages (snippet): 50/100d SMA beat EMA counterparts in its sample; 20d dominant in some years and weak in others. Journalism-grade.
- Monash 2023 (reported via Yahoo/Bloomberg, https://uk.finance.yahoo.com/news/quant-momentum-trade-hot-again-141756696.html, secondary): trend following beat constant BTC/ETH holding, shorter lookbacks more profitable. Not verified at the source.
- Mroziewicz, Slepaczuk, "A novel approach to trading strategy parameter optimization using double out-of-sample data and walk-forward techniques", arXiv 2602.10785, https://arxiv.org/abs/2602.10785 (EMA crossovers on crypto, walk-forward, costs; body not parsed, no findings claimed).
- Rozario et al. (above): SMA best Sharpe 1.09 vs EMA 1.35 / DEMA 1.32 in-sample on BTC; but window instability dominates the type difference.
- Takeaway: SMA vs EMA is second-order; ensembles reduce dependence on one parameter, consistent with the standard trend-following literature (Hurst et al.).

## 7. Crypto-specific regime risks and guards
- Flash crashes/outage: 10 Oct 2025, ~$19B liquidations, thin books, WBETH and USDe depegs on Binance (Galaxy https://www.galaxy.com/insights/research/cryptos-flash-crash-liquidation-binance-adl-auto-deleveraging ; Cointelegraph https://cointelegraph.com/research/exclusively-obtained-orderbook-data-reveals-details-about-usde-crash). Binance 99.98% API uptime in H1 2025 (own report, https://www.binance.com/en/blog/tech/4885724370067176471) but 15 Apr 2025 AWS outage halted major exchanges (Fortune https://fortune.com/crypto/2025/04/15/binance-crypto-exchanges-amazon-web-services-aws-outage/) and ~25 min futures halt on 29 Aug 2025. A daily, spot-only, market-order bot is mostly insulated (no leverage, no stops), but a close-time order can hit a thin book or a down API; catch-up logic handles missed closes.
- Weekends: lower vol/liquidity (Kinateder & Papavassiliou 2021; Hansen et al.). Daily rule trades every day of the week, including thin Sunday 00:00 UTC. Market orders on BTCUSDT at $20 are not a size issue.
- Stablecoin: the bot holds USDT as its cash leg. A USDT depeg would hit the "safe" side; trend gates do not guard it. Practitioner guards (not found in sources, general practice, flagged as opinion): cap per-asset exposure, keep only operating funds on the exchange, optional USDC/FDUSD cash leg, circuit-breaker on abnormal spread/price deviation before sending orders.
- No source was found on how trend funds handled Oct 2025 specifically.

## 8. Live/forward track records
- No published live record of a simple BTC SMA + vol target rule vs B&H was found. Products exist but all are new, with no return data seen: Global X Bitcoin Trend Strategy ETF (BTRN, listed 21 Mar 2024, EMA-crossover signal, CME futures or T-bills) https://www.globalxetfs.com/articles/introducing-the-global-x-bitcoin-trend-strategy-etf-btrn ; Bitwise Trendwise ETFs (BITC, AETH, BTOP, Dec 2024, 10d/20d EMA rotation between futures and Treasuries) https://markets.financialcontent.com/ms.intelvalue/article/bizwire-2024-12-3-bitwise-debuts-momentum-based-trendwise-strategies-in-three-crypto-futures-etfs . Check their fact sheets for 2025 NAV vs BTC; they are a free forward test of "trend to cash" at industry scale.
- Backtest-only claims: Man AHL proxy long-short trend in BTC/ETH beat B&H since 2017 at 10% vol (secondary, Bloomberg via Yahoo); BIT Research (2026) 68.4% vs 62.8% annualized over 10y (vendor, paywalled).

## Ranked improvement candidates (forward-test in paper lab; no claim they are better)
1. Min-notional-aware trade filter: effective band = max(0.10, 1.2 x min_notional / equity); skip, do not retry, sub-min orders; log skips. Plumbing, highest practical value at $20.
2. SMA hysteresis band: on at close > SMA x 1.02, off at close < SMA x 0.98. Targets whipsaw/trade count.
3. Trend ensemble: average of SMA 50/100/200 gates (fractional trend weight), reduces dependence on one length; also naturally smooths flips.
4. Slower vol window variant: 60-90d or max(30d, 90d) vol; lower target (0.25-0.30) variant as a risk-preference option.
5. 2-close confirmation on trend flip.
6. Close-hour sensitivity: shadow-run the rule at 08:00 and 12:00 UTC daily bars.
7. Pre-trade sanity guard: skip order if BTCUSDT mid deviates abnormally from a reference (or spread too wide) and retry next hour; plus an alert if USDT trades far from 1.
Evaluate on forward paper data only (holdout used). Log per variant: trades, fees, skipped orders, exposure.
