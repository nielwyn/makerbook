import { expect, test as base, type Page } from '@playwright/test';

/** Login from the environment only (E2E_EMAIL / E2E_PASSWORD); never hard-coded. */
export function credentials(): { email: string; password: string } {
	const email = process.env.E2E_EMAIL ?? '';
	const password = process.env.E2E_PASSWORD ?? '';
	if (!email || !password) {
		throw new Error('set E2E_EMAIL and E2E_PASSWORD (the bootstrap login from the env file)');
	}
	return { email, password };
}

/** Signs in through the login form and waits for the dashboard. */
export async function login(page: Page): Promise<void> {
	const { email, password } = credentials();
	await page.goto('/login');
	await page.getByLabel('Email').fill(email);
	await page.getByLabel('Password').fill(password);
	await page.getByRole('button', { name: 'Log in' }).click();
	await expect(page).toHaveURL(/\/dashboard$/);
	await expect(page.getByText('engine connected', { exact: true })).toBeVisible();
}

/** The stored JWT, for direct API calls from a test. */
export async function apiToken(page: Page): Promise<string> {
	const t = await page.evaluate(() => localStorage.getItem('makerbook_token'));
	if (!t) throw new Error('no token in localStorage');
	return t;
}

interface Fixtures {
	/** Console errors and uncaught page errors seen during the test; asserted empty after it. */
	consoleErrors: string[];
}

export const test = base.extend<Fixtures>({
	consoleErrors: async ({ page }, use) => {
		const errors: string[] = [];
		page.on('console', (msg) => {
			if (msg.type() === 'error') errors.push(`console: ${msg.text()}`);
		});
		page.on('pageerror', (err) => errors.push(`pageerror: ${err.message}`));
		await use(errors);
		expect(errors, 'console errors').toEqual([]);
	}
});

export { expect };
