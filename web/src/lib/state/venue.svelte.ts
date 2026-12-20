// Trading venue of this stack (GET /api/health "venue"): the UI shows the real-money banner on
// mainnet (approved 2026-12-20). Anything but exactly "mainnet" counts as testnet.
import { api } from '$lib/api';
import { venueOf, type Venue } from '$lib/venue';

export const venue = $state<{ value: Venue; known: boolean }>({ value: 'testnet', known: false });

/** Refetches GET /api/health (no auth). Errors keep the last value, never thrown. */
export async function refreshVenue(): Promise<void> {
	try {
		venue.value = venueOf(await api.health());
		venue.known = true;
	} catch {
		// keep the last value
	}
}
