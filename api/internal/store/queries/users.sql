-- name: GetUserByEmail :one
SELECT * FROM users WHERE lower(email) = lower(sqlc.arg(email));

-- name: InsertUserIfNone :execrows
INSERT INTO users (email, password_hash)
SELECT sqlc.arg(email), sqlc.arg(password_hash)
WHERE NOT EXISTS (SELECT 1 FROM users);
