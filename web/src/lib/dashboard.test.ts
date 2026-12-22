import { describe, expect, it } from 'vitest';
import {
	addDec,
	botStatus,
	fmtCountdown,
	fmtLocal,
	mulDec,
	nextDecisionMs,
	pctOf,
	realMoneySummary,
	subDec,
	visibleFills
} from './dashboard';
import type { Fill, Position, Strategy } from './types';

const strat = {
	id: 's',
	name: 'trend vol 1d',
	symbol: 'BTCUSDT',
	interval: '1d',
	mode: 'live',
	state: 'running',
	initial_quote_balance: '20'
} as Strategy;
const pos = (qty: string, avg: string, pnl: string) =>
	({
		strategy_id: 's',
		symbol: 'BTCUSDT',
		qty,
		avg_entry_price: avg,
		realized_pnl: pnl
	}) as Position;

describe('decimal helpers', () => {
	it('adds, subtracts, multiplies exactly', () => {
		expect(addDec('0.1', '0.2')).toBe('0.3');
		expect(subDec('1', '2.50')).toBe('-1.50');
		expect(mulDec('0.0002', '45000.5')).toBe('9.00010');
		expect(addDec('x', '1')).toBeNull();
	});
	it('pctOf', () => {
		expect(pctOf('1', '20')).toBe('5.00');
		expect(pctOf('-0.5', '20')).toBe('-2.50');
		expect(pctOf('1', '0')).toBeNull();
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

describe('realMoneySummary', () => {
	it('all in USDT', () => {
		const r = realMoneySummary(strat, pos('0', '0', '1.00'), null);
		expect(r.holding).toBe('All in USDT');
		expect(r.value).toBe('21.00');
		expect(r.change).toBe('1.00');
		expect(r.changePct).toBe('5.00');
	});
	it('no position yet', () => {
		const r = realMoneySummary(strat, undefined, '100');
		expect(r.value).toBe('20');
		expect(r.change).toBe('0');
	});
	it('holding coin', () => {
		// bought 0.0002 @ 50000 (cost 10), cash 10; mark 60000 -> coin 12, value 22
		const r = realMoneySummary(strat, pos('0.0002', '50000', '0'), '60000');
		expect(r.holding).toBe('0.0002 BTC + 10.00 USDT');
		expect(r.value).toBe('22.0000');
		expect(r.changePct).toBe('10.00');
	});
	it('unknown price while holding', () => {
		const r = realMoneySummary(strat, pos('0.0002', '50000', '0'), null);
		expect(r.value).toBeNull();
		expect(r.change).toBeNull();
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
