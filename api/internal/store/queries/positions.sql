-- name: UpsertPosition :execrows
INSERT INTO positions (strategy_id, symbol, qty, avg_entry_price, realized_pnl, fees_paid_quote, updated_at, other_fees)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
ON CONFLICT (strategy_id, symbol) DO UPDATE
SET qty = EXCLUDED.qty, avg_entry_price = EXCLUDED.avg_entry_price, realized_pnl = EXCLUDED.realized_pnl,
    fees_paid_quote = EXCLUDED.fees_paid_quote, updated_at = EXCLUDED.updated_at, other_fees = EXCLUDED.other_fees
WHERE positions.updated_at <= EXCLUDED.updated_at;

-- name: GetPosition :one
SELECT * FROM positions WHERE strategy_id = $1 AND symbol = $2;

-- name: ListPositions :many
SELECT p.* FROM positions p
JOIN strategies s ON s.id = p.strategy_id
WHERE s.user_id = $1
ORDER BY p.strategy_id, p.symbol;
