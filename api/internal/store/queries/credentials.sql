-- name: InsertCredential :one
INSERT INTO exchange_credentials (id, user_id, exchange, label, testnet, api_key_enc, api_secret_enc, key_version)
VALUES (sqlc.arg(id), sqlc.arg(user_id), sqlc.arg(exchange), sqlc.arg(label), true,
        sqlc.arg(api_key_enc), sqlc.arg(api_secret_enc), sqlc.arg(key_version))
RETURNING id, user_id, exchange, label, testnet, created_at;

-- name: ListCredentials :many
SELECT id, user_id, exchange, label, testnet, created_at
FROM exchange_credentials
WHERE user_id = sqlc.arg(user_id)
ORDER BY created_at DESC, id DESC;

-- name: DeleteCredential :execrows
DELETE FROM exchange_credentials WHERE user_id = sqlc.arg(user_id) AND id = sqlc.arg(id);

-- name: NewestCredential :one
SELECT * FROM exchange_credentials
WHERE user_id = sqlc.arg(user_id) AND exchange = sqlc.arg(exchange)
ORDER BY created_at DESC, id DESC
LIMIT 1;

-- name: NewestCredentialOwner :one
SELECT user_id FROM exchange_credentials
WHERE exchange = sqlc.arg(exchange)
ORDER BY created_at DESC, id DESC
LIMIT 1;
