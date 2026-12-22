<script lang="ts">
	import {
		ColorType,
		createChart,
		CrosshairMode,
		LineSeries,
		LineStyle,
		type IChartApi,
		type ISeriesApi,
		type UTCTimestamp
	} from 'lightweight-charts';
	import { removeSeriesSafe } from '$lib/chartTeardown';
	import type { ChartLine } from '$lib/lab';

	interface Props {
		lines: ChartLine[];
		height?: number;
	}
	let { lines, height = 320 }: Props = $props();

	let el: HTMLDivElement | undefined = $state();
	let chart: IChartApi | null = $state(null);
	/** Values under the crosshair, by line id (display only). */
	let hover = $state<Record<string, number | undefined>>({});
	let hoverTime = $state<number | null>(null);
	// Charts already removed: their cleanup runs before the series effect's cleanup.
	const gone = new WeakSet<IChartApi>();
	$effect(() => {
		if (!el) return;
		const c = createChart(el, {
			height,
			autoSize: true,
			layout: {
				background: { type: ColorType.Solid, color: '#0f172a' },
				textColor: '#cbd5e1',
				// Logo off; the licence attribution is the "Charts by TradingView" link in the layout footer.
				attributionLogo: false
			},
			grid: { vertLines: { color: '#1e293b' }, horzLines: { color: '#1e293b' } },
			crosshair: { mode: CrosshairMode.Magnet },
			timeScale: { timeVisible: false },
			localization: { priceFormatter: (v: number) => v.toFixed(1) + ' %' }
		});
		chart = c;
		return () => {
			gone.add(c);
			c.remove();
			chart = null;
		};
	});

	$effect(() => {
		const c = chart;
		if (!c) return;
		const made: { id: string; s: ISeriesApi<'Line'> }[] = [];
		for (const l of lines) {
			const s = c.addSeries(LineSeries, {
				color: l.color,
				lineWidth: 2,
				lineStyle: l.dotted ? LineStyle.Dotted : l.dashed ? LineStyle.Dashed : LineStyle.Solid,
				priceLineVisible: false,
				lastValueVisible: !l.dashed,
				title: ''
			});
			s.setData(l.data.map((d) => ({ time: d.time as UTCTimestamp, value: d.value })));
			made.push({ id: l.id, s });
		}
		c.timeScale().fitContent();
		const onMove = (p: Parameters<Parameters<IChartApi['subscribeCrosshairMove']>[0]>[0]) => {
			if (p.time === undefined) {
				hover = {};
				hoverTime = null;
				return;
			}
			const next: Record<string, number | undefined> = {};
			for (const m of made) {
				const d = p.seriesData.get(m.s);
				next[m.id] = d && 'value' in d ? d.value : undefined;
			}
			hover = next;
			hoverTime = typeof p.time === 'number' ? p.time : null;
		};
		c.subscribeCrosshairMove(onMove);
		return () => {
			c.unsubscribeCrosshairMove(onMove);
			removeSeriesSafe(
				c,
				made.map((m) => m.s),
				gone.has(c)
			);
		};
	});

	function lastValue(l: ChartLine): number | undefined {
		return l.data[l.data.length - 1]?.value;
	}

	function fmt(v: number | undefined): string {
		return v === undefined ? '—' : (v > 0 ? '+' : '') + v.toFixed(2) + ' %';
	}

	function day(sec: number | null): string {
		return sec === null ? 'latest' : new Date(sec * 1000).toISOString().slice(0, 10);
	}
</script>

<div>
	<ul class="mb-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-slate-300" aria-label="Chart legend">
		<li class="text-slate-500">{day(hoverTime)}:</li>
		{#each lines as l (l.id)}
			<li class="flex items-center gap-1.5">
				<svg width="18" height="6" aria-hidden="true">
					<line
						x1="0"
						y1="3"
						x2="18"
						y2="3"
						stroke={l.color}
						stroke-width="2"
						stroke-dasharray={l.dotted ? '1.5 2.5' : l.dashed ? '4 3' : undefined}
					/>
				</svg>
				<span>{l.label}</span>
				<span class="font-mono text-slate-100">
					{fmt(hoverTime === null ? lastValue(l) : hover[l.id])}
				</span>
			</li>
		{/each}
	</ul>
	<div class="relative">
		<div
			bind:this={el}
			class="w-full"
			style="height: {height}px"
			role="img"
			aria-label="Return since start, percent, per strategy and buy-and-hold"
		></div>
		{#if !chart}<div
				class="absolute inset-0 flex items-center justify-center text-sm text-slate-500"
			>
				Loading…
			</div>{/if}
	</div>
</div>
