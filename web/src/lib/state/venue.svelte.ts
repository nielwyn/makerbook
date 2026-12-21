// Trading venue of this stack (GET /api/health "venue"): the UI shows the real-money banner on
// mainnet (approved 2026-12-20). Anything but exactly "mainnet" counts as testnet.
import { api } from '$lib/api';
import { capOf, venueOf, type Venue } from '$lib/venue';

export const venue = $state<{ value: Venue; known: boolean; cap: string | null }>({
	value: 'testnet',
	known: false,
	cap: null
});

/** Refetches GET /api/health (no auth). Errors keep the last value, never thrown. */
export async function refreshVenue(): Promise<void> {
	try {
		const h = await api.health();
		venue.value = venueOf(h);
		venue.cap = capOf(h);
		venue.known = true;
	} catch {
		// keep the last value
	}
}
