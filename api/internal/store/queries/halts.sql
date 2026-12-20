-- name: InsertHaltEvent :exec
INSERT INTO halt_events (action, reason, user_id) VALUES ($1, $2, $3);

-- name: LatestHaltEvent :one
SELECT action, reason FROM halt_events ORDER BY id DESC LIMIT 1;
