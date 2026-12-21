import { describe, expect, it } from 'vitest';
import {
	cmpDecimal,
	fmtDecimal,
	fmtPct,
	fmtQty,
	fmtTime,
	parseDecimal,
	signDecimal
} from './format';

describe('fmtDecimal', () => {
	it.each([
		['1.005', 2, '1.01'],
		['1.004', 2, '1.00'],
		['2.5', 0, '3'],
		['-2.5', 0, '-3'],
		['-1.005', 2, '-1.01'],
		['0.999', 2, '1.00'],
		['9.995', 2, '10.00'],
		['999999.995', 2, '1,000,000.00'],
		['1234567.891', 1, '1,234,567.9'],
		['100', 0, '100'],
		['1000', 0, '1,000']
	])('rounds half away from zero: %s @%d → %s', (s, dp, want) => {
		expect(fmtDecimal(s, dp)).toBe(want);
	});

	it('pads the fraction', () => {
		expect(fmtDecimal('1', 4)).toBe('1.0000');
		expect(fmtDecimal('1.2', 3)).toBe('1.200');
		expect(fmtDecimal('.5', 2)).toBe('0.50');
		expect(fmtDecimal('0001.50', 2)).toBe('1.50');
	});

	it('handles negatives and negative zero', () => {
		expect(fmtDecimal('-1234.5', 2)).toBe('-1,234.50');
		expect(fmtDecimal('-0', 2)).toBe('0.00');
		expect(fmtDecimal('-0.004', 2)).toBe('0.00');
		expect(fmtDecimal('-0.005', 2)).toBe('-0.01');
		expect(fmtDecimal('-0.0', 0)).toBe('0');
	});

	it('keeps exact digits beyond float precision', () => {
		expect(fmtDecimal('12345678901234567890.123456789012345678', 18)).toBe(
			'12,345,678,901,234,567,890.123456789012345678'
		);
		expect(fmtDecimal('0.1000000000000000055', 18)).toBe('0.100000000000000006');
	});

	it('returns invalid input unchanged', () => {
		expect(fmtDecimal('abc', 2)).toBe('abc');
		expect(fmtDecimal('', 2)).toBe('');
	});
});

describe('fmtPct', () => {
	it('appends percent', () => {
		expect(fmtPct('12.5')).toBe('12.50%');
		expect(fmtPct('-3.14159', 3)).toBe('-3.142%');
		expect(fmtPct('x')).toBe('x');
	});
});

describe('fmtTime', () => {
	it('formats UTC', () => {
		expect(fmtTime(0)).toBe('1970-01-01 00:00:00');
		expect(fmtTime(1718000000123)).toBe('2024-06-10 06:13:20');
	});
});

describe('cmpDecimal', () => {
	it.each([
		['1', '2', -1],
		['2', '1', 1],
		['1.0', '1', 0],
		['-1', '1', -1],
		['-2', '-1', -1],
		['-0', '0', 0],
		['10', '9.99', 1],
		['0.10', '0.09', 1],
		['-0.10', '-0.09', -1],
		['100000000000000000001', '100000000000000000000', 1]
	])('%s vs %s → %d', (a, b, want) => {
		expect(cmpDecimal(a, b)).toBe(want);
	});

	it('sorts', () => {
		expect(['3', '-1', '10', '2.5', '0'].sort(cmpDecimal)).toEqual(['-1', '0', '2.5', '3', '10']);
	});

	it('orders invalid first', () => {
		expect(cmpDecimal('x', '1')).toBe(-1);
		expect(cmpDecimal('1', 'x')).toBe(1);
	});
});

describe('parseDecimal / signDecimal', () => {
	it('parses', () => {
		expect(parseDecimal('-001.20')).toEqual({ neg: true, int: '1', frac: '20' });
		expect(parseDecimal('1e5')).toBeNull();
		expect(parseDecimal('.')).toBeNull();
	});
	it('signs', () => {
		expect(signDecimal('-0.1')).toBe(-1);
		expect(signDecimal('0.000')).toBe(0);
		expect(signDecimal('5')).toBe(1);
	});
});

describe('fmtQty', () => {
	it('trims trailing zeros up to 8 decimals', () => {
		expect(fmtQty('0.01500000')).toBe('0.015');
		expect(fmtQty('2.00000000')).toBe('2');
		expect(fmtQty('0.123456789')).toBe('0.12345679');
		expect(fmtQty('1234.5')).toBe('1,234.5');
		expect(fmtQty('abc')).toBe('abc');
	});
});
