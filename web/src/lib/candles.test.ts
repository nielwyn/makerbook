import { describe, expect, it } from 'vitest';
import { isCandleGap, mergeCandles } from './candles';
import type { Candle } from './types';

const MIN = 60_000;

function candle(open_time_ms: number, closed = true): Candle {
	return {
		symbol: 'BTCUSDT',
		interval: '1m',
		open_time_ms,
		close_time_ms: open_time_ms + MIN - 1,
		open: '1',
		high: '1',
		low: '1',
		close: '1',
		volume: '1',
		quote_volume: '1',
		trades: 1,
		closed
	};
}

describe('isCandleGap', () => {
	const cases: [number | null, number, boolean, string][] = [
		[null, 5 * MIN, false, 'empty chart'],
		[0, 0, false, 'same bar (forming update)'],
		[0, MIN, false, 'next bar'],
		[0, MIN + 1, true, 'just over one interval'],
		[0, 2 * MIN, true, 'one bar missing'],
		[10 * MIN, 5 * MIN, false, 'older bar']
	];
	it.each(cases)('last %s, next %d → %s (%s)', (last, next, want) => {
		expect(isCandleGap(last, next, MIN)).toBe(want);
	});

	it('uses the given interval', () => {
		expect(isCandleGap(0, 3_600_000, 3_600_000)).toBe(false);
		expect(isCandleGap(0, 2 * 3_600_000, 3_600_000)).toBe(true);
	});
});

describe('mergeCandles', () => {
	it('keeps live bars newer than the fetched history', () => {
		const fetched = [candle(0), candle(MIN), candle(2 * MIN)];
		const current = [candle(MIN), candle(5 * MIN), candle(6 * MIN, false)];
		expect(mergeCandles(fetched, current, 10).map((c) => c.open_time_ms)).toEqual([
			0,
			MIN,
			2 * MIN,
			5 * MIN,
			6 * MIN
		]);
	});

	it('keeps the current bars when nothing was fetched and caps the length', () => {
		expect(mergeCandles([], [candle(MIN)], 10).map((c) => c.open_time_ms)).toEqual([MIN]);
		const fetched = [candle(0), candle(MIN), candle(2 * MIN)];
		expect(mergeCandles(fetched, [], 2).map((c) => c.open_time_ms)).toEqual([MIN, 2 * MIN]);
	});
});
