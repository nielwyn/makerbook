import { describe, expect, it } from 'vitest';
import type { DcaParams, EmaCrossRsiParams, RiskLimits } from './types';
import {
	defaultDcaParams,
	defaultEmaCrossRsiParams,
	defaultRiskLimits,
	isDecimal,
	isU32,
	validateDcaParams,
	validateEmaCrossRsiParams,
	parseMlParams,
	prefixErrors,
	validateNonNegativeDecimal,
	validatePositiveDecimal,
	validateRiskLimits
} from './validate';

const risk: RiskLimits = {
	max_order_quote: '100',
	max_position_quote: '1000',
	max_daily_loss_quote: '50',
	max_drawdown_pct: '20',
	max_open_orders: 3
};
const dca: DcaParams = {
	quote_amount: '25',
	every_n_candles: 24,
	max_buys: null,
	limit_offset_bps: '5'
};
const ema: EmaCrossRsiParams = {
	fast_period: 9,
	slow_period: 21,
	rsi_period: 14,
	rsi_buy_max: '70',
	rsi_sell_min: '80',
	quote_amount: '100'
};

describe('primitives', () => {
	it('isDecimal', () => {
		expect(isDecimal('1.5')).toBe(true);
		expect(isDecimal('-1')).toBe(true);
		expect(isDecimal('1e5')).toBe(false);
		expect(isDecimal(' 1')).toBe(false);
		expect(isDecimal('')).toBe(false);
		expect(isDecimal(1)).toBe(false);
	});
	it('isU32', () => {
		expect(isU32(0)).toBe(true);
		expect(isU32(1.5)).toBe(false);
		expect(isU32(-1)).toBe(false);
		expect(isU32(4294967296)).toBe(false);
	});
	it('single-field helpers', () => {
		expect(validatePositiveDecimal('1')).toBeNull();
		expect(validatePositiveDecimal('0')).toBe('must be > 0');
		expect(validateNonNegativeDecimal('0')).toBeNull();
		expect(validateNonNegativeDecimal('-1')).toBe('must be >= 0');
		expect(validateNonNegativeDecimal('x')).toBe('must be a decimal number');
	});
});

describe('validateRiskLimits', () => {
	it('accepts the C2 example', () => {
		expect(validateRiskLimits(risk)).toEqual({});
	});
	it.each([
		['max_order_quote', { max_order_quote: '0' }],
		['max_position_quote', { max_position_quote: '-1' }],
		['max_daily_loss_quote', { max_daily_loss_quote: '0' }],
		['max_drawdown_pct', { max_drawdown_pct: '0' }],
		['max_drawdown_pct', { max_drawdown_pct: '100.01' }],
		['max_open_orders', { max_open_orders: 0 }],
		['max_order_quote', { max_order_quote: '1001' }],
		['max_order_quote', { max_order_quote: 'abc' }]
	])('rejects %s', (field, patch) => {
		expect(validateRiskLimits({ ...risk, ...patch })).toHaveProperty(field);
	});
	it('allows drawdown 100 and order == position', () => {
		expect(
			validateRiskLimits({ ...risk, max_drawdown_pct: '100', max_order_quote: '1000' })
		).toEqual({});
	});
});

describe('validateDcaParams', () => {
	it('accepts the C2 example', () => {
		expect(validateDcaParams(dca)).toEqual({});
		expect(validateDcaParams({ ...dca, max_buys: 5, limit_offset_bps: '0' })).toEqual({});
	});
	it.each([
		['quote_amount', { quote_amount: '0' }],
		['every_n_candles', { every_n_candles: 0 }],
		['max_buys', { max_buys: 0 }],
		['limit_offset_bps', { limit_offset_bps: '-0.1' }],
		['limit_offset_bps', { limit_offset_bps: '10000' }]
	])('rejects %s', (field, patch) => {
		expect(validateDcaParams({ ...dca, ...patch })).toHaveProperty(field);
	});
});

describe('validateEmaCrossRsiParams', () => {
	it('accepts the C2 example', () => {
		expect(validateEmaCrossRsiParams(ema)).toEqual({});
		expect(validateEmaCrossRsiParams({ ...ema, rsi_sell_min: '100' })).toEqual({});
	});
	it.each([
		['fast_period', { fast_period: 0 }],
		['slow_period', { slow_period: 9 }],
		['rsi_period', { rsi_period: 1 }],
		['rsi_buy_max', { rsi_buy_max: '0' }],
		['rsi_sell_min', { rsi_sell_min: '70' }],
		['rsi_sell_min', { rsi_sell_min: '100.5' }],
		['quote_amount', { quote_amount: '0' }]
	])('rejects %s', (field, patch) => {
		expect(validateEmaCrossRsiParams({ ...ema, ...patch })).toHaveProperty(field);
	});
});

describe('form helpers', () => {
	it('defaults are valid', () => {
		expect(validateRiskLimits(defaultRiskLimits())).toEqual({});
		expect(validateDcaParams(defaultDcaParams())).toEqual({});
		expect(validateEmaCrossRsiParams(defaultEmaCrossRsiParams())).toEqual({});
	});
	it('parseMlParams', () => {
		expect(parseMlParams('{"model":"m1"}')).toEqual({ value: { model: 'm1' }, error: null });
		expect(parseMlParams('[1]').error).toBe('must be a JSON object');
		expect(parseMlParams('{').error).toBe('invalid JSON');
	});
	it('prefixErrors', () => {
		expect(prefixErrors('params', { a: 'x' })).toEqual({ 'params.a': 'x' });
	});
});
