import { login, test, expect } from './fixtures';

// S-06 (tagged @smoke) and the Q-10 "every page" check: each page loads with 0 console errors.
const SMOKE_PAGES = [
	{ path: '/dashboard', heading: 'Dashboard' },
	{ path: '/strategies', heading: 'Strategies' },
	{ path: '/orders', heading: 'Orders' }
] as const;

const OTHER_PAGES = [
	{ path: '/backtests', heading: 'Backtests' },
	{ path: '/settings', heading: 'Settings' }
] as const;

for (const p of SMOKE_PAGES) {
	test(`${p.path} loads @smoke`, async ({ page, consoleErrors }) => {
		await login(page);
		await page.goto(p.path);
		await expect(page.getByRole('heading', { level: 1, name: p.heading })).toBeVisible();
		await expect(page.getByRole('button', { name: 'HALT', exact: true })).toBeVisible();
		await page.waitForLoadState('networkidle');
		expect(consoleErrors).toEqual([]);
	});
}

for (const p of OTHER_PAGES) {
	test(`${p.path} loads`, async ({ page, consoleErrors }) => {
		await login(page);
		await page.goto(p.path);
		await expect(page.getByRole('heading', { level: 1, name: p.heading })).toBeVisible();
		await expect(page.getByRole('button', { name: 'HALT', exact: true })).toBeVisible();
		await page.waitForLoadState('networkidle');
		expect(consoleErrors).toEqual([]);
	});
}

test('login page loads and rejects a wrong password', async ({ page }) => {
	await page.goto('/dashboard');
	await expect(page).toHaveURL(/\/login$/);
	await page.getByLabel('Email').fill('nobody@example.com');
	await page.getByLabel('Password').fill('wrong-password-e2e');
	await page.getByRole('button', { name: 'Log in' }).click();
	await expect(page.getByRole('alert')).toBeVisible();
	await expect(page).toHaveURL(/\/login$/);
});
