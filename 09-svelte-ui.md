# Step 09 — SvelteKit UI

## Goal
Package makerbook-web in web/: SPA for login, dashboard (engine status, positions, live chart, recent fills), strategies (CRUD, start/stop), backtests (create, progress, results), orders; kill switch on every page. Talks only to the C7 API.

## Depends on
- Step 08b merged: `cd api && go build ./...`
- contracts/C1-vocab.md, C7-http-ws.md; C2-domain.md for DTO field names (Order, Fill, Position, Candle, TopOfBook, Trade, Signal, RiskLimits, DcaParams, EmaCrossRsiParams, BacktestMetrics, EquityPoint)
- Node ≥22, npm.

## Context
- SPA: @sveltejs/adapter-static with fallback "index.html"; `export const ssr = false; export const prerender = false;` in src/routes/+layout.ts. Vite dev server proxies /api (incl. ws: true) → http://127.0.0.1:8080.
- Auth: POST /api/auth/login → token in localStorage "makerbook_token" + expires_ms; api.ts adds Bearer header; 401 anywhere → clear token, goto /login. Root layout guards every route except /login.
- Money: strings everywhere (01 §2, §7). Display via lib/format.ts string ops only (no Number()). Exception: chart series values use Number() (chart pixel maths, comment it).
- WS: lib/ws.ts connects /api/ws?token=…; reconnect backoff 500 ms ×2 max 10 s; on (re)connect resubscribe markets and emit "reconnected" so pages refetch REST state. Messages dispatched by C7 type.
- Stores: Svelte 5 runes in .svelte.ts modules (lib/state/*.svelte.ts): engineStatus, live events; no svelte/store.
- Kill switch (lib/components/KillSwitch.svelte in +layout.svelte): always visible; red "HALT" → in-page confirm modal (not window.confirm) with reason input (default "manual halt") → POST /api/halt → shows counts. While engine_status.halted: banner "Trading halted" + "Resume" (confirm modal, POST /api/resume). Disabled with tooltip when engine disconnected.
- Notes from 08b: halt/stop responses return before the persisted strategy state catches up (stopping → stopped ~0.1 s later via events); pages must update strategy rows from WS strategy_status frames, not only from the halt/stop response. Decimal inputs must be sent as JSON strings (numbers → 400). limit > 500 is clamped; invalid ids → 400.
- Pages:
  - /login: email, password, error message.
  - /dashboard: EngineStatus card (connected, halted, live_enabled, version); positions table (symbol, qty, avg entry, realized P&L, fees); symbol/interval picker (default BTCUSDT 1m) → candle chart (GET /api/candles last 500 + live `candle` frames) and top-of-book line; recent fills (GET /api/fills limit 20 + live).
  - /strategies: table (name, kind, symbol, interval, mode, state, actions start/stop/edit/delete per C7 rules; disabled actions when not allowed); "New" form: kind selector renders params fields for DcaParams / EmaCrossRsiParams (C2 field names, string inputs for decimals), RiskLimits fields, initial_quote_balance, mode (paper default; live option shows a warning and is disabled unless engine_status.live_enabled). Client-side validation mirrors C2 validate() rules; server 400 message shown verbatim.
  - /strategies/[id]: details, position, orders + fills for that strategy (paginated), live updates.
  - /orders: filters (strategy, status), paginated with next_before_ms ("Load more").
  - /backtests: list + "New" form (BacktestIn; dates → start_ms/end_ms UTC); progress bar from backtest_progress frames; finished rows link to detail.
  - /backtests/[id]: metrics table (C2 BacktestMetrics), equity chart (/equity), fills table (/fills), cancel button while queued/running.
- Accessibility: labels on inputs, buttons have text, modal traps focus and closes on Escape.

## Files
- web/package.json — new — name makerbook-web, "type":"module", engines node ≥22, scripts: dev, build, preview, check (svelte-kit sync && svelte-check --tsconfig ./tsconfig.json --fail-on-warnings), lint (prettier --check . && eslint .), format, test (vitest run)
- web/package-lock.json — new
- web/{svelte.config.(ts|js — .js only if SvelteKit cannot load .ts; verify), vite.config.ts, tsconfig.json, eslint.config.ts, .prettierrc, .prettierignore, .gitignore} — new (TypeScript only, 01 §7)
- web/src/{app.html, app.css, app.d.ts} — new (app.css: `@import "tailwindcss";`)
- web/src/lib/{api.ts, ws.ts, format.ts, types.ts, validate.ts} — new
- web/src/lib/state/{engine.svelte.ts, events.svelte.ts} — new
- web/src/lib/components/{KillSwitch,ConfirmModal,CandleChart,EquityChart,PositionsTable,OrdersTable,FillsTable,StrategyForm,BacktestForm,MetricsTable,Pagination}.svelte — new
- web/src/routes/{+layout.svelte,+layout.ts,+page.ts (redirect /dashboard)} and login/, dashboard/, strategies/, strategies/[id]/, orders/, backtests/, backtests/[id]/ (+page.svelte each) — new
- web/src/lib/*.test.ts — new
Deps (latest compatible majors): dev — @sveltejs/kit 2, @sveltejs/adapter-static 3, @sveltejs/vite-plugin-svelte, svelte 5, vite, typescript 5, svelte-check, tailwindcss 4, @tailwindcss/vite, vitest, eslint 9, eslint-plugin-svelte, typescript-eslint, globals, prettier 3, prettier-plugin-svelte. runtime — lightweight-charts 5. Nothing else.

## Interfaces
```ts
// types.ts — mirror C7/C2 exactly (decimals: string; times: number ms; enums: C1 string unions)
export type Decimal = string;
export type Side = 'buy' | 'sell'; export type Mode = 'backtest' | 'paper' | 'live'; /* … every C1 enum */
export interface Order { client_order_id: string; exchange_order_id: string | null; strategy_id: string | null; symbol: string; side: Side; order_type: OrderType; time_in_force: TimeInForce; price: Decimal | null; qty: Decimal; filled_qty: Decimal; avg_fill_price: Decimal | null; status: OrderStatus; mode: Mode; reject_reason: string | null; created_ms: number; updated_ms: number }
// + Fill, Position, Candle, TopOfBook, Trade, Signal, RiskLimits, DcaParams, EmaCrossRsiParams, BacktestMetrics, EquityPoint,
//   Strategy, StrategyIn, BacktestRun, BacktestIn, EngineStatus, Page<T> { items: T[]; next_before_ms: number | null }, WsMessage (discriminated union on `type`)

// api.ts
export class ApiError extends Error { status: number; code: string }
export function login(email: string, password: string): Promise<void>;
export function logout(): void; export function token(): string | null;
export const api: {
  health(): Promise<{ status: string; engine: EngineStatus }>; status(): Promise<EngineStatus>;
  strategies: { list(): Promise<Strategy[]>; get(id: string): Promise<Strategy>; create(s: StrategyIn): Promise<Strategy>; update(id: string, s: StrategyIn): Promise<Strategy>; remove(id: string): Promise<void>; start(id: string): Promise<Strategy>; stop(id: string, cancelOpenOrders: boolean): Promise<Strategy> };
  orders(q: { strategy_id?: string; status?: OrderStatus; limit?: number; before_ms?: number }): Promise<Page<Order>>;
  fills(q: { strategy_id?: string; limit?: number; before_ms?: number }): Promise<Page<Fill>>;
  positions(): Promise<Position[]>;
  candles(q: { symbol: string; interval: Interval; start_ms: number; end_ms: number }): Promise<Candle[]>;
  backtests: { list(q?: { limit?: number; before_ms?: number }): Promise<Page<BacktestRun>>; get(id: string): Promise<BacktestRun>; create(b: BacktestIn): Promise<BacktestRun>; equity(id: string): Promise<EquityPoint[]>; fills(id: string): Promise<Fill[]>; cancel(id: string): Promise<BacktestRun> };
  halt(reason: string): Promise<{ canceled_orders: number; stopped_strategies: number }>; resume(reason: string): Promise<EngineStatus>;
};
// ws.ts
export function connectWs(onMessage: (m: WsMessage) => void, onReconnect: () => void): { subscribeMarket(symbol: string, interval: Interval): void; unsubscribeMarket(symbol: string, interval: Interval): void; close(): void };
// format.ts — string-only decimal formatting
export function fmtDecimal(s: Decimal, dp: number): string;  // round half away from zero on the string; "-0" → "0"; thousands separators
export function fmtPct(s: Decimal, dp?: number): string; export function fmtTime(ms: number): string; // UTC "YYYY-MM-DD HH:mm:ss"
export function cmpDecimal(a: Decimal, b: Decimal): -1 | 0 | 1; // for sorting, string-based
// validate.ts — mirrors C2 validate() for DcaParams, EmaCrossRsiParams, RiskLimits; returns field → message map
```

## Tasks
1. Scaffold config files + package.json by hand (no interactive generators); `npm install`; `npm run check` on an empty layout.
2. types.ts, format.ts (+ tests: rounding, negatives, padding, separators, cmpDecimal), validate.ts (+ tests per rule).
3. api.ts (+ tests with mocked fetch: bearer header, query building, ApiError from C7 error body, 401 → token cleared).
4. ws.ts (+ tests with a fake WebSocket: reconnect backoff sequence, resubscribe, message dispatch).
5. State modules, layout with auth guard + nav + KillSwitch + ConfirmModal.
6. Pages in order: login, dashboard, strategies (+ form), strategy detail, orders, backtests (+ form), backtest detail.
7. lint, check, test, build.

## Acceptance
```
cd web && npm ci
cd web && npm run lint
cd web && npm run check          # 0 errors, 0 warnings
cd web && npm test
cd web && npm run build          # outputs web/build/index.html
find web -name '*.js' -o -name '*.mjs' -o -name '*.cjs' | grep -vE 'node_modules|\.svelte-kit|/build/'   # empty, or only svelte.config.js with a stated reason
grep -rLE '<script[^>]*lang="ts"' web/src --include=*.svelte | xargs -r grep -l '<script'                                  # empty (every .svelte script is lang="ts")
grep -rnE 'parseFloat|Number\(' web/src --include=*.ts --include=*.svelte | grep -v 'CandleChart\|EquityChart' | grep -v '\.test\.ts'   # empty (money never converted outside charts)
grep -rn 'window.confirm\|confirm(' web/src --include=*.svelte                                                                         # empty
grep -rln 'KillSwitch' web/src/routes/+layout.svelte                                                                                    # found
```
Manual smoke (run + report): with engine + API from step 08b's smoke running, `cd web && npm run dev`, log in, create a DCA paper strategy, start it, see the chart update and an order appear; press HALT → confirm → banner shows "Trading halted"; Resume clears it.

## Out of scope
Credentials page (10b) · Grafana/metrics (11) · serving web/build from Go or a container (12) · i18n · mobile-specific layouts · e2e browser test frameworks.
