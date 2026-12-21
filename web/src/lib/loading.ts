// Loading-state rules shared by every page that waits on the API.

export type LoadPhase = 'loading' | 'error' | 'ready';

/**
 * `loaded`: the first request has settled with data. Once true, background refreshes never show a
 * "Loading…" again (stale data stays on screen). Before that, a failure shows the error state.
 */
export function loadPhase(loaded: boolean, error: string | null): LoadPhase {
	if (loaded) return 'ready';
	return error ? 'error' : 'loading';
}

/** True when a "Loading…" placeholder should replace the content. */
export function showLoading(loaded: boolean, error: string | null): boolean {
	return loadPhase(loaded, error) === 'loading';
}
