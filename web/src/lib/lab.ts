// Paper strategy lab helpers (pure; unit-tested). Decimals stay strings: comparisons use
// cmpDecimal; numbers appear only for chart pixels (01 §2 exception, marked below).
import { cmpDecimal, parseDecimal } from './format';
import { fractionToPct } from './validate';
import type { KeyCheckStatus, LabHealth, LabStrategy } from './types';

/** Categorical line colours, fixed order, validated for the dark chart surface (#0f172a). */
export const SERIES_COLORS = ['#338ced', '#e76624', '#00a888', '#d28e05', '#e24d8b', '#0aac23'];
/** Buy-and-hold reference line: neutral, dashed (fallback for symbols without their own). */
export const BH_COLOR = '#94a3b8';
/** Per-symbol buy-and-hold colour and dash, so two coins' "just holding" lines differ. */
export const BH_STYLES: Record<string, { color: string; dotted: boolean }> = {
	BTCUSDT: { color: '#e2e8f0', dotted: false },
	ETHUSDT: { color: '#a78bfa', dotted: true }
};
/** Strategies past the colour count (shown only one at a time). */
export const EXTRA_COLOR = '#cbd5e1';

/** Normalises a decimal string so "0.40" and "0.4" compare equal ("-0" → "0"). */
export function normDecimal(s: string): string {
	const p = parseDecimal(s);
	if (!p) return s;
	const frac = p.frac.replace(/0+$/, '');
	const zero = p.int === '0' && frac === '';
	return (p.neg && !zero ? '-' : '') + p.int + (frac ? '.' + frac : '');
}

/** Stable JSON of params: sorted keys, decimal strings normalised (twin matching). */
export function canonicalParams(v: unknown): string {
	if (typeof v === 'string') return JSON.stringify(normDecimal(v));
	if (Array.isArray(v)) return '[' + v.map(canonicalParams).join(',') + ']';
	if (v && typeof v === 'object') {
		const o = v as Record<string, unknown>;
		return (
			'{' +
			Object.keys(o)
				.sort()
				.map((k) => JSON.stringify(k) + ':' + canonicalParams(o[k]))
				.join(',') +
			'}'
		);
	}
	return JSON.stringify(v ?? null);
}

function sameSetup(a: LabStrategy, b: LabStrategy): boolean {
	return (
		a.kind === b.kind &&
		a.symbol === b.symbol &&
		a.interval === b.interval &&
		canonicalParams(a.params) === canonicalParams(b.params)
	);
}

export interface TwinPair {
	live: LabStrategy;
	paper: LabStrategy;
}

/** Paper strategies with exactly the live strategy's kind/symbol/interval/params. */
export function findTwins(items: LabStrategy[]): TwinPair[] {
	const out: TwinPair[] = [];
	for (const live of items.filter((s) => s.mode === 'live')) {
		for (const paper of items.filter((s) => s.mode === 'paper')) {
			if (sameSetup(live, paper)) out.push({ live, paper });
		}
	}
	return out;
}

/** Plain trend_vol summary; the 2026-12-22 options show only when set. */
function trendVolSummary(p: Record<string, unknown>, v: (k: string) => string): string {
	const list = Array.isArray(p.sma_periods) ? (p.sma_periods as number[]) : null;
	const trend = list && list.length > 0 ? `Trends ${list.join('/')}d` : `Trend ${v('sma_period')}d`;
	const pct = fractionToPct(p.trend_margin);
	const margin = pct === '' ? '' : ` · switch margin ${pct}%`;
	return `${trend} · swing ${v('target_vol')} · look-back ${v('vol_lookback')}d · dead zone ${v('band')}${margin}`;
}

/** Short, plain description of the key parameters. */
export function keyParams(s: Pick<LabStrategy, 'kind' | 'params'>): string {
	const p = (s.params ?? {}) as Record<string, unknown>;
	const v = (k: string) => (p[k] === undefined || p[k] === null ? '—' : String(p[k]));
	switch (s.kind) {
		case 'trend_vol':
			return trendVolSummary(p, v);
		case 'ema_cross_rsi':
			return `EMA ${v('fast_period')}/${v('slow_period')} · RSI ${v('rsi_period')} · ${v('quote_amount')} per buy`;
		case 'dca':
			return `${v('quote_amount')} every ${v('every_n_candles')} candles`;
		default:
			return canonicalParams(s.params);
	}
}

/** Strategy return vs buy-and-hold over the same period. */
export function vsBuyHold(
	s: Pick<LabStrategy, 'return_pct' | 'bh_return_pct'>
): 'ahead' | 'behind' | 'even' | 'unknown' {
	if (s.bh_return_pct === null) return 'unknown';
	const c = cmpDecimal(s.return_pct, s.bh_return_pct);
	return c > 0 ? 'ahead' : c < 0 ? 'behind' : 'even';
}

/** "≈ " in front of a Just holding figure whose start price is only approximate, else "". */
export function bhApproxMark(s: Pick<LabStrategy, 'bh_approx' | 'bh_return_pct'>): string {
	return s.bh_approx && s.bh_return_pct !== null ? '≈ ' : '';
}

/** Whole days since start (at least 0). */
export function daysSince(startMs: number, nowMs: number): number {
	return Math.max(0, Math.floor((nowMs - startMs) / 86_400_000));
}

/** "42 s", "3 min", "5 h", "2 d"; "—" for null or negative. */
export function ageText(ageMs: number | null): string {
	if (ageMs === null || ageMs < 0 || !Number.isFinite(ageMs)) return '—';
	const s = Math.floor(ageMs / 1000);
	if (s < 60) return `${s} s`;
	const m = Math.floor(s / 60);
	if (m < 60) return `${m} min`;
	const h = Math.floor(m / 60);
	if (h < 48) return `${h} h`;
	return `${Math.floor(h / 24)} d`;
}

export type Level = 'ok' | 'warn' | 'bad' | 'info';

export interface HealthItem {
	label: string;
	value: string;
	level: Level;
	title?: string;
}

/** Live feed (WS trade/book frames) older than this is shown as stale (matches the alert). */
export const LIVE_STALE_MS = 180_000;

const KEY_TEXT: Record<KeyCheckStatus, [string, Level]> = {
	not_applicable: ['n/a (testnet)', 'info'],
	no_key: ['no key stored', 'warn'],
	failed: ['FAILED', 'bad'],
	ok: ['ok (no failure reported)', 'ok']
};

/**
 * Per-symbol age of the last live frame (receive time, not the candle/trade timestamp).
 * `seen` maps symbol -> last receive ms; a symbol with no frame yet has age null.
 */
export function liveAges(
	seen: ReadonlyMap<string, number>,
	symbols: string[],
	nowMs: number
): { symbol: string; ageMs: number | null }[] {
	return symbols.map((symbol) => {
		const t = seen.get(symbol);
		return { symbol, ageMs: t === undefined ? null : Math.max(0, nowMs - t) };
	});
}

/** Below this age a market's prices count as live: shown as a plain ✓, no ticking number. */
export const LIVE_FRESH_MS = 10_000;

/** Health item for the live feed: "BTC ✓" per fresh market, an age only once it lags. */
export function liveItem(ages: { symbol: string; ageMs: number | null }[]): HealthItem {
	const label = 'Live prices';
	if (ages.length === 0 || ages.every((a) => a.ageMs === null))
		return { label, value: 'waiting…', level: 'info' };
	const value = ages
		.map((a) => {
			const coin = a.symbol.replace(/USDT$/, '');
			if (a.ageMs === null) return `${coin} waiting…`;
			return a.ageMs <= LIVE_FRESH_MS ? `${coin} ✓` : `${coin} ${ageText(a.ageMs)} ago`;
		})
		.join(' · ');
	const stale = ages.some((a) => a.ageMs !== null && a.ageMs > LIVE_STALE_MS);
	return { label, value, level: stale ? 'bad' : 'ok' };
}

/**
 * The health strip: engine, venue, halt, market-data age, key check. `live` = per-symbol age of
 * the last live market frame on this page; latest stored candle age is shown too (a 1d strategy
 * stores one candle a day, so it is informational only and never mixed into the live item).
 */
export function healthItems(
	h: LabHealth,
	nowMs: number,
	live: { symbol: string; ageMs: number | null }[]
): HealthItem[] {
	const out: HealthItem[] = [
		{
			label: 'Engine',
			value: h.engine.connected ? 'connected' : 'DISCONNECTED',
			level: h.engine.connected ? 'ok' : 'bad'
		},
		{
			label: 'Venue',
			value: h.venue === 'mainnet' ? 'mainnet (real money)' : 'testnet',
			level: 'info'
		},
		{
			label: 'Halted',
			value: h.engine.halted ? 'YES' : 'no',
			level: h.engine.halted ? 'bad' : 'ok'
		},
		liveItem(live),
		{
			label: 'Latest stored candle',
			value: h.latest_candle_ms === null ? '—' : ageText(nowMs - h.latest_candle_ms) + ' ago',
			level: 'info'
		}
	];
	const [value, level] = KEY_TEXT[h.key_check.status] ?? ['unknown', 'warn'];
	out.push({
		label: 'Key check',
		value,
		level,
		title: h.key_check.message ?? undefined
	});
	return out;
}

export interface ChartLine {
	id: string;
	label: string;
	color: string;
	dashed: boolean;
	/** Dotted instead of dashed (only with dashed). */
	dotted?: boolean;
	data: { time: number; value: number }[];
}

/** Day start (UTC, seconds) of a ms timestamp: one chart point per day. */
function daySec(ms: number): number {
	return Math.floor(ms / 86_400_000) * 86_400;
}

function toDaily(points: { ts_ms: number; v: string | null }[]): { time: number; value: number }[] {
	const out: { time: number; value: number }[] = [];
	for (const p of points) {
		if (p.v === null) continue;
		// Chart pixel maths only: percent strings become JS numbers here (01 §2 exception).
		const value = Number(p.v);
		if (!Number.isFinite(value)) continue;
		const time = daySec(p.ts_ms);
		const last = out[out.length - 1];
		if (last && last.time === time) last.value = value;
		else if (!last || last.time < time) out.push({ time, value });
	}
	return out;
}

/**
 * Chart lines: each strategy's % since its start (colour by its position in `all`, so a filter
 * never repaints a line), plus dashed buy-and-hold lines. selectedId null = every strategy (up to
 * the colour count) with one B&H line per symbol from its earliest-starting strategy.
 */
export function chartLines(all: LabStrategy[], selectedId: string | null): ChartLine[] {
	const colored = all.slice(0, SERIES_COLORS.length);
	const shown = selectedId === null ? colored : all.filter((s) => s.strategy_id === selectedId);
	const lines: ChartLine[] = [];
	for (const s of shown) {
		const i = all.indexOf(s);
		lines.push({
			id: s.strategy_id,
			label: s.name,
			color: SERIES_COLORS[i] ?? EXTRA_COLOR,
			dashed: false,
			data: toDaily(s.points.map((p) => ({ ts_ms: p.ts_ms, v: p.return_pct })))
		});
	}
	const bhBy = new Map<string, LabStrategy>();
	for (const s of shown) {
		const cur = bhBy.get(s.symbol);
		if (!cur || s.start_ms < cur.start_ms) bhBy.set(s.symbol, s);
	}
	for (const [symbol, s] of bhBy) {
		lines.push({
			id: 'bh-' + symbol,
			label:
				`Just holding ${symbol.replace(/USDT$/, '')}` +
				(selectedId === null ? ` (from ${s.name} start)` : ''),
			color: BH_STYLES[symbol]?.color ?? BH_COLOR,
			dashed: true,
			dotted: BH_STYLES[symbol]?.dotted ?? false,
			data: toDaily(s.points.map((p) => ({ ts_ms: p.ts_ms, v: p.bh_return_pct })))
		});
	}
	return lines;
}

/** Markets the page subscribes to for the live-data age: running strategies' markets, else BTCUSDT 1d. */
export function liveMarkets(
	items: LabStrategy[]
): { symbol: string; interval: LabStrategy['interval'] }[] {
	const seen = new Set<string>();
	const out: { symbol: string; interval: LabStrategy['interval'] }[] = [];
	for (const s of items) {
		if (s.state !== 'running') continue;
		const k = s.symbol + '/' + s.interval;
		if (seen.has(k)) continue;
		seen.add(k);
		out.push({ symbol: s.symbol, interval: s.interval });
	}
	return out.length ? out : [{ symbol: 'BTCUSDT', interval: '1d' }];
}
