-- name: InsertEngineEvent :execrows
INSERT INTO engine_events (engine_run_id, seq, kind, payload, ts)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT (engine_run_id, seq) DO NOTHING;

-- name: LastEngineEvent :one
SELECT engine_run_id, seq FROM engine_events ORDER BY id DESC LIMIT 1;
