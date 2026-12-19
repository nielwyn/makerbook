<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api, ApiError } from '$lib/api';
	import FillsTable from '$lib/components/FillsTable.svelte';
	import OrdersTable from '$lib/components/OrdersTable.svelte';
	import Pagination from '$lib/components/Pagination.svelte';
	import PositionsTable from '$lib/components/PositionsTable.svelte';
	import { fmtDecimal, fmtTime } from '$lib/format';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import type { Fill, Order, Position, Strategy } from '$lib/types';

	const PAGE = 50;
	const id = $derived(page.params.id ?? '');

	let strategy = $state<Strategy | null>(null);
	let position = $state<Position | null>(null);
	let orders = $state<Order[]>([]);
	let ordersNext = $state<number | null>(null);
	let ordersLoading = $state(false);
	let fills = $state<Fill[]>([]);
	let fillsNext = $state<number | null>(null);
	let fillsLoading = $state(false);
	let error = $state<string | null>(null);

	function msg(e: unknown): string {
		return e instanceof ApiError || e instanceof Error ? e.message : 'request failed';
	}

	async function load(sid: string) {
		try {
			const [s, ps, o, f] = await Promise.all([
				api.strategies.get(sid),
				api.positions(),
				api.orders({ strategy_id: sid, limit: PAGE }),
				api.fills({ strategy_id: sid, limit: PAGE })
			]);
			if (sid !== id) return;
			strategy = s;
			position = ps.find((p) => p.strategy_id === sid) ?? null;
			orders = o.items;
			ordersNext = o.next_before_ms;
			fills = f.items;
			fillsNext = f.next_before_ms;
			error = null;
		} catch (e) {
			error = msg(e);
		}
	}

	async function moreOrders() {
		if (ordersNext === null) return;
		ordersLoading = true;
		try {
			const o = await api.orders({ strategy_id: id, limit: PAGE, before_ms: ordersNext });
			const seen = new Set(orders.map((x) => x.client_order_id));
			orders = [...orders, ...o.items.filter((x) => !seen.has(x.client_order_id))];
			ordersNext = o.next_before_ms;
		} catch (e) {
			error = msg(e);
		} finally {
			ordersLoading = false;
		}
	}

	async function moreFills() {
		if (fillsNext === null) return;
		fillsLoading = true;
		try {
			const f = await api.fills({ strategy_id: id, limit: PAGE, before_ms: fillsNext });
			const key = (x: Fill) => x.client_order_id + '/' + x.fill_id;
			const seen = new Set(fills.map(key));
			fills = [...fills, ...f.items.filter((x) => !seen.has(key(x)))];
			fillsNext = f.next_before_ms;
		} catch (e) {
			error = msg(e);
		} finally {
			fillsLoading = false;
		}
	}

	$effect(() => {
		const sid = id;
		void load(sid);
		const offs = [
			onWs('strategy_status', (d) => {
				if (strategy && d.strategy_id === sid) {
					strategy.state = d.state;
					strategy.state_message = d.message;
				}
			}),
			onWs('position', (p) => {
				if (p.strategy_id === sid) position = p;
			}),
			onWs('order_update', (o) => {
				if (o.strategy_id !== sid) return;
				const i = orders.findIndex((x) => x.client_order_id === o.client_order_id);
				if (i >= 0) orders[i] = o;
				else orders = [o, ...orders];
			}),
			onWs('fill', (f) => {
				if (f.strategy_id !== sid) return;
				if (fills.some((x) => x.client_order_id === f.client_order_id && x.fill_id === f.fill_id)) {
					return;
				}
				fills = [f, ...fills];
			}),
			onReconnected(() => void load(sid))
		];
		return () => offs.forEach((off) => off());
	});
</script>

<p class="mb-2 text-sm">
	<a class="text-sky-400 hover:underline" href={resolve('/strategies')}>← Strategies</a>
</p>
{#if error}<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>{/if}

{#if strategy}
	<h1 class="mb-4 text-2xl font-semibold">{strategy.name}</h1>
	<section class="mb-4 grid gap-4 md:grid-cols-3">
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Details</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				<dt class="text-slate-400">State</dt>
				<dd>{strategy.state}</dd>
				{#if strategy.state_message}
					<dt class="text-slate-400">Message</dt>
					<dd>{strategy.state_message}</dd>
				{/if}
				<dt class="text-slate-400">Kind</dt>
				<dd>{strategy.kind}</dd>
				<dt class="text-slate-400">Market</dt>
				<dd>{strategy.symbol} {strategy.interval}</dd>
				<dt class="text-slate-400">Mode</dt>
				<dd class={strategy.mode === 'live' ? 'text-amber-400' : ''}>{strategy.mode}</dd>
				<dt class="text-slate-400">Initial quote</dt>
				<dd class="font-mono">{fmtDecimal(strategy.initial_quote_balance, 2)}</dd>
				<dt class="text-slate-400">Created</dt>
				<dd class="text-xs">{fmtTime(strategy.created_ms)}</dd>
				<dt class="text-slate-400">Updated</dt>
				<dd class="text-xs">{fmtTime(strategy.updated_ms)}</dd>
			</dl>
		</div>
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Parameters</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				{#each Object.entries(strategy.params) as [k, v] (k)}
					<dt class="text-slate-400">{k}</dt>
					<dd class="font-mono">{v === null ? '—' : String(v)}</dd>
				{/each}
			</dl>
		</div>
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Risk limits</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				{#each Object.entries(strategy.risk_limits) as [k, v] (k)}
					<dt class="text-slate-400">{k}</dt>
					<dd class="font-mono">{String(v)}</dd>
				{/each}
			</dl>
		</div>
	</section>

	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Position</h2>
		<PositionsTable
			positions={position ? [position] : []}
			strategyNames={{ [strategy.id]: strategy.name }}
		/>
	</section>

	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Orders</h2>
		<OrdersTable {orders} showStrategy={false} />
		<Pagination hasMore={ordersNext !== null} loading={ordersLoading} onmore={moreOrders} />
	</section>

	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Fills</h2>
		<FillsTable {fills} />
		<Pagination hasMore={fillsNext !== null} loading={fillsLoading} onmore={moreFills} />
	</section>
{:else if !error}
	<p class="text-slate-400">Loading…</p>
{/if}
