<script lang="ts">
	import { api } from '$lib/api';
	import { isCandleGap, mergeCandles } from '$lib/candles';
	import CandleChart from '$lib/components/CandleChart.svelte';
	import Skeleton from '$lib/components/Skeleton.svelte';
	import FillsTable from '$lib/components/FillsTable.svelte';
	import PositionsTable from '$lib/components/PositionsTable.svelte';
	import { fmtDecimal, fmtTime } from '$lib/format';
	import { showSkeleton } from '$lib/loading';
	import { engine } from '$lib/state/engine.svelte';
	import { onReconnected, onWs, subscribeMarket } from '$lib/state/events.svelte';
	import {
		INTERVAL_MS,
		INTERVALS,
		type Candle,
		type Fill,
		type Interval,
		type Position,
		type TopOfBook
	} from '$lib/types';

	const SYMBOLS = ['BTCUSDT', 'ETHUSDT'];
	const MAX_CANDLES = 500;
	const FILLS_LIMIT = 20;
	/** A first load with no candles is retried once after this long (the engine backfill may still be arriving). */
	const EMPTY_RETRY_MS = 3_000;

	let symbol = $state('BTCUSDT');
	let interval = $state<Interval>('1m');
	let candles = $state<Candle[]>([]);
	let top = $state<TopOfBook | null>(null);
	let positions = $state<Position[]>([]);
	let fills = $state<Fill[]>([]);
	let strategyNames = $state<Record<string, string>>({});
	let error = $state<string | null>(null);
	let accountLoaded = $state(false);
	let chartError = $state<string | null>(null);

	const status = $derived(engine.status);

	function msg(e: unknown): string {
		return e instanceof Error ? e.message : 'request failed';
	}

	async function loadAccount() {
		try {
			const [p, f, s] = await Promise.all([
				api.positions(),
				api.fills({ limit: FILLS_LIMIT }),
				api.strategies.list()
			]);
			positions = p;
			fills = f.items;
			strategyNames = Object.fromEntries(s.map((x) => [x.id, x.name]));
			error = null;
			accountLoaded = true;
		} catch (e) {
			error = msg(e);
		}
	}

	/** Loads the visible range; live bars newer than the stored history are kept. Returns the number of stored candles fetched. */
	async function loadCandles(sym: string, iv: Interval): Promise<number> {
		const end_ms = Date.now();
		const start_ms = end_ms - MAX_CANDLES * INTERVAL_MS[iv];
		try {
			const items = await api.candles({ symbol: sym, interval: iv, start_ms, end_ms });
			if (sym === symbol && iv === interval) {
				candles = mergeCandles(items, candles, MAX_CANDLES);
				chartError = null;
			}
			return items.length;
		} catch (e) {
			chartError = msg(e);
			return 0;
		}
	}

	let gapRefetch = false;
	async function refetchGap(sym: string, iv: Interval) {
		if (gapRefetch) return;
		gapRefetch = true;
		try {
			await loadCandles(sym, iv);
		} finally {
			gapRefetch = false;
		}
	}

	function upsertCandle(c: Candle) {
		if (c.symbol !== symbol || c.interval !== interval) return;
		const last = candles[candles.length - 1];
		// Live bar more than one interval past the chart's last bar: bars are missing, refetch.
		if (last && isCandleGap(last.open_time_ms, c.open_time_ms, INTERVAL_MS[interval])) {
			void refetchGap(symbol, interval);
		}
		if (last && last.open_time_ms === c.open_time_ms) {
			candles[candles.length - 1] = c;
		} else if (!last || c.open_time_ms > last.open_time_ms) {
			candles = [...candles, c].slice(-MAX_CANDLES);
		}
	}

	function upsertPosition(p: Position) {
		const i = positions.findIndex((x) => x.strategy_id === p.strategy_id && x.symbol === p.symbol);
		if (i >= 0) positions[i] = p;
		else positions = [...positions, p];
	}

	function addFill(f: Fill) {
		if (fills.some((x) => x.client_order_id === f.client_order_id && x.fill_id === f.fill_id))
			return;
		fills = [f, ...fills].sort((a, b) => b.ts_ms - a.ts_ms).slice(0, FILLS_LIMIT);
	}

	$effect(() => {
		void loadAccount();
		const offs = [
			onWs('position', upsertPosition),
			onWs('fill', addFill),
			onWs('candle', upsertCandle),
			onWs('top_of_book', (t) => {
				if (t.symbol === symbol) top = t;
			}),
			onReconnected(() => {
				void loadAccount();
				void loadCandles(symbol, interval);
			})
		];
		return () => offs.forEach((off) => off());
	});

	// Market selection: refetch history and (re)subscribe the live feed.
	$effect(() => {
		const sym = symbol;
		const iv = interval;
		candles = [];
		top = null;
		let retry: ReturnType<typeof setTimeout> | undefined;
		let active = true;
		void loadCandles(sym, iv).then((n) => {
			if (n === 0 && active) retry = setTimeout(() => void loadCandles(sym, iv), EMPTY_RETRY_MS);
		});
		const unsubscribe = subscribeMarket(sym, iv);
		return () => {
			active = false;
			clearTimeout(retry);
			unsubscribe();
		};
	});
</script>

<h1 class="mb-4 text-2xl font-semibold">Dashboard</h1>
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<div class="grid gap-4 lg:grid-cols-4">
	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Trading engine</h2>
		{#if status}
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				<dt class="text-slate-400">Connected</dt>
				<dd class={status.connected ? 'text-emerald-400' : 'text-amber-400'}>
					{status.connected ? 'yes' : 'no'}
				</dd>
				<dt class="text-slate-400">Halted</dt>
				<dd class={status.halted ? 'text-red-400' : ''}>{status.halted ? 'yes' : 'no'}</dd>
				<dt class="text-slate-400" title="Whether strategies may trade real money">Real money</dt>
				<dd>{status.live_enabled ? 'allowed' : 'off'}</dd>
				<dt class="text-slate-400">Running since</dt>
				<dd class="text-xs" title="Engine version {status.version ?? 'unknown'}">
					{status.started_ms !== null ? fmtTime(status.started_ms) : '—'}
				</dd>
			</dl>
		{:else}
			<Skeleton lines={4} label="Loading engine status" />
		{/if}
	</section>

	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4 lg:col-span-3">
		<div class="mb-2 flex flex-wrap items-end gap-3">
			<h2 class="font-semibold">Market</h2>
			<div>
				<label for="dash-symbol" class="block text-xs text-slate-400">Market</label>
				<select
					id="dash-symbol"
					class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
					bind:value={symbol}
				>
					{#each SYMBOLS as s (s)}<option value={s}>{s}</option>{/each}
				</select>
			</div>
			<div>
				<label for="dash-interval" class="block text-xs text-slate-400">Candle size</label>
				<select
					id="dash-interval"
					class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
					bind:value={interval}
				>
					{#each INTERVALS as i (i)}<option value={i}>{i}</option>{/each}
				</select>
			</div>
			<div class="ml-auto text-sm" aria-live="polite">
				{#if top}
					<span class="text-cyan-400" title="Highest price a buyer offers">
						buy {fmtDecimal(top.bid.price, 2)}
					</span>
					<span class="text-slate-500">/</span>
					<span class="text-pink-400" title="Lowest price a seller wants">
						sell {fmtDecimal(top.ask.price, 2)}
					</span>
				{:else}
					<span class="text-slate-500">waiting for live prices…</span>
				{/if}
			</div>
		</div>
		{#if chartError}<p class="mb-2 text-sm text-red-400" role="alert">{chartError}</p>{/if}
		<CandleChart {candles} {top} />
		<p class="mt-1 text-xs text-slate-500">
			{#if candles.length > 0}Latest price {fmtDecimal(
					candles[candles.length - 1]?.close ?? '0',
					2
				)} USDT{/if}
		</p>
	</section>
</div>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">What you hold</h2>
	<PositionsTable {positions} {strategyNames} loading={showSkeleton(accountLoaded, error)} />
</section>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">Recent fills</h2>
	<FillsTable {fills} loading={showSkeleton(accountLoaded, error)} />
</section>
