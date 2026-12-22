// Client-side mirror of the C2 validate() rules. Each function returns a field → message map;
// an empty map means valid. The server stays authoritative (its 400 message is shown verbatim).
import { cmpDecimal } from './format';
import type { DcaParams, Decimal, EmaCrossRsiParams, RiskLimits, TrendVolParams } from './types';

export type FieldErrors = Record<string, string>;

const PLAIN_DECIMAL_RE = /^-?\d+(\.\d+)?$/;
const U32_MAX = 4294967295;

/** A plain decimal string as the API accepts it (no exponent, no spaces). */
export function isDecimal(s: unknown): s is Decimal {
	return typeof s === 'string' && PLAIN_DECIMAL_RE.test(s);
}

/** An unsigned 32-bit integer. */
export function isU32(n: unknown): n is number {
	return typeof n === 'number' && Number.isInteger(n) && n >= 0 && n <= U32_MAX;
}

function decGt(s: Decimal, bound: Decimal): boolean {
	return cmpDecimal(s, bound) > 0;
}

function checkPositive(errs: FieldErrors, field: string, v: unknown): boolean {
	if (!isDecimal(v)) {
		errs[field] = 'must be a decimal number';
		return false;
	}
	if (!decGt(v, '0')) {
		errs[field] = 'must be > 0';
		return false;
	}
	return true;
}

function checkU32(errs: FieldErrors, field: string, v: unknown): v is number {
	if (!isU32(v)) {
		errs[field] = 'must be a whole number';
		return false;
	}
	return true;
}

/** All amounts > 0; 0 < max_drawdown_pct <= 100; max_open_orders >= 1; max_order_quote <= max_position_quote. */
export function validateRiskLimits(r: RiskLimits): FieldErrors {
	const errs: FieldErrors = {};
	const order = checkPositive(errs, 'max_order_quote', r.max_order_quote);
	const pos = checkPositive(errs, 'max_position_quote', r.max_position_quote);
	checkPositive(errs, 'max_daily_loss_quote', r.max_daily_loss_quote);
	if (checkPositive(errs, 'max_drawdown_pct', r.max_drawdown_pct)) {
		if (decGt(r.max_drawdown_pct, '100')) errs.max_drawdown_pct = 'must be <= 100';
	}
	if (checkU32(errs, 'max_open_orders', r.max_open_orders) && r.max_open_orders < 1) {
		errs.max_open_orders = 'must be >= 1';
	}
	if (order && pos && decGt(r.max_order_quote, r.max_position_quote)) {
		errs.max_order_quote = 'must be <= max_position_quote';
	}
	return errs;
}

/** quote_amount > 0; every_n_candles >= 1; max_buys != 0; 0 <= limit_offset_bps < 10000. */
export function validateDcaParams(p: DcaParams): FieldErrors {
	const errs: FieldErrors = {};
	checkPositive(errs, 'quote_amount', p.quote_amount);
	if (checkU32(errs, 'every_n_candles', p.every_n_candles) && p.every_n_candles < 1) {
		errs.every_n_candles = 'must be >= 1';
	}
	if (p.max_buys !== null && checkU32(errs, 'max_buys', p.max_buys) && p.max_buys === 0) {
		errs.max_buys = 'must be empty (no cap) or >= 1';
	}
	if (!isDecimal(p.limit_offset_bps)) {
		errs.limit_offset_bps = 'must be a decimal number';
	} else if (cmpDecimal(p.limit_offset_bps, '0') < 0) {
		errs.limit_offset_bps = 'must be >= 0';
	} else if (cmpDecimal(p.limit_offset_bps, '10000') >= 0) {
		errs.limit_offset_bps = 'must be < 10000';
	}
	return errs;
}

/** 1 <= fast < slow; rsi_period >= 2; 0 < rsi_buy_max < rsi_sell_min <= 100; quote_amount > 0. */
export function validateEmaCrossRsiParams(p: EmaCrossRsiParams): FieldErrors {
	const errs: FieldErrors = {};
	const fast = checkU32(errs, 'fast_period', p.fast_period);
	const slow = checkU32(errs, 'slow_period', p.slow_period);
	if (fast && p.fast_period < 1) errs.fast_period = 'must be >= 1';
	else if (fast && slow && p.fast_period >= p.slow_period) {
		errs.slow_period = 'must be > fast_period';
	}
	if (checkU32(errs, 'rsi_period', p.rsi_period) && p.rsi_period < 2) {
		errs.rsi_period = 'must be >= 2';
	}
	const buy = checkPositive(errs, 'rsi_buy_max', p.rsi_buy_max);
	const sell = checkPositive(errs, 'rsi_sell_min', p.rsi_sell_min);
	if (sell && decGt(p.rsi_sell_min, '100')) errs.rsi_sell_min = 'must be <= 100';
	else if (buy && sell && cmpDecimal(p.rsi_buy_max, p.rsi_sell_min) >= 0) {
		errs.rsi_sell_min = 'must be > rsi_buy_max';
	}
	checkPositive(errs, 'quote_amount', p.quote_amount);
	return errs;
}

/**
 * 20 <= sma_period <= 400 (or 1..5 distinct sma_periods in 20..400 and no sma_period);
 * 0.05 <= target_vol <= 2; 5 <= vol_lookback <= 365; 0 < band <= 0.5; 0 <= trend_margin <= 0.2.
 */
export function validateTrendVolParams(p: TrendVolParams): FieldErrors {
	const errs: FieldErrors = {};
	if (p.sma_periods === undefined) {
		if (checkU32(errs, 'sma_period', p.sma_period) && (p.sma_period < 20 || p.sma_period > 400)) {
			errs.sma_period = 'must be 20..400';
		}
	} else {
		if (p.sma_period !== undefined) errs.sma_period = 'not allowed together with sma_periods';
		const v = p.sma_periods;
		if (v.length < 1 || v.length > 5) errs.sma_periods = 'use 1 to 5 lengths';
		else if (v.some((n) => !isU32(n) || n < 20 || n > 400))
			errs.sma_periods = 'each must be 20..400';
		else if (new Set(v).size !== v.length) errs.sma_periods = 'lengths must be different';
	}
	if (p.trend_margin !== undefined) {
		if (!isDecimal(p.trend_margin)) errs.trend_margin = 'must be a decimal number';
		else if (cmpDecimal(p.trend_margin, '0') < 0 || decGt(p.trend_margin, '0.2')) {
			errs.trend_margin = 'must be 0..0.2';
		}
	}
	if (!isDecimal(p.target_vol)) errs.target_vol = 'must be a decimal number';
	else if (cmpDecimal(p.target_vol, '0.05') < 0 || decGt(p.target_vol, '2')) {
		errs.target_vol = 'must be 0.05..2';
	}
	if (
		checkU32(errs, 'vol_lookback', p.vol_lookback) &&
		(p.vol_lookback < 5 || p.vol_lookback > 365)
	) {
		errs.vol_lookback = 'must be 5..365';
	}
	if (checkPositive(errs, 'band', p.band) && decGt(p.band, '0.5')) errs.band = 'must be <= 0.5';
	return errs;
}

/** UI percent ("2.5") to the stored decimal fraction ("0.025"); null when not a plain percent. */
export function pctToFraction(pct: string): string | null {
	const t = pct.trim();
	if (!/^\d+(\.\d+)?$/.test(t)) return null;
	const [i = '0', f = ''] = t.split('.');
	const padded = i.padStart(3, '0');
	const int = padded.slice(0, -2).replace(/^0+(?=\d)/, '');
	const frac = (padded.slice(-2) + f).replace(/0+$/, '');
	return frac === '' ? int : `${int}.${frac}`;
}

/** Stored decimal fraction ("0.025") to UI percent ("2.5"); "" for none/zero/invalid. */
export function fractionToPct(fraction: unknown): string {
	if (!isDecimal(fraction) || fraction.startsWith('-')) return '';
	const [i = '0', f = ''] = fraction.split('.');
	const f2 = f.padEnd(2, '0');
	const int = (i + f2.slice(0, 2)).replace(/^0+(?=\d)/, '');
	const frac = f2.slice(2).replace(/0+$/, '');
	const out = frac === '' ? int : `${int}.${frac}`;
	return out === '0' ? '' : out;
}

/** "50, 100, 200" to [50, 100, 200]; empty text is "not set" (value null, no error). */
export function parsePeriodList(text: string): { value: number[] | null; error: string | null } {
	const t = text.trim();
	if (t === '') return { value: null, error: null };
	const parts = t.split(/[\s,]+/).filter((x) => x !== '');
	if (!parts.every((x) => /^\d+$/.test(x))) {
		return { value: null, error: 'whole numbers separated by commas, e.g. 50, 100, 200' };
	}
	return { value: parts.map((x) => parseInt(x, 10)), error: null };
}

/** Positive decimal check for single fields (initial balances etc.). */
export function validatePositiveDecimal(v: unknown): string | null {
	const errs: FieldErrors = {};
	return checkPositive(errs, 'v', v) ? null : (errs.v ?? null);
}

/** Non-negative decimal check (fees, slippage). */
export function validateNonNegativeDecimal(v: unknown): string | null {
	if (!isDecimal(v)) return 'must be a decimal number';
	return cmpDecimal(v, '0') < 0 ? 'must be >= 0' : null;
}

/** C2 example values used as form defaults. */
export function defaultRiskLimits(): RiskLimits {
	return {
		max_order_quote: '100',
		max_position_quote: '1000',
		max_daily_loss_quote: '50',
		max_drawdown_pct: '20',
		max_open_orders: 3
	};
}

export function defaultDcaParams(): DcaParams {
	return { quote_amount: '25', every_n_candles: 24, max_buys: null, limit_offset_bps: '5' };
}

export function defaultEmaCrossRsiParams(): EmaCrossRsiParams {
	return {
		fast_period: 9,
		slow_period: 21,
		rsi_period: 14,
		rsi_buy_max: '70',
		rsi_sell_min: '80',
		quote_amount: '100'
	};
}

/** Holdout-validated defaults (docs/research/holdout-2026-12-20.md); use with interval 1d. */
export function defaultTrendVolParams(): TrendVolParams {
	return { sma_period: 50, target_vol: '0.4', vol_lookback: 30, band: '0.1' };
}

/** Parses the free-form `ml` params JSON (step 11 defines the fields). */
export function parseMlParams(text: string): {
	value: Record<string, unknown> | null;
	error: string | null;
} {
	try {
		const v: unknown = JSON.parse(text);
		if (v && typeof v === 'object' && !Array.isArray(v)) {
			return { value: v as Record<string, unknown>, error: null };
		}
		return { value: null, error: 'must be a JSON object' };
	} catch {
		return { value: null, error: 'invalid JSON' };
	}
}

/** Prefixes every key of `errs` with `prefix.` (matches the server's "params.x" naming). */
export function prefixErrors(prefix: string, errs: FieldErrors): FieldErrors {
	const out: FieldErrors = {};
	for (const [k, v] of Object.entries(errs)) out[`${prefix}.${k}`] = v;
	return out;
}
