<script lang="ts">
	import { resolve } from '$app/paths';
	import { fmtDecimal, fmtQty, fmtTime } from '$lib/format';
	import type { Order } from '$lib/types';

	interface Props {
		orders: Order[];
		showStrategy?: boolean;
		loading?: boolean;
	}
	let { orders, showStrategy = true, loading = false }: Props = $props();
</script>

<div class="overflow-x-auto">
	<table class="w-full text-sm">
		<thead class="text-left text-xs text-slate-400 uppercase">
			<tr>
				<th class="py-1 pr-3">Created</th>
				{#if showStrategy}<th class="py-1 pr-3">Strategy</th>{/if}
				<th class="py-1 pr-3">Symbol</th>
				<th class="py-1 pr-3">Side</th>
				<th class="py-1 pr-3">Type</th>
				<th class="py-1 pr-3 text-right">Price</th>
				<th class="py-1 pr-3 text-right">Amount</th>
				<th class="py-1 pr-3 text-right">Filled</th>
				<th class="py-1 pr-3 text-right">Fill price</th>
				<th class="py-1 pr-3">Status</th>
				<th class="py-1">Mode</th>
			</tr>
		</thead>
		<tbody>
			{#each orders as o (o.client_order_id)}
				<tr class="border-t border-slate-800" title="Order {o.client_order_id}">
					<td class="py-1 pr-3 text-xs whitespace-nowrap text-slate-400">
						{fmtTime(o.created_ms)}
					</td>
					{#if showStrategy}
						<td class="py-1 pr-3">
							{#if o.strategy_id}
								<a
									class="text-sky-400 hover:underline"
									href={resolve('/strategies/[id]', { id: o.strategy_id })}
								>
									{o.strategy_id.slice(0, 8)}
								</a>
							{:else}—{/if}
						</td>
					{/if}
					<td class="py-1 pr-3">{o.symbol}</td>
					<td class="py-1 pr-3 {o.side === 'buy' ? 'text-emerald-400' : 'text-red-400'}">
						{o.side}
					</td>
					<td class="py-1 pr-3">{o.order_type} / {o.time_in_force}</td>
					<td class="py-1 pr-3 text-right font-mono">{o.price ? fmtDecimal(o.price, 2) : '—'}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtQty(o.qty)}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtQty(o.filled_qty)}</td>
					<td class="py-1 pr-3 text-right font-mono">
						{o.avg_fill_price ? fmtDecimal(o.avg_fill_price, 2) : '—'}
					</td>
					<td class="py-1 pr-3" title={o.reject_reason ?? undefined}>{o.status}</td>
					<td class="py-1">{o.mode}</td>
				</tr>
			{:else}
				{#if loading}<tr>
						<td colspan={showStrategy ? 10 : 9} class="py-3 text-center text-slate-500">
							Loading…
						</td>
					</tr>{:else}
					<tr>
						<td colspan={showStrategy ? 10 : 9} class="py-3 text-center text-slate-500">
							No orders yet
						</td>
					</tr>
				{/if}
			{/each}
		</tbody>
	</table>
</div>
