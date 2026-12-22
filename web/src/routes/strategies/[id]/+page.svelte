<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api, ApiError } from '$lib/api';
	import { fractionToPct } from '$lib/validate';
	import FillsTable from '$lib/components/FillsTable.svelte';
	import OrdersTable from '$lib/components/OrdersTable.svelte';
	import Pagination from '$lib/components/Pagination.svelte';
	import PositionsTable from '$lib/components/PositionsTable.svelte';
	import { fmtDecimal, fmtTime } from '$lib/format';
	import { showLoading } from '$lib/loading';
	import { onReconnected, onWs } from '$lib/state/events.svelte';
	import type { Fill, Order, Position, Strategy } from '$lib/types';

	const PAGE = 50;
	// Plain-language names for the stored field names (display only).
	const PARAM_LABELS: Record<string, string> = {
		quote_amount: 'Amount per buy (USDT)',
		every_n_candles: 'Buy every (candles)',
		max_buys: 'Max number of buys',
		limit_offset_bps: 'Price offset (basis points)',
		fast_period: 'Fast average length',
		slow_period: 'Slow average length',
		rsi_period: 'RSI length',
		rsi_buy_max: 'Buy only if RSI below',
		rsi_sell_min: 'Sell only if RSI above',
		sma_period: 'Trend length (days)',
		target_vol: 'Target yearly swing',
		vol_lookback: 'Swing look-back (days)',
		band: 'Dead zone around trend',
		trend_margin: 'Trend margin',
		sma_periods: 'Trend lengths (days)'
	};
	// Plain display of the optional trend_vol params; null hides the row (not set).
	function paramShown(k: string, v: unknown): string | null {
		if (k === 'trend_margin') {
			const pct = fractionToPct(v);
			return pct === '' ? null : `${pct}%`;
		}
		if (k === 'sma_periods') return Array.isArray(v) && v.length > 0 ? v.join(', ') : null;
		return v === null ? '—' : String(v);
	}
	const RISK_LABELS: Record<string, string> = {
		max_order_quote: 'Max per order (USDT)',
		max_position_quote: 'Max total held (USDT)',
		max_daily_loss_quote: 'Max loss per day (USDT)',
		max_drawdown_pct: 'Max drop before pausing (%)',
		max_open_orders: 'Max open orders'
	};
	const id = $derived(page.params.id ?? '');

	let strategy = $state<Strategy | null>(null);
	let position = $state<Position | null>(null);
	let orders = $state<Order[]>([]);
	let ordersNext = $state<string | null>(null);
	let ordersLoading = $state(false);
	let fills = $state<Fill[]>([]);
	let fillsNext = $state<string | null>(null);
	let fillsLoading = $state(false);
	let error = $state<string | null>(null);
	let loaded = $state(false);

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
			ordersNext = o.next_cursor;
			fills = f.items;
			fillsNext = f.next_cursor;
			error = null;
			loaded = true;
		} catch (e) {
			error = msg(e);
		}
	}

	async function moreOrders() {
		if (ordersNext === null) return;
		ordersLoading = true;
		try {
			const o = await api.orders({ strategy_id: id, limit: PAGE, cursor: ordersNext });
			const seen = new Set(orders.map((x) => x.client_order_id));
			orders = [...orders, ...o.items.filter((x) => !seen.has(x.client_order_id))];
			ordersNext = o.next_cursor;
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
			const f = await api.fills({ strategy_id: id, limit: PAGE, cursor: fillsNext });
			const key = (x: Fill) => x.client_order_id + '/' + x.fill_id;
			const seen = new Set(fills.map(key));
			fills = [...fills, ...f.items.filter((x) => !seen.has(key(x)))];
			fillsNext = f.next_cursor;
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
				<dt class="text-slate-400">Type</dt>
				<dd>{strategy.kind}</dd>
				<dt class="text-slate-400">Market</dt>
				<dd>{strategy.symbol} {strategy.interval}</dd>
				<dt class="text-slate-400" title="Paper = practice with pretend money; live = real money">
					Mode
				</dt>
				<dd class={strategy.mode === 'live' ? 'text-amber-400' : ''}>{strategy.mode}</dd>
				<dt class="text-slate-400">Starting balance</dt>
				<dd class="font-mono">{fmtDecimal(strategy.initial_quote_balance, 2)} USDT</dd>
				<dt class="text-slate-400">Created</dt>
				<dd class="text-xs">{fmtTime(strategy.created_ms)}</dd>
			</dl>
		</div>
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Settings</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				{#each Object.entries(strategy.params) as [k, v] (k)}
					{@const shown = paramShown(k, v)}
					{#if shown !== null}
						<dt class="text-slate-400">{PARAM_LABELS[k] ?? k}</dt>
						<dd class="font-mono">{shown}</dd>
					{/if}
				{/each}
			</dl>
		</div>
		<div class="rounded-lg border border-slate-800 bg-slate-900 p-4">
			<h2 class="mb-2 font-semibold">Safety limits</h2>
			<dl class="grid grid-cols-2 gap-y-1 text-sm">
				{#each Object.entries(strategy.risk_limits) as [k, v] (k)}
					<dt class="text-slate-400">{RISK_LABELS[k] ?? k}</dt>
					<dd class="font-mono">{String(v)}</dd>
				{/each}
			</dl>
		</div>
	</section>

	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Holding</h2>
		<PositionsTable
			loading={showLoading(loaded, error)}
			positions={position ? [position] : []}
			strategyNames={{ [strategy.id]: strategy.name }}
		/>
	</section>

	<section class="mb-4 rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Orders</h2>
		<OrdersTable {orders} showStrategy={false} loading={showLoading(loaded, error)} />
		<Pagination hasMore={ordersNext !== null} loading={ordersLoading} onmore={moreOrders} />
	</section>

	<section class="rounded-lg border border-slate-800 bg-slate-900 p-4">
		<h2 class="mb-2 font-semibold">Trades filled</h2>
		<FillsTable {fills} loading={showLoading(loaded, error)} />
		<Pagination hasMore={fillsNext !== null} loading={fillsLoading} onmore={moreFills} />
	</section>
{:else if !error}
	<p class="text-sm text-slate-500">Loading…</p>
{/if}
