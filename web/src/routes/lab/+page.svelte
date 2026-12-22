<script lang="ts">
	import { resolve } from '$app/paths';
	import { api } from '$lib/api';
	import HealthStrip from '$lib/components/HealthStrip.svelte';
	import LabChart from '$lib/components/LabChart.svelte';
	import { fmtDecimal, fmtPct, fmtTime, signDecimal } from '$lib/format';
	import {
		bhApproxMark,
		chartLines,
		daysSince,
		findTwins,
		healthItems,
		liveAges,
		keyParams,
		liveMarkets,
		vsBuyHold
	} from '$lib/lab';
	import { onReconnected, onWs, subscribeMarket } from '$lib/state/events.svelte';
	import type { Decimal, LabStrategy, LabSummary } from '$lib/types';

	const REFRESH_MS = 60_000;

	let summary = $state<LabSummary | null>(null);
	let error = $state<string | null>(null);
	let now = $state(Date.now());
	// Receive time per symbol: plain map (no re-render per frame); the 1 s tick publishes it.
	// eslint-disable-next-line svelte/prefer-svelte-reactivity -- deliberately non-reactive
	const seenAt = new Map<string, number>();
	let ages = $state<{ symbol: string; ageMs: number | null }[]>([]);
	let selected = $state<string>('all');

	async function load() {
		try {
			summary = await api.lab.summary();
			error = null;
		} catch (e) {
			error = e instanceof Error ? e.message : 'request failed';
		}
	}

	let symbols: string[] = [];
	const seen = (f: { symbol: string }) => seenAt.set(f.symbol, Date.now());

	$effect(() => {
		void load();
		const refresh = setInterval(() => void load(), REFRESH_MS);
		const tick = setInterval(() => {
			now = Date.now();
			ages = liveAges(seenAt, symbols, now);
		}, 1000);
		const offs = [
			onWs('trade', seen),
			onWs('top_of_book', seen),
			onWs('candle', seen),
			onReconnected(() => void load())
		];
		return () => {
			clearInterval(refresh);
			clearInterval(tick);
			offs.forEach((off) => off());
		};
	});

	const items = $derived(summary?.items ?? []);
	// Live feed age: subscribe to the running strategies' markets (or BTCUSDT 1d).
	const marketKey = $derived(
		liveMarkets(items)
			.map((m) => m.symbol + '/' + m.interval)
			.join(',')
	);
	$effect(() => {
		const markets = marketKey.split(',').map((k) => {
			const [symbol, interval] = k.split('/');
			return { symbol: symbol!, interval: interval as LabStrategy['interval'] };
		});
		symbols = [...new Set(markets.map((m) => m.symbol))];
		ages = liveAges(seenAt, symbols, Date.now());
		const offs = markets.map((m) => subscribeMarket(m.symbol, m.interval));
		return () => offs.forEach((off) => off());
	});

	const health = $derived(summary ? healthItems(summary.health, now, ages) : []);
	const twins = $derived(findTwins(items));
	const lines = $derived(chartLines(items, selected === 'all' ? null : selected));

	function tone(s: Decimal | null): string {
		if (s === null) return '';
		const g = signDecimal(s);
		return g < 0 ? 'text-red-400' : g > 0 ? 'text-emerald-400' : '';
	}
	function pct(s: Decimal | null): string {
		if (s === null) return '—';
		return (signDecimal(s) > 0 ? '+' : '') + fmtPct(s, 2);
	}
	const VS_TEXT = {
		ahead: 'strategy ahead',
		behind: 'strategy behind',
		even: 'same',
		unknown: '—'
	};
</script>

<h1 class="mb-1 text-2xl font-semibold">Strategy lab</h1>
<p class="mb-3 max-w-3xl text-sm text-slate-400">
	How each strategy is doing since it started, compared with just holding the coin.
	<strong class="text-slate-200">Judge after months, not days.</strong>
	Trades are rare, and staying in USDT while the coin falls is the strategy working.
</p>

{#if summary}
	<div class="mb-4"><HealthStrip items={health} /></div>
{/if}
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-2 font-semibold">Strategies</h2>
	{#if !summary && !error}
		<div class="overflow-x-auto">
			<table class="w-full text-sm">
				<tbody>
					<tr><td colspan="8" class="py-3 text-center text-slate-500">Loading…</td></tr>
				</tbody>
			</table>
		</div>
	{:else if !summary}
		<p class="text-sm text-slate-400">Could not load the lab data.</p>
	{:else if items.length === 0}
		<p class="text-sm text-slate-400">
			No strategies yet. Create the lab variants with <code>testing/tools/lab_setup.py</code> (see RUNBOOK
			"Lab").
		</p>
	{:else}
		<div class="overflow-x-auto">
			<table class="w-full text-sm">
				<thead class="text-left text-xs text-slate-400 uppercase">
					<tr>
						<th class="py-1 pr-3">Name</th>
						<th class="py-1 pr-3">Mode</th>
						<th class="py-1 pr-3">Market</th>
						<th class="py-1 pr-3">Settings</th>
						<th class="py-1 pr-3">Started</th>
						<th class="py-1 pr-3 text-right">Return</th>
						<th class="py-1 pr-3 text-right">Just holding</th>
						<th class="py-1 pr-3 text-right">Worst drop</th>
						<th class="py-1 pr-3 text-right">Trades</th>
						<th
							class="py-1 pr-3 text-right"
							title="Share of the account held in the coin right now"
						>
							In coin
						</th>
						<th class="py-1">Status</th>
					</tr>
				</thead>
				<tbody>
					{#each items as s (s.strategy_id)}
						<tr class="border-t border-slate-800 align-top">
							<td class="py-1 pr-3">
								<a
									class="text-sky-400 hover:underline"
									href={resolve('/strategies/[id]', { id: s.strategy_id })}
								>
									{s.name}
								</a>
							</td>
							<td class="py-1 pr-3">
								<span
									class="rounded px-1.5 py-0.5 text-xs {s.mode === 'live'
										? 'bg-red-900 text-red-200'
										: 'bg-slate-800 text-slate-300'}"
								>
									{s.mode}
								</span>
							</td>
							<td class="py-1 pr-3 whitespace-nowrap">{s.symbol} {s.interval}</td>
							<td class="py-1 pr-3 text-xs text-slate-300">{keyParams(s)}</td>
							<td class="py-1 pr-3 text-xs whitespace-nowrap">
								{fmtTime(s.start_ms).slice(0, 10)}
								<span class="text-slate-500">({daysSince(s.start_ms, now)} d)</span>
							</td>
							<td class="py-1 pr-3 text-right font-mono {tone(s.return_pct)}">
								{pct(s.return_pct)}
								<div class="text-xs text-slate-500">
									{fmtDecimal(s.equity, 2)} / {fmtDecimal(s.initial_quote, 2)}
								</div>
							</td>
							<td class="py-1 pr-3 text-right font-mono {tone(s.bh_return_pct)}">
								{bhApproxMark(s)}{pct(s.bh_return_pct)}
								<div class="text-xs text-slate-500">{VS_TEXT[vsBuyHold(s)]}</div>
							</td>
							<td class="py-1 pr-3 text-right font-mono">
								{(signDecimal(s.max_drawdown_pct) > 0 ? '-' : '') + fmtPct(s.max_drawdown_pct, 2)}
							</td>
							<td class="py-1 pr-3 text-right font-mono">{s.trades}</td>
							<td class="py-1 pr-3 text-right font-mono">{fmtPct(s.exposure_pct, 1)}</td>
							<td class="py-1 text-xs">
								<span class={s.state === 'running' ? 'text-emerald-400' : 'text-amber-400'}>
									{s.state}
								</span>
								{#if s.state_message}<div class="max-w-xs text-slate-500">
										{s.state_message}
									</div>{/if}
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
		<details class="mt-2 text-xs text-slate-500">
			<summary class="cursor-pointer">What do these columns mean?</summary>
			<p class="mt-1">
				Return: account value now vs the starting balance (grey: value / start, USDT). Just holding:
				bought at the strategy's start, after the 0.1% buy fee (≈ = start price is approximate).
				Worst drop: the biggest fall from a previous high. In coin: share of the account held in the
				coin now.
			</p>
		</details>
	{/if}
</section>

{#if twins.length > 0}
	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-1 font-semibold">Real money vs practice</h2>
		<p class="mb-2 text-xs text-slate-400">
			Same settings, practice vs real money. Gaps come from real fees, the smaller live balance and
			the start day.
		</p>
		<table class="w-full text-sm">
			<thead class="text-left text-xs text-slate-400 uppercase">
				<tr>
					<th class="py-1 pr-3">Live</th>
					<th class="py-1 pr-3">Paper copy</th>
					<th class="py-1 pr-3 text-right">Return live / paper</th>
					<th class="py-1 pr-3 text-right">Trades live / paper</th>
					<th class="py-1 pr-3 text-right">In coin live / paper</th>
				</tr>
			</thead>
			<tbody>
				{#each twins as t (t.live.strategy_id + t.paper.strategy_id)}
					<tr class="border-t border-slate-800">
						<td class="py-1 pr-3">{t.live.name}</td>
						<td class="py-1 pr-3">{t.paper.name}</td>
						<td class="py-1 pr-3 text-right font-mono">
							<span class={tone(t.live.return_pct)}>{pct(t.live.return_pct)}</span> /
							<span class={tone(t.paper.return_pct)}>{pct(t.paper.return_pct)}</span>
						</td>
						<td class="py-1 pr-3 text-right font-mono">{t.live.trades} / {t.paper.trades}</td>
						<td class="py-1 pr-3 text-right font-mono">
							{fmtPct(t.live.exposure_pct, 1)} / {fmtPct(t.paper.exposure_pct, 1)}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</section>
{/if}

{#if !summary && !error}
	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Return since start</h2>
		<p class="text-sm text-slate-500">Loading…</p>
	</section>
{:else if items.length > 0}
	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<div class="mb-2 flex flex-wrap items-end gap-3">
			<h2 class="font-semibold">Return since start</h2>
			<div class="ml-auto">
				<label for="lab-pick" class="block text-xs text-slate-400">Show</label>
				<select
					id="lab-pick"
					class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
					bind:value={selected}
				>
					<option value="all">All strategies</option>
					{#each items as s (s.strategy_id)}<option value={s.strategy_id}>{s.name}</option>{/each}
				</select>
			</div>
		</div>
		<LabChart {lines} />
		<p class="mt-2 text-xs text-slate-500">
			Each line is % since that strategy's start. Dashed = just holding the coin.
		</p>
	</section>
{/if}
