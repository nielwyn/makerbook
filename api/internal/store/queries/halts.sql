-- name: InsertHaltEvent :exec
INSERT INTO halt_events (action, reason, user_id) VALUES ($1, $2, $3);
