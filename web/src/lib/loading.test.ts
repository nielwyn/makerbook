import { describe, expect, it } from 'vitest';
import { loadPhase, showSkeleton, whenVisible } from './loading';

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

describe('showSkeleton', () => {
	it('only before the first data and without an error', () => {
		expect(showSkeleton(false, null)).toBe(true);
		expect(showSkeleton(false, 'x')).toBe(false);
		expect(showSkeleton(true, null)).toBe(false);
	});
});

describe('whenVisible', () => {
	it('runs immediately without IntersectionObserver', () => {
		let n = 0;
		const stop = whenVisible({} as Element, () => n++);
		expect(n).toBe(1);
		stop();
	});
});
