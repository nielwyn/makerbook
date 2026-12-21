<script lang="ts">
	interface Props {
		cols: number;
		rows?: number;
	}
	let { cols, rows = 4 }: Props = $props();
</script>

{#each Array.from({ length: rows }, (_, i) => i) as r (r)}
	<tr class="border-t border-slate-800" aria-hidden="true">
		{#each Array.from({ length: cols }, (_, i) => i) as c (c)}
			<td class="py-2 pr-3"><div class="skeleton h-4 rounded"></div></td>
		{/each}
	</tr>
{/each}
