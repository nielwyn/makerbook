// Loading-state rules shared by every page that waits on the API.

export type LoadPhase = 'loading' | 'error' | 'ready';

/**
 * `loaded`: the first request has settled with data. Once true, background refreshes never show a
 * skeleton again (stale data stays on screen). Before that, a failure shows the error state.
 */
export function loadPhase(loaded: boolean, error: string | null): LoadPhase {
	if (loaded) return 'ready';
	return error ? 'error' : 'loading';
}

/** True when a skeleton placeholder should replace the content. */
export function showSkeleton(loaded: boolean, error: string | null): boolean {
	return loadPhase(loaded, error) === 'loading';
}

/** Calls `cb` once when `el` first becomes visible (or right away without IntersectionObserver). */
export function whenVisible(el: Element, cb: () => void): () => void {
	if (typeof IntersectionObserver === 'undefined') {
		cb();
		return () => {};
	}
	const io = new IntersectionObserver(
		(entries) => {
			if (entries.some((e) => e.isIntersecting)) {
				io.disconnect();
				cb();
			}
		},
		{ rootMargin: '200px' }
	);
	io.observe(el);
	return () => io.disconnect();
}
