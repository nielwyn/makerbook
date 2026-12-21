<script lang="ts">
	import { fmtDecimal, fmtPct } from '$lib/format';
	import type { BacktestMetrics } from '$lib/types';

	interface Props {
		metrics: BacktestMetrics;
	}
	let { metrics }: Props = $props();

	const rows = $derived<[string, string][]>([
		['Starting balance', fmtDecimal(metrics.initial_equity, 2)],
		['Final balance', fmtDecimal(metrics.final_equity, 2)],
		['Strategy return', fmtPct(metrics.total_return_pct)],
		['Just holding the coin', fmtPct(metrics.buy_hold_return_pct)],
		['Worst drop from a peak', fmtPct(metrics.max_drawdown_pct)],
		['Return vs. risk (Sharpe)', fmtDecimal(metrics.sharpe_ratio, 2)],
		['Trades', String(metrics.num_trades)],
		['Winning trades', fmtPct(metrics.win_rate_pct)],
		['Fees paid', fmtDecimal(metrics.fees_paid, 2)],
		['Time holding the coin', fmtPct(metrics.exposure_pct)]
	]);
</script>

<table class="text-sm">
	<tbody>
		{#each rows as [label, value] (label)}
			<tr class="border-t border-slate-800">
				<th scope="row" class="py-1 pr-6 text-left font-normal text-slate-400">{label}</th>
				<td class="py-1 text-right font-mono">{value}</td>
			</tr>
		{/each}
	</tbody>
</table>
