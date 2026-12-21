// The only place the UI talks HTTP to the Go API (C7).
import type {
	BacktestIn,
	BacktestRun,
	Candle,
	Credential,
	CredentialIn,
	EngineStatus,
	EquityPoint,
	Fill,
	HaltResult,
	Interval,
	LabSummary,
	Order,
	OrderStatus,
	Page,
	Position,
	Strategy,
	StrategyIn
} from './types';

export const TOKEN_KEY = 'makerbook_token';
export const EXPIRES_KEY = 'makerbook_token_expires_ms';
const BASE = '/api';

/** A C7 error response (`{"error":{"code","message"}}`) or a network failure (status 0). */
export class ApiError extends Error {
	status: number;
	code: string;
	constructor(status: number, code: string, message: string) {
		super(message);
		this.name = 'ApiError';
		this.status = status;
		this.code = code;
	}
}

function storage(): Storage | null {
	try {
		return globalThis.localStorage ?? null;
	} catch {
		return null;
	}
}

let unauthorizedHandler: () => void = () => {};

const tokenListeners = new Set<() => void>();

/** Calls fn whenever the stored token is set or cleared (login, logout, 401, expiry). Returns an unsubscribe. */
export function onTokenChange(fn: () => void): () => void {
	tokenListeners.add(fn);
	return () => tokenListeners.delete(fn);
}

function notifyTokenChange(): void {
	for (const fn of tokenListeners) fn();
}

/** Called after any 401 (token already cleared). The root layout points this at goto('/login'). */
export function setUnauthorizedHandler(fn: () => void): void {
	unauthorizedHandler = fn;
}

/** The stored JWT, or null when absent or expired. */
export function token(): string | null {
	const s = storage();
	if (!s) return null;
	const t = s.getItem(TOKEN_KEY);
	if (!t) return null;
	const exp = s.getItem(EXPIRES_KEY);
	if (exp !== null && /^\d+$/.test(exp) && parseInt(exp, 10) <= Date.now()) {
		clearToken();
		return null;
	}
	return t;
}

function clearToken(): void {
	const s = storage();
	const had = s?.getItem(TOKEN_KEY) != null;
	s?.removeItem(TOKEN_KEY);
	s?.removeItem(EXPIRES_KEY);
	if (had) notifyTokenChange();
}

/** Drops the stored token. */
export function logout(): void {
	clearToken();
}

type Query = Record<string, string | number | boolean | undefined | null>;

/** Builds "?a=1&b=x" from the defined entries (empty string when none). */
export function buildQuery(q: Query | undefined): string {
	if (!q) return '';
	const p = new URLSearchParams();
	for (const [k, v] of Object.entries(q)) {
		if (v === undefined || v === null || v === '') continue;
		p.append(k, String(v));
	}
	const s = p.toString();
	return s ? '?' + s : '';
}

const CODE_BY_STATUS: Record<number, string> = {
	400: 'bad_request',
	401: 'unauthorized',
	403: 'forbidden',
	404: 'not_found',
	409: 'conflict',
	503: 'engine_unavailable',
	500: 'internal'
};

async function toApiError(res: Response): Promise<ApiError> {
	let code = CODE_BY_STATUS[res.status] ?? 'internal';
	let message = res.statusText || `HTTP ${res.status}`;
	try {
		const body: unknown = await res.json();
		if (body && typeof body === 'object' && 'error' in body) {
			const e = (body as { error: { code?: unknown; message?: unknown } }).error;
			if (e && typeof e.code === 'string') code = e.code;
			if (e && typeof e.message === 'string') message = e.message;
		}
	} catch {
		// non-JSON body: keep the status-derived values
	}
	return new ApiError(res.status, code, message);
}

interface RequestOpts {
	body?: unknown;
	query?: Query;
	auth?: boolean;
}

async function request<T>(method: string, path: string, opts: RequestOpts = {}): Promise<T> {
	const headers: Record<string, string> = { Accept: 'application/json' };
	const useAuth = opts.auth ?? true;
	if (useAuth) {
		const t = token();
		if (t) headers.Authorization = `Bearer ${t}`;
	}
	let body: string | undefined;
	if (opts.body !== undefined) {
		headers['Content-Type'] = 'application/json';
		body = JSON.stringify(opts.body);
	}
	let res: Response;
	try {
		res = await fetch(BASE + path + buildQuery(opts.query), { method, headers, body });
	} catch (e) {
		throw new ApiError(0, 'network', e instanceof Error ? e.message : 'network error');
	}
	if (!res.ok) {
		const err = await toApiError(res);
		if (res.status === 401) {
			clearToken();
			if (useAuth) unauthorizedHandler();
		}
		throw err;
	}
	if (res.status === 204) return undefined as T;
	return (await res.json()) as T;
}

/** POST /api/auth/login; stores the token and its expiry. */
export async function login(email: string, password: string): Promise<void> {
	const out = await request<{ token: string; expires_ms: number }>('POST', '/auth/login', {
		body: { email, password },
		auth: false
	});
	const s = storage();
	s?.setItem(TOKEN_KEY, out.token);
	s?.setItem(EXPIRES_KEY, String(out.expires_ms));
	notifyTokenChange();
}

const items = <T>(p: Promise<{ items: T[] }>): Promise<T[]> => p.then((r) => r.items);
const enc = encodeURIComponent;

export const api = {
	health: () =>
		request<{
			status: string;
			engine: EngineStatus;
			venue?: 'testnet' | 'mainnet';
			mainnet_cap_quote?: string;
		}>('GET', '/health', { auth: false }),
	status: () => request<EngineStatus>('GET', '/status'),
	strategies: {
		list: () => items(request<{ items: Strategy[] }>('GET', '/strategies')),
		get: (id: string) => request<Strategy>('GET', `/strategies/${enc(id)}`),
		create: (s: StrategyIn) => request<Strategy>('POST', '/strategies', { body: s }),
		update: (id: string, s: StrategyIn) =>
			request<Strategy>('PUT', `/strategies/${enc(id)}`, { body: s }),
		remove: (id: string) => request<void>('DELETE', `/strategies/${enc(id)}`),
		start: (id: string) => request<Strategy>('POST', `/strategies/${enc(id)}/start`),
		stop: (id: string, cancelOpenOrders: boolean) =>
			request<Strategy>('POST', `/strategies/${enc(id)}/stop`, {
				body: { cancel_open_orders: cancelOpenOrders }
			})
	},
	orders: (q: { strategy_id?: string; status?: OrderStatus; limit?: number; cursor?: string }) =>
		request<Page<Order>>('GET', '/orders', { query: q }),
	fills: (q: { strategy_id?: string; limit?: number; cursor?: string }) =>
		request<Page<Fill>>('GET', '/fills', { query: q }),
	positions: () => items(request<{ items: Position[] }>('GET', '/positions')),
	candles: (q: { symbol: string; interval: Interval; start_ms: number; end_ms: number }) =>
		items(request<{ items: Candle[] }>('GET', '/candles', { query: q })),
	backtests: {
		list: (q?: { limit?: number; cursor?: string }) =>
			request<Page<BacktestRun>>('GET', '/backtests', { query: q }),
		get: (id: string) => request<BacktestRun>('GET', `/backtests/${enc(id)}`),
		create: (b: BacktestIn) => request<BacktestRun>('POST', '/backtests', { body: b }),
		equity: (id: string) =>
			items(request<{ items: EquityPoint[] }>('GET', `/backtests/${enc(id)}/equity`)),
		fills: (id: string) => items(request<{ items: Fill[] }>('GET', `/backtests/${enc(id)}/fills`)),
		cancel: (id: string) => request<BacktestRun>('POST', `/backtests/${enc(id)}/cancel`)
	},
	credentials: {
		list: () => items(request<{ items: Credential[] }>('GET', '/credentials')),
		create: (c: CredentialIn) => request<Credential>('POST', '/credentials', { body: c }),
		remove: (id: string) => request<void>('DELETE', `/credentials/${enc(id)}`)
	},
	lab: {
		summary: () => request<LabSummary>('GET', '/lab/summary')
	},
	halt: (reason: string) => request<HaltResult>('POST', '/halt', { body: { reason } }),
	resume: (reason: string) => request<EngineStatus>('POST', '/resume', { body: { reason } })
};
