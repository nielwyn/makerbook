// Venue helpers (pure; tested in venue.test.ts).

export type Venue = 'testnet' | 'mainnet';

/** The venue named by a /api/health body: "mainnet" only when it says exactly that. */
export function venueOf(health: { venue?: unknown } | null | undefined): Venue {
	return health?.venue === 'mainnet' ? 'mainnet' : 'testnet';
}

/** Text of the banner shown on every page of a mainnet stack. */
export const MAINNET_BANNER = 'MAINNET — REAL MONEY';
