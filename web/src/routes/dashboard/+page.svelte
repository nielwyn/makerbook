<script lang="ts">
	import { api } from '$lib/api';
	import CandleChart from '$lib/components/CandleChart.svelte';
	import FillsTable from '$lib/components/FillsTable.svelte';
	import PositionsTable from '$lib/components/PositionsTable.svelte';
	import { fmtDecimal, fmtTime } from '$lib/format';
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

	let symbol = $state('BTCUSDT');
	let interval = $state<Interval>('1m');
	let candles = $state<Candle[]>([]);
	let top = $state<TopOfBook | null>(null);
	let positions = $state<Position[]>([]);
	let fills = $state<Fill[]>([]);
	let strategyNames = $state<Record<string, string>>({});
	let error = $state<string | null>(null);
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
		} catch (e) {
			error = msg(e);
		}
	}

	async function loadCandles(sym: string, iv: Interval) {
		const end_ms = Date.now();
		const start_ms = end_ms - MAX_CANDLES * INTERVAL_MS[iv];
		try {
			const items = await api.candles({ symbol: sym, interval: iv, start_ms, end_ms });
			if (sym === symbol && iv === interval) {
				candles = items.slice(-MAX_CANDLES);
				chartError = null;
			}
		} catch (e) {
			chartError = msg(e);
		}
	}

	function upsertCandle(c: Candle) {
		if (c.symbol !== symbol || c.interval !== interval) return;
		const last = candles[candles.length - 1];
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
		void loadCandles(sym, iv);
		return subscribeMarket(sym, iv);
	});
</script>

<h1 class="mb-4 text-2xl font-semibold">Dashboard</h1>
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<div class="grid gap-4 lg:grid-cols-4">
	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Engine</h2>
		{#if status}
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				<dt class="text-slate-400">Connected</dt>
				<dd class={status.connected ? 'text-emerald-400' : 'text-amber-400'}>
					{status.connected ? 'yes' : 'no'}
				</dd>
				<dt class="text-slate-400">Halted</dt>
				<dd class={status.halted ? 'text-red-400' : ''}>{status.halted ? 'yes' : 'no'}</dd>
				<dt class="text-slate-400">Live enabled</dt>
				<dd>{status.live_enabled ? 'yes' : 'no'}</dd>
				<dt class="text-slate-400">Version</dt>
				<dd>{status.version ?? '—'}</dd>
				<dt class="text-slate-400">Started</dt>
				<dd class="text-xs">{status.started_ms !== null ? fmtTime(status.started_ms) : '—'}</dd>
			</dl>
		{:else}
			<p class="text-sm text-slate-400">Loading…</p>
		{/if}
	</section>

	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4 lg:col-span-3">
		<div class="mb-2 flex flex-wrap items-end gap-3">
			<h2 class="font-semibold">Market</h2>
			<div>
				<label for="dash-symbol" class="block text-xs text-slate-400">Symbol</label>
				<select
					id="dash-symbol"
					class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
					bind:value={symbol}
				>
					{#each SYMBOLS as s (s)}<option value={s}>{s}</option>{/each}
				</select>
			</div>
			<div>
				<label for="dash-interval" class="block text-xs text-slate-400">Interval</label>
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
					<span class="text-cyan-400">bid {fmtDecimal(top.bid.price, 2)}</span>
					<span class="text-slate-500">/</span>
					<span class="text-pink-400">ask {fmtDecimal(top.ask.price, 2)}</span>
					<span class="text-xs text-slate-500">{fmtTime(top.ts_ms)}</span>
				{:else}
					<span class="text-slate-500">no top of book yet</span>
				{/if}
			</div>
		</div>
		{#if chartError}<p class="mb-2 text-sm text-red-400" role="alert">{chartError}</p>{/if}
		<CandleChart {candles} {top} />
		<p class="mt-1 text-xs text-slate-500">
			{candles.length} candles{#if candles.length > 0}, last close {fmtDecimal(
					candles[candles.length - 1]?.close ?? '0',
					2
				)}{/if}
		</p>
	</section>
</div>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">Positions</h2>
	<PositionsTable {positions} {strategyNames} />
</section>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">Recent fills</h2>
	<FillsTable {fills} />
</section>
