<script lang="ts">
	import { venue } from '$lib/state/venue.svelte';
	import { capText } from '$lib/venue';
	import { ApiError } from '$lib/api';
	import {
		INTERVALS,
		STRATEGY_KINDS,
		type DcaParams,
		type EmaCrossRsiParams,
		type TrendVolParams,
		type Interval,
		type Mode,
		type RiskLimits,
		type Strategy,
		type StrategyIn,
		type StrategyKind,
		type StrategyParams
	} from '$lib/types';
	import {
		defaultDcaParams,
		defaultEmaCrossRsiParams,
		defaultTrendVolParams,
		defaultRiskLimits,
		parseMlParams,
		parsePeriodList,
		pctToFraction,
		fractionToPct,
		prefixErrors,
		validateDcaParams,
		validateEmaCrossRsiParams,
		validateTrendVolParams,
		validatePositiveDecimal,
		validateRiskLimits,
		type FieldErrors
	} from '$lib/validate';

	interface Props {
		initial?: Strategy | null;
		liveEnabled: boolean;
		submitLabel?: string;
		onsubmit: (s: StrategyIn) => Promise<void>;
		oncancel: () => void;
	}
	let { initial = null, liveEnabled, submitLabel = 'Save', onsubmit, oncancel }: Props = $props();

	const SYMBOLS = ['BTCUSDT', 'ETHUSDT'];
	const uid = Math.random().toString(36).slice(2, 8);
	const fid = (k: string) => `sf-${uid}-${k}`;

	function init() {
		const s = initial;
		return {
			name: s?.name ?? '',
			kind: (s?.kind ?? 'dca') as StrategyKind,
			symbol: s?.symbol ?? 'BTCUSDT',
			interval: (s?.interval ?? '1h') as Interval,
			mode: (s?.mode === 'live' ? 'live' : 'paper') as Mode,
			dca: s?.kind === 'dca' ? { ...(s.params as DcaParams) } : defaultDcaParams(),
			ema:
				s?.kind === 'ema_cross_rsi'
					? { ...(s.params as EmaCrossRsiParams) }
					: defaultEmaCrossRsiParams(),
			tv:
				s?.kind === 'trend_vol'
					? {
							...(s.params as TrendVolParams),
							sma_period: (s.params as TrendVolParams).sma_period ?? 50
						}
					: defaultTrendVolParams(),
			mlText: s?.kind === 'ml' ? JSON.stringify(s.params, null, 2) : '{}',
			risk: s ? { ...s.risk_limits } : defaultRiskLimits(),
			initialQuote: s?.initial_quote_balance ?? '1000'
		};
	}
	const start = init();

	let name = $state(start.name);
	let kind = $state<StrategyKind>(start.kind);
	let symbol = $state(start.symbol);
	let interval = $state<Interval>(start.interval);
	let mode = $state<Mode>(start.mode);
	let dca = $state<DcaParams>(start.dca);
	let ema = $state<EmaCrossRsiParams>(start.ema);
	let tv = $state<TrendVolParams>(start.tv);
	let mlText = $state(start.mlText);
	let risk = $state<RiskLimits>(start.risk);
	let initialQuote = $state(start.initialQuote);
	let marginPct = $state(fractionToPct(start.tv.trend_margin));
	let periodsText = $state((start.tv.sma_periods ?? []).join(', '));
	let maxBuysText = $state(start.dca.max_buys === null ? '' : String(start.dca.max_buys));

	let errors = $state<FieldErrors>({});
	let serverError = $state<string | null>(null);
	let busy = $state(false);

	function intOrNull(t: string): number | null {
		return /^\d+$/.test(t.trim()) ? parseInt(t.trim(), 10) : null;
	}

	function build(): { body: StrategyIn | null; errs: FieldErrors } {
		let errs: FieldErrors = {};
		if (!name.trim()) errs.name = 'required';
		if (!/^[A-Z0-9]{4,20}$/.test(symbol)) errs.symbol = 'uppercase symbol, e.g. BTCUSDT';
		if (mode === 'live' && !liveEnabled) errs.mode = 'live trading is not enabled on the engine';
		let params: StrategyParams | null = null;
		if (kind === 'dca') {
			const t = maxBuysText.trim();
			const max_buys = t === '' ? null : intOrNull(t);
			if (t !== '' && max_buys === null) errs['params.max_buys'] = 'must be a whole number';
			const p: DcaParams = { ...dca, max_buys };
			const e = validateDcaParams(p);
			if (t !== '' && max_buys === null) delete e.max_buys;
			errs = { ...errs, ...prefixErrors('params', e) };
			params = p;
		} else if (kind === 'ema_cross_rsi') {
			const p: EmaCrossRsiParams = { ...ema };
			errs = { ...errs, ...prefixErrors('params', validateEmaCrossRsiParams(p)) };
			params = p;
		} else if (kind === 'trend_vol') {
			const p: TrendVolParams = { ...tv };
			delete p.trend_margin;
			delete p.sma_periods;
			const extra: FieldErrors = {};
			const pct = marginPct.trim();
			if (pct !== '') {
				const frac = pctToFraction(pct);
				if (frac === null || parseFloat(pct) > 20) extra.trend_margin = 'must be 0 to 20 (%)';
				else if (frac !== '0') p.trend_margin = frac;
			}
			const list = parsePeriodList(periodsText);
			if (list.error) extra.sma_periods = list.error;
			else if (list.value) {
				p.sma_periods = list.value;
				delete p.sma_period;
			}
			const e = validateTrendVolParams(p);
			if (extra.trend_margin) delete e.trend_margin;
			if (extra.sma_periods) delete e.sma_periods;
			errs = { ...errs, ...prefixErrors('params', { ...e, ...extra }) };
			params = p;
		} else {
			const r = parseMlParams(mlText);
			if (r.error) errs['params.json'] = r.error;
			params = r.value;
		}
		const riskCopy: RiskLimits = { ...risk };
		errs = { ...errs, ...prefixErrors('risk_limits', validateRiskLimits(riskCopy)) };
		const qe = validatePositiveDecimal(initialQuote);
		if (qe) errs.initial_quote_balance = qe;
		if (Object.keys(errs).length > 0 || !params) return { body: null, errs };
		return {
			body: {
				name: name.trim(),
				kind,
				symbol,
				interval,
				mode,
				params,
				risk_limits: riskCopy,
				initial_quote_balance: initialQuote
			},
			errs
		};
	}

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		serverError = null;
		const { body, errs } = build();
		errors = errs;
		if (!body) return;
		busy = true;
		try {
			await onsubmit(body);
		} catch (err) {
			serverError =
				err instanceof ApiError || err instanceof Error ? err.message : 'request failed';
		} finally {
			busy = false;
		}
	}

	const inputCls =
		'mt-1 w-full rounded border border-slate-600 bg-slate-800 px-2 py-1 text-sm text-slate-100';
	const labelCls = 'block text-xs text-slate-400';
</script>

{#snippet err(key: string)}
	{#if errors[key]}<p class="mt-0.5 text-xs text-red-400">{errors[key]}</p>{/if}
{/snippet}

<form class="space-y-4" onsubmit={submit} novalidate>
	<div class="grid grid-cols-2 gap-3 md:grid-cols-5">
		<div class="col-span-2">
			<label class={labelCls} for={fid('name')}>Name</label>
			<input id={fid('name')} class={inputCls} bind:value={name} />
			{@render err('name')}
		</div>
		<div>
			<label class={labelCls} for={fid('kind')}>Strategy type</label>
			<select id={fid('kind')} class={inputCls} bind:value={kind}>
				{#each STRATEGY_KINDS as k (k)}<option value={k}>{k}</option>{/each}
			</select>
		</div>
		<div>
			<label class={labelCls} for={fid('symbol')}>Market</label>
			<select id={fid('symbol')} class={inputCls} bind:value={symbol}>
				{#each SYMBOLS as s (s)}<option value={s}>{s}</option>{/each}
			</select>
			{@render err('symbol')}
		</div>
		<div>
			<label class={labelCls} for={fid('interval')}>Candle size</label>
			<select id={fid('interval')} class={inputCls} bind:value={interval}>
				{#each INTERVALS as i (i)}<option value={i}>{i}</option>{/each}
			</select>
		</div>
	</div>

	<fieldset class="rounded border border-slate-800 p-3">
		<legend class="px-1 text-xs text-slate-400">Settings ({kind})</legend>
		{#if kind === 'dca'}
			<div class="grid grid-cols-2 gap-3 md:grid-cols-4">
				<div>
					<label class={labelCls} for={fid('dca-qa')}>Amount per buy (USDT)</label>
					<input
						id={fid('dca-qa')}
						class={inputCls}
						inputmode="decimal"
						bind:value={dca.quote_amount}
					/>
					{@render err('params.quote_amount')}
				</div>
				<div>
					<label class={labelCls} for={fid('dca-n')}>Buy every (candles)</label>
					<input
						id={fid('dca-n')}
						class={inputCls}
						type="number"
						min="1"
						step="1"
						bind:value={dca.every_n_candles}
					/>
					{@render err('params.every_n_candles')}
				</div>
				<div>
					<label class={labelCls} for={fid('dca-max')}>Max number of buys (blank = no limit)</label>
					<input
						id={fid('dca-max')}
						class={inputCls}
						inputmode="numeric"
						bind:value={maxBuysText}
					/>
					{@render err('params.max_buys')}
				</div>
				<div>
					<label class={labelCls} for={fid('dca-off')}>Price offset (basis points, 100 = 1%)</label>
					<input
						id={fid('dca-off')}
						class={inputCls}
						inputmode="decimal"
						bind:value={dca.limit_offset_bps}
					/>
					{@render err('params.limit_offset_bps')}
				</div>
			</div>
		{:else if kind === 'ema_cross_rsi'}
			<div class="grid grid-cols-2 gap-3 md:grid-cols-6">
				<div>
					<label class={labelCls} for={fid('ema-f')}>Fast average length (candles)</label>
					<input
						id={fid('ema-f')}
						class={inputCls}
						type="number"
						min="1"
						step="1"
						bind:value={ema.fast_period}
					/>
					{@render err('params.fast_period')}
				</div>
				<div>
					<label class={labelCls} for={fid('ema-s')}>Slow average length (candles)</label>
					<input
						id={fid('ema-s')}
						class={inputCls}
						type="number"
						min="2"
						step="1"
						bind:value={ema.slow_period}
					/>
					{@render err('params.slow_period')}
				</div>
				<div>
					<label class={labelCls} for={fid('ema-r')}>RSI length (candles)</label>
					<input
						id={fid('ema-r')}
						class={inputCls}
						type="number"
						min="2"
						step="1"
						bind:value={ema.rsi_period}
					/>
					{@render err('params.rsi_period')}
				</div>
				<div>
					<label class={labelCls} for={fid('ema-b')}>Buy only if RSI below</label>
					<input
						id={fid('ema-b')}
						class={inputCls}
						inputmode="decimal"
						bind:value={ema.rsi_buy_max}
					/>
					{@render err('params.rsi_buy_max')}
				</div>
				<div>
					<label class={labelCls} for={fid('ema-sm')}>Sell only if RSI above</label>
					<input
						id={fid('ema-sm')}
						class={inputCls}
						inputmode="decimal"
						bind:value={ema.rsi_sell_min}
					/>
					{@render err('params.rsi_sell_min')}
				</div>
				<div>
					<label class={labelCls} for={fid('ema-qa')}>Amount per buy (USDT)</label>
					<input
						id={fid('ema-qa')}
						class={inputCls}
						inputmode="decimal"
						bind:value={ema.quote_amount}
					/>
					{@render err('params.quote_amount')}
				</div>
			</div>
		{:else if kind === 'trend_vol'}
			<p class="mb-2 text-xs text-slate-400">
				Holds the coin while the price is above its average, and less of it when the market is wild.
				Designed for 1d candles.
			</p>
			<div class="grid grid-cols-2 gap-3 md:grid-cols-4">
				<div>
					<label class={labelCls} for={fid('tv-n')}>Trend length (days)</label>
					<input
						id={fid('tv-n')}
						class={inputCls}
						type="number"
						min="20"
						max="400"
						step="1"
						bind:value={tv.sma_period}
						disabled={periodsText.trim() !== ''}
					/>
					{@render err('params.sma_period')}
				</div>
				<div>
					<label class={labelCls} for={fid('tv-tv')}>Target yearly swing (0.4 = 40%)</label>
					<input
						id={fid('tv-tv')}
						class={inputCls}
						inputmode="decimal"
						bind:value={tv.target_vol}
					/>
					{@render err('params.target_vol')}
				</div>
				<div>
					<label class={labelCls} for={fid('tv-vlb')}>Swing look-back (days)</label>
					<input
						id={fid('tv-vlb')}
						class={inputCls}
						type="number"
						min="5"
						max="365"
						step="1"
						bind:value={tv.vol_lookback}
					/>
					{@render err('params.vol_lookback')}
				</div>
				<div>
					<label class={labelCls} for={fid('tv-b')}>Dead zone around trend (0.1 = 10%)</label>
					<input id={fid('tv-b')} class={inputCls} inputmode="decimal" bind:value={tv.band} />
					{@render err('params.band')}
				</div>
				<div>
					<label class={labelCls} for={fid('tv-m')}>Trend margin (%)</label>
					<input
						id={fid('tv-m')}
						class={inputCls}
						inputmode="decimal"
						placeholder="0"
						bind:value={marginPct}
					/>
					<p class="mt-1 text-xs text-slate-500">
						Wait until price is this far past the average before switching; fewer back-and-forth
						trades.
					</p>
					{@render err('params.trend_margin')}
				</div>
				<div>
					<label class={labelCls} for={fid('tv-ens')}>Use several trend lengths (days)</label>
					<input
						id={fid('tv-ens')}
						class={inputCls}
						placeholder="optional, e.g. 50, 100, 200"
						bind:value={periodsText}
					/>
					<p class="mt-1 text-xs text-slate-500">
						Holds more the more of these averages the price is above. Replaces the single trend
						length.
					</p>
					{@render err('params.sma_periods')}
				</div>
			</div>
		{:else}
			<label class={labelCls} for={fid('ml')}>Settings (JSON)</label>
			<textarea id={fid('ml')} class="{inputCls} font-mono" rows="4" bind:value={mlText}></textarea>
			{@render err('params.json')}
		{/if}
	</fieldset>

	<fieldset class="rounded border border-slate-800 p-3">
		<legend class="px-1 text-xs text-slate-400">Safety limits</legend>
		<div class="grid grid-cols-2 gap-3 md:grid-cols-5">
			<div>
				<label class={labelCls} for={fid('r-oq')}>Max per order (USDT)</label>
				<input
					id={fid('r-oq')}
					class={inputCls}
					inputmode="decimal"
					bind:value={risk.max_order_quote}
				/>
				{@render err('risk_limits.max_order_quote')}
			</div>
			<div>
				<label class={labelCls} for={fid('r-pq')}>Max total held (USDT)</label>
				<input
					id={fid('r-pq')}
					class={inputCls}
					inputmode="decimal"
					bind:value={risk.max_position_quote}
				/>
				{@render err('risk_limits.max_position_quote')}
			</div>
			<div>
				<label class={labelCls} for={fid('r-dl')}>Max loss per day (USDT)</label>
				<input
					id={fid('r-dl')}
					class={inputCls}
					inputmode="decimal"
					bind:value={risk.max_daily_loss_quote}
				/>
				{@render err('risk_limits.max_daily_loss_quote')}
			</div>
			<div>
				<label class={labelCls} for={fid('r-dd')}>Max drop before pausing (%)</label>
				<input
					id={fid('r-dd')}
					class={inputCls}
					inputmode="decimal"
					bind:value={risk.max_drawdown_pct}
				/>
				{@render err('risk_limits.max_drawdown_pct')}
			</div>
			<div>
				<label class={labelCls} for={fid('r-oo')}>Max open orders</label>
				<input
					id={fid('r-oo')}
					class={inputCls}
					type="number"
					min="1"
					step="1"
					bind:value={risk.max_open_orders}
				/>
				{@render err('risk_limits.max_open_orders')}
			</div>
		</div>
	</fieldset>

	<div class="grid grid-cols-2 gap-3 md:grid-cols-4">
		<div>
			<label class={labelCls} for={fid('iqb')}>Starting balance (USDT)</label>
			<input id={fid('iqb')} class={inputCls} inputmode="decimal" bind:value={initialQuote} />
			{@render err('initial_quote_balance')}
		</div>
		<div>
			<label class={labelCls} for={fid('mode')}>Mode</label>
			<select id={fid('mode')} class={inputCls} bind:value={mode}>
				<option value="paper">paper (practice, no real money)</option>
				<option value="live" disabled={!liveEnabled}>
					live ({venue.value === 'mainnet' ? 'MAINNET — real money' : 'testnet'}){liveEnabled
						? ''
						: ' — not enabled'}
				</option>
			</select>
			{@render err('mode')}
		</div>
	</div>
	{#if mode === 'live'}
		<p class="rounded border border-amber-600 bg-amber-950 p-2 text-sm text-amber-300" role="alert">
			{venue.value === 'mainnet'
				? `Live mode places REAL-MONEY orders on Binance spot mainnet (${capText(venue.cap, 'capped at')}, trend_vol on BTCUSDT only).`
				: 'Live mode places real orders on the Binance spot testnet with your stored trade-only keys.'}
		</p>
	{/if}

	{#if serverError}
		<p class="text-sm text-red-400" role="alert">{serverError}</p>
	{/if}
	<div class="flex gap-2">
		<button
			type="submit"
			class="rounded bg-sky-600 px-3 py-1.5 text-sm font-semibold text-white hover:bg-sky-500 disabled:opacity-50"
			disabled={busy}
		>
			{busy ? 'Saving…' : submitLabel}
		</button>
		<button
			type="button"
			class="rounded border border-slate-600 px-3 py-1.5 text-sm hover:bg-slate-800"
			onclick={oncancel}
		>
			Cancel
		</button>
	</div>
</form>
