// Dashboard helpers (pure; unit-tested). Money stays in decimal strings: arithmetic is exact
// BigInt on scaled integers, never a JS number.
import { fmtDecimal, fmtQty, parseDecimal } from './format';
import {
	INTERVAL_MS,
	type Decimal,
	type Fill,
	type Interval,
	type LabStrategy,
	type Strategy
} from './types';

/** Exact decimal difference a - b; null when an input is not a decimal. */
export function subDec(a: Decimal, b: Decimal): Decimal | null {
	const x = parseDecimal(a);
	const y = parseDecimal(b);
	if (!x || !y) return null;
	const sc = Math.max(x.frac.length, y.frac.length);
	const big = (d: NonNullable<typeof x>) => {
		const n = BigInt(d.int + d.frac.padEnd(sc, '0'));
		return d.neg ? -n : n;
	};
	const diff = big(x) - big(y);
	const neg = diff < 0n;
	const digits = (neg ? -diff : diff).toString().padStart(sc + 1, '0');
	const int = digits.slice(0, digits.length - sc);
	return (neg ? '-' : '') + int + (sc > 0 ? '.' + digits.slice(digits.length - sc) : '');
}

/** Next interval boundary (UTC-aligned) strictly after nowMs: the daily close for "1d" is 00:00 UTC. */
export function nextDecisionMs(nowMs: number, interval: Interval): number {
	const len = INTERVAL_MS[interval];
	return (Math.floor(nowMs / len) + 1) * len;
}

/** "Wed 07:00" style local time (or in `timeZone` when given, for tests). */
export function fmtLocal(ms: number, timeZone?: string): string {
	return new Intl.DateTimeFormat('en-GB', {
		weekday: 'short',
		day: 'numeric',
		month: 'short',
		hour: '2-digit',
		minute: '2-digit',
		hour12: false,
		timeZone
	}).format(new Date(ms));
}

/** "in 5h 12m" / "in 3m" / "any moment". */
export function fmtCountdown(ms: number): string {
	if (ms < 60_000) return 'any moment';
	const mins = Math.floor(ms / 60_000);
	const h = Math.floor(mins / 60);
	const m = mins % 60;
	return h > 0 ? `in ${h}h ${m}m` : `in ${m}m`;
}

export interface RealMoney {
	strategyId: string;
	name: string;
	symbol: string;
	interval: Interval;
	state: Strategy['state'];
	/** Lab equity; null while the lab summary has no item for this strategy. */
	value: Decimal | null;
	/** "All in USDT" or "0.0003 BTC + 5.00 USDT"; "—" when unknown. */
	holding: string;
	/** equity - initial_quote. */
	change: Decimal | null;
	/** Lab return_pct. */
	changePct: Decimal | null;
}

/** Live (real-money) strategies only. */
export const liveStrategies = (all: Strategy[]): Strategy[] => all.filter((s) => s.mode === 'live');

/** Real-money summary straight from the Lab summary item (single source of truth). */
export function realMoneySummary(s: Strategy, item: LabStrategy | undefined): RealMoney {
	const base = s.symbol.replace(/USDT$/, '');
	const common = {
		strategyId: s.id,
		name: s.name,
		symbol: s.symbol,
		interval: s.interval,
		state: s.state
	};
	if (!item) return { ...common, value: null, holding: '—', change: null, changePct: null };
	const held =
		(parseDecimal(item.base_qty) ?? { int: '0', frac: '' }).int +
		(parseDecimal(item.base_qty)?.frac ?? '');
	const holding = /^0*$/.test(held)
		? 'All in USDT'
		: `${fmtQty(item.base_qty)} ${base} + ${fmtDecimal(item.quote_qty, 2)} USDT`;
	return {
		...common,
		value: item.equity,
		holding,
		change: subDec(item.equity, item.initial_quote),
		changePct: item.return_pct
	};
}

/** Fills to show: real-money only unless `includePractice`. Fills of unknown strategy count by their own mode. */
export function visibleFills(fills: Fill[], includePractice: boolean): Fill[] {
	return includePractice ? fills : fills.filter((f) => f.mode === 'live');
}

export type BotStatus = { text: string; level: 'ok' | 'warn' | 'bad' };

/** One-line bot state for the top strip. */
export function botStatus(
	st: { connected: boolean; halted: boolean } | null,
	error: string | null
): BotStatus {
	if (!st)
		return { text: error ? 'Bot status unavailable' : 'Loading…', level: error ? 'bad' : 'warn' };
	if (st.halted) return { text: 'HALTED — trading is stopped', level: 'bad' };
	if (!st.connected) return { text: 'Bot not connected', level: 'warn' };
	return { text: 'Bot running ✓', level: 'ok' };
}
