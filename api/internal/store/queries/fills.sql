-- name: InsertFill :execrows
INSERT INTO fills (client_order_id, fill_id, strategy_id, symbol, side, price, qty, fee, fee_asset, liquidity, mode, ts)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
ON CONFLICT (client_order_id, fill_id) DO NOTHING;

-- name: ListFills :many
SELECT f.* FROM fills f
JOIN strategies s ON s.id = f.strategy_id
WHERE s.user_id = sqlc.arg(user_id)
  AND (sqlc.narg(strategy_id)::uuid IS NULL OR f.strategy_id = sqlc.narg(strategy_id)::uuid)
  AND (sqlc.narg(cursor_ts)::timestamptz IS NULL
       OR (f.ts, f.id) < (sqlc.narg(cursor_ts)::timestamptz, sqlc.narg(cursor_pk)::bigint))
ORDER BY f.ts DESC, f.id DESC
LIMIT sqlc.arg(lim);

-- name: FillQuoteFlows :one
SELECT
    COALESCE(SUM(CASE WHEN side = 'sell' THEN price * qty ELSE -(price * qty) END), 0)::numeric AS trade_flow,
    COALESCE(SUM(fee) FILTER (WHERE fee_asset = sqlc.arg(quote_asset)::text), 0)::numeric AS quote_fees
FROM fills
WHERE strategy_id = sqlc.arg(strategy_id);

-- name: ListStrategyFillFlows :many
-- Every fill of a strategy, oldest first (restart-safe risk seed, approved 2026-12-20).
SELECT side, price, qty, fee, fee_asset, ts FROM fills
WHERE strategy_id = sqlc.arg(strategy_id)
ORDER BY ts, id;
