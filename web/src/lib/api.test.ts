import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
	ApiError,
	EXPIRES_KEY,
	TOKEN_KEY,
	api,
	buildQuery,
	login,
	logout,
	setUnauthorizedHandler,
	token,
	onTokenChange
} from './api';

class MemStorage {
	m = new Map<string, string>();
	getItem(k: string) {
		return this.m.get(k) ?? null;
	}
	setItem(k: string, v: string) {
		this.m.set(k, v);
	}
	removeItem(k: string) {
		this.m.delete(k);
	}
	clear() {
		this.m.clear();
	}
}

type Call = { url: string; init: RequestInit };
let calls: Call[];
let store: MemStorage;

function respond(status: number, body?: unknown) {
	const fetchMock = vi.fn(async (url: string, init: RequestInit) => {
		calls.push({ url, init });
		return new Response(body === undefined ? null : JSON.stringify(body), {
			status,
			headers: { 'Content-Type': 'application/json' }
		});
	});
	vi.stubGlobal('fetch', fetchMock);
	return fetchMock;
}

const far = () => String(Date.now() + 3_600_000);

beforeEach(() => {
	calls = [];
	store = new MemStorage();
	vi.stubGlobal('localStorage', store);
	setUnauthorizedHandler(() => {});
});
afterEach(() => {
	vi.unstubAllGlobals();
});

describe('token storage', () => {
	it('login stores token and expiry; logout clears', async () => {
		respond(200, { token: 'jwt-1', expires_ms: 9999999999999 });
		await login('a@b.c', 'pw');
		expect(calls[0]?.url).toBe('/api/auth/login');
		expect(calls[0]?.init.method).toBe('POST');
		expect(JSON.parse(String(calls[0]?.init.body))).toEqual({ email: 'a@b.c', password: 'pw' });
		expect(new Headers(calls[0]?.init.headers).get('Authorization')).toBeNull();
		expect(store.getItem(TOKEN_KEY)).toBe('jwt-1');
		expect(token()).toBe('jwt-1');
		logout();
		expect(token()).toBeNull();
	});

	it('expired token is dropped', () => {
		store.setItem(TOKEN_KEY, 'old');
		store.setItem(EXPIRES_KEY, String(Date.now() - 1));
		expect(token()).toBeNull();
		expect(store.getItem(TOKEN_KEY)).toBeNull();
	});

	it('failed login does not trigger the unauthorized handler', async () => {
		const onUnauth = vi.fn();
		setUnauthorizedHandler(onUnauth);
		respond(401, { error: { code: 'unauthorized', message: 'invalid email or password' } });
		await expect(login('a@b.c', 'bad')).rejects.toMatchObject({
			status: 401,
			message: 'invalid email or password'
		});
		expect(onUnauth).not.toHaveBeenCalled();
	});
});

describe('requests', () => {
	beforeEach(() => {
		store.setItem(TOKEN_KEY, 'jwt-x');
		store.setItem(EXPIRES_KEY, far());
	});

	it('adds the bearer header', async () => {
		respond(200, { connected: true });
		await api.status();
		expect(calls[0]?.url).toBe('/api/status');
		expect(new Headers(calls[0]?.init.headers).get('Authorization')).toBe('Bearer jwt-x');
	});

	it('builds queries, skipping undefined', async () => {
		respond(200, { items: [], next_cursor: null });
		await api.orders({ strategy_id: 's1', status: 'filled', limit: 50, cursor: undefined });
		expect(calls[0]?.url).toBe('/api/orders?strategy_id=s1&status=filled&limit=50');
		await api.fills({});
		expect(calls[1]?.url).toBe('/api/fills');
		await api.backtests.list({ cursor: 'MTIzOmFiYw' });
		expect(calls[2]?.url).toBe('/api/backtests?cursor=MTIzOmFiYw');
		const p = await api.backtests.list({ limit: 2 });
		expect(p.next_cursor).toBeNull();
	});

	it('buildQuery encodes values', () => {
		expect(buildQuery({ a: 'x y', b: 1, c: undefined, d: null })).toBe('?a=x+y&b=1');
		expect(buildQuery(undefined)).toBe('');
	});

	it('unwraps items lists', async () => {
		respond(200, { items: [{ open_time_ms: 1 }] });
		const c = await api.candles({ symbol: 'BTCUSDT', interval: '1m', start_ms: 0, end_ms: 10 });
		expect(c).toEqual([{ open_time_ms: 1 }]);
		expect(calls[0]?.url).toBe('/api/candles?symbol=BTCUSDT&interval=1m&start_ms=0&end_ms=10');
	});

	it('sends JSON bodies', async () => {
		respond(200, { id: 's1' });
		await api.strategies.stop('s1', true);
		expect(calls[0]?.url).toBe('/api/strategies/s1/stop');
		expect(calls[0]?.init.method).toBe('POST');
		expect(new Headers(calls[0]?.init.headers).get('Content-Type')).toBe('application/json');
		expect(JSON.parse(String(calls[0]?.init.body))).toEqual({ cancel_open_orders: true });
		await api.halt('manual halt');
		expect(JSON.parse(String(calls[1]?.init.body))).toEqual({ reason: 'manual halt' });
	});

	it('handles 204', async () => {
		respond(204);
		await expect(api.strategies.remove('s1')).resolves.toBeUndefined();
		expect(calls[0]?.init.method).toBe('DELETE');
	});

	it('maps the C7 error body to ApiError', async () => {
		respond(409, { error: { code: 'conflict', message: 'strategy is running' } });
		const err = await api.strategies.start('s1').catch((e: unknown) => e);
		expect(err).toBeInstanceOf(ApiError);
		expect(err).toMatchObject({ status: 409, code: 'conflict', message: 'strategy is running' });
	});

	it('falls back to status-derived code for non-JSON bodies', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => new Response('oops', { status: 503, statusText: 'Service Unavailable' }))
		);
		await expect(api.status()).rejects.toMatchObject({ status: 503, code: 'engine_unavailable' });
	});

	it('network failure → ApiError status 0', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => {
				throw new TypeError('failed to fetch');
			})
		);
		await expect(api.status()).rejects.toMatchObject({ status: 0, code: 'network' });
	});

	it('401 clears the token and calls the handler', async () => {
		const onUnauth = vi.fn();
		setUnauthorizedHandler(onUnauth);
		respond(401, { error: { code: 'unauthorized', message: 'unauthorized' } });
		await expect(api.positions()).rejects.toMatchObject({ status: 401, code: 'unauthorized' });
		expect(token()).toBeNull();
		expect(onUnauth).toHaveBeenCalledOnce();
	});
	it('notifies token listeners on login, logout and 401', async () => {
		const seen: (string | null)[] = [];
		const off = onTokenChange(() => seen.push(token()));
		respond(200, { token: 'jwt-2', expires_ms: 9999999999999 });
		await login('a@b.c', 'pw');
		logout();
		logout(); // already cleared: no second notification
		respond(200, { token: 'jwt-3', expires_ms: 9999999999999 });
		await login('a@b.c', 'pw');
		respond(401, { error: { code: 'unauthorized', message: 'unauthorized' } });
		await expect(api.positions()).rejects.toMatchObject({ status: 401 });
		off();
		respond(200, { token: 'jwt-4', expires_ms: 9999999999999 });
		await login('a@b.c', 'pw');
		expect(seen).toEqual(['jwt-2', null, 'jwt-3', null]);
	});
});

describe('credentials', () => {
	beforeEach(() => {
		store.setItem(TOKEN_KEY, 'jwt-1');
		store.setItem(EXPIRES_KEY, far());
	});

	const cred = {
		id: 'c1',
		exchange: 'binance' as const,
		label: 'main',
		testnet: true as const,
		created_ms: 1
	};

	it('list unwraps items', async () => {
		respond(200, { items: [cred] });
		await expect(api.credentials.list()).resolves.toEqual([cred]);
		expect(calls[0]?.url).toBe('/api/credentials');
		expect(calls[0]?.init.method).toBe('GET');
		expect(new Headers(calls[0]?.init.headers).get('Authorization')).toBe('Bearer jwt-1');
	});

	it('create posts CredentialIn and returns Credential', async () => {
		respond(201, cred);
		const body = {
			exchange: 'binance' as const,
			label: 'main',
			api_key: 'FAKE'.repeat(5),
			api_secret: 'FAKE'.repeat(6)
		};
		await expect(api.credentials.create(body)).resolves.toEqual(cred);
		expect(calls[0]?.url).toBe('/api/credentials');
		expect(calls[0]?.init.method).toBe('POST');
		expect(new Headers(calls[0]?.init.headers).get('Content-Type')).toBe('application/json');
		expect(JSON.parse(String(calls[0]?.init.body))).toEqual(body);
	});

	it('create surfaces 409 conflict', async () => {
		respond(409, { error: { code: 'conflict', message: 'label exists' } });
		await expect(
			api.credentials.create({
				exchange: 'binance',
				label: 'main',
				api_key: 'FAKE'.repeat(5),
				api_secret: 'FAKE'.repeat(5)
			})
		).rejects.toMatchObject({ status: 409, code: 'conflict' });
	});

	it('remove sends DELETE with an encoded id and handles 204', async () => {
		respond(204);
		await expect(api.credentials.remove('a/b')).resolves.toBeUndefined();
		expect(calls[0]?.url).toBe('/api/credentials/a%2Fb');
		expect(calls[0]?.init.method).toBe('DELETE');
	});
});
