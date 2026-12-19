-- name: CreateBacktest :one
INSERT INTO backtest_runs (user_id, kind, symbol, interval, params, risk_limits, start_time, end_time,
                           initial_quote, fee_maker_bps, fee_taker_bps, slippage_bps)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
RETURNING *;

-- name: GetBacktest :one
SELECT * FROM backtest_runs WHERE id = $1 AND user_id = $2;

-- name: GetBacktestByID :one
SELECT * FROM backtest_runs WHERE id = $1;

-- name: ListBacktests :many
SELECT * FROM backtest_runs
WHERE user_id = sqlc.arg(user_id)
  -- created_at comes from now() (microseconds); cursors carry milliseconds, so compare and
  -- order on the millisecond value.
  AND (sqlc.narg(cursor_ts)::timestamptz IS NULL
       OR (date_trunc('milliseconds', created_at), id) < (sqlc.narg(cursor_ts)::timestamptz, sqlc.narg(cursor_pk)::uuid))
ORDER BY date_trunc('milliseconds', created_at) DESC, id DESC
LIMIT sqlc.arg(lim);

-- name: ClaimQueuedBacktest :one
UPDATE backtest_runs SET status = 'running', started_at = now()
WHERE id = (
    SELECT q.id FROM backtest_runs q
    WHERE q.status = 'queued'
    ORDER BY q.created_at, q.id
    LIMIT 1
    FOR UPDATE SKIP LOCKED
)
RETURNING *;

-- name: UpdateBacktestProgress :execrows
UPDATE backtest_runs SET processed_candles = $2, total_candles = $3
WHERE id = $1 AND status = 'running';

-- name: FinishBacktest :one
UPDATE backtest_runs SET status = $2, metrics = $3, error = $4, finished_at = now()
WHERE id = $1 AND status = 'running'
RETURNING *;

-- name: CancelQueuedBacktest :one
UPDATE backtest_runs SET status = 'canceled', finished_at = now()
WHERE id = $1 AND user_id = $2 AND status = 'queued'
RETURNING *;

-- name: FailRunningBacktests :execrows
UPDATE backtest_runs SET status = 'failed', error = sqlc.arg(error)::text, finished_at = now()
WHERE status = 'running';

-- name: InsertEquity :copyfrom
INSERT INTO backtest_equity (run_id, ts, equity) VALUES ($1, $2, $3);

-- name: InsertBacktestFill :execrows
INSERT INTO backtest_fills (run_id, seq, client_order_id, side, price, qty, fee, fee_asset, liquidity, ts)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
ON CONFLICT (run_id, seq) DO NOTHING;

-- name: ListEquity :many
SELECT e.ts, e.equity FROM backtest_equity e
JOIN backtest_runs r ON r.id = e.run_id
WHERE e.run_id = $1 AND r.user_id = $2
ORDER BY e.ts;

-- name: ListBacktestFills :many
SELECT f.*, r.symbol FROM backtest_fills f
JOIN backtest_runs r ON r.id = f.run_id
WHERE f.run_id = $1 AND r.user_id = $2
ORDER BY f.seq;
