<script lang="ts">
	import { fmtDecimal, fmtPct } from '$lib/format';
	import type { BacktestMetrics } from '$lib/types';

	interface Props {
		metrics: BacktestMetrics;
	}
	let { metrics }: Props = $props();

	const rows = $derived<[string, string][]>([
		['Initial equity', fmtDecimal(metrics.initial_equity, 2)],
		['Final equity', fmtDecimal(metrics.final_equity, 2)],
		['Total return', fmtPct(metrics.total_return_pct)],
		['Buy & hold return', fmtPct(metrics.buy_hold_return_pct)],
		['Max drawdown', fmtPct(metrics.max_drawdown_pct)],
		['Sharpe ratio', fmtDecimal(metrics.sharpe_ratio, 2)],
		['Trades', String(metrics.num_trades)],
		['Win rate', fmtPct(metrics.win_rate_pct)],
		['Fees paid', fmtDecimal(metrics.fees_paid, 4)],
		['Exposure', fmtPct(metrics.exposure_pct)]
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
