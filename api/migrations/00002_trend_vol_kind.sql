-- Approved 2026-12-20 (additive): strategy kind 'trend_vol' (C1/C2) and Position.other_fees (C2
-- fee accounting: fees in a third asset such as BNB, unconverted, asset -> decimal string).
-- The kind CHECKs of 00001 are unnamed, so Postgres named them <table>_kind_check.

-- +goose Up
ALTER TABLE strategies DROP CONSTRAINT strategies_kind_check;
ALTER TABLE strategies ADD CONSTRAINT strategies_kind_check
    CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml', 'trend_vol'));

ALTER TABLE backtest_runs DROP CONSTRAINT backtest_runs_kind_check;
ALTER TABLE backtest_runs ADD CONSTRAINT backtest_runs_kind_check
    CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml', 'trend_vol'));

ALTER TABLE positions ADD COLUMN other_fees jsonb NOT NULL DEFAULT '{}'::jsonb
    CHECK (jsonb_typeof(other_fees) = 'object');

-- +goose Down
ALTER TABLE positions DROP COLUMN other_fees;

-- Down fails (by design) while trend_vol rows exist: delete or convert them first.
ALTER TABLE backtest_runs DROP CONSTRAINT backtest_runs_kind_check;
ALTER TABLE backtest_runs ADD CONSTRAINT backtest_runs_kind_check
    CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml'));

ALTER TABLE strategies DROP CONSTRAINT strategies_kind_check;
ALTER TABLE strategies ADD CONSTRAINT strategies_kind_check
    CHECK (kind IN ('dca', 'ema_cross_rsi', 'ml'));
