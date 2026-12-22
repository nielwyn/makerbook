<script lang="ts">
	import { resolve } from '$app/paths';
	import '../app.css';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { logout, setUnauthorizedHandler, token } from '$lib/api';
	import KillSwitch from '$lib/components/KillSwitch.svelte';
	import { engine, refreshEngineStatus, resetEngineStatus } from '$lib/state/engine.svelte';
	import { startLive, stopLive } from '$lib/state/events.svelte';
	import { refreshVenue, venue } from '$lib/state/venue.svelte';
	import { MAINNET_BANNER, capText } from '$lib/venue';

	let { children } = $props();

	const NAV = [
		{ href: '/dashboard' as const, label: 'Dashboard' },
		{ href: '/strategies' as const, label: 'Strategies' },
		{ href: '/lab' as const, label: 'Lab' },
		{ href: '/orders' as const, label: 'Orders' },
		{ href: '/backtests' as const, label: 'Backtests' },
		{ href: '/settings' as const, label: 'Settings' }
	];

	const path = $derived(page.url.pathname);
	const isLogin = $derived(path === '/login');
	let authed = $state(false);

	function signOut(toLogin: boolean) {
		stopLive();
		resetEngineStatus();
		authed = false;
		if (toLogin) void goto(resolve('/login'));
	}

	setUnauthorizedHandler(() => signOut(true));

	$effect(() => {
		if (isLogin) {
			authed = false;
			return;
		}
		if (!token()) {
			signOut(true);
			return;
		}
		if (!authed) {
			authed = true;
			startLive();
			void refreshEngineStatus();
		}
	});

	function onLogout() {
		logout();
		signOut(true);
	}

	const status = $derived(engine.status);
	const mainnet = $derived(venue.value === 'mainnet');

	$effect(() => {
		void refreshVenue();
	});
</script>

{#if mainnet}
	<div
		class="sticky top-0 z-50 bg-red-700 px-4 py-1.5 text-center text-sm font-bold tracking-wide text-white"
		role="alert"
		data-testid="mainnet-banner"
	>
		{MAINNET_BANNER} — Binance spot mainnet, trend_vol on BTCUSDT only, {capText(venue.cap, 'max')}
	</div>
{/if}

<div class="min-h-screen {status?.halted ? 'pt-10' : ''}">
	<header class="border-b border-slate-800 bg-slate-900">
		<div class="mx-auto flex max-w-7xl flex-wrap items-center gap-4 px-4 py-2">
			<a
				href={resolve(authed ? '/dashboard' : '/login')}
				class="font-bold tracking-tight text-sky-400"
			>
				makerbook
			</a>
			{#if authed}
				<nav class="flex max-w-full flex-wrap gap-1 text-sm" aria-label="Main">
					{#each NAV as item (item.href)}
						<a
							href={resolve(item.href)}
							class="rounded px-2 py-1 hover:bg-slate-800 {path.startsWith(item.href)
								? 'bg-slate-800 text-white'
								: 'text-slate-400'}"
							aria-current={path.startsWith(item.href) ? 'page' : undefined}
						>
							{item.label}
						</a>
					{/each}
				</nav>
			{/if}
			<div class="ml-auto flex items-center gap-3">
				{#if authed}
					<span class="text-xs {status?.connected ? 'text-emerald-400' : 'text-amber-400'}">
						engine {status ? (status.connected ? 'connected' : 'disconnected') : '…'}
					</span>
				{/if}
				<KillSwitch />
				{#if authed}
					<button
						type="button"
						class="rounded border border-slate-700 px-2 py-1 text-xs text-slate-300 hover:bg-slate-800"
						onclick={onLogout}
					>
						Log out
					</button>
				{/if}
			</div>
		</div>
	</header>
	<main class="mx-auto max-w-7xl px-4 py-6">
		{#if isLogin || authed}
			{@render children()}
		{/if}
	</main>
	<footer class="mx-auto max-w-7xl px-4 pb-4 text-xs text-slate-500">
		Charts by <a
			class="underline hover:text-slate-300"
			href="https://www.tradingview.com/"
			target="_blank"
			rel="noopener noreferrer"
		>
			TradingView
		</a>
	</footer>
</div>
