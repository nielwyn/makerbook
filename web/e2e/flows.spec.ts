import type { Page } from '@playwright/test';
import { apiToken, login, test, expect } from './fixtures';

// Q-10 flows: chart, load more, and the halt dialog driven by keyboard only (Tab, Enter, Esc),
// plus the halted banner. Halt is global to the engine, so the halt test refuses to run while any
// strategy is running unless E2E_ALLOW_HALT=1.

interface StrategyItem {
	name: string;
	state: string;
}

async function api(page: Page, method: 'GET' | 'POST', path: string, data?: unknown) {
	const token = await apiToken(page);
	const res = await page.request.fetch(`/api${path}`, {
		method,
		headers: { Authorization: `Bearer ${token}` },
		data
	});
	expect(res.ok(), `${method} ${path} → ${res.status()}`).toBe(true);
	return res.json();
}

/** Presses Tab until `target` has focus (keyboard only), failing after `max` presses. */
async function tabTo(page: Page, target: ReturnType<Page['getByRole']>, max = 40): Promise<void> {
	for (let i = 0; i < max; i++) {
		if (await target.evaluate((el) => el === document.activeElement)) return;
		await page.keyboard.press('Tab');
	}
	await expect(target).toBeFocused();
}

test('dashboard renders the candle chart', async ({ page, consoleErrors }) => {
	await login(page);
	const chart = page.getByRole('img', { name: 'Candle chart' });
	await expect(chart).toBeVisible();
	await expect(chart.locator('canvas').first()).toBeVisible();
	await page.waitForLoadState('networkidle');
	expect(consoleErrors).toEqual([]);
});

test('orders "Load more" requests the next page with the cursor', async ({
	page,
	consoleErrors
}) => {
	// Force a second page: the real first page gets a sentinel next_cursor, the sentinel page is
	// empty. This tests the UI paging, not the API (that is L-05).
	const SENTINEL = 'e2e-next-page';
	let cursorRequests = 0;
	await page.route('**/api/orders?**', async (route) => {
		const url = new URL(route.request().url());
		if (url.searchParams.get('cursor') === SENTINEL) {
			cursorRequests++;
			await route.fulfill({ json: { items: [], next_cursor: null } });
			return;
		}
		const res = await route.fetch();
		const body = (await res.json()) as { items: unknown[]; next_cursor: string | null };
		await route.fulfill({ response: res, json: { ...body, next_cursor: SENTINEL } });
	});
	await login(page);
	await page.goto('/orders');
	const more = page.getByRole('button', { name: 'Load more' });
	await expect(more).toBeVisible();
	await more.click();
	await expect(more).toBeHidden();
	expect(cursorRequests).toBe(1);
	expect(consoleErrors).toEqual([]);
});

test('HALT is enabled right after signing in (no reload)', async ({ page, consoleErrors }) => {
	await login(page);
	await expect(page.getByRole('button', { name: 'HALT', exact: true })).toBeEnabled();
	expect(consoleErrors).toEqual([]);
});

test('halt dialog works with the keyboard only; banner shows while halted', async ({
	page,
	consoleErrors
}) => {
	await login(page);
	// Reload so this test does not depend on the after-login HALT state (tested above).
	await page.reload();
	await expect(page.getByRole('button', { name: 'HALT', exact: true })).toBeEnabled();
	const status = await api(page, 'GET', '/status');
	test.skip(status.halted === true, 'engine already halted before the test');
	const { items } = (await api(page, 'GET', '/strategies')) as { items: StrategyItem[] };
	const running = items.filter((s) => ['starting', 'running', 'stopping'].includes(s.state));
	test.skip(
		running.length > 0 && process.env.E2E_ALLOW_HALT !== '1',
		`${running.length} strategies running; halt is global (set E2E_ALLOW_HALT=1)`
	);

	let halted = false;
	try {
		const haltButton = page.getByRole('button', { name: 'HALT', exact: true });
		const dialog = page.getByRole('dialog', { name: 'Halt all trading?' });
		const banner = page.getByRole('status').filter({ hasText: 'Trading halted' });

		// Open with Enter, close with Esc: nothing happens, focus returns to HALT.
		await page.locator('body').focus();
		await tabTo(page, haltButton);
		await page.keyboard.press('Enter');
		await expect(dialog).toBeVisible();
		await expect(dialog.getByLabel('Reason')).toBeFocused();
		await page.keyboard.press('Escape');
		await expect(dialog).toBeHidden();
		await expect(haltButton).toBeFocused();
		await expect(banner).toBeHidden();

		// Tab stays trapped inside the dialog.
		await page.keyboard.press('Enter');
		await expect(dialog).toBeVisible();
		for (let i = 0; i < 5; i++) {
			await page.keyboard.press('Tab');
			expect(await dialog.evaluate((d) => d.contains(document.activeElement))).toBe(true);
		}

		// Enter in the reason field submits: halt.
		await dialog.getByLabel('Reason').focus();
		await page.keyboard.press('Control+A');
		await page.keyboard.type('e2e keyboard halt');
		await page.keyboard.press('Enter');
		halted = true;
		await expect(dialog).toBeHidden();
		await expect(banner).toBeVisible();
		await expect(banner).toContainText('orders canceled');

		// Resume, keyboard only.
		const resumeButton = banner.getByRole('button', { name: 'Resume' });
		await tabTo(page, resumeButton);
		await page.keyboard.press('Enter');
		const resumeDialog = page.getByRole('dialog', { name: 'Resume trading?' });
		await expect(resumeDialog).toBeVisible();
		await page.keyboard.press('Enter');
		await expect(resumeDialog).toBeHidden();
		await expect(banner).toBeHidden();
		halted = false;
		expect((await api(page, 'GET', '/status')).halted).toBe(false);
	} finally {
		if (halted) await api(page, 'POST', '/resume', { reason: 'e2e cleanup' });
	}
	expect(consoleErrors).toEqual([]);
});
