<script lang="ts">
	import { resolve } from '$app/paths';
	import { goto } from '$app/navigation';
	import { ApiError, login } from '$lib/api';

	let email = $state('');
	let password = $state('');
	let error = $state<string | null>(null);
	let busy = $state(false);

	async function onsubmit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = null;
		try {
			await login(email.trim(), password);
			await goto(resolve('/dashboard'));
		} catch (err) {
			error =
				err instanceof ApiError
					? err.status === 0
						? 'Cannot reach the API'
						: err.message
					: 'Login failed';
		} finally {
			busy = false;
		}
	}
</script>

<div class="mx-auto mt-16 max-w-sm rounded-lg border border-slate-800 bg-slate-900 p-6">
	<h1 class="mb-4 text-xl font-semibold">Log in</h1>
	<form class="space-y-4" {onsubmit}>
		<div>
			<label for="email" class="block text-sm text-slate-400">Email</label>
			<input
				id="email"
				type="email"
				autocomplete="username"
				required
				class="mt-1 w-full rounded border border-slate-600 bg-slate-800 px-2 py-1.5"
				bind:value={email}
			/>
		</div>
		<div>
			<label for="password" class="block text-sm text-slate-400">Password</label>
			<input
				id="password"
				type="password"
				autocomplete="current-password"
				required
				class="mt-1 w-full rounded border border-slate-600 bg-slate-800 px-2 py-1.5"
				bind:value={password}
			/>
		</div>
		{#if error}
			<p class="text-sm text-red-400" role="alert">{error}</p>
		{/if}
		<button
			type="submit"
			class="w-full rounded bg-sky-600 py-2 font-semibold text-white hover:bg-sky-500 disabled:opacity-50"
			disabled={busy}
		>
			{busy ? 'Logging in…' : 'Log in'}
		</button>
	</form>
</div>
