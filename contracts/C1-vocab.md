# C1 — Vocabulary
Same strings in serde JSON, SQL CHECKs, URLs, logs, TS.
- side: buy sell
- mode: backtest paper live (default paper; DB orders/fills/strategies hold only paper|live)
- order_type: limit limit_maker market
- time_in_force: gtc ioc fok
- order_status: pending_new new partially_filled filled canceled rejected expired (open = pending_new|new|partially_filled)
- liquidity: maker taker
- interval: 1m 5m 15m 1h 4h 1d
- strategy_kind: dca ema_cross_rsi ml trend_vol (trend_vol approved 2026-12-20; proto STRATEGY_KIND_TREND_VOL = 4, migration 00002 extends the kind CHECKs)
- strategy_state: stopped starting running stopping error
- urgency: passive (maker, limit_maker) urgent (taker ok)
- backtest_status: queued running done failed canceled
- event kind: order_update fill position strategy_status signal risk_rejected halted resumed
- exchange: binance

Proto enum ↔ string: drop enum-name prefix, lowercase. SIDE_BUY→buy, ORDER_TYPE_LIMIT_MAKER→limit_maker, INTERVAL_1M→1m. `*_UNSPECIFIED`(0) invalid → INVALID_ARGUMENT.

OrderStatus::can_transition_to (unlisted = forbidden):
- pending_new → new partially_filled filled canceled rejected expired
- new → partially_filled filled canceled expired
- partially_filled → partially_filled filled canceled expired
- filled canceled rejected expired → none (terminal)
- Reopen (approved 2026-12-20): the one exception to terminal — rejected|expired → new|partially_filled|filled, only when the engine reports that an order it wrote off (unknown outcome / vanished from exchange) reappeared on the exchange. Not part of can_transition_to; the engine does it via its own reopen path. filled and canceled stay final.

StrategyState::can_transition_to: stopped→starting; starting→running|stopped; running→stopping; stopping→stopped; error→starting|stopped; any non-error→error.
