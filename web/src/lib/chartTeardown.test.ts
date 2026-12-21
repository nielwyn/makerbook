import { describe, expect, it } from 'vitest';
import { removeSeriesSafe } from './chartTeardown';

describe('removeSeriesSafe', () => {
	it('removes every series from a live chart', () => {
		const removed: string[] = [];
		removeSeriesSafe({ removeSeries: (s: string) => void removed.push(s) }, ['a', 'b'], false);
		expect(removed).toEqual(['a', 'b']);
	});
	it('does nothing once the chart is gone', () => {
		const removed: string[] = [];
		removeSeriesSafe({ removeSeries: (s: string) => void removed.push(s) }, ['a'], true);
		expect(removed).toEqual([]);
	});
	it('never throws when the chart disposed underneath (the nav-blocking bug)', () => {
		const dead = {
			removeSeries() {
				throw new Error('Value is undefined');
			}
		};
		expect(() => removeSeriesSafe(dead, ['a', 'b'], false)).not.toThrow();
	});
});
