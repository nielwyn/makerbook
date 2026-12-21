-- Paper strategy lab (GET /api/lab/summary): read-only queries.

-- name: ListLabFills :many
-- Every fill of a strategy, oldest first, with its order id (trade count).
SELECT client_order_id, side, price, qty, fee, fee_asset, ts FROM fills
WHERE strategy_id = sqlc.arg(strategy_id)
ORDER BY ts, id;

-- name: ListDailyLastCloses :many
-- The last stored close of each UTC day for a symbol (any interval), closing in
-- (start_time, end_time), oldest first.
SELECT DISTINCT ON ((close_time AT TIME ZONE 'UTC')::date) close_time, close FROM candles
WHERE symbol = sqlc.arg(symbol) AND close_time > sqlc.arg(start_time) AND close_time < sqlc.arg(end_time)
ORDER BY (close_time AT TIME ZONE 'UTC')::date, close_time DESC;

-- name: LatestCloseAtOrBefore :one
-- The newest stored close of a symbol (any interval) at or before ts.
SELECT close_time, close FROM candles
WHERE symbol = sqlc.arg(symbol) AND close_time <= sqlc.arg(ts)
ORDER BY close_time DESC
LIMIT 1;

-- name: LatestEngineHalted :one
-- The newest halted engine event (its payload carries the reason).
SELECT payload, ts FROM engine_events WHERE kind = 'halted' ORDER BY id DESC LIMIT 1;
