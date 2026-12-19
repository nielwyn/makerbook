<script lang="ts">
	import { fmtDecimal, fmtTime } from '$lib/format';
	import type { Fill } from '$lib/types';

	interface Props {
		fills: Fill[];
	}
	let { fills }: Props = $props();
</script>

<div class="overflow-x-auto">
	<table class="w-full text-sm">
		<thead class="text-left text-xs text-slate-400 uppercase">
			<tr>
				<th class="py-1 pr-3">Time</th>
				<th class="py-1 pr-3">Symbol</th>
				<th class="py-1 pr-3">Side</th>
				<th class="py-1 pr-3 text-right">Price</th>
				<th class="py-1 pr-3 text-right">Qty</th>
				<th class="py-1 pr-3 text-right">Fee</th>
				<th class="py-1 pr-3">Liquidity</th>
				<th class="py-1 pr-3">Mode</th>
				<th class="py-1">Order</th>
			</tr>
		</thead>
		<tbody>
			{#each fills as f (f.client_order_id + '/' + f.fill_id)}
				<tr class="border-t border-slate-800">
					<td class="py-1 pr-3 text-xs whitespace-nowrap text-slate-400">{fmtTime(f.ts_ms)}</td>
					<td class="py-1 pr-3">{f.symbol}</td>
					<td class="py-1 pr-3 {f.side === 'buy' ? 'text-emerald-400' : 'text-red-400'}">
						{f.side}
					</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(f.price, 2)}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(f.qty, 6)}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(f.fee, 6)} {f.fee_asset}</td>
					<td class="py-1 pr-3">{f.liquidity}</td>
					<td class="py-1 pr-3">{f.mode}</td>
					<td class="py-1 font-mono text-xs text-slate-400">{f.client_order_id}</td>
				</tr>
			{:else}
				<tr><td colspan="9" class="py-3 text-center text-slate-500">No fills</td></tr>
			{/each}
		</tbody>
	</table>
</div>
