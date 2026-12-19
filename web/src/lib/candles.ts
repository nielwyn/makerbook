// Pure helpers for the dashboard candle chart (F6). Times are ms since epoch.
import type { Candle } from './types';

/**
 * True when a live candle opening at `nextOpenMs` leaves a hole after the chart's last bar
 * (`lastOpenMs`): it opens more than one interval later, so bars in between are missing and
 * the history must be refetched. No last bar (empty chart) is not a gap.
 */
export function isCandleGap(
	lastOpenMs: number | null,
	nextOpenMs: number,
	intervalMs: number
): boolean {
	if (lastOpenMs === null) return false;
	return nextOpenMs - lastOpenMs > intervalMs;
}

/**
 * Refetched history plus the live bars newer than its last one (the forming bar is not stored
 * yet), oldest first, at most `max` bars.
 */
export function mergeCandles(fetched: Candle[], current: Candle[], max: number): Candle[] {
	const lastFetched = fetched.length > 0 ? fetched[fetched.length - 1]!.open_time_ms : null;
	const newer =
		lastFetched === null ? current : current.filter((c) => c.open_time_ms > lastFetched);
	return [...fetched, ...newer].slice(-max);
}
