import { describe, expect, it } from 'vitest';
import { MAINNET_BANNER, venueOf } from './venue';

describe('venueOf', () => {
	it('is mainnet only for exactly "mainnet"', () => {
		expect(venueOf({ venue: 'mainnet' })).toBe('mainnet');
		expect(venueOf({ venue: 'testnet' })).toBe('testnet');
		expect(venueOf({ venue: 'MAINNET' })).toBe('testnet');
		expect(venueOf({})).toBe('testnet');
		expect(venueOf(null)).toBe('testnet');
		expect(venueOf(undefined)).toBe('testnet');
	});
	it('banner says real money', () => {
		expect(MAINNET_BANNER).toContain('REAL MONEY');
		expect(MAINNET_BANNER).toContain('MAINNET');
	});
});
