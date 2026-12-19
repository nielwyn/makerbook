// Engine status shared by every page (kill switch, banners, start buttons).
import { api } from '$lib/api';
import type { EngineStatus } from '$lib/types';

export const engine = $state<{ status: EngineStatus | null; error: string | null }>({
	status: null,
	error: null
});

/** Replaces the current status (from REST or an engine_status frame). */
export function setEngineStatus(s: EngineStatus): void {
	engine.status = s;
	engine.error = null;
}

/** Applies a halted/resumed event before the next engine_status frame arrives. */
export function setHalted(halted: boolean): void {
	if (engine.status) engine.status = { ...engine.status, halted };
}

/** Refetches GET /api/status. Errors are kept in engine.error, never thrown. */
export async function refreshEngineStatus(): Promise<void> {
	try {
		setEngineStatus(await api.status());
	} catch (e) {
		engine.error = e instanceof Error ? e.message : 'status unavailable';
	}
}

export function resetEngineStatus(): void {
	engine.status = null;
	engine.error = null;
}
