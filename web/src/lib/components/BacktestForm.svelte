<script lang="ts">
	import { ApiError } from '$lib/api';
	import {
		INTERVALS,
		STRATEGY_KINDS,
		type BacktestIn,
		type DcaParams,
		type EmaCrossRsiParams,
		type TrendVolParams,
		type Interval,
		type RiskLimits,
		type StrategyKind,
		type StrategyParams
	} from '$lib/types';
	import {
		defaultDcaParams,
		defaultEmaCrossRsiParams,
		defaultTrendVolParams,
		defaultRiskLimits,
		parseMlParams,
		prefixErrors,
		validateDcaParams,
		validateEmaCrossRsiParams,
		validateTrendVolParams,
		validateNonNegativeDecimal,
		validatePositiveDecimal,
		validateRiskLimits,
		type FieldErrors
	} from '$lib/validate';

	interface Props {
		onsubmit: (b: BacktestIn) => Promise<void>;
		oncancel: () => void;
	}
	let { onsubmit, oncancel }: Props = $props();

	const SYMBOLS = ['BTCUSDT', 'ETHUSDT'];
	const DAY_MS = 86_400_000;
	const uid = Math.random().toString(36).slice(2, 8);
	const fid = (k: string) => `bf-${uid}-${k}`;

	function isoDate(ms: number): string {
		return new Date(ms).toISOString().slice(0, 10);
	}
	const today = Date.now() - (Date.now() % DAY_MS);

	let kind = $state<StrategyKind>('dca');
	let symbol = $state('BTCUSDT');
	let interval = $state<Interval>('1h');
	let dca = $state<DcaParams>(defaultDcaParams());
	let maxBuysText = $state('');
	let ema = $state<EmaCrossRsiParams>(defaultEmaCrossRsiParams());
	let tv = $state<TrendVolParams>(defaultTrendVolParams());
	let mlText = $state('{}');
	let risk = $state<RiskLimits>(defaultRiskLimits());
	let startDate = $state(isoDate(today - 30 * DAY_MS));
	let endDate = $state(isoDate(today - DAY_MS));
	let initialQuote = $state('1000');
	let feeMaker = $state('');
	let feeTaker = $state('');
	let slippage = $state('');

	let errors = $state<FieldErrors>({});
	let serverError = $state<string | null>(null);
	let busy = $state(false);

	/** "YYYY-MM-DD" → UTC midnight ms, or null. */
	function utcDayMs(s: string): number | null {
		const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(s);
		if (!m) return null;
		const ms = Date.UTC(
			parseInt(m[1] ?? '', 10),
			parseInt(m[2] ?? '', 10) - 1,
			parseInt(m[3] ?? '', 10)
		);
		return isNaN(ms) ? null : ms;
	}

	function optionalFee(errs: FieldErrors, key: string, v: string): string | undefined {
		const t = v.trim();
		if (t === '') return undefined;
		const e = validateNonNegativeDecimal(t);
		if (e) errs[key] = e;
		return t;
	}

	function build(): { body: BacktestIn | null; errs: FieldErrors } {
		let errs: FieldErrors = {};
		let params: StrategyParams | null = null;
		if (kind === 'dca') {
			const t = maxBuysText.trim();
			const max_buys = t === '' ? null : /^\d+$/.test(t) ? parseInt(t, 10) : null;
			const p: DcaParams = { ...dca, max_buys };
			errs = { ...errs, ...prefixErrors('params', validateDcaParams(p)) };
			if (t !== '' && max_buys === null) errs['params.max_buys'] = 'must be a whole number';
			params = p;
		} else if (kind === 'ema_cross_rsi') {
			const p: EmaCrossRsiParams = { ...ema };
			errs = { ...errs, ...prefixErrors('params', validateEmaCrossRsiParams(p)) };
			params = p;
		} else if (kind === 'trend_vol') {
			const p: TrendVolParams = { ...tv };
			errs = { ...errs, ...prefixErrors('params', validateTrendVolParams(p)) };
			params = p;
		} else {
			const r = parseMlParams(mlText);
			if (r.error) errs['params.json'] = r.error;
			params = r.value;
		}
		const riskCopy: RiskLimits = { ...risk };
		errs = { ...errs, ...prefixErrors('risk_limits', validateRiskLimits(riskCopy)) };
		const start_ms = utcDayMs(startDate);
		const endDay = utcDayMs(endDate);
		if (start_ms === null) errs.start = 'pick a start date';
		if (endDay === null) errs.end = 'pick an end date';
		// End date is inclusive: run until the last millisecond of that UTC day.
		const end_ms = endDay === null ? null : endDay + DAY_MS - 1;
		if (start_ms !== null && end_ms !== null && end_ms <= start_ms)
			errs.end = 'must be after start';
		const qe = validatePositiveDecimal(initialQuote);
		if (qe) errs.initial_quote = qe;
		const fee_maker_bps = optionalFee(errs, 'fee_maker_bps', feeMaker);
		const fee_taker_bps = optionalFee(errs, 'fee_taker_bps', feeTaker);
		const slippage_bps = optionalFee(errs, 'slippage_bps', slippage);
		if (Object.keys(errs).length > 0 || !params || start_ms === null || end_ms === null) {
			return { body: null, errs };
		}
		const body: BacktestIn = {
			kind,
			symbol,
			interval,
			params,
			risk_limits: riskCopy,
			start_ms,
			end_ms,
			initial_quote: initialQuote
		};
		if (fee_maker_bps !== undefined) body.fee_maker_bps = fee_maker_bps;
		if (fee_taker_bps !== undefined) body.fee_taker_bps = fee_taker_bps;
		if (slippage_bps !== undefined) body.slippage_bps = slippage_bps;
		return { body, errs };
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
		</div>
		<div>
			<label class={labelCls} for={fid('interval')}>Candle size</label>
			<select id={fid('interval')} class={inputCls} bind:value={interval}>
				{#each INTERVALS as i (i)}<option value={i}>{i}</option>{/each}
			</select>
		</div>
		<div>
			<label class={labelCls} for={fid('start')}>Start (UTC)</label>
			<input id={fid('start')} class={inputCls} type="date" bind:value={startDate} />
			{@render err('start')}
		</div>
		<div>
			<label class={labelCls} for={fid('end')}>End (UTC, inclusive)</label>
			<input id={fid('end')} class={inputCls} type="date" bind:value={endDate} />
			{@render err('end')}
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
			<label class={labelCls} for={fid('iq')}>Starting balance (USDT)</label>
			<input id={fid('iq')} class={inputCls} inputmode="decimal" bind:value={initialQuote} />
			{@render err('initial_quote')}
		</div>
		<div>
			<label class={labelCls} for={fid('fm')}>Maker fee (basis points, blank = default)</label>
			<input id={fid('fm')} class={inputCls} inputmode="decimal" bind:value={feeMaker} />
			{@render err('fee_maker_bps')}
		</div>
		<div>
			<label class={labelCls} for={fid('ft')}>Taker fee (basis points, blank = default)</label>
			<input id={fid('ft')} class={inputCls} inputmode="decimal" bind:value={feeTaker} />
			{@render err('fee_taker_bps')}
		</div>
		<div>
			<label class={labelCls} for={fid('sl')}>Slippage (basis points, blank = 5)</label>
			<input id={fid('sl')} class={inputCls} inputmode="decimal" bind:value={slippage} />
			{@render err('slippage_bps')}
		</div>
	</div>

	{#if serverError}
		<p class="text-sm text-red-400" role="alert">{serverError}</p>
	{/if}
	<div class="flex gap-2">
		<button
			type="submit"
			class="rounded bg-sky-600 px-3 py-1.5 text-sm font-semibold text-white hover:bg-sky-500 disabled:opacity-50"
			disabled={busy}
		>
			{busy ? 'Submitting…' : 'Run backtest'}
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
