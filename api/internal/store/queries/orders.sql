-- name: GetOrderForUpdate :one
SELECT * FROM orders WHERE client_order_id = $1 FOR UPDATE;

-- name: InsertOrder :execrows
INSERT INTO orders (client_order_id, exchange_order_id, strategy_id, symbol, side, order_type, time_in_force,
                    price, qty, filled_qty, avg_fill_price, status, mode, reject_reason, created_at, updated_at)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
ON CONFLICT (client_order_id) DO NOTHING;

-- name: UpdateOrder :exec
UPDATE orders
SET exchange_order_id = COALESCE(sqlc.narg(exchange_order_id), exchange_order_id),
    strategy_id       = COALESCE(sqlc.narg(strategy_id), strategy_id),
    price             = sqlc.narg(price),
    qty               = sqlc.arg(qty),
    filled_qty        = sqlc.arg(filled_qty),
    avg_fill_price    = sqlc.narg(avg_fill_price),
    status            = sqlc.arg(status),
    reject_reason     = sqlc.narg(reject_reason),
    updated_at        = sqlc.arg(updated_at)
WHERE client_order_id = sqlc.arg(client_order_id);

-- name: ListOpenOrderIDs :many
SELECT client_order_id FROM orders
WHERE status IN ('pending_new', 'new', 'partially_filled')
ORDER BY client_order_id;

-- name: ListOpenClientOrderIDs :many
SELECT client_order_id, status FROM orders
WHERE strategy_id = $1 AND status IN ('pending_new', 'new', 'partially_filled')
ORDER BY client_order_id;

-- name: ListOrders :many
SELECT o.* FROM orders o
JOIN strategies s ON s.id = o.strategy_id
WHERE s.user_id = sqlc.arg(user_id)
  AND (sqlc.narg(strategy_id)::uuid IS NULL OR o.strategy_id = sqlc.narg(strategy_id)::uuid)
  AND (sqlc.narg(status)::text IS NULL OR o.status = sqlc.narg(status)::text)
  AND (sqlc.narg(cursor_ts)::timestamptz IS NULL
       OR (o.created_at, o.client_order_id) < (sqlc.narg(cursor_ts)::timestamptz, sqlc.narg(cursor_pk)::text))
ORDER BY o.created_at DESC, o.client_order_id DESC
LIMIT sqlc.arg(lim);
