<script lang="ts">
	import { resolve } from '$app/paths';
	import { fmtDecimal, fmtTime, signDecimal } from '$lib/format';
	import type { Position } from '$lib/types';

	interface Props {
		positions: Position[];
		strategyNames?: Record<string, string>;
	}
	let { positions, strategyNames = {} }: Props = $props();
</script>

<div class="overflow-x-auto">
	<table class="w-full text-sm">
		<thead class="text-left text-xs text-slate-400 uppercase">
			<tr>
				<th class="py-1 pr-3">Strategy</th>
				<th class="py-1 pr-3">Symbol</th>
				<th class="py-1 pr-3 text-right">Qty</th>
				<th class="py-1 pr-3 text-right">Avg entry</th>
				<th class="py-1 pr-3 text-right">Realized P&amp;L</th>
				<th class="py-1 pr-3 text-right">Fees</th>
				<th class="py-1">Updated</th>
			</tr>
		</thead>
		<tbody>
			{#each positions as p (p.strategy_id + p.symbol)}
				<tr class="border-t border-slate-800">
					<td class="py-1 pr-3">
						<a
							class="text-sky-400 hover:underline"
							href={resolve('/strategies/[id]', { id: p.strategy_id })}
						>
							{strategyNames[p.strategy_id] ?? p.strategy_id.slice(0, 8)}
						</a>
					</td>
					<td class="py-1 pr-3">{p.symbol}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(p.qty, 6)}</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(p.avg_entry_price, 2)}</td>
					<td
						class="py-1 pr-3 text-right font-mono {signDecimal(p.realized_pnl) < 0
							? 'text-red-400'
							: signDecimal(p.realized_pnl) > 0
								? 'text-emerald-400'
								: ''}"
					>
						{fmtDecimal(p.realized_pnl, 2)}
					</td>
					<td class="py-1 pr-3 text-right font-mono">{fmtDecimal(p.fees_paid_quote, 4)}</td>
					<td class="py-1 text-xs text-slate-400">{fmtTime(p.updated_ms)}</td>
				</tr>
			{:else}
				<tr><td colspan="7" class="py-3 text-center text-slate-500">No positions</td></tr>
			{/each}
		</tbody>
	</table>
</div>
