import { describe, expect, it } from 'vitest';
import { loadPhase, showLoading } from './loading';

describe('loadPhase', () => {
	it('is loading until the first response', () => {
		expect(loadPhase(false, null)).toBe('loading');
	});
	it('shows the error state when the first request fails', () => {
		expect(loadPhase(false, 'boom')).toBe('error');
	});
	it('keeps stale data on a failed background refresh', () => {
		expect(loadPhase(true, 'boom')).toBe('ready');
		expect(loadPhase(true, null)).toBe('ready');
	});
});

describe('showLoading', () => {
	it('only before the first data and without an error', () => {
		expect(showLoading(false, null)).toBe(true);
		expect(showLoading(false, 'x')).toBe(false);
		expect(showLoading(true, null)).toBe(false);
	});
});
