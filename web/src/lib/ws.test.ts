import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { EXPIRES_KEY, TOKEN_KEY } from './api';
import type { WsMessage } from './types';
import { backoffMs, connectWs, parseFrame } from './ws';

class FakeWebSocket {
	static CONNECTING = 0;
	static OPEN = 1;
	static CLOSING = 2;
	static CLOSED = 3;
	static instances: FakeWebSocket[] = [];
	readyState = FakeWebSocket.CONNECTING;
	sent: string[] = [];
	onopen: (() => void) | null = null;
	onmessage: ((ev: { data: unknown }) => void) | null = null;
	onclose: (() => void) | null = null;
	onerror: (() => void) | null = null;
	constructor(public url: string) {
		FakeWebSocket.instances.push(this);
	}
	send(s: string) {
		this.sent.push(s);
	}
	close() {
		this.readyState = FakeWebSocket.CLOSED;
		this.onclose?.();
	}
	// test helpers
	serverOpen() {
		this.readyState = FakeWebSocket.OPEN;
		this.onopen?.();
	}
	serverDrop() {
		this.readyState = FakeWebSocket.CLOSED;
		this.onerror?.();
		this.onclose?.();
	}
	serverSend(data: unknown) {
		this.onmessage?.({ data });
	}
	sentFrames() {
		return this.sent.map((s) => JSON.parse(s));
	}
}

const latest = () => {
	const ws = FakeWebSocket.instances[FakeWebSocket.instances.length - 1];
	if (!ws) throw new Error('no socket');
	return ws;
};

beforeEach(() => {
	vi.useFakeTimers();
	FakeWebSocket.instances = [];
	const m = new Map<string, string>([
		[TOKEN_KEY, 'jwt/1'],
		[EXPIRES_KEY, String(Date.now() + 3_600_000)]
	]);
	vi.stubGlobal('localStorage', {
		getItem: (k: string) => m.get(k) ?? null,
		setItem: (k: string, v: string) => m.set(k, v),
		removeItem: (k: string) => m.delete(k)
	});
	vi.stubGlobal('location', { protocol: 'http:', host: 'localhost:5173' });
	vi.stubGlobal('WebSocket', FakeWebSocket);
});
afterEach(() => {
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe('backoffMs', () => {
	it('doubles from 500 ms up to 10 s', () => {
		expect([0, 1, 2, 3, 4, 5, 6, 20].map(backoffMs)).toEqual([
			500, 1000, 2000, 4000, 8000, 10000, 10000, 10000
		]);
	});
});

describe('parseFrame', () => {
	it('accepts known types only', () => {
		expect(parseFrame('{"type":"fill","data":{}}')).toEqual({ type: 'fill', data: {} });
		expect(parseFrame('{"type":"nope","data":{}}')).toBeNull();
		expect(parseFrame('{"type":"fill"}')).toBeNull();
		expect(parseFrame('not json')).toBeNull();
		expect(parseFrame(42)).toBeNull();
	});
});

describe('connectWs', () => {
	it('connects with the token in the URL and dispatches messages', () => {
		const got: WsMessage[] = [];
		const h = connectWs(
			(m) => got.push(m),
			() => {}
		);
		const ws = latest();
		expect(ws.url).toBe('ws://localhost:5173/api/ws?token=jwt%2F1');
		ws.serverOpen();
		ws.serverSend(JSON.stringify({ type: 'engine_status', data: { connected: true } }));
		ws.serverSend('garbage');
		ws.serverSend(JSON.stringify({ type: 'halted', data: { reason: 'x', canceled_orders: 2 } }));
		expect(got.map((m) => m.type)).toEqual(['engine_status', 'halted']);
		h.close();
	});

	it('reconnects with backoff 500 ×2 up to 10 s, resetting after a successful open', () => {
		const onReconnect = vi.fn();
		const h = connectWs(() => {}, onReconnect);
		expect(FakeWebSocket.instances).toHaveLength(1);
		latest().serverOpen();
		latest().serverDrop();

		const waits = [500, 1000, 2000, 4000, 8000, 10000, 10000];
		for (const w of waits) {
			const n = FakeWebSocket.instances.length;
			vi.advanceTimersByTime(w - 1);
			expect(FakeWebSocket.instances).toHaveLength(n);
			vi.advanceTimersByTime(1);
			expect(FakeWebSocket.instances).toHaveLength(n + 1);
			latest().serverDrop();
		}
		expect(onReconnect).not.toHaveBeenCalled();

		vi.advanceTimersByTime(10000);
		latest().serverOpen();
		expect(onReconnect).toHaveBeenCalledOnce();

		latest().serverDrop();
		const n = FakeWebSocket.instances.length;
		vi.advanceTimersByTime(500);
		expect(FakeWebSocket.instances).toHaveLength(n + 1);
		h.close();
	});

	it('subscribes, resubscribes on reconnect, and emits reconnected', () => {
		const onReconnect = vi.fn();
		const h = connectWs(() => {}, onReconnect);
		h.subscribeMarket('BTCUSDT', '1m'); // before open: queued
		latest().serverOpen();
		expect(onReconnect).not.toHaveBeenCalled();
		expect(latest().sentFrames()).toEqual([
			{ type: 'subscribe_market', data: { symbol: 'BTCUSDT', interval: '1m' } }
		]);
		h.subscribeMarket('ETHUSDT', '1h');
		h.subscribeMarket('ETHUSDT', '1h'); // duplicate ignored
		h.unsubscribeMarket('BTCUSDT', '1m');
		expect(latest().sentFrames()).toHaveLength(3);
		expect(latest().sentFrames()[2]).toEqual({
			type: 'unsubscribe_market',
			data: { symbol: 'BTCUSDT', interval: '1m' }
		});

		latest().serverDrop();
		vi.advanceTimersByTime(500);
		latest().serverOpen();
		expect(latest().sentFrames()).toEqual([
			{ type: 'subscribe_market', data: { symbol: 'ETHUSDT', interval: '1h' } }
		]);
		expect(onReconnect).toHaveBeenCalledOnce();
		h.close();
	});

	it('close stops reconnecting', () => {
		const h = connectWs(
			() => {},
			() => {}
		);
		latest().serverOpen();
		h.close();
		vi.advanceTimersByTime(60_000);
		expect(FakeWebSocket.instances).toHaveLength(1);
	});

	it('waits for a token before connecting', () => {
		vi.stubGlobal('localStorage', {
			getItem: () => null,
			setItem: () => {},
			removeItem: () => {}
		});
		const h = connectWs(
			() => {},
			() => {}
		);
		expect(FakeWebSocket.instances).toHaveLength(0);
		h.close();
	});
});
