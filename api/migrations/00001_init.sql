-- +goose Up

-- Money, prices, quantities and fees are NUMERIC(38,18). Never float.
-- Every timestamp is TIMESTAMPTZ stored in UTC.
-- Enumerations are text + CHECK; the allowed values are the §C1 vocabulary.

CREATE TABLE users (
    id            uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    email         text        NOT NULL CHECK (length(email) BETWEEN 3 AND 320),
    password_hash text        NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_email_lower_key ON users (lower(email));

CREATE TABLE strategies (
    id                    uuid          PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id               uuid          NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name                  text          NOT NULL CHECK (length(name) BETWEEN 1 AND 100),
    kind                  text          NOT NULL CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml')),
    symbol                text          NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval              text          NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    mode                  text          NOT NULL DEFAULT 'paper' CHECK (mode IN ('paper', 'live')),
    params                jsonb         NOT NULL DEFAULT '{}'::jsonb,
    risk_limits           jsonb         NOT NULL,
    initial_quote_balance numeric(38,18) NOT NULL CHECK (initial_quote_balance > 0),
    state                 text          NOT NULL DEFAULT 'stopped'
                                        CHECK (state IN ('stopped', 'starting', 'running', 'stopping', 'error')),
    state_message         text,
    created_at            timestamptz   NOT NULL DEFAULT now(),
    updated_at            timestamptz   NOT NULL DEFAULT now(),
    UNIQUE (user_id, name)
);

CREATE TABLE orders (
    client_order_id   text           PRIMARY KEY CHECK (client_order_id ~ '^[A-Za-z0-9_-]{1,36}$'),
    exchange_order_id text,
    strategy_id       uuid           REFERENCES strategies (id) ON DELETE SET NULL,
    symbol            text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    side              text           NOT NULL CHECK (side IN ('buy', 'sell')),
    order_type        text           NOT NULL CHECK (order_type IN ('limit', 'limit_maker', 'market')),
    time_in_force     text           NOT NULL CHECK (time_in_force IN ('gtc', 'ioc', 'fok')),
    price             numeric(38,18) CHECK (price IS NULL OR price > 0),
    qty               numeric(38,18) NOT NULL CHECK (qty > 0),
    filled_qty        numeric(38,18) NOT NULL DEFAULT 0 CHECK (filled_qty >= 0),
    avg_fill_price    numeric(38,18) CHECK (avg_fill_price IS NULL OR avg_fill_price > 0),
    status            text           NOT NULL CHECK (status IN ('pending_new', 'new', 'partially_filled',
                                                                'filled', 'canceled', 'rejected', 'expired')),
    mode              text           NOT NULL CHECK (mode IN ('paper', 'live')),
    reject_reason     text,
    created_at        timestamptz    NOT NULL,
    updated_at        timestamptz    NOT NULL,
    CHECK (filled_qty <= qty),
    CHECK (order_type = 'market' OR price IS NOT NULL)
);
CREATE INDEX orders_strategy_created_idx ON orders (strategy_id, created_at DESC);
CREATE INDEX orders_open_idx ON orders (status)
    WHERE status IN ('pending_new', 'new', 'partially_filled');

CREATE TABLE fills (
    id              bigint         GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    client_order_id text           NOT NULL REFERENCES orders (client_order_id) ON DELETE RESTRICT,
    fill_id         text           NOT NULL,
    strategy_id     uuid           REFERENCES strategies (id) ON DELETE SET NULL,
    symbol          text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    side            text           NOT NULL CHECK (side IN ('buy', 'sell')),
    price           numeric(38,18) NOT NULL CHECK (price > 0),
    qty             numeric(38,18) NOT NULL CHECK (qty > 0),
    fee             numeric(38,18) NOT NULL CHECK (fee >= 0),
    fee_asset       text           NOT NULL CHECK (fee_asset ~ '^[A-Z0-9]{2,10}$'),
    liquidity       text           NOT NULL CHECK (liquidity IN ('maker', 'taker')),
    mode            text           NOT NULL CHECK (mode IN ('paper', 'live')),
    ts              timestamptz    NOT NULL,
    created_at      timestamptz    NOT NULL DEFAULT now(),
    UNIQUE (client_order_id, fill_id)
);
CREATE INDEX fills_strategy_ts_idx ON fills (strategy_id, ts DESC);

CREATE TABLE positions (
    strategy_id     uuid           NOT NULL REFERENCES strategies (id) ON DELETE CASCADE,
    symbol          text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    qty             numeric(38,18) NOT NULL CHECK (qty >= 0),
    avg_entry_price numeric(38,18) NOT NULL CHECK (avg_entry_price >= 0),
    realized_pnl    numeric(38,18) NOT NULL DEFAULT 0,
    fees_paid_quote numeric(38,18) NOT NULL DEFAULT 0 CHECK (fees_paid_quote >= 0),
    updated_at      timestamptz    NOT NULL,
    PRIMARY KEY (strategy_id, symbol)
);

-- Closed candles only.
CREATE TABLE candles (
    symbol       text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval     text           NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    open_time    timestamptz    NOT NULL,
    close_time   timestamptz    NOT NULL,
    open         numeric(38,18) NOT NULL,
    high         numeric(38,18) NOT NULL,
    low          numeric(38,18) NOT NULL,
    close        numeric(38,18) NOT NULL,
    volume       numeric(38,18) NOT NULL,
    quote_volume numeric(38,18) NOT NULL,
    trades       bigint         NOT NULL CHECK (trades >= 0),
    PRIMARY KEY (symbol, interval, open_time),
    CHECK (close_time > open_time),
    CHECK (low <= high)
);

CREATE TABLE backtest_runs (
    id                uuid           PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id           uuid           NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind              text           NOT NULL CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml')),
    symbol            text           NOT NULL CHECK (symbol ~ '^[A-Z0-9]{5,20}$'),
    interval          text           NOT NULL CHECK (interval IN ('1m', '5m', '15m', '1h', '4h', '1d')),
    params            jsonb          NOT NULL DEFAULT '{}'::jsonb,
    risk_limits       jsonb          NOT NULL,
    start_time        timestamptz    NOT NULL,
    end_time          timestamptz    NOT NULL,
    initial_quote     numeric(38,18) NOT NULL CHECK (initial_quote > 0),
    fee_maker_bps     numeric(38,18) NOT NULL CHECK (fee_maker_bps >= 0),
    fee_taker_bps     numeric(38,18) NOT NULL CHECK (fee_taker_bps >= 0),
    slippage_bps      numeric(38,18) NOT NULL CHECK (slippage_bps >= 0),
    status            text           NOT NULL DEFAULT 'queued'
                                     CHECK (status IN ('queued', 'running', 'done', 'failed', 'canceled')),
    processed_candles bigint         NOT NULL DEFAULT 0 CHECK (processed_candles >= 0),
    total_candles     bigint         NOT NULL DEFAULT 0 CHECK (total_candles >= 0),
    metrics           jsonb,
    error             text,
    created_at        timestamptz    NOT NULL DEFAULT now(),
    started_at        timestamptz,
    finished_at       timestamptz,
    CHECK (end_time > start_time)
);
CREATE INDEX backtest_runs_user_created_idx ON backtest_runs (user_id, created_at DESC);
CREATE INDEX backtest_runs_queued_idx ON backtest_runs (created_at) WHERE status = 'queued';

CREATE TABLE backtest_equity (
    run_id uuid           NOT NULL REFERENCES backtest_runs (id) ON DELETE CASCADE,
    ts     timestamptz    NOT NULL,
    equity numeric(38,18) NOT NULL,
    PRIMARY KEY (run_id, ts)
);

CREATE TABLE backtest_fills (
    run_id          uuid           NOT NULL REFERENCES backtest_runs (id) ON DELETE CASCADE,
    seq             integer        NOT NULL CHECK (seq >= 0),
    client_order_id text           NOT NULL,
    side            text           NOT NULL CHECK (side IN ('buy', 'sell')),
    price           numeric(38,18) NOT NULL CHECK (price > 0),
    qty             numeric(38,18) NOT NULL CHECK (qty > 0),
    fee             numeric(38,18) NOT NULL CHECK (fee >= 0),
    fee_asset       text           NOT NULL,
    liquidity       text           NOT NULL CHECK (liquidity IN ('maker', 'taker')),
    ts              timestamptz    NOT NULL,
    PRIMARY KEY (run_id, seq)
);

-- Audit log of every EngineEvent the API received (§C4). (engine_run_id, seq) makes inserts idempotent.
CREATE TABLE engine_events (
    id            bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    engine_run_id text        NOT NULL,
    seq           bigint      NOT NULL CHECK (seq > 0),
    kind          text        NOT NULL CHECK (kind IN ('order_update', 'fill', 'position', 'strategy_status',
                                                       'signal', 'risk_rejected', 'halted', 'resumed')),
    payload       jsonb       NOT NULL,
    ts            timestamptz NOT NULL,
    received_at   timestamptz NOT NULL DEFAULT now(),
    UNIQUE (engine_run_id, seq)
);
CREATE INDEX engine_events_ts_idx ON engine_events (ts DESC);

CREATE TABLE halt_events (
    id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    action     text        NOT NULL CHECK (action IN ('halt', 'resume')),
    reason     text        NOT NULL,
    user_id    uuid        REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

-- Trade-only exchange API keys, AES-256-GCM encrypted by the API (step 10).
-- Each *_enc column holds nonce (12 bytes) || ciphertext || tag (16 bytes).
-- CHECK (testnet) is deliberate: this plan never stores mainnet keys.
CREATE TABLE exchange_credentials (
    id             uuid        PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id        uuid        NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    exchange       text        NOT NULL CHECK (exchange IN ('binance')),
    label          text        NOT NULL CHECK (length(label) BETWEEN 1 AND 100),
    testnet        boolean     NOT NULL DEFAULT true CHECK (testnet),
    api_key_enc    bytea       NOT NULL CHECK (length(api_key_enc) > 28),
    api_secret_enc bytea       NOT NULL CHECK (length(api_secret_enc) > 28),
    key_version    integer     NOT NULL DEFAULT 1 CHECK (key_version > 0),
    created_at     timestamptz NOT NULL DEFAULT now(),
    UNIQUE (user_id, exchange, label)
);

-- +goose Down
DROP TABLE exchange_credentials;
DROP TABLE halt_events;
DROP TABLE engine_events;
DROP TABLE backtest_fills;
DROP TABLE backtest_equity;
DROP TABLE backtest_runs;
DROP TABLE candles;
DROP TABLE positions;
DROP TABLE fills;
DROP TABLE orders;
DROP TABLE strategies;
DROP TABLE users;
