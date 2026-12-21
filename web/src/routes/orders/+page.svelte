<script lang="ts">
	import { api, ApiError } from '$lib/api';
	import OrdersTable from '$lib/components/OrdersTable.svelte';
	import { showSkeleton } from '$lib/loading';
	import Pagination from '$lib/components/Pagination.svelte';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import { ORDER_STATUSES, type Order, type OrderStatus, type Strategy } from '$lib/types';

	const PAGE = 100;

	let strategies = $state<Strategy[]>([]);
	let strategyId = $state('');
	let status = $state<OrderStatus | ''>('');
	let orders = $state<Order[]>([]);
	let next = $state<string | null>(null);
	let loading = $state(false);
	let loaded = $state(false);
	let error = $state<string | null>(null);
	let gen = 0;

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	function query(cursor?: string) {
		return {
			strategy_id: strategyId || undefined,
			status: status || undefined,
			limit: PAGE,
			cursor
		};
	}

	async function reload() {
		const g = ++gen;
		loading = true;
		try {
			const p = await api.orders(query());
			if (g !== gen) return;
			orders = p.items;
			next = p.next_cursor;
			error = null;
			loaded = true;
		} catch (e) {
			if (g === gen) error = msg(e);
		} finally {
			if (g === gen) loading = false;
		}
	}

	async function more() {
		if (next === null) return;
		const g = gen;
		loading = true;
		try {
			const p = await api.orders(query(next));
			if (g !== gen) return;
			const seen = new Set(orders.map((x) => x.client_order_id));
			orders = [...orders, ...p.items.filter((x) => !seen.has(x.client_order_id))];
			next = p.next_cursor;
		} catch (e) {
			error = msg(e);
		} finally {
			loading = false;
		}
	}

	function matches(o: Order): boolean {
		return (!strategyId || o.strategy_id === strategyId) && (!status || o.status === status);
	}

	$effect(() => {
		api.strategies
			.list()
			.then((s) => (strategies = s))
			.catch(() => {});
		const offs = [
			onWs('order_update', (o) => {
				const i = orders.findIndex((x) => x.client_order_id === o.client_order_id);
				if (i >= 0) {
					if (matches(o)) orders[i] = o;
					else orders = orders.filter((_, j) => j !== i);
				} else if (matches(o)) {
					orders = [o, ...orders];
				}
			}),
			onReconnected(() => void reload())
		];
		return () => offs.forEach((off) => off());
	});

	// Refetch whenever a filter changes.
	$effect(() => {
		void strategyId;
		void status;
		void reload();
	});
</script>

<h1 class="mb-4 text-2xl font-semibold">Orders</h1>

<div class="mb-4 flex flex-wrap items-end gap-3">
	<div>
		<label for="ord-strategy" class="block text-xs text-slate-400">Strategy</label>
		<select
			id="ord-strategy"
			class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
			bind:value={strategyId}
		>
			<option value="">All strategies</option>
			{#each strategies as s (s.id)}<option value={s.id}>{s.name}</option>{/each}
		</select>
	</div>
	<div>
		<label for="ord-status" class="block text-xs text-slate-400">Status</label>
		<select
			id="ord-status"
			class="rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm"
			bind:value={status}
		>
			<option value="">All statuses</option>
			{#each ORDER_STATUSES as st (st)}<option value={st}>{st}</option>{/each}
		</select>
	</div>
</div>

{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
	<OrdersTable {orders} loading={showSkeleton(loaded, error)} />
	<Pagination hasMore={next !== null} {loading} onmore={more} />
</section>
