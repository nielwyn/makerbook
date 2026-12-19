// Playwright runs these files under Node. Only process.env is used, so declare just that instead
// of adding @types/node (no new dependency).
declare const process: { env: Record<string, string | undefined> };
