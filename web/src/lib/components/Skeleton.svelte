<script lang="ts">
	interface Props {
		/** Number of text-line bars. */
		lines?: number;
		/** Height of the whole block in px (replaces the line bars, e.g. for a chart). */
		height?: number;
		label?: string;
	}
	let { lines = 3, height, label = 'Loading' }: Props = $props();
</script>

<div role="status" aria-busy="true" aria-label={label} class="w-full">
	{#if height}
		<div class="skeleton w-full rounded" style="height: {height}px"></div>
	{:else}
		<div class="space-y-2">
			{#each Array.from({ length: lines }, (_, i) => i) as i (i)}
				<div class="skeleton h-4 rounded" style="width: {100 - ((i * 17) % 40)}%"></div>
			{/each}
		</div>
	{/if}
	<span class="sr-only">{label}…</span>
</div>
