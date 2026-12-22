import { describe, expect, it } from 'vitest';
import {
	bhApproxMark,
	BH_COLOR,
	BH_STYLES,
	SERIES_COLORS,
	ageText,
	canonicalParams,
	chartLines,
	daysSince,
	findTwins,
	healthItems,
	liveAges,
	liveItem,
	keyParams,
	liveMarkets,
	normDecimal,
	vsBuyHold
} from './lab';
import type { LabHealth, LabStrategy } from './types';

const DAY = 86_400_000;
const TV = { sma_period: 50, target_vol: '0.4', vol_lookback: 30, band: '0.10' };

function strat(over: Partial<LabStrategy>): LabStrategy {
	return {
		strategy_id: 'id',
		name: 'n',
		kind: 'trend_vol',
		symbol: 'BTCUSDT',
		interval: '1d',
		mode: 'paper',
		state: 'running',
		state_message: null,
		params: TV,
		initial_quote: '1000',
		start_ms: 10 * DAY,
		equity: '1000',
		return_pct: '0',
		max_drawdown_pct: '0',
		trades: 0,
		fills: 0,
		quote_qty: '1000',
		base_qty: '0',
		exposure_pct: '0',
		mark_price: null,
		mark_ms: null,
		bh_start_price: null,
		bh_start_ms: null,
		bh_approx: false,
		bh_return_pct: null,
		points: [],
		...over
	};
}

describe('normDecimal / canonicalParams', () => {
	it('normalises decimals', () => {
		expect(normDecimal('0.40')).toBe('0.4');
		expect(normDecimal('10.000')).toBe('10');
		expect(normDecimal('-0.0')).toBe('0');
		expect(normDecimal('abc')).toBe('abc');
	});
	it('ignores key order and trailing zeros', () => {
		expect(canonicalParams({ b: '0.10', a: 1 })).toBe(canonicalParams({ a: 1, b: '0.1' }));
		expect(canonicalParams({ a: 1 })).not.toBe(canonicalParams({ a: 2 }));
		expect(canonicalParams(null)).toBe('null');
	});
});

describe('findTwins', () => {
	it('pairs paper strategies with the same setup as the live one', () => {
		const live = strat({ strategy_id: 'L', mode: 'live', params: { ...TV, band: '0.1' } });
		const twin = strat({ strategy_id: 'P', name: 'lab-tv-50d-twin' });
		const other = strat({ strategy_id: 'Q', params: { ...TV, sma_period: 100 } });
		const eth = strat({ strategy_id: 'E', symbol: 'ETHUSDT' });
		const pairs = findTwins([live, twin, other, eth]);
		expect(pairs.map((p) => [p.live.strategy_id, p.paper.strategy_id])).toEqual([['L', 'P']]);
	});
	it('no live strategy → no twins', () => {
		expect(findTwins([strat({}), strat({ strategy_id: 'x' })])).toEqual([]);
	});
});

describe('keyParams', () => {
	it('describes trend_vol', () => {
		expect(keyParams({ kind: 'trend_vol', params: TV })).toBe(
			'Trend 50d · swing 0.4 · look-back 30d · dead zone 0.10'
		);
	});
	it('shows margin and several lengths only when set', () => {
		expect(keyParams({ kind: 'trend_vol', params: { ...TV, trend_margin: '0.02' } })).toBe(
			'Trend 50d · swing 0.4 · look-back 30d · dead zone 0.10 · switch margin 2%'
		);
		expect(keyParams({ kind: 'trend_vol', params: { ...TV, trend_margin: '0' } })).toBe(
			keyParams({ kind: 'trend_vol', params: TV })
		);
		const { sma_period: _d, ...rest } = TV as Record<string, unknown>;
		void _d;
		expect(keyParams({ kind: 'trend_vol', params: { ...rest, sma_periods: [50, 100, 200] } })).toBe(
			'Trends 50/100/200d · swing 0.4 · look-back 30d · dead zone 0.10'
		);
	});
	it('describes dca and ema', () => {
		expect(
			keyParams({
				kind: 'dca',
				params: { quote_amount: '10', every_n_candles: 5, max_buys: null, limit_offset_bps: '5' }
			})
		).toBe('10 every 5 candles');
		expect(
			keyParams({
				kind: 'ema_cross_rsi',
				params: {
					fast_period: 12,
					slow_period: 26,
					rsi_period: 14,
					rsi_buy_max: '70',
					rsi_sell_min: '30',
					quote_amount: '50'
				}
			})
		).toBe('EMA 12/26 · RSI 14 · 50 per buy');
	});
});

describe('vsBuyHold / daysSince / ageText', () => {
	it('compares as decimals', () => {
		expect(vsBuyHold({ return_pct: '-2.5', bh_return_pct: '-10' })).toBe('ahead');
		expect(vsBuyHold({ return_pct: '1.10', bh_return_pct: '1.2' })).toBe('behind');
		expect(vsBuyHold({ return_pct: '1.0', bh_return_pct: '1' })).toBe('even');
		expect(vsBuyHold({ return_pct: '1', bh_return_pct: null })).toBe('unknown');
	});

	it('marks an approximate just-holding start with ≈', () => {
		expect(bhApproxMark({ bh_approx: true, bh_return_pct: '-1.5' })).toBe('≈ ');
		expect(bhApproxMark({ bh_approx: false, bh_return_pct: '-1.5' })).toBe('');
		expect(bhApproxMark({ bh_approx: true, bh_return_pct: null })).toBe('');
	});
	it('counts whole days', () => {
		expect(daysSince(0, DAY - 1)).toBe(0);
		expect(daysSince(0, 3 * DAY)).toBe(3);
		expect(daysSince(5 * DAY, 0)).toBe(0);
	});
	it.each([
		[null, '—'],
		[-1, '—'],
		[42_000, '42 s'],
		[180_000, '3 min'],
		[5 * 3_600_000, '5 h'],
		[3 * DAY, '3 d']
	])('ageText(%s) = %s', (ms, want) => {
		expect(ageText(ms)).toBe(want);
	});
});

describe('healthItems', () => {
	const h: LabHealth = {
		engine: {
			connected: true,
			engine_run_id: 'r',
			halted: false,
			live_enabled: true,
			version: null,
			started_ms: null
		},
		venue: 'mainnet',
		latest_candle_ms: 1000,
		key_check: { status: 'ok', message: null }
	};
	it('all green', () => {
		const it = healthItems(h, 61_000, [{ symbol: 'BTCUSDT', ageMs: 5_000 }]);
		expect(it.map((x) => x.level)).toEqual(['ok', 'info', 'ok', 'ok', 'info', 'ok']);
		expect(it[3]!.value).toBe('BTC ✓');
		expect(it[4]!.value).toBe('1 min ago');
		expect(it[1]!.value).toContain('real money');
	});
	it('flags disconnect, halt, stale feed and failed key', () => {
		const bad = healthItems(
			{
				...h,
				engine: { ...h.engine, connected: false, halted: true },
				key_check: { status: 'failed', message: 'mainnet key check failed: ip' }
			},
			0,
			[{ symbol: 'BTCUSDT', ageMs: 10 * 60_000 }]
		);
		expect(bad.map((x) => x.level)).toEqual(['bad', 'info', 'bad', 'bad', 'info', 'bad']);
		expect(bad[5]!.title).toContain('ip');
	});
	it('waiting for the first frame; testnet key n/a', () => {
		const t = healthItems(
			{ ...h, venue: 'testnet', key_check: { status: 'not_applicable', message: null } },
			0,
			[]
		);
		expect(t[3]!.value).toBe('waiting…');
		expect(t[5]!.value).toContain('n/a');
	});
});

describe('chartLines', () => {
	const pts = (start: number, r: string[], bh: (string | null)[]) =>
		r.map((v, i) => ({
			ts_ms: start + i * DAY + (i ? DAY - 1 : 0),
			equity: '1000',
			return_pct: v,
			bh_return_pct: bh[i] ?? null
		}));
	const a = strat({
		strategy_id: 'a',
		name: 'A',
		start_ms: 0,
		points: pts(0, ['0', '1.5', '-2'], ['0', '3', '4'])
	});
	const b = strat({
		strategy_id: 'b',
		name: 'B',
		start_ms: DAY,
		points: pts(DAY, ['0', '2'], ['0', '1'])
	});
	it('all: one line per strategy plus one B&H per symbol from the earliest start', () => {
		const lines = chartLines([a, b], null);
		expect(lines.map((l) => l.id)).toEqual(['a', 'b', 'bh-BTCUSDT']);
		expect(lines[0]!.color).toBe(SERIES_COLORS[0]);
		expect(lines[1]!.color).toBe(SERIES_COLORS[1]);
		expect(lines[2]!.color).toBe(BH_STYLES.BTCUSDT!.color);
		expect(lines[2]!.label).toBe('Just holding BTC (from A start)');
		expect(lines[2]!.dashed).toBe(true);
		expect(lines[2]!.data.map((d) => d.value)).toEqual([0, 3, 4]);
		expect(lines[0]!.data.map((d) => d.time)).toEqual([0, 86_400, 2 * 86_400]);
	});
	it('one selected: keeps its colour (entity, not rank)', () => {
		const lines = chartLines([a, b], 'b');
		expect(lines.map((l) => l.id)).toEqual(['b', 'bh-BTCUSDT']);
		expect(lines[0]!.color).toBe(SERIES_COLORS[1]);
		expect(lines[1]!.data.map((d) => d.value)).toEqual([0, 1]);
	});
	it('skips null B&H points and collapses same-day points', () => {
		const c = strat({
			strategy_id: 'c',
			points: [
				{ ts_ms: 0, equity: '1', return_pct: '0', bh_return_pct: null },
				{ ts_ms: 1000, equity: '1', return_pct: '5', bh_return_pct: null }
			]
		});
		const lines = chartLines([c], null);
		expect(lines[0]!.data).toEqual([{ time: 0, value: 5 }]);
		expect(lines[1]!.data).toEqual([]);
	});
	it('more strategies than colours: the extra ones only when selected', () => {
		const many = Array.from({ length: SERIES_COLORS.length + 1 }, (_, i) =>
			strat({ strategy_id: 's' + i, points: [] })
		);
		expect(chartLines(many, null).filter((l) => !l.dashed)).toHaveLength(SERIES_COLORS.length);
		expect(chartLines(many, 's' + SERIES_COLORS.length)[0]!.id).toBe('s' + SERIES_COLORS.length);
	});
});

describe('liveMarkets', () => {
	it('distinct running markets, else BTCUSDT 1d', () => {
		expect(
			liveMarkets([
				strat({}),
				strat({ strategy_id: 'x' }),
				strat({ symbol: 'ETHUSDT' }),
				strat({ interval: '1h', state: 'stopped' })
			])
		).toEqual([
			{ symbol: 'BTCUSDT', interval: '1d' },
			{ symbol: 'ETHUSDT', interval: '1d' }
		]);
		expect(liveMarkets([])).toEqual([{ symbol: 'BTCUSDT', interval: '1d' }]);
	});
});

describe('liveAges / liveItem', () => {
	it('keeps one stable line per market across interleaved frames', () => {
		const seen = new Map<string, number>();
		seen.set('BTCUSDT', 1000);
		seen.set('ETHUSDT', 2000);
		seen.set('BTCUSDT', 4000); // newer BTC frame must not touch ETH
		const it = liveItem(liveAges(seen, ['BTCUSDT', 'ETHUSDT'], 5000));
		expect(it.value).toBe('BTC ✓ · ETH ✓');
		expect(it.level).toBe('ok');
	});
	it('waits per market, goes bad when any market is stale', () => {
		const seen = new Map([['BTCUSDT', 0]]);
		expect(liveItem(liveAges(seen, ['BTCUSDT', 'ETHUSDT'], 1000)).value).toContain('ETH waiting…');
		expect(liveItem(liveAges(seen, ['BTCUSDT'], 45_000)).value).toBe('BTC 45 s ago');
		expect(liveItem(liveAges(seen, ['BTCUSDT', 'ETHUSDT'], 999_999)).level).toBe('bad');
		expect(liveItem(liveAges(new Map(), ['BTCUSDT'], 5)).value).toBe('waiting…');
	});
});

describe('chartLines buy-and-hold styles', () => {
	const mk = (id: string, symbol: string, start: number) =>
		({
			strategy_id: id,
			name: id,
			symbol,
			start_ms: start,
			points: [{ ts_ms: start, return_pct: '0', bh_return_pct: '0' }]
		}) as unknown as LabStrategy;
	it('BTC and ETH holding lines differ in colour and dash; unknown symbol falls back', () => {
		const lines = chartLines(
			[mk('x', 'BTCUSDT', 0), mk('y', 'ETHUSDT', 0), mk('z', 'SOLUSDT', 0)],
			null
		);
		const bh = Object.fromEntries(lines.filter((l) => l.dashed).map((l) => [l.id, l]));
		expect(bh['bh-BTCUSDT']!.color).not.toBe(bh['bh-ETHUSDT']!.color);
		expect(bh['bh-BTCUSDT']!.dotted).toBe(false);
		expect(bh['bh-ETHUSDT']!.dotted).toBe(true);
		expect(bh['bh-SOLUSDT']!.color).toBe(BH_COLOR);
	});
});
