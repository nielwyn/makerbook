// Chart teardown helpers. Svelte runs effect cleanups in declaration order, so a chart's own
// cleanup (chart.remove()) runs before the cleanup of the effect that owns its series. Removing a
// series from an already-removed chart throws; a throw inside a cleanup aborts the page teardown
// and the next page never mounts (no requests fire).

/** Minimal slice of lightweight-charts' IChartApi used for teardown. */
export interface SeriesOwner<S> {
	removeSeries(s: S): void;
}

/** Removes `series` from `chart` unless the chart is already gone; never throws. */
export function removeSeriesSafe<S>(chart: SeriesOwner<S>, series: S[], chartGone: boolean): void {
	if (chartGone) return;
	for (const s of series) {
		try {
			chart.removeSeries(s);
		} catch {
			// chart disposed underneath us: nothing left to release
		}
	}
}
