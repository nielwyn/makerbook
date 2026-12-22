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

-- name: Close1mAround :one
-- The 1m candle covering ts (open_time <= ts <= close_time), else the newest 1m candle that
-- closed within the 5 minutes before ts. Preferred over any-interval closes for B&H starts.
SELECT open_time, close_time, close FROM candles
WHERE symbol = sqlc.arg(symbol) AND interval = '1m'
  AND open_time <= sqlc.arg(ts) AND close_time >= sqlc.arg(ts)::timestamptz - interval '5 minutes'
ORDER BY open_time DESC
LIMIT 1;

-- name: Latest1mOpen :one
-- Open time of the newest stored 1m candle of a symbol.
SELECT open_time FROM candles WHERE symbol = sqlc.arg(symbol) AND interval = '1m'
ORDER BY open_time DESC LIMIT 1;

-- name: ActiveSymbolStarts :many
-- Per symbol of the starting/running/stopping strategies, the earliest created_at.
SELECT symbol, min(created_at)::timestamptz AS first_created FROM strategies
WHERE state IN ('starting', 'running', 'stopping')
GROUP BY symbol ORDER BY symbol;

-- name: LatestEngineHalted :one
-- The newest halted engine event (its payload carries the reason).
SELECT payload, ts FROM engine_events WHERE kind = 'halted' ORDER BY id DESC LIMIT 1;
