import { defineConfig, devices } from '@playwright/test';

// Browser tests (testing/TEST-PLAN.agent.md S-06, Q-10). Chromium only (user decision).
// Runs against a running stack: E2E_BASE_URL (default the staging web, http://localhost:3100).
// Login comes from E2E_EMAIL / E2E_PASSWORD; never hard-code them.
export default defineConfig({
	testDir: './e2e',
	testMatch: '**/*.spec.ts',
	// The halt flow is global to the engine, so tests run one at a time.
	fullyParallel: false,
	workers: 1,
	retries: 0,
	timeout: 60_000,
	expect: { timeout: 10_000 },
	forbidOnly: !!process.env.CI,
	reporter: [['list'], ['html', { open: 'never', outputFolder: 'playwright-report' }]],
	outputDir: 'test-results',
	use: {
		baseURL: process.env.E2E_BASE_URL ?? 'http://localhost:3100',
		headless: true,
		trace: 'retain-on-failure',
		screenshot: 'only-on-failure'
	},
	projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }]
});
