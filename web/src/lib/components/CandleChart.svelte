<script lang="ts">
	import { whenVisible } from '$lib/loading';
	import Skeleton from './Skeleton.svelte';
	import {
		type IChartApi,
		type IPriceLine,
		type ISeriesApi,
		type UTCTimestamp
	} from 'lightweight-charts';
	import type { Candle, TopOfBook } from '$lib/types';

	interface Props {
		candles: Candle[];
		top?: TopOfBook | null;
		height?: number;
	}
	let { candles, top = null, height = 360 }: Props = $props();

	let el: HTMLDivElement | undefined = $state();
	let chart: IChartApi | null = null;
	let series: ISeriesApi<'Candlestick'> | null = $state(null);
	let bidLine: IPriceLine | null = null;
	let askLine: IPriceLine | null = null;
	type LC = typeof import('lightweight-charts');
	let lc: LC | null = $state(null);
	$effect(() => {
		if (!el) return;
		return whenVisible(el, () => void import('lightweight-charts').then((m) => (lc = m)));
	});

	$effect(() => {
		if (!el || !lc) return;
		const { createChart, ColorType, CandlestickSeries } = lc;
		const c = createChart(el, {
			height,
			autoSize: true,
			layout: { background: { type: ColorType.Solid, color: '#0f172a' }, textColor: '#cbd5e1' },
			grid: { vertLines: { color: '#1e293b' }, horzLines: { color: '#1e293b' } },
			timeScale: { timeVisible: true, secondsVisible: false }
		});
		chart = c;
		series = c.addSeries(CandlestickSeries, {
			upColor: '#10b981',
			downColor: '#ef4444',
			borderVisible: false,
			wickUpColor: '#10b981',
			wickDownColor: '#ef4444'
		});
		return () => {
			c.remove();
			chart = null;
			series = null;
			bidLine = null;
			askLine = null;
		};
	});

	// Chart pixel maths only: decimal strings become JS numbers here (01 §2 exception).
	$effect(() => {
		if (!series) return;
		series.setData(
			candles.map((k) => ({
				time: Math.floor(k.open_time_ms / 1000) as UTCTimestamp,
				open: Number(k.open),
				high: Number(k.high),
				low: Number(k.low),
				close: Number(k.close)
			}))
		);
	});

	// Top-of-book as bid/ask price lines (chart display only, Number() for pixels).
	$effect(() => {
		const s = series;
		if (!s) return;
		if (!top) {
			if (bidLine) s.removePriceLine(bidLine);
			if (askLine) s.removePriceLine(askLine);
			bidLine = askLine = null;
			return;
		}
		const bid = Number(top.bid.price);
		const ask = Number(top.ask.price);
		if (bidLine) bidLine.applyOptions({ price: bid });
		else
			bidLine = s.createPriceLine({
				price: bid,
				color: '#22d3ee',
				lineStyle: lc!.LineStyle.Dotted,
				lineWidth: 1,
				title: 'bid'
			});
		if (askLine) askLine.applyOptions({ price: ask });
		else
			askLine = s.createPriceLine({
				price: ask,
				color: '#f472b6',
				lineStyle: lc!.LineStyle.Dotted,
				lineWidth: 1,
				title: 'ask'
			});
	});

	export function fit(): void {
		chart?.timeScale().fitContent();
	}
</script>

<div class="relative">
	<div
		bind:this={el}
		class="w-full"
		style="height: {height}px"
		role="img"
		aria-label="Candle chart"
	></div>
	{#if !series}<div class="absolute inset-0"><Skeleton {height} label="Loading chart" /></div>{/if}
</div>
