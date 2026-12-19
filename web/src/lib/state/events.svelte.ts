// Live WS events: one connection for the whole app, fanned out to page handlers.
// The Map/Set registries below are plain bookkeeping, deliberately not reactive.
/* eslint-disable svelte/prefer-svelte-reactivity */
import type { Interval, WsMessage, WsMessageType } from '$lib/types';
import { connectWs, type WsHandle } from '$lib/ws';
import { refreshEngineStatus, setEngineStatus, setHalted } from './engine.svelte';

type Handler<T extends WsMessageType> = (data: Extract<WsMessage, { type: T }>['data']) => void;

const MARKET_TYPES: ReadonlySet<WsMessageType> = new Set(['top_of_book', 'trade', 'candle']);
const RECENT_MAX = 50;

/** Recent engine events (market data excluded), newest first. */
export const live = $state<{ connected: boolean; recent: WsMessage[] }>({
	connected: false,
	recent: []
});

let handle: WsHandle | null = null;
const handlers = new Map<WsMessageType, Set<(d: unknown) => void>>();
const reconnectHandlers = new Set<() => void>();
const marketRefs = new Map<string, number>();

function dispatch(m: WsMessage): void {
	live.connected = true;
	switch (m.type) {
		case 'engine_status':
			setEngineStatus(m.data);
			break;
		case 'halted':
			setHalted(true);
			break;
		case 'resumed':
			setHalted(false);
			break;
	}
	if (!MARKET_TYPES.has(m.type) && m.type !== 'engine_status') {
		live.recent = [m, ...live.recent].slice(0, RECENT_MAX);
	}
	for (const h of handlers.get(m.type) ?? []) h(m.data);
}

/** Opens the app-wide connection (idempotent). */
export function startLive(): void {
	if (handle) return;
	handle = connectWs(dispatch, () => {
		void refreshEngineStatus();
		for (const h of reconnectHandlers) h();
	});
	for (const k of marketRefs.keys()) {
		const [symbol, interval] = k.split('|') as [string, Interval];
		handle.subscribeMarket(symbol, interval);
	}
}

/** Closes the connection (logout / 401). Handlers stay registered. */
export function stopLive(): void {
	handle?.close();
	handle = null;
	live.connected = false;
	live.recent = [];
}

/** Registers a handler for one frame type; returns the unregister function. */
export function onWs<T extends WsMessageType>(type: T, h: Handler<T>): () => void {
	let set = handlers.get(type);
	if (!set) {
		set = new Set();
		handlers.set(type, set);
	}
	const fn = h as (d: unknown) => void;
	set.add(fn);
	return () => set.delete(fn);
}

/** Called after each WS reconnect so pages can refetch REST state. */
export function onReconnected(h: () => void): () => void {
	reconnectHandlers.add(h);
	return () => reconnectHandlers.delete(h);
}

/** Ref-counted market subscription; returns the release function. */
export function subscribeMarket(symbol: string, interval: Interval): () => void {
	const k = `${symbol}|${interval}`;
	const n = marketRefs.get(k) ?? 0;
	marketRefs.set(k, n + 1);
	if (n === 0) handle?.subscribeMarket(symbol, interval);
	let released = false;
	return () => {
		if (released) return;
		released = true;
		const left = (marketRefs.get(k) ?? 1) - 1;
		if (left <= 0) {
			marketRefs.delete(k);
			handle?.unsubscribeMarket(symbol, interval);
		} else {
			marketRefs.set(k, left);
		}
	};
}
