// Dashboard helpers (pure; unit-tested). Money stays in decimal strings: arithmetic is exact
// BigInt on scaled integers, never a JS number.
import { fmtDecimal, fmtQty, parseDecimal } from './format';
import {
	INTERVAL_MS,
	type Decimal,
	type Fill,
	type Interval,
	type Position,
	type Strategy
} from './types';

interface Scaled {
	n: bigint;
	sc: number;
}

function toScaled(s: Decimal): Scaled | null {
	const p = parseDecimal(s);
	if (!p) return null;
	const n = BigInt(p.int + p.frac);
	return { n: p.neg ? -n : n, sc: p.frac.length };
}

function rescale(a: Scaled, sc: number): bigint {
	return a.n * 10n ** BigInt(sc - a.sc);
}

function fromScaled(a: Scaled): Decimal {
	const neg = a.n < 0n;
	const digits = (neg ? -a.n : a.n).toString().padStart(a.sc + 1, '0');
	const int = digits.slice(0, digits.length - a.sc);
	const frac = digits.slice(digits.length - a.sc);
	return (neg ? '-' : '') + int + (a.sc > 0 ? '.' + frac : '');
}

function bin(a: Decimal, b: Decimal, op: '+' | '-' | '*'): Decimal | null {
	const x = toScaled(a);
	const y = toScaled(b);
	if (!x || !y) return null;
	if (op === '*') return fromScaled({ n: x.n * y.n, sc: x.sc + y.sc });
	const sc = Math.max(x.sc, y.sc);
	const [p, q] = [rescale(x, sc), rescale(y, sc)];
	return fromScaled({ n: op === '+' ? p + q : p - q, sc });
}

/** Exact decimal sum; null when an input is not a decimal. */
export const addDec = (a: Decimal, b: Decimal): Decimal | null => bin(a, b, '+');
/** Exact decimal difference; null when an input is not a decimal. */
export const subDec = (a: Decimal, b: Decimal): Decimal | null => bin(a, b, '-');
/** Exact decimal product; null when an input is not a decimal. */
export const mulDec = (a: Decimal, b: Decimal): Decimal | null => bin(a, b, '*');

/** part / whole as a percent string with 2 decimals, truncated ("12.34"); null if whole is 0 or invalid. */
export function pctOf(part: Decimal, whole: Decimal): Decimal | null {
	const x = toScaled(part);
	const y = toScaled(whole);
	if (!x || !y || y.n === 0n) return null;
	const sc = Math.max(x.sc, y.sc);
	const q = (rescale(x, sc) * 10000n) / rescale(y, sc);
	return fromScaled({ n: q, sc: 2 });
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
	/** Cash + coin at the current price; null while the price is unknown and a coin is held. */
	value: Decimal | null;
	/** "All in USDT" or "0.0002 BTC + 12.30 USDT". */
	holding: string;
	/** Value minus starting money; null when value is unknown. */
	change: Decimal | null;
	changePct: Decimal | null;
}

/** Live (real-money) strategies only. */
export const liveStrategies = (all: Strategy[]): Strategy[] => all.filter((s) => s.mode === 'live');

/**
 * Real-money summary of one strategy. realized_pnl is net of fees (C2), so
 * equity = start + realized + qty * (mark - avg entry), and cash = equity - qty * mark.
 */
export function realMoneySummary(
	s: Strategy,
	pos: Position | undefined,
	mark: Decimal | null
): RealMoney {
	const base = s.symbol.replace(/USDT$/, '');
	const qty = pos?.qty ?? '0';
	const held = (toScaled(qty)?.n ?? 0n) > 0n;
	const realized = pos?.realized_pnl ?? '0';
	let equity = addDec(s.initial_quote_balance, realized);
	let cash: Decimal | null = equity;
	if (held && pos) {
		if (mark === null || equity === null) {
			equity = null;
			cash = null;
		} else {
			const unreal = mulDec(qty, subDec(mark, pos.avg_entry_price) ?? '0');
			const coin = mulDec(qty, mark);
			equity = unreal === null ? null : addDec(equity, unreal);
			cash = equity !== null && coin !== null ? subDec(equity, coin) : null;
		}
	}
	const change = equity === null ? null : subDec(equity, s.initial_quote_balance);
	const holding = !held
		? 'All in USDT'
		: cash === null
			? `${fmtQty(qty)} ${base}`
			: `${fmtQty(qty)} ${base} + ${fmtDecimal(cash, 2)} USDT`;
	return {
		strategyId: s.id,
		name: s.name,
		symbol: s.symbol,
		interval: s.interval,
		state: s.state,
		value: equity,
		holding,
		change,
		changePct: change === null ? null : pctOf(change, s.initial_quote_balance)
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
