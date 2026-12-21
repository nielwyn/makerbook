// Venue helpers (pure; tested in venue.test.ts).

export type Venue = 'testnet' | 'mainnet';

/** The venue named by a /api/health body: "mainnet" only when it says exactly that. */
export function venueOf(health: { venue?: unknown } | null | undefined): Venue {
	return health?.venue === 'mainnet' ? 'mainnet' : 'testnet';
}

/** The mainnet at-risk cap named by a /api/health body, or null when absent/not a positive number. */
export function capOf(health: { mainnet_cap_quote?: unknown } | null | undefined): string | null {
	const v = health?.mainnet_cap_quote;
	return typeof v === 'string' && /^\d+(\.\d+)?$/.test(v) && Number(v) > 0 ? v : null;
}

/** "max 20 USDT at risk" / "capped at 20 USDT at risk"; no number while the cap is unknown. */
export function capText(cap: string | null, verb: 'max' | 'capped at'): string {
	return cap ? `${verb} ${cap} USDT at risk` : 'with a strict at-risk cap';
}

/** Text of the banner shown on every page of a mainnet stack. */
export const MAINNET_BANNER = 'MAINNET — REAL MONEY';
