<script lang="ts">
	import { resolve } from '$app/paths';
	import { fmtDecimal, fmtTime } from '$lib/format';
	import type { Order } from '$lib/types';

	interface Props {
		orders: Order[];
		showStrategy?: boolean;
	}
	let { orders, showStrategy = true }: Props = $props();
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
				<th class="py-1 pr-3 text-right">Qty</th>
				<th class="py-1 pr-3 text-right">Filled</th>
				<th class="py-1 pr-3 text-right">Avg fill</th>
				<th class="py-1 pr-3">Status</th>
				<th class="py-1 pr-3">Mode</th>
				<th class="py-1">Client order id</th>
			</tr>
		</thead>
		<tbody>
			{#each orders as o (o.client_order_id)}
				<tr class="border-t border-slate-800">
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
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(o.qty, 6)}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(o.filled_qty, 6)}</td>
					<td class="py-1 pr-3 text-right font-mono">
						{o.avg_fill_price ? fmtDecimal(o.avg_fill_price, 2) : '—'}
					</td>
					<td class="py-1 pr-3" title={o.reject_reason ?? undefined}>{o.status}</td>
					<td class="py-1 pr-3">{o.mode}</td>
					<td class="py-1 font-mono text-xs text-slate-400">{o.client_order_id}</td>
				</tr>
			{:else}
				<tr><td colspan="12" class="py-3 text-center text-slate-500">No orders</td></tr>
			{/each}
		</tbody>
	</table>
</div>
