-- name: ListStrategies :many
SELECT * FROM strategies WHERE user_id = $1 ORDER BY created_at, id;

-- name: GetStrategy :one
SELECT * FROM strategies WHERE id = $1 AND user_id = $2;

-- name: GetStrategyByID :one
SELECT * FROM strategies WHERE id = $1;

-- name: CreateStrategy :one
INSERT INTO strategies (user_id, name, kind, symbol, interval, mode, params, risk_limits, initial_quote_balance)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
RETURNING *;

-- name: UpdateStrategy :one
UPDATE strategies
SET name = $3, kind = $4, symbol = $5, interval = $6, mode = $7, params = $8, risk_limits = $9,
    initial_quote_balance = $10, updated_at = now()
WHERE id = $1 AND user_id = $2 AND state = 'stopped'
RETURNING *;

-- name: DeleteStrategy :execrows
DELETE FROM strategies WHERE id = $1 AND user_id = $2 AND state = 'stopped';

-- name: SetStrategyState :one
UPDATE strategies SET state = $2, state_message = $3, updated_at = now()
WHERE id = $1
RETURNING *;

-- name: SyncStrategyState :execrows
UPDATE strategies SET state = $2, updated_at = now()
WHERE id = $1 AND state <> $2;

-- name: StopActiveStrategiesExcept :execrows
UPDATE strategies SET state = 'stopped', state_message = sqlc.arg(state_message), updated_at = now()
WHERE state IN ('starting', 'running', 'stopping') AND NOT (id = ANY (sqlc.arg(keep)::uuid[]));

-- name: ListActiveMarkets :many
SELECT DISTINCT symbol, interval FROM strategies
WHERE state IN ('starting', 'running', 'stopping')
ORDER BY symbol, interval;

-- name: StopStoppingStrategiesExcept :execrows
UPDATE strategies SET state = 'stopped', state_message = sqlc.arg(state_message), updated_at = now()
WHERE state = 'stopping' AND NOT (id = ANY (sqlc.arg(keep)::uuid[]));

-- name: ListStrategiesByStateMessage :many
SELECT * FROM strategies WHERE state = sqlc.arg(state) AND state_message = sqlc.arg(state_message)
ORDER BY created_at, id;

-- name: ReplaceStrategyMessage :execrows
UPDATE strategies SET state_message = sqlc.arg(new_message), updated_at = now()
WHERE id = sqlc.arg(id) AND state = sqlc.arg(state) AND state_message = sqlc.arg(old_message);
