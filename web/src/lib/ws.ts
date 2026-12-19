// WebSocket client for GET /api/ws (C7): reconnects with backoff, resubscribes markets.
import { token } from './api';
import { WS_MESSAGE_TYPES, type Interval, type WsClientMessage, type WsMessage } from './types';

export const BACKOFF_INITIAL_MS = 500;
export const BACKOFF_MAX_MS = 10_000;

/** Backoff after `attempt` consecutive failures (0-based): 500, 1000, 2000 … capped at 10 s. */
export function backoffMs(attempt: number): number {
	let d = BACKOFF_INITIAL_MS;
	for (let i = 0; i < attempt && d < BACKOFF_MAX_MS; i++) d *= 2;
	return Math.min(d, BACKOFF_MAX_MS);
}

const KNOWN_TYPES: ReadonlySet<string> = new Set(WS_MESSAGE_TYPES);

/** Parses one server frame; null when it is not a known `{type,data}` message. */
export function parseFrame(raw: unknown): WsMessage | null {
	if (typeof raw !== 'string') return null;
	try {
		const m: unknown = JSON.parse(raw);
		if (
			m &&
			typeof m === 'object' &&
			'type' in m &&
			typeof m.type === 'string' &&
			KNOWN_TYPES.has(m.type) &&
			'data' in m
		) {
			return m as WsMessage;
		}
	} catch {
		// ignore malformed frames
	}
	return null;
}

function wsUrl(t: string): string {
	const loc = globalThis.location;
	const proto = loc?.protocol === 'https:' ? 'wss:' : 'ws:';
	return `${proto}//${loc?.host ?? '127.0.0.1'}/api/ws?token=${encodeURIComponent(t)}`;
}

export interface WsHandle {
	subscribeMarket(symbol: string, interval: Interval): void;
	unsubscribeMarket(symbol: string, interval: Interval): void;
	close(): void;
}

/**
 * Connects to /api/ws. `onMessage` gets every known frame; `onReconnect` fires after each
 * successful re-connection (not the first one) once market subscriptions were re-sent, so pages
 * can refetch REST state they may have missed.
 */
export function connectWs(onMessage: (m: WsMessage) => void, onReconnect: () => void): WsHandle {
	const subs = new Map<string, { symbol: string; interval: Interval }>();
	let sock: WebSocket | null = null;
	let timer: ReturnType<typeof setTimeout> | null = null;
	let attempt = 0;
	let everOpened = false;
	let closed = false;

	const send = (m: WsClientMessage) => {
		if (sock && sock.readyState === WebSocket.OPEN) sock.send(JSON.stringify(m));
	};

	const schedule = () => {
		if (closed || timer !== null) return;
		const d = backoffMs(attempt);
		attempt++;
		timer = setTimeout(() => {
			timer = null;
			open();
		}, d);
	};

	function open() {
		if (closed) return;
		const t = token();
		if (!t) {
			schedule();
			return;
		}
		let s: WebSocket;
		try {
			s = new WebSocket(wsUrl(t));
		} catch {
			schedule();
			return;
		}
		sock = s;
		s.onopen = () => {
			attempt = 0;
			for (const m of subs.values()) send({ type: 'subscribe_market', data: m });
			if (everOpened) onReconnect();
			everOpened = true;
		};
		s.onmessage = (ev: MessageEvent) => {
			const m = parseFrame(ev.data);
			if (m) onMessage(m);
		};
		s.onclose = () => {
			if (sock === s) sock = null;
			schedule();
		};
		s.onerror = () => {
			// onclose follows and schedules the reconnect
		};
	}

	open();

	return {
		subscribeMarket(symbol, interval) {
			const k = `${symbol}|${interval}`;
			if (subs.has(k)) return;
			subs.set(k, { symbol, interval });
			send({ type: 'subscribe_market', data: { symbol, interval } });
		},
		unsubscribeMarket(symbol, interval) {
			const k = `${symbol}|${interval}`;
			if (!subs.delete(k)) return;
			send({ type: 'unsubscribe_market', data: { symbol, interval } });
		},
		close() {
			closed = true;
			if (timer !== null) clearTimeout(timer);
			timer = null;
			const s = sock;
			sock = null;
			if (s) {
				s.onclose = null;
				s.close();
			}
		}
	};
}
