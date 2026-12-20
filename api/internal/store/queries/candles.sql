-- name: UpsertCandle :exec
INSERT INTO candles (symbol, interval, open_time, close_time, open, high, low, close, volume, quote_volume, trades)
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
ON CONFLICT (symbol, interval, open_time) DO UPDATE
SET close_time = EXCLUDED.close_time, open = EXCLUDED.open, high = EXCLUDED.high, low = EXCLUDED.low,
    close = EXCLUDED.close, volume = EXCLUDED.volume, quote_volume = EXCLUDED.quote_volume,
    trades = EXCLUDED.trades;

-- name: ListCandles :many
SELECT * FROM candles
WHERE symbol = sqlc.arg(symbol) AND interval = sqlc.arg(interval)
  AND open_time >= sqlc.arg(start_time) AND open_time < sqlc.arg(end_time)
ORDER BY open_time
LIMIT sqlc.arg(lim);

-- name: ListCandleCloses :many
-- Closes of candles closing in [start_time, end_time), oldest first (risk seed marks).
SELECT close_time, close FROM candles
WHERE symbol = sqlc.arg(symbol) AND interval = sqlc.arg(interval)
  AND close_time >= sqlc.arg(start_time) AND close_time < sqlc.arg(end_time)
ORDER BY open_time;
