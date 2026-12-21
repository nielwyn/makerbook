import { login, test, expect } from './fixtures';

// Regression: leaving /lab threw in the chart teardown, which aborted the page swap, so the next
// tab (e.g. Dashboard) stayed on "Loading…" and never fired its requests.
const TABS = [
	{ label: 'Dashboard', heading: 'Dashboard' },
	{ label: 'Strategies', heading: 'Strategies' },
	{ label: 'Lab', heading: 'Strategy lab' },
	{ label: 'Orders', heading: 'Orders' },
	{ label: 'Backtests', heading: 'Backtests' },
	{ label: 'Settings', heading: 'Settings' }
] as const;

const SEQUENCE = [2, 0, 2, 3, 2, 1, 2, 4, 2, 5, 2, 0, 0, 2, 2, 1];

test('switching tabs always reloads the page data', async ({ page }) => {
	const pageErrors: string[] = [];
	page.on('pageerror', (e) => pageErrors.push(e.message));
	await login(page);
	const nav = page.getByRole('navigation', { name: 'Main' });
	let prev = 0;
	for (const i of SEQUENCE) {
		const tab = TABS[i]!;
		const api = prev === i ? null : page.waitForRequest((r) => r.url().includes('/api/'));
		await nav.getByText(tab.label, { exact: true }).click();
		await expect(page.getByRole('heading', { level: 1, name: tab.heading })).toBeVisible();
		if (api) await api;
		await expect(page.getByText('Loading…').first()).toBeHidden({ timeout: 5000 });
		prev = i;
	}
	// rapid switching and history buttons
	for (const i of [2, 0, 2, 3, 2]) await nav.getByText(TABS[i]!.label, { exact: true }).click();
	await page.goBack();
	await page.goForward();
	await expect(page.getByRole('heading', { level: 1, name: 'Strategy lab' })).toBeVisible();
	await expect(page.getByText('Loading…').first()).toBeHidden({ timeout: 5000 });
	expect(pageErrors).toEqual([]);
});
