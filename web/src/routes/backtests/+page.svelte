<script lang="ts">
	import { resolve } from '$app/paths';
	import { api, ApiError } from '$lib/api';
	import BacktestForm from '$lib/components/BacktestForm.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import Pagination from '$lib/components/Pagination.svelte';
	import { fmtPct, fmtTime } from '$lib/format';
	import { showSkeleton } from '$lib/loading';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import type { BacktestIn, BacktestRun, BacktestStatus } from '$lib/types';

	const PAGE = 50;

	let runs = $state<BacktestRun[]>([]);
	let next = $state<string | null>(null);
	let loading = $state(false);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let creating = $state(false);

	const finished = (s: BacktestStatus) => s === 'done' || s === 'failed' || s === 'canceled';

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	function pct(r: BacktestRun): number {
		if (r.status === 'done') return 100;
		if (r.total_candles <= 0) return 0;
		return Math.min(100, Math.floor((r.processed_candles * 100) / r.total_candles));
	}

	async function load() {
		loading = true;
		try {
			const p = await api.backtests.list({ limit: PAGE });
			runs = p.items;
			next = p.next_cursor;
			error = null;
			loaded = true;
		} catch (e) {
			error = msg(e);
		} finally {
			loading = false;
		}
	}

	async function more() {
		if (next === null) return;
		loading = true;
		try {
			const p = await api.backtests.list({ limit: PAGE, cursor: next });
			const seen = new Set(runs.map((r) => r.id));
			runs = [...runs, ...p.items.filter((r) => !seen.has(r.id))];
			next = p.next_cursor;
		} catch (e) {
			error = msg(e);
		} finally {
			loading = false;
		}
	}

	async function refreshRun(id: string) {
		try {
			const r = await api.backtests.get(id);
			const i = runs.findIndex((x) => x.id === id);
			if (i >= 0) runs[i] = r;
			else runs = [r, ...runs];
		} catch (e) {
			error = msg(e);
		}
	}

	$effect(() => {
		void load();
		const offs = [
			onWs('backtest_progress', (d) => {
				const r = runs.find((x) => x.id === d.run_id);
				if (!r) return;
				r.processed_candles = d.processed_candles;
				r.total_candles = d.total_candles;
				if (r.status === 'queued') r.status = 'running';
			}),
			onWs('backtest_finished', (d) => void refreshRun(d.run_id)),
			onReconnected(() => void load())
		];
		return () => offs.forEach((off) => off());
	});

	async function create(b: BacktestIn) {
		const r = await api.backtests.create(b);
		runs = [r, ...runs.filter((x) => x.id !== r.id)];
		creating = false;
	}
</script>

<div class="mb-4 flex items-center gap-3">
	<h1 class="text-2xl font-semibold">Backtests</h1>
	{#if !creating}
		<button
			type="button"
			class="ml-auto rounded bg-sky-600 px-3 py-1.5 text-sm font-semibold text-white hover:bg-sky-500"
			onclick={() => (creating = true)}
		>
			New backtest
		</button>
	{/if}
</div>

{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

{#if creating}
	<section class="mb-6 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-3 font-semibold">New backtest</h2>
		<BacktestForm onsubmit={create} oncancel={() => (creating = false)} />
	</section>
{/if}

<section class="overflow-x-auto rounded-lg border border-slate-800 bg-slate-900 p-4">
	<table class="w-full text-sm">
		<thead class="text-left text-xs text-slate-400 uppercase">
			<tr>
				<th class="py-1 pr-3">Created</th>
				<th class="py-1 pr-3">Type</th>
				<th class="py-1 pr-3">Market</th>
				<th class="py-1 pr-3">Period (UTC)</th>
				<th class="py-1 pr-3">Status</th>
				<th class="py-1 pr-3">Progress</th>
				<th class="py-1 pr-3 text-right">Return</th>
				<th class="py-1"></th>
			</tr>
		</thead>
		<tbody>
			{#each runs as r (r.id)}
				<tr class="border-t border-slate-800">
					<td class="py-1.5 pr-3 text-xs whitespace-nowrap text-slate-400">
						{fmtTime(r.created_ms)}
					</td>
					<td class="py-1.5 pr-3">{r.kind}</td>
					<td class="py-1.5 pr-3">{r.symbol} {r.interval}</td>
					<td class="py-1.5 pr-3 text-xs">
						{fmtTime(r.start_ms).slice(0, 10)} → {fmtTime(r.end_ms).slice(0, 10)}
					</td>
					<td
						class="py-1.5 pr-3 {r.status === 'failed'
							? 'text-red-400'
							: r.status === 'done'
								? 'text-emerald-400'
								: ''}"
						title={r.error ?? undefined}
					>
						{r.status}
					</td>
					<td class="py-1.5 pr-3">
						<div class="flex items-center gap-2">
							<div
								class="h-2 w-32 overflow-hidden rounded bg-slate-800"
								role="progressbar"
								aria-label="Backtest progress"
								aria-valuemin={0}
								aria-valuemax={100}
								aria-valuenow={pct(r)}
							>
								<div class="h-full bg-sky-500" style="width: {pct(r)}%"></div>
							</div>
							<span class="text-xs text-slate-400">{r.processed_candles}/{r.total_candles}</span>
						</div>
					</td>
					<td class="py-1.5 pr-3 text-right font-mono">
						{r.metrics ? fmtPct(r.metrics.total_return_pct) : '—'}
					</td>
					<td class="py-1.5">
						{#if finished(r.status)}
							<a
								class="text-sky-400 hover:underline"
								href={resolve('/backtests/[id]', { id: r.id })}
							>
								Details
							</a>
						{/if}
					</td>
				</tr>
			{:else}
				{#if showSkeleton(loaded, error)}
					<SkeletonRows cols={8} />
				{:else if loaded}
					<tr>
						<td colspan="8" class="py-3 text-center text-slate-500">
							No backtests yet. A backtest replays a strategy on past prices.
						</td>
					</tr>
				{/if}
			{/each}
		</tbody>
	</table>
	<Pagination hasMore={next !== null} {loading} onmore={more} />
</section>
