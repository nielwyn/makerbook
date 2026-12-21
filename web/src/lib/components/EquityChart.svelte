<script lang="ts">
	import { whenVisible } from '$lib/loading';
	import Skeleton from './Skeleton.svelte';
	import { type ISeriesApi, type UTCTimestamp } from 'lightweight-charts';
	import type { EquityPoint } from '$lib/types';

	interface Props {
		points: EquityPoint[];
		height?: number;
	}
	let { points, height = 300 }: Props = $props();

	let el: HTMLDivElement | undefined = $state();
	let series: ISeriesApi<'Area'> | null = $state(null);
	let fitContent: (() => void) | null = null;
	type LC = typeof import('lightweight-charts');
	let lc: LC | null = $state(null);
	$effect(() => {
		if (!el) return;
		return whenVisible(el, () => void import('lightweight-charts').then((m) => (lc = m)));
	});

	$effect(() => {
		if (!el || !lc) return;
		const { createChart, ColorType, AreaSeries } = lc;
		const c = createChart(el, {
			height,
			autoSize: true,
			layout: { background: { type: ColorType.Solid, color: '#0f172a' }, textColor: '#cbd5e1' },
			grid: { vertLines: { color: '#1e293b' }, horzLines: { color: '#1e293b' } },
			timeScale: { timeVisible: true, secondsVisible: false }
		});
		series = c.addSeries(AreaSeries, {
			lineColor: '#38bdf8',
			topColor: 'rgba(56, 189, 248, 0.35)',
			bottomColor: 'rgba(56, 189, 248, 0.02)',
			lineWidth: 2
		});
		fitContent = () => c.timeScale().fitContent();
		return () => {
			c.remove();
			series = null;
			fitContent = null;
		};
	});

	// Chart pixel maths only: equity strings become JS numbers here (01 §2 exception).
	// Points sharing a second are collapsed to the last one (chart times must be unique).
	$effect(() => {
		if (!series) return;
		const data: { time: UTCTimestamp; value: number }[] = [];
		for (const p of points) {
			const time = Math.floor(p.ts_ms / 1000) as UTCTimestamp;
			const value = Number(p.equity);
			const last = data[data.length - 1];
			if (last && last.time === time) last.value = value;
			else if (!last || last.time < time) data.push({ time, value });
		}
		series.setData(data);
		fitContent?.();
	});
</script>

<div class="relative">
	<div
		bind:this={el}
		class="w-full"
		style="height: {height}px"
		role="img"
		aria-label="Equity chart"
	></div>
	{#if !series}<div class="absolute inset-0"><Skeleton {height} label="Loading chart" /></div>{/if}
</div>
