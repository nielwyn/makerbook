<script lang="ts">
	import { resolve } from '$app/paths';
	import { api, ApiError } from '$lib/api';
	import ConfirmModal from '$lib/components/ConfirmModal.svelte';
	import SkeletonRows from '$lib/components/SkeletonRows.svelte';
	import StrategyForm from '$lib/components/StrategyForm.svelte';
	import { fmtDecimal } from '$lib/format';
	import { showSkeleton } from '$lib/loading';
	import { engine } from '$lib/state/engine.svelte';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import type { Strategy, StrategyIn } from '$lib/types';

	let strategies = $state<Strategy[]>([]);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let creating = $state(false);
	let editing = $state<Strategy | null>(null);
	let rowBusy = $state<Record<string, boolean>>({});

	let stopTarget = $state<Strategy | null>(null);
	let cancelOpen = $state(true);
	let deleteTarget = $state<Strategy | null>(null);
	let modalBusy = $state(false);
	let modalError = $state<string | null>(null);

	const status = $derived(engine.status);
	const liveEnabled = $derived(status?.live_enabled ?? false);

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	async function load() {
		try {
			strategies = await api.strategies.list();
			error = null;
			loaded = true;
		} catch (e) {
			error = msg(e);
		}
	}

	function replace(s: Strategy) {
		const i = strategies.findIndex((x) => x.id === s.id);
		if (i >= 0) strategies[i] = s;
		else strategies = [s, ...strategies];
	}

	$effect(() => {
		void load();
		const offs = [
			onWs('strategy_status', (d) => {
				const s = strategies.find((x) => x.id === d.strategy_id);
				if (s) {
					s.state = d.state;
					s.state_message = d.message;
				}
			}),
			onReconnected(() => void load())
		];
		return () => offs.forEach((off) => off());
	});

	const canStart = (s: Strategy) =>
		(s.state === 'stopped' || s.state === 'error') && !!status?.connected && !status.halted;
	const startTitle = (s: Strategy) =>
		!status?.connected
			? 'Engine disconnected'
			: status.halted
				? 'Trading halted'
				: canStart(s)
					? 'Start'
					: `Cannot start while ${s.state}`;
	const canStop = (s: Strategy) =>
		s.state === 'starting' || s.state === 'running' || s.state === 'error';
	const canEdit = (s: Strategy) => s.state === 'stopped';

	async function start(s: Strategy) {
		rowBusy[s.id] = true;
		error = null;
		try {
			replace(await api.strategies.start(s.id));
		} catch (e) {
			error = msg(e);
		} finally {
			rowBusy[s.id] = false;
		}
	}

	async function doStop() {
		if (!stopTarget) return;
		modalBusy = true;
		modalError = null;
		try {
			replace(await api.strategies.stop(stopTarget.id, cancelOpen));
			stopTarget = null;
		} catch (e) {
			modalError = msg(e);
		} finally {
			modalBusy = false;
		}
	}

	async function doDelete() {
		if (!deleteTarget) return;
		const id = deleteTarget.id;
		modalBusy = true;
		modalError = null;
		try {
			await api.strategies.remove(id);
			strategies = strategies.filter((x) => x.id !== id);
			deleteTarget = null;
		} catch (e) {
			modalError = msg(e);
		} finally {
			modalBusy = false;
		}
	}

	async function create(body: StrategyIn) {
		replace(await api.strategies.create(body));
		creating = false;
	}

	async function update(body: StrategyIn) {
		if (!editing) return;
		replace(await api.strategies.update(editing.id, body));
		editing = null;
	}

	const btn =
		'rounded border border-slate-600 px-2 py-0.5 text-xs hover:bg-slate-800 disabled:cursor-not-allowed disabled:opacity-40';
</script>

<div class="mb-4 flex items-center gap-3">
	<h1 class="text-2xl font-semibold">Strategies</h1>
	{#if !creating && !editing}
		<button
			type="button"
			class="ml-auto rounded bg-sky-600 px-3 py-1.5 text-sm font-semibold text-white hover:bg-sky-500"
			onclick={() => (creating = true)}
		>
			New strategy
		</button>
	{/if}
</div>

{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

{#if creating}
	<section class="mb-6 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-3 font-semibold">New strategy</h2>
		<StrategyForm
			{liveEnabled}
			submitLabel="Create"
			onsubmit={create}
			oncancel={() => (creating = false)}
		/>
	</section>
{/if}

{#if editing}
	<section class="mb-6 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-3 font-semibold">Edit {editing.name}</h2>
		{#key editing.id}
			<StrategyForm
				initial={editing}
				{liveEnabled}
				submitLabel="Save"
				onsubmit={update}
				oncancel={() => (editing = null)}
			/>
		{/key}
	</section>
{/if}

<div class="overflow-x-auto rounded-lg border border-slate-800 bg-slate-900 p-4">
	<table class="w-full text-sm">
		<thead class="text-left text-xs text-slate-400 uppercase">
			<tr>
				<th class="py-1 pr-3">Name</th>
				<th class="py-1 pr-3">Type</th>
				<th class="py-1 pr-3">Market</th>
				<th class="py-1 pr-3" title="Paper = practice with pretend money; live = real money">
					Mode
				</th>
				<th class="py-1 pr-3 text-right">Starting balance (USDT)</th>
				<th class="py-1 pr-3">Status</th>
				<th class="py-1">Actions</th>
			</tr>
		</thead>
		<tbody>
			{#each strategies as s (s.id)}
				<tr class="border-t border-slate-800">
					<td class="py-1.5 pr-3">
						<a
							class="text-sky-400 hover:underline"
							href={resolve('/strategies/[id]', { id: s.id })}
						>
							{s.name}
						</a>
					</td>
					<td class="py-1.5 pr-3">{s.kind}</td>
					<td class="py-1.5 pr-3 whitespace-nowrap">{s.symbol} · {s.interval}</td>
					<td class="py-1.5 pr-3 {s.mode === 'live' ? 'text-amber-400' : ''}">{s.mode}</td>
					<td class="py-1.5 pr-3 text-right font-mono">{fmtDecimal(s.initial_quote_balance, 2)}</td>
					<td class="py-1.5 pr-3" title={s.state_message ?? undefined}>
						<span
							class={s.state === 'running'
								? 'text-emerald-400'
								: s.state === 'error'
									? 'text-red-400'
									: s.state === 'stopped'
										? 'text-slate-400'
										: 'text-amber-400'}
						>
							{s.state}
						</span>
						{#if s.state_message}<span class="block text-xs text-slate-500">
								{s.state_message}
							</span>{/if}
					</td>
					<td class="py-1.5">
						<div class="flex flex-wrap gap-1">
							<span title={startTitle(s)}>
								<button
									type="button"
									class={btn}
									disabled={!canStart(s) || rowBusy[s.id]}
									onclick={() => start(s)}
								>
									Start
								</button>
							</span>
							<button
								type="button"
								class={btn}
								disabled={!canStop(s) || rowBusy[s.id]}
								onclick={() => {
									cancelOpen = true;
									modalError = null;
									stopTarget = s;
								}}
							>
								Stop
							</button>
							<button
								type="button"
								class={btn}
								disabled={!canEdit(s) || creating}
								title={canEdit(s) ? 'Edit' : 'Stop the strategy to edit it'}
								onclick={() => (editing = s)}
							>
								Edit
							</button>
							<button
								type="button"
								class={btn}
								disabled={!canEdit(s)}
								title={canEdit(s) ? 'Delete' : 'Stop the strategy to delete it'}
								onclick={() => {
									modalError = null;
									deleteTarget = s;
								}}
							>
								Delete
							</button>
						</div>
					</td>
				</tr>
			{:else}
				{#if showSkeleton(loaded, error)}
					<SkeletonRows cols={7} />
				{:else if loaded}
					<tr>
						<td colspan="7" class="py-3 text-center text-slate-500">
							No strategies yet. Click "New strategy" to add one.
						</td>
					</tr>
				{/if}
			{/each}
		</tbody>
	</table>
</div>

<ConfirmModal
	open={stopTarget !== null}
	title="Stop {stopTarget?.name ?? ''}?"
	acceptLabel="Stop"
	busy={modalBusy}
	error={modalError}
	onaccept={doStop}
	oncancel={() => (stopTarget = null)}
>
	<label class="flex items-center gap-2">
		<input type="checkbox" bind:checked={cancelOpen} />
		Cancel open orders
	</label>
</ConfirmModal>

<ConfirmModal
	open={deleteTarget !== null}
	title="Delete {deleteTarget?.name ?? ''}?"
	acceptLabel="Delete"
	danger
	busy={modalBusy}
	error={modalError}
	onaccept={doDelete}
	oncancel={() => (deleteTarget = null)}
>
	<p>This removes the strategy. Its orders and fills stay in the history.</p>
</ConfirmModal>
