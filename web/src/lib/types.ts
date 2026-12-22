// Wire types mirroring contracts C1 (vocabulary), C2 (domain serde JSON) and C7 (HTTP/WS DTOs).
// Decimals are strings, times are integer milliseconds, enums are C1 string unions.

export type Decimal = string;

// ---- C1 enums
export type Side = 'buy' | 'sell';
export type Mode = 'backtest' | 'paper' | 'live';
export type OrderType = 'limit' | 'limit_maker' | 'market';
export type TimeInForce = 'gtc' | 'ioc' | 'fok';
export type OrderStatus =
	'pending_new' | 'new' | 'partially_filled' | 'filled' | 'canceled' | 'rejected' | 'expired';
export type Liquidity = 'maker' | 'taker';
export type Interval = '1m' | '5m' | '15m' | '1h' | '4h' | '1d';
export type StrategyKind = 'dca' | 'ema_cross_rsi' | 'ml' | 'trend_vol';
export type StrategyState = 'stopped' | 'starting' | 'running' | 'stopping' | 'error';
export type Urgency = 'passive' | 'urgent';
export type BacktestStatus = 'queued' | 'running' | 'done' | 'failed' | 'canceled';
export type EventKind =
	| 'order_update'
	| 'fill'
	| 'position'
	| 'strategy_status'
	| 'signal'
	| 'risk_rejected'
	| 'halted'
	| 'resumed';
export type Exchange = 'binance';

export const SIDES: readonly Side[] = ['buy', 'sell'];
export const ORDER_STATUSES: readonly OrderStatus[] = [
	'pending_new',
	'new',
	'partially_filled',
	'filled',
	'canceled',
	'rejected',
	'expired'
];
export const INTERVALS: readonly Interval[] = ['1m', '5m', '15m', '1h', '4h', '1d'];
/** Interval length in ms (C2 Interval::duration_ms). */
export const INTERVAL_MS: Readonly<Record<Interval, number>> = {
	'1m': 60_000,
	'5m': 300_000,
	'15m': 900_000,
	'1h': 3_600_000,
	'4h': 14_400_000,
	'1d': 86_400_000
};
export const STRATEGY_KINDS: readonly StrategyKind[] = ['dca', 'ema_cross_rsi', 'ml', 'trend_vol'];
export const BACKTEST_STATUSES: readonly BacktestStatus[] = [
	'queued',
	'running',
	'done',
	'failed',
	'canceled'
];

/** open = pending_new | new | partially_filled (C1). */
export function isOpenStatus(s: OrderStatus): boolean {
	return s === 'pending_new' || s === 'new' || s === 'partially_filled';
}

// ---- C2 market
export interface BookLevel {
	price: Decimal;
	qty: Decimal;
}
export interface Candle {
	symbol: string;
	interval: Interval;
	open_time_ms: number;
	close_time_ms: number;
	open: Decimal;
	high: Decimal;
	low: Decimal;
	close: Decimal;
	volume: Decimal;
	quote_volume: Decimal;
	trades: number;
	closed: boolean;
}
export interface Trade {
	symbol: string;
	trade_id: number;
	price: Decimal;
	qty: Decimal;
	ts_ms: number;
	buyer_is_maker: boolean;
}
export interface TopOfBook {
	symbol: string;
	bid: BookLevel;
	ask: BookLevel;
	ts_ms: number;
}

// ---- C2 orders / fills / positions
export interface Order {
	client_order_id: string;
	exchange_order_id: string | null;
	strategy_id: string | null;
	symbol: string;
	side: Side;
	order_type: OrderType;
	time_in_force: TimeInForce;
	price: Decimal | null;
	qty: Decimal;
	filled_qty: Decimal;
	avg_fill_price: Decimal | null;
	status: OrderStatus;
	mode: Mode;
	reject_reason: string | null;
	created_ms: number;
	updated_ms: number;
}
export interface Fill {
	fill_id: string;
	client_order_id: string;
	strategy_id: string | null;
	symbol: string;
	side: Side;
	price: Decimal;
	qty: Decimal;
	fee: Decimal;
	fee_asset: string;
	liquidity: Liquidity;
	mode: Mode;
	ts_ms: number;
}
export interface Position {
	strategy_id: string;
	symbol: string;
	qty: Decimal;
	avg_entry_price: Decimal;
	realized_pnl: Decimal;
	fees_paid_quote: Decimal;
	/** Fees in a third asset (e.g. BNB), unconverted: asset → amount (C2, 2026-12-20). */
	other_fees?: Record<string, Decimal>;
	updated_ms: number;
}

// ---- C2 strategy
/** JSON: {"base_qty":"0.01"} | {"quote_amount":"100"} | "close_position" */
export type SignalSize = { base_qty: Decimal } | { quote_amount: Decimal } | 'close_position';
export interface Signal {
	strategy_id: string;
	symbol: string;
	side: Side;
	size: SignalSize;
	limit_price: Decimal | null;
	urgency: Urgency;
	reason: string;
	ts_ms: number;
}
export interface RiskLimits {
	max_order_quote: Decimal;
	max_position_quote: Decimal;
	max_daily_loss_quote: Decimal;
	max_drawdown_pct: Decimal;
	max_open_orders: number;
}
export interface DcaParams {
	quote_amount: Decimal;
	every_n_candles: number;
	max_buys: number | null;
	limit_offset_bps: Decimal;
}
export interface EmaCrossRsiParams {
	fast_period: number;
	slow_period: number;
	rsi_period: number;
	rsi_buy_max: Decimal;
	rsi_sell_min: Decimal;
	quote_amount: Decimal;
}
/** `ml` params are defined by step 11; they travel as opaque JSON. */
export type MlParams = Record<string, unknown>;
/** C2 TrendVolParams (trend filter × vol target, 2026-12-20). */
export interface TrendVolParams {
	/** Required unless `sma_periods` is set (then it must be absent). */
	sma_period?: number;
	target_vol: Decimal;
	vol_lookback: number;
	band: Decimal;
	/** Approved 2026-12-22, optional (default 0): fraction, e.g. "0.02" = 2%. */
	trend_margin?: Decimal;
	/** Approved 2026-12-22, optional: 1..5 trend lengths replacing `sma_period`. */
	sma_periods?: number[];
}
export type StrategyParams = DcaParams | EmaCrossRsiParams | TrendVolParams | MlParams;

// ---- C2 backtest
export interface EquityPoint {
	ts_ms: number;
	equity: Decimal;
}
export interface BacktestMetrics {
	initial_equity: Decimal;
	final_equity: Decimal;
	total_return_pct: Decimal;
	buy_hold_return_pct: Decimal;
	max_drawdown_pct: Decimal;
	sharpe_ratio: Decimal;
	num_trades: number;
	win_rate_pct: Decimal;
	fees_paid: Decimal;
	exposure_pct: Decimal;
}

// ---- C7 DTOs
export interface Strategy {
	id: string;
	name: string;
	kind: StrategyKind;
	symbol: string;
	interval: Interval;
	mode: Mode;
	params: StrategyParams;
	risk_limits: RiskLimits;
	initial_quote_balance: Decimal;
	state: StrategyState;
	state_message: string | null;
	created_ms: number;
	updated_ms: number;
}
export interface StrategyIn {
	name: string;
	kind: StrategyKind;
	symbol: string;
	interval: Interval;
	mode: Mode;
	params: StrategyParams;
	risk_limits: RiskLimits;
	initial_quote_balance: Decimal;
}
export interface BacktestRun {
	id: string;
	kind: StrategyKind;
	symbol: string;
	interval: Interval;
	params: StrategyParams;
	risk_limits: RiskLimits;
	start_ms: number;
	end_ms: number;
	initial_quote: Decimal;
	fee_maker_bps: Decimal;
	fee_taker_bps: Decimal;
	slippage_bps: Decimal;
	status: BacktestStatus;
	processed_candles: number;
	total_candles: number;
	metrics: BacktestMetrics | null;
	error: string | null;
	created_ms: number;
	started_ms: number | null;
	finished_ms: number | null;
}
export interface BacktestIn {
	kind: StrategyKind;
	symbol: string;
	interval: Interval;
	params: StrategyParams;
	risk_limits: RiskLimits;
	start_ms: number;
	end_ms: number;
	initial_quote: Decimal;
	fee_maker_bps?: Decimal;
	fee_taker_bps?: Decimal;
	slippage_bps?: Decimal;
}
export interface EngineStatus {
	connected: boolean;
	engine_run_id: string | null;
	halted: boolean;
	live_enabled: boolean;
	version: string | null;
	started_ms: number | null;
}
/** C7 paginated list. next_cursor is opaque: pass it back as ?cursor for the next page. */
export interface Page<T> {
	items: T[];
	next_cursor: string | null;
}
/** C7 Credential: a stored testnet key pair. Key material is never returned. */
export interface Credential {
	id: string;
	exchange: 'binance';
	label: string;
	testnet: true;
	created_ms: number;
}
/** C7 CredentialIn: sent once, never stored client-side (testnet is always true server-side). */
export interface CredentialIn {
	exchange: 'binance';
	label: string;
	api_key: string;
	api_secret: string;
}
export interface HaltResult {
	canceled_orders: number;
	stopped_strategies: number;
}

// ---- C7 WS frames (server → client), discriminated on `type`
export interface StrategyStatusData {
	strategy_id: string;
	state: StrategyState;
	message: string | null;
}
export interface RiskRejectedData {
	strategy_id: string;
	signal: Signal;
	reason: string;
}
export interface HaltedData {
	reason: string;
	canceled_orders: number;
}
export interface ResumedData {
	reason: string;
}
export interface BacktestProgressData {
	run_id: string;
	processed_candles: number;
	total_candles: number;
}
export interface BacktestFinishedData {
	run_id: string;
	status: BacktestStatus;
}

export type WsMessage =
	| { type: 'order_update'; data: Order }
	| { type: 'fill'; data: Fill }
	| { type: 'position'; data: Position }
	| { type: 'strategy_status'; data: StrategyStatusData }
	| { type: 'signal'; data: Signal }
	| { type: 'risk_rejected'; data: RiskRejectedData }
	| { type: 'halted'; data: HaltedData }
	| { type: 'resumed'; data: ResumedData }
	| { type: 'top_of_book'; data: TopOfBook }
	| { type: 'trade'; data: Trade }
	| { type: 'candle'; data: Candle }
	| { type: 'backtest_progress'; data: BacktestProgressData }
	| { type: 'backtest_finished'; data: BacktestFinishedData }
	| { type: 'engine_status'; data: EngineStatus };

export type WsMessageType = WsMessage['type'];

export const WS_MESSAGE_TYPES: readonly WsMessageType[] = [
	'order_update',
	'fill',
	'position',
	'strategy_status',
	'signal',
	'risk_rejected',
	'halted',
	'resumed',
	'top_of_book',
	'trade',
	'candle',
	'backtest_progress',
	'backtest_finished',
	'engine_status'
];

/** Client → server frames. */
export type WsClientMessage =
	| { type: 'subscribe_market'; data: { symbol: string; interval: Interval } }
	| { type: 'unsubscribe_market'; data: { symbol: string; interval: Interval } };

// ---- Paper strategy lab (GET /api/lab/summary, added 2026-12-21)
export interface LabPoint {
	ts_ms: number;
	equity: Decimal;
	/** Percent since the strategy's start ("12.5" = +12.5 %). */
	return_pct: Decimal;
	/** Buy-and-hold of the symbol over the same period; null while no start price is known. */
	bh_return_pct: Decimal | null;
}
export interface LabStrategy {
	strategy_id: string;
	name: string;
	kind: StrategyKind;
	symbol: string;
	interval: Interval;
	mode: Mode;
	state: StrategyState;
	state_message: string | null;
	params: StrategyParams;
	initial_quote: Decimal;
	start_ms: number;
	equity: Decimal;
	return_pct: Decimal;
	max_drawdown_pct: Decimal;
	/** Orders with at least one fill. */
	trades: number;
	fills: number;
	quote_qty: Decimal;
	base_qty: Decimal;
	exposure_pct: Decimal;
	mark_price: Decimal | null;
	mark_ms: number | null;
	bh_start_price: Decimal | null;
	/** Time of bh_start_price; bh_approx = not a 1m close near the strategy's start. */
	bh_start_ms: number | null;
	bh_approx: boolean;
	bh_return_pct: Decimal | null;
	points: LabPoint[];
}
export type KeyCheckStatus = 'not_applicable' | 'no_key' | 'failed' | 'ok';
export interface LabHealth {
	engine: EngineStatus;
	venue: 'testnet' | 'mainnet';
	latest_candle_ms: number | null;
	key_check: { status: KeyCheckStatus; message: string | null };
}
export interface LabSummary {
	generated_ms: number;
	health: LabHealth;
	items: LabStrategy[];
}
