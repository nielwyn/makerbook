<script lang="ts">
	interface Props {
		hasMore: boolean;
		loading?: boolean;
		onmore: () => void;
	}
	let { hasMore, loading = false, onmore }: Props = $props();
</script>

{#if hasMore}
	<div class="mt-3 flex justify-center">
		<button
			type="button"
			class="rounded border border-slate-600 px-3 py-1 text-sm hover:bg-slate-800 disabled:opacity-50"
			disabled={loading}
			onclick={onmore}
		>
			{loading ? 'Loading…' : 'Load more'}
		</button>
	</div>
{/if}
