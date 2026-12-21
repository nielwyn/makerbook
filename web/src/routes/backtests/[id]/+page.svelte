<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api, ApiError } from '$lib/api';
	import ConfirmModal from '$lib/components/ConfirmModal.svelte';
	import EquityChart from '$lib/components/EquityChart.svelte';
	import FillsTable from '$lib/components/FillsTable.svelte';
	import Pagination from '$lib/components/Pagination.svelte';
	import Skeleton from '$lib/components/Skeleton.svelte';
	import MetricsTable from '$lib/components/MetricsTable.svelte';
	import { fmtDecimal, fmtTime } from '$lib/format';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import type { BacktestRun, EquityPoint, Fill } from '$lib/types';

	const id = $derived(page.params.id ?? '');

	let run = $state<BacktestRun | null>(null);
	let equity = $state<EquityPoint[]>([]);
	let fills = $state<Fill[]>([]);
	let error = $state<string | null>(null);
	/** Equity/fills fetched (they only exist once the run has finished). */
	let detailLoaded = $state(false);
	/** Fills are rendered in slices so a long run stays light. */
	const FILLS_SLICE = 100;
	let fillsShown = $state(FILLS_SLICE);
	let cancelOpen = $state(false);
	let cancelBusy = $state(false);
	let cancelError = $state<string | null>(null);

	const active = $derived(run?.status === 'queued' || run?.status === 'running');
	const pct = $derived(
		!run
			? 0
			: run.status === 'done'
				? 100
				: run.total_candles > 0
					? Math.min(100, Math.floor((run.processed_candles * 100) / run.total_candles))
					: 0
	);

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	async function load(rid: string) {
		try {
			const r = await api.backtests.get(rid);
			if (rid !== id) return;
			run = r;
			if (r.status === 'done' || r.status === 'failed' || r.status === 'canceled') {
				const [e, f] = await Promise.all([api.backtests.equity(rid), api.backtests.fills(rid)]);
				equity = e;
				fills = f;
				detailLoaded = true;
			}
			error = null;
		} catch (e) {
			error = msg(e);
		}
	}

	$effect(() => {
		const rid = id;
		void load(rid);
		const offs = [
			onWs('backtest_progress', (d) => {
				if (!run || d.run_id !== rid) return;
				run.processed_candles = d.processed_candles;
				run.total_candles = d.total_candles;
				if (run.status === 'queued') run.status = 'running';
			}),
			onWs('backtest_finished', (d) => {
				if (d.run_id === rid) void load(rid);
			}),
			onReconnected(() => void load(rid))
		];
		return () => offs.forEach((off) => off());
	});

	async function doCancel() {
		cancelBusy = true;
		cancelError = null;
		try {
			run = await api.backtests.cancel(id);
			cancelOpen = false;
		} catch (e) {
			cancelError = msg(e);
		} finally {
			cancelBusy = false;
		}
	}
</script>

<p class="mb-2 text-sm">
	<a class="text-sky-400 hover:underline" href={resolve('/backtests')}>← Backtests</a>
</p>
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

{#if run}
	<div class="mb-4 flex items-center gap-3">
		<h1 class="text-2xl font-semibold">
			Backtest {run.kind} · {run.symbol}
			{run.interval}
		</h1>
		{#if active}
			<button
				type="button"
				class="ml-auto rounded border border-red-600 px-3 py-1.5 text-sm text-red-400 hover:bg-red-950"
				onclick={() => {
					cancelError = null;
					cancelOpen = true;
				}}
			>
				Cancel backtest
			</button>
		{/if}
	</div>

	<section class="mb-4 grid gap-4 md:grid-cols-2">
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Test setup</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				<dt class="text-slate-400">Status</dt>
				<dd>{run.status}</dd>
				{#if run.error}
					<dt class="text-slate-400">Error</dt>
					<dd class="text-red-400">{run.error}</dd>
				{/if}
				<dt class="text-slate-400">Period (UTC)</dt>
				<dd class="text-xs">{fmtTime(run.start_ms)} → {fmtTime(run.end_ms)}</dd>
				<dt class="text-slate-400">Starting balance</dt>
				<dd class="font-mono">{fmtDecimal(run.initial_quote, 2)} USDT</dd>
				<dt class="text-slate-400" title="Maker = order waits in the book, taker = matches at once">
					Fees maker / taker
				</dt>
				<dd class="font-mono">{run.fee_maker_bps} / {run.fee_taker_bps} bps</dd>
				<dt class="text-slate-400" title="Assumed price drift between order and fill">Slippage</dt>
				<dd class="font-mono">{run.slippage_bps} bps</dd>
				<dt class="text-slate-400">Progress</dt>
				<dd>
					<div
						class="mt-1 h-2 w-full overflow-hidden rounded bg-slate-800"
						role="progressbar"
						aria-label="Backtest progress"
						aria-valuemin={0}
						aria-valuemax={100}
						aria-valuenow={pct}
					>
						<div class="h-full bg-sky-500" style="width: {pct}%"></div>
					</div>
					<span class="text-xs text-slate-400">{run.processed_candles}/{run.total_candles}</span>
				</dd>
				<dt class="text-slate-400">Finished</dt>
				<dd class="text-xs">{run.finished_ms !== null ? fmtTime(run.finished_ms) : '—'}</dd>
			</dl>
		</div>
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Results</h2>
			{#if run.metrics}
				<MetricsTable metrics={run.metrics} />
			{:else}
				<p class="text-sm text-slate-400">{active ? 'Running…' : 'No metrics'}</p>
			{/if}
		</div>
	</section>

	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Account value over time</h2>
		{#if equity.length > 0}
			<EquityChart points={equity} />
		{:else if !detailLoaded && !active && !error && run.status === 'done'}
			<Skeleton height={300} label="Loading equity" />
		{:else}
			<p class="text-sm text-slate-400">
				{active ? 'Available when the run finishes' : 'No equity data'}
			</p>
		{/if}
	</section>

	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Trades ({fills.length})</h2>
		<FillsTable fills={fills.slice(0, fillsShown)} loading={!detailLoaded && !active && !error} />
		<Pagination hasMore={fills.length > fillsShown} onmore={() => (fillsShown += FILLS_SLICE)} />
	</section>
{:else if !error}
	<Skeleton lines={8} label="Loading backtest" />
{/if}

<ConfirmModal
	open={cancelOpen}
	title="Cancel this backtest?"
	acceptLabel="Cancel backtest"
	cancelLabel="Keep running"
	danger
	busy={cancelBusy}
	error={cancelError}
	onaccept={doCancel}
	oncancel={() => (cancelOpen = false)}
/>
