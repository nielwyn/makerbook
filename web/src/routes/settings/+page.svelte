<script lang="ts">
	import { api, ApiError } from '$lib/api';
	import ConfirmModal from '$lib/components/ConfirmModal.svelte';
	import { fmtTime } from '$lib/format';
	import type { Credential } from '$lib/types';
	import { venue } from '$lib/state/venue.svelte';

	const LABEL_MAX = 100;
	const KEY_RE = /^[A-Za-z0-9]{16,256}$/;

	let credentials = $state<Credential[]>([]);
	let loading = $state(true);
	let error = $state<string | null>(null);

	// Key material lives only in these two inputs and is cleared after every submit.
	let label = $state('');
	let apiKey = $state('');
	let apiSecret = $state('');
	let saving = $state(false);
	let formError = $state<string | null>(null);
	let saved = $state<string | null>(null);

	let deleteTarget = $state<Credential | null>(null);
	let modalBusy = $state(false);
	let modalError = $state<string | null>(null);

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	async function load() {
		try {
			credentials = await api.credentials.list();
			error = null;
		} catch (e) {
			error = msg(e);
		} finally {
			loading = false;
		}
	}

	$effect(() => {
		void load();
	});

	function validate(): string | null {
		const n = [...label].length;
		if (n < 1 || n > LABEL_MAX) return `Label must be 1–${LABEL_MAX} characters`;
		if (!KEY_RE.test(apiKey)) return 'API key must be 16–256 letters or digits';
		if (!KEY_RE.test(apiSecret)) return 'API secret must be 16–256 letters or digits';
		return null;
	}

	async function onsubmit(e: SubmitEvent) {
		e.preventDefault();
		saved = null;
		formError = validate();
		if (formError) {
			apiKey = '';
			apiSecret = '';
			return;
		}
		saving = true;
		const body = { exchange: 'binance' as const, label, api_key: apiKey, api_secret: apiSecret };
		apiKey = '';
		apiSecret = '';
		try {
			const c = await api.credentials.create(body);
			credentials = [c, ...credentials.filter((x) => x.id !== c.id)];
			saved =
				venue.value === 'mainnet'
					? `Saved “${c.label}”: the engine verified it (spot trading only, IP-restricted).`
					: `Saved “${c.label}” and sent it to the engine.`;
			label = '';
		} catch (err) {
			formError = msg(err);
		} finally {
			body.api_key = '';
			body.api_secret = '';
			saving = false;
		}
	}

	async function doDelete() {
		if (!deleteTarget) return;
		const id = deleteTarget.id;
		modalBusy = true;
		modalError = null;
		try {
			await api.credentials.remove(id);
			credentials = credentials.filter((x) => x.id !== id);
			deleteTarget = null;
		} catch (e) {
			modalError = msg(e);
		} finally {
			modalBusy = false;
		}
	}

	const input =
		'w-full rounded border border-slate-700 bg-slate-950 px-2 py-1 text-sm focus:border-sky-500 focus:outline-none';
</script>

<h1 class="mb-4 text-2xl font-semibold">Settings</h1>

{#if venue.value === 'mainnet'}
	<div
		class="mb-6 rounded-lg border border-red-600 bg-red-950/50 px-4 py-3 text-sm text-red-100"
		role="note"
		data-testid="mainnet-key-note"
	>
		<strong>MAINNET — REAL MONEY. Binance spot mainnet key.</strong>
		<ul class="mt-1 list-disc pl-5">
			<li>Enable only spot trading. Withdrawals must be OFF.</li>
			<li>Margin, futures and universal/internal transfer permissions must be off.</li>
			<li>The key must be restricted to your IP (trusted IPs only).</li>
		</ul>
		The engine checks these permissions when you save and every hour; a key that fails is refused and
		trading halts. Keys are encrypted at rest and never shown again.
	</div>
{:else}
	<div
		class="mb-6 rounded-lg border border-amber-600 bg-amber-950/40 px-4 py-3 text-sm text-amber-200"
		role="note"
	>
		<strong>Testnet keys only — trade permission, no withdrawals.</strong>
		Keys are for testnet.binance.vision. They are encrypted at rest and never shown again.
	</div>
{/if}

{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<section class="mb-6 rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-3 font-semibold">Exchange credentials</h2>
	<div class="overflow-x-auto">
		<table class="w-full text-sm">
			<thead class="text-left text-xs text-slate-400 uppercase">
				<tr>
					<th class="py-1 pr-3">Label</th>
					<th class="py-1 pr-3">Exchange</th>
					<th class="py-1 pr-3">Created</th>
					<th class="py-1 pr-3">Network</th>
					<th class="py-1">Actions</th>
				</tr>
			</thead>
			<tbody>
				{#each credentials as c (c.id)}
					<tr class="border-t border-slate-800">
						<td class="py-1.5 pr-3">{c.label}</td>
						<td class="py-1.5 pr-3">{c.exchange}</td>
						<td class="py-1.5 pr-3">{fmtTime(c.created_ms)}</td>
						<td
							class="py-1.5 pr-3 {venue.value === 'mainnet' ? 'text-red-400' : 'text-emerald-400'}"
						>
							{venue.value === 'mainnet' ? 'mainnet' : c.testnet ? 'testnet' : ''}
						</td>
						<td class="py-1.5">
							<button
								type="button"
								class="rounded border border-slate-600 px-2 py-0.5 text-xs hover:bg-slate-800"
								onclick={() => {
									modalError = null;
									deleteTarget = c;
								}}
							>
								Delete
							</button>
						</td>
					</tr>
				{:else}
					<tr>
						<td colspan="5" class="py-3 text-center text-slate-500">
							{loading ? 'Loading…' : 'No credentials yet'}
						</td>
					</tr>
				{/each}
			</tbody>
		</table>
	</div>
	<p class="mt-2 text-xs text-slate-500">
		The engine uses the newest credential. Deleting one does not remove keys the engine already
		holds until it restarts or receives another credential.
	</p>
</section>

<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
	<h2 class="mb-3 font-semibold">
		{venue.value === 'mainnet'
			? 'Add Binance MAINNET credential (real money)'
			: 'Add testnet credential'}
	</h2>
	<form class="grid max-w-lg gap-3" autocomplete="off" {onsubmit}>
		<label class="grid gap-1 text-sm">
			<span class="text-slate-400">Label</span>
			<input class={input} type="text" bind:value={label} maxlength={LABEL_MAX} required />
		</label>
		<label class="grid gap-1 text-sm">
			<span class="text-slate-400">API key</span>
			<input
				class={input}
				type="password"
				autocomplete="off"
				spellcheck="false"
				bind:value={apiKey}
				required
			/>
		</label>
		<label class="grid gap-1 text-sm">
			<span class="text-slate-400">API secret</span>
			<input
				class={input}
				type="password"
				autocomplete="off"
				spellcheck="false"
				bind:value={apiSecret}
				required
			/>
		</label>
		{#if formError}<p class="text-sm text-red-400" role="alert">{formError}</p>{/if}
		{#if saved}<p class="text-sm text-emerald-400" role="status">{saved}</p>{/if}
		<div>
			<button
				type="submit"
				class="rounded bg-sky-600 px-3 py-1.5 text-sm font-semibold text-white hover:bg-sky-500 disabled:opacity-50"
				disabled={saving}
			>
				{saving ? 'Saving…' : 'Save credential'}
			</button>
		</div>
	</form>
</section>

<ConfirmModal
	open={deleteTarget !== null}
	title="Delete {deleteTarget?.label ?? ''}?"
	acceptLabel="Delete"
	danger
	busy={modalBusy}
	error={modalError}
	onaccept={doDelete}
	oncancel={() => (deleteTarget = null)}
>
	The credential is removed from the database. The engine keeps the keys it already holds until it
	restarts or receives another credential.
</ConfirmModal>
