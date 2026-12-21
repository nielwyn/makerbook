<script lang="ts">
	import type { HealthItem, Level } from '$lib/lab';

	interface Props {
		items: HealthItem[];
	}
	let { items }: Props = $props();

	const TONE: Record<Level, string> = {
		ok: 'border-emerald-800 text-emerald-300',
		warn: 'border-amber-700 text-amber-300',
		bad: 'border-red-700 bg-red-950 text-red-300',
		info: 'border-slate-700 text-slate-300'
	};
	const ICON: Record<Level, string> = { ok: '✓', warn: '!', bad: '✕', info: '·' };
</script>

<ul class="flex flex-wrap gap-2 text-xs" aria-label="System health">
	{#each items as h (h.label)}
		<li class="rounded border px-2 py-1 {TONE[h.level]}" title={h.title}>
			<span aria-hidden="true">{ICON[h.level]}</span>
			<span class="text-slate-400">{h.label}:</span>
			<span class="font-medium">{h.value}</span>
		</li>
	{/each}
</ul>
