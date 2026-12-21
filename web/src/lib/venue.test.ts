import { describe, expect, it } from 'vitest';
import { MAINNET_BANNER, capOf, capText, venueOf } from './venue';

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

describe('mainnet cap text', () => {
	it('shows the real cap from health', () => {
		const cap = capOf({ mainnet_cap_quote: '20' });
		expect(cap).toBe('20');
		expect(capText(cap, 'max')).toBe('max 20 USDT at risk');
		expect(capText(cap, 'capped at')).toBe('capped at 20 USDT at risk');
	});
	it('has no number while unknown or invalid', () => {
		for (const h of [
			{},
			null,
			{ mainnet_cap_quote: '0' },
			{ mainnet_cap_quote: 'abc' },
			{ mainnet_cap_quote: 20 }
		]) {
			const t = capText(capOf(h), 'max');
			expect(capOf(h)).toBeNull();
			expect(t).not.toMatch(/\d/);
		}
	});
});
