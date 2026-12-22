<script lang="ts">
	import { api } from '$lib/api';
	import { isCandleGap, mergeCandles } from '$lib/candles';
	import CandleChart from '$lib/components/CandleChart.svelte';
	import { resolve } from '$app/paths';
	import {
		botStatus,
		fmtCountdown,
		fmtLocal,
		liveStrategies,
		nextDecisionMs,
		realMoneySummary,
		visibleFills
	} from '$lib/dashboard';
	import { fmtDecimal, fmtQty, signDecimal } from '$lib/format';
	import { showLoading } from '$lib/loading';
	import { engine } from '$lib/state/engine.svelte';
	import { onReconnected, onWs, subscribeMarket } from '$lib/state/events.svelte';
	import {
		INTERVAL_MS,
		INTERVALS,
		type Candle,
		type Fill,
		type Interval,
		type Position,
		type Strategy
	} from '$lib/types';

	const SYMBOLS = ['BTCUSDT', 'ETHUSDT'];
	const MAX_CANDLES = 500;
	const FILLS_LIMIT = 100;
	const FILLS_SHOWN = 10;
	const MARK_REFRESH_MS = 30_000;
	/** A first load with no candles is retried once after this long (the engine backfill may still be arriving). */
	const EMPTY_RETRY_MS = 3_000;

	let symbol = $state('BTCUSDT');
	let interval = $state<Interval>('1d');
	let candles = $state<Candle[]>([]);
	let positions = $state<Position[]>([]);
	let fills = $state<Fill[]>([]);
	let strategies = $state<Strategy[]>([]);
	let marks = $state<Record<string, string>>({});
	let showPractice = $state(false);
	let nowMs = $state(Date.now());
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
			strategies = s;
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

	const live = $derived(liveStrategies(strategies));
	const liveSymbols = $derived([...new Set(live.map((s) => s.symbol))].sort().join(','));
	const summaries = $derived(
		live.map((s) =>
			realMoneySummary(
				s,
				positions.find((p) => p.strategy_id === s.id),
				marks[s.symbol] ?? null
			)
		)
	);
	const shownFills = $derived(visibleFills(fills, showPractice).slice(0, FILLS_SHOWN));
	const bot = $derived(botStatus(status, engine.error));
	const lastClose = $derived(candles[candles.length - 1]?.close ?? null);
	const base = $derived(symbol.replace(/USDT$/, ''));

	/** Latest price of each real-money market (separate from the chart's market). */
	async function loadMarks() {
		const end_ms = Date.now();
		for (const sym of liveSymbols.split(',').filter(Boolean)) {
			try {
				const items = await api.candles({
					symbol: sym,
					interval: '1m',
					start_ms: end_ms - 10 * 60_000,
					end_ms
				});
				const c = items[items.length - 1];
				if (c) marks[sym] = c.close;
			} catch {
				// keep the previous mark; the card shows "—" until one arrives
			}
		}
	}

	$effect(() => {
		if (!liveSymbols) return;
		void loadMarks();
		const t = setInterval(() => {
			nowMs = Date.now();
			void loadMarks();
		}, MARK_REFRESH_MS);
		return () => clearInterval(t);
	});

	function changeTone(d: string | null): string {
		if (d === null) return '';
		return signDecimal(d) < 0 ? 'text-red-400' : signDecimal(d) > 0 ? 'text-emerald-400' : '';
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
			onReconnected(() => {
				void loadAccount();
				void loadMarks();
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

<div class="mb-4 flex flex-wrap items-center gap-3">
	<h1 class="text-2xl font-semibold">Dashboard</h1>
	<p
		class="rounded border px-2 py-1 text-sm font-medium {bot.level === 'ok'
			? 'border-emerald-800 text-emerald-300'
			: bot.level === 'warn'
				? 'border-amber-700 text-amber-300'
				: 'border-red-700 bg-red-950 text-red-300'}"
		aria-live="polite"
		title={status ? `Engine version ${status.version ?? 'unknown'}` : undefined}
	>
		{bot.text}
	</p>
	{#if status && !status.live_enabled}
		<span class="text-sm text-amber-300">Real-money trading is switched off</span>
	{/if}
</div>
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">Your real money</h2>
	{#if !accountLoaded}
		<p class="text-sm text-slate-500">{showLoading(accountLoaded, error) ? 'Loading…' : ''}</p>
	{:else if summaries.length === 0}
		<p class="text-sm text-slate-400">
			No real-money strategy yet.
			<a class="text-sky-400 hover:underline" href={resolve('/strategies')}>Strategies</a>
		</p>
	{:else}
		<div class="grid gap-4 md:grid-cols-2">
			{#each summaries as r (r.strategyId)}
				{@const next = nextDecisionMs(nowMs, r.interval)}
				<div class="rounded border border-slate-800 p-3">
					<div class="flex items-baseline justify-between gap-2">
						<a
							class="font-medium text-sky-400 hover:underline"
							href={resolve('/strategies/[id]', { id: r.strategyId })}
						>
							{r.name}
						</a>
						<span class="text-xs {r.state === 'running' ? 'text-emerald-400' : 'text-amber-400'}">
							{r.state === 'running' ? 'running' : r.state}
						</span>
					</div>
					<p class="mt-2 text-3xl font-semibold">
						{r.value !== null ? fmtDecimal(r.value, 2) : '—'}
						<span class="text-base font-normal text-slate-400">USDT</span>
					</p>
					<p class="text-sm {changeTone(r.change)}">
						{#if r.change !== null && r.changePct !== null}
							{signDecimal(r.change) > 0 ? '+' : ''}{fmtDecimal(r.change, 2)} USDT ({signDecimal(
								r.change
							) > 0
								? '+'
								: ''}{fmtDecimal(r.changePct, 2)}%) since start
						{:else}
							change since start: price loading…
						{/if}
					</p>
					<dl class="mt-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
						<dt class="text-slate-400">Holding now</dt>
						<dd>{r.holding}</dd>
						<dt class="text-slate-400">Next decision</dt>
						<dd>
							{fmtLocal(next)} <span class="text-slate-400">({fmtCountdown(next - nowMs)})</span>
						</dd>
					</dl>
				</div>
			{/each}
		</div>
	{/if}
	<p class="mt-3 text-sm">
		<a class="text-sky-400 hover:underline" href={resolve('/lab')}>Practice strategies → Lab</a>
	</p>
</section>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<div class="mb-2 flex flex-wrap items-baseline gap-x-4 gap-y-1">
		<h2 class="font-semibold">{base} price now</h2>
		<p class="text-xl font-semibold" aria-live="polite">
			{#if lastClose !== null}{fmtDecimal(lastClose, 2)}
				<span class="text-sm font-normal text-slate-400">USDT</span>{:else}
				<span class="text-sm font-normal text-slate-500">Loading…</span>{/if}
		</p>
		<details class="ml-auto text-sm">
			<summary class="cursor-pointer text-slate-400">Chart options</summary>
			<div class="mt-2 flex gap-3">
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
			</div>
		</details>
	</div>
	{#if chartError}<p class="mb-2 text-sm text-red-400" role="alert">{chartError}</p>{/if}
	<CandleChart {candles} height={260} />
</section>

<section class="mt-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<div class="mb-2 flex flex-wrap items-center gap-3">
		<h2 class="font-semibold">Recent trades</h2>
		<label class="ml-auto flex items-center gap-2 text-sm text-slate-400">
			<input type="checkbox" bind:checked={showPractice} />
			Include practice trades
		</label>
	</div>
	<div class="overflow-x-auto">
		<table class="w-full text-sm">
			<thead class="text-left text-xs text-slate-400 uppercase">
				<tr>
					<th class="py-1 pr-3">Time</th>
					<th class="py-1 pr-3">Trade</th>
					<th class="py-1 pr-3 text-right">Amount</th>
					<th class="py-1 pr-3 text-right">Price</th>
					<th class="py-1 text-right">Fee</th>
				</tr>
			</thead>
			<tbody>
				{#each shownFills as f (f.client_order_id + '/' + f.fill_id)}
					<tr class="border-t border-slate-800">
						<td class="py-1 pr-3 text-xs whitespace-nowrap text-slate-400">{fmtLocal(f.ts_ms)}</td>
						<td class="py-1 pr-3 {f.side === 'buy' ? 'text-emerald-400' : 'text-red-400'}">
							{f.side === 'buy' ? 'Bought' : 'Sold'}{f.mode === 'live' ? '' : ' (practice)'}
						</td>
						<td class="py-1 pr-3 text-right font-mono">
							{fmtQty(f.qty)}
							{f.symbol.replace(/USDT$/, '')}
						</td>
						<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(f.price, 2)}</td>
						<td class="py-1 text-right font-mono">{fmtQty(f.fee, 8)} {f.fee_asset}</td>
					</tr>
				{:else}
					<tr>
						<td colspan="5" class="py-3 text-center text-slate-500">
							{showLoading(accountLoaded, error) ? 'Loading…' : 'No trades yet'}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
</section>
