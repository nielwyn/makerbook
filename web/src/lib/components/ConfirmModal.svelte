<script lang="ts">
	import type { Snippet } from 'svelte';
	import { tick } from 'svelte';

	interface Props {
		open: boolean;
		title: string;
		acceptLabel?: string;
		cancelLabel?: string;
		danger?: boolean;
		busy?: boolean;
		error?: string | null;
		onaccept: () => void;
		oncancel: () => void;
		children?: Snippet;
	}

	let {
		open,
		title,
		acceptLabel = 'OK',
		cancelLabel = 'Cancel',
		danger = false,
		busy = false,
		error = null,
		onaccept,
		oncancel,
		children
	}: Props = $props();

	let dialog: HTMLDivElement | undefined = $state();
	let returnFocus: HTMLElement | null = null;
	const titleId = `modal-title-${Math.random().toString(36).slice(2)}`;

	const FOCUSABLE =
		'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

	function focusables(): HTMLElement[] {
		return dialog ? Array.from(dialog.querySelectorAll<HTMLElement>(FOCUSABLE)) : [];
	}

	$effect(() => {
		if (!open) return;
		returnFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
		void tick().then(() => {
			const first = focusables()[0];
			(first ?? dialog)?.focus();
		});
		return () => {
			returnFocus?.focus();
			returnFocus = null;
		};
	});

	function onkeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			e.preventDefault();
			if (!busy) oncancel();
			return;
		}
		if (e.key !== 'Tab') return;
		const els = focusables();
		const first = els[0];
		const last = els[els.length - 1];
		if (!first || !last) {
			e.preventDefault();
			return;
		}
		if (e.shiftKey && document.activeElement === first) {
			e.preventDefault();
			last.focus();
		} else if (!e.shiftKey && document.activeElement === last) {
			e.preventDefault();
			first.focus();
		}
	}

	function onsubmit(e: SubmitEvent) {
		e.preventDefault();
		if (!busy) onaccept();
	}
</script>

{#if open}
	<div class="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4">
		<div
			bind:this={dialog}
			role="dialog"
			aria-modal="true"
			aria-labelledby={titleId}
			tabindex="-1"
			{onkeydown}
			class="w-full max-w-md rounded-lg border border-slate-700 bg-slate-900 p-5 shadow-xl"
		>
			<form {onsubmit}>
				<h2 id={titleId} class="mb-3 text-lg font-semibold">{title}</h2>
				{#if children}
					<div class="mb-4 text-sm text-slate-300">{@render children()}</div>
				{/if}
				{#if error}
					<p class="mb-3 text-sm text-red-400" role="alert">{error}</p>
				{/if}
				<div class="flex justify-end gap-2">
					<button
						type="button"
						class="rounded border border-slate-600 px-3 py-1.5 text-sm hover:bg-slate-800"
						disabled={busy}
						onclick={oncancel}
					>
						{cancelLabel}
					</button>
					<button
						type="submit"
						class="rounded px-3 py-1.5 text-sm font-semibold text-white disabled:opacity-50 {danger
							? 'bg-red-600 hover:bg-red-500'
							: 'bg-sky-600 hover:bg-sky-500'}"
						disabled={busy}
					>
						{busy ? 'Working…' : acceptLabel}
					</button>
				</div>
			</form>
		</div>
	</div>
{/if}
