<script lang="ts">
	import { api, ApiError } from '$lib/api';
	import { auth } from '$lib/state/auth.svelte';
	import { engine, refreshEngineStatus, setEngineStatus } from '$lib/state/engine.svelte';
	import type { HaltResult } from '$lib/types';
	import ConfirmModal from './ConfirmModal.svelte';

	let haltOpen = $state(false);
	let resumeOpen = $state(false);
	let reason = $state('manual halt');
	let resumeReason = $state('manual resume');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let result = $state<HaltResult | null>(null);

	const status = $derived(engine.status);
	const connected = $derived(status?.connected ?? false);
	const halted = $derived(status?.halted ?? false);
	const loggedIn = $derived(auth.loggedIn && status !== null);
	const disabledReason = $derived(
		!loggedIn ? 'Log in to use the kill switch' : !connected ? 'Engine disconnected' : ''
	);

	function message(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	function openHalt() {
		reason = 'manual halt';
		error = null;
		haltOpen = true;
	}

	async function doHalt() {
		busy = true;
		error = null;
		try {
			result = await api.halt(reason.trim() || 'manual halt');
			haltOpen = false;
			await refreshEngineStatus();
		} catch (e) {
			error = message(e);
		} finally {
			busy = false;
		}
	}

	function openResume() {
		resumeReason = 'manual resume';
		error = null;
		resumeOpen = true;
	}

	async function doResume() {
		busy = true;
		error = null;
		try {
			setEngineStatus(await api.resume(resumeReason.trim() || 'manual resume'));
			resumeOpen = false;
			result = null;
		} catch (e) {
			error = message(e);
		} finally {
			busy = false;
		}
	}
</script>

<div class="flex items-center gap-3">
	{#if result && !halted}
		<span class="text-xs text-slate-400">
			Last halt: {result.canceled_orders} orders canceled, {result.stopped_strategies} strategies stopped
		</span>
	{/if}
	<span title={disabledReason || 'Halt all trading'}>
		<button
			type="button"
			class="rounded bg-red-600 px-4 py-1.5 text-sm font-bold tracking-wide text-white hover:bg-red-500 disabled:cursor-not-allowed disabled:opacity-40"
			disabled={disabledReason !== '' || busy}
			onclick={openHalt}
		>
			HALT
		</button>
	</span>
</div>

{#if halted}
	<div
		class="fixed inset-x-0 top-0 z-40 flex items-center justify-center gap-4 bg-red-700 px-4 py-2 text-sm font-semibold text-white"
		role="status"
	>
		<span>Trading halted</span>
		{#if result}
			<span class="font-normal">
				{result.canceled_orders} orders canceled, {result.stopped_strategies} strategies stopped
			</span>
		{/if}
		<button
			type="button"
			class="rounded bg-white px-3 py-1 text-red-700 hover:bg-red-100 disabled:opacity-50"
			disabled={!connected || busy}
			title={connected ? 'Resume trading' : 'Engine disconnected'}
			onclick={openResume}
		>
			Resume
		</button>
	</div>
{/if}

<ConfirmModal
	open={haltOpen}
	title="Halt all trading?"
	acceptLabel="HALT"
	danger
	{busy}
	{error}
	onaccept={doHalt}
	oncancel={() => (haltOpen = false)}
>
	<p class="mb-3">
		Cancels every open order, stops all strategies and rejects new orders until resumed.
	</p>
	<label class="block text-xs text-slate-400" for="halt-reason">Reason</label>
	<input
		id="halt-reason"
		class="mt-1 w-full rounded border border-slate-600 bg-slate-800 px-2 py-1 text-slate-100"
		bind:value={reason}
	/>
</ConfirmModal>

<ConfirmModal
	open={resumeOpen}
	title="Resume trading?"
	acceptLabel="Resume"
	{busy}
	{error}
	onaccept={doResume}
	oncancel={() => (resumeOpen = false)}
>
	<p class="mb-3">Strategies stay stopped; start them again from the Strategies page.</p>
	<label class="block text-xs text-slate-400" for="resume-reason">Reason</label>
	<input
		id="resume-reason"
		class="mt-1 w-full rounded border border-slate-600 bg-slate-800 px-2 py-1 text-slate-100"
		bind:value={resumeReason}
	/>
</ConfirmModal>
