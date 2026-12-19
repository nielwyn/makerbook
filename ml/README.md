# ml — offline training for the optional `ml` strategy
1. `python3 -m venv .venv && .venv/bin/pip install -r ml/requirements.txt` (offline tooling, never in CI).
2. Import 1m dumps into `MAKERBOOK_DATA_DIR` (step 05 import tool), then `MAKERBOOK_DATA_DIR=./data .venv/bin/python ml/train.py --symbol BTCUSDT --interval 1h --window 32 --out model.onnx`.
3. Read the walk-forward fold table (rolling train/test, no shuffling); do not use a model that fails to beat the base rate out of sample.
4. Build the engine with `cargo build -p makerbook-engine --features makerbook-strategy/ml`, start kind `ml` with `{"model_path":"model.onnx","window":32,"buy_threshold":"0.6","sell_threshold":"0.4","quote_amount":"100"}`.
5. Features mirror `engine/crates/strategy/src/ml/features.rs`; results are deterministic per machine. Test: `MAKERBOOK_TEST_ONNX_MODEL=model.onnx cargo test -p makerbook-strategy --features ml -- --ignored` (window 20 model).
