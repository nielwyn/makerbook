import { describe, expect, it } from 'vitest';
import {
	botStatus,
	fmtCountdown,
	fmtLocal,
	nextDecisionMs,
	realMoneySummary,
	subDec,
	visibleFills
} from './dashboard';
import type { Fill, LabStrategy, Strategy } from './types';

const strat = {
	id: 's',
	name: 'trend vol 1d',
	symbol: 'BTCUSDT',
	interval: '1d',
	mode: 'live',
	state: 'running',
	initial_quote_balance: '20'
} as Strategy;
describe('subDec', () => {
	it('subtracts exactly', () => {
		expect(subDec('1', '2.50')).toBe('-1.50');
		expect(subDec('18.5', '20')).toBe('-1.5');
		expect(subDec('x', '1')).toBeNull();
	});
});

describe('nextDecisionMs', () => {
	it('is the next 00:00 UTC for 1d', () => {
		const now = Date.UTC(2026, 11, 22, 10, 30);
		expect(nextDecisionMs(now, '1d')).toBe(Date.UTC(2026, 11, 23));
		expect(nextDecisionMs(Date.UTC(2026, 11, 23), '1d')).toBe(Date.UTC(2026, 11, 24));
	});
	it('works for 4h', () => {
		expect(nextDecisionMs(Date.UTC(2026, 11, 22, 5), '4h')).toBe(Date.UTC(2026, 11, 22, 8));
	});
	it('formats local time', () => {
		expect(fmtLocal(Date.UTC(2026, 11, 23), 'Asia/Bangkok')).toContain('07:00');
	});
	it('formats countdown', () => {
		expect(fmtCountdown(30_000)).toBe('any moment');
		expect(fmtCountdown(5 * 3_600_000 + 12 * 60_000)).toBe('in 5h 12m');
		expect(fmtCountdown(3 * 60_000)).toBe('in 3m');
	});
});

const item = (o: Partial<LabStrategy>) =>
	({
		initial_quote: '20',
		equity: '20',
		return_pct: '0',
		base_qty: '0',
		quote_qty: '20',
		...o
	}) as LabStrategy;

describe('realMoneySummary', () => {
	it('all in USDT', () => {
		const r = realMoneySummary(strat, item({ equity: '21', return_pct: '5' }));
		expect(r.holding).toBe('All in USDT');
		expect(r.value).toBe('21');
		expect(r.change).toBe('1');
		expect(r.changePct).toBe('5');
	});
	it('holding coin', () => {
		const r = realMoneySummary(
			strat,
			item({
				base_qty: '0.0003',
				quote_qty: '5',
				equity: '18.50',
				return_pct: '-7.5',
				mark_price: '45000'
			})
		);
		expect(r.holding).toBe('0.0003 BTC + 5.00 USDT');
		expect(r.value).toBe('18.50');
		expect(r.change).toBe('-1.50');
	});
	it('missing item', () => {
		const r = realMoneySummary(strat, undefined);
		expect(r.value).toBeNull();
		expect(r.holding).toBe('—');
	});
});

describe('visibleFills / botStatus', () => {
	it('filters practice fills', () => {
		const f = [{ mode: 'live' }, { mode: 'paper' }] as Fill[];
		expect(visibleFills(f, false)).toHaveLength(1);
		expect(visibleFills(f, true)).toHaveLength(2);
	});
	it('status line', () => {
		expect(botStatus({ connected: true, halted: false }, null).text).toBe('Bot running ✓');
		expect(botStatus({ connected: true, halted: true }, null).level).toBe('bad');
		expect(botStatus({ connected: false, halted: false }, null).level).toBe('warn');
		expect(botStatus(null, 'x').level).toBe('bad');
	});
});
