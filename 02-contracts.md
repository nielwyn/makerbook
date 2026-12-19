# Step 02 — Contracts: proto, domain crate, schema — DONE (commit "step 02")
Built: proto/engine.proto (C5), api/migrations/00001_init.sql (C6), engine workspace + engine/crates/domain (C2, C3 MarketData/Exchange). Contract docs: contracts/C1-vocab, C2-domain, C3-traits, C4-events-db, C7-http-ws, C8-env.

Re-run only if broken. Acceptance:
```
protoc --proto_path=proto --descriptor_set_out=/dev/null proto/engine.proto
# dev DB per 01 §10, then goose up → down-to 0 → up; 12 public tables excluding goose_db_version
cd engine && cargo fmt --check && cargo clippy -p makerbook-domain --all-targets -- -D warnings && cargo test -p makerbook-domain
cd engine && cargo tree -p makerbook-domain -e normal --depth 1   # only async-trait, futures-core, rust_decimal, serde, thiserror, uuid
```
Notes from execution: rust_decimal "serde" also accepts JSON numbers on input (always serializes strings); strict string-only input = follow-up, not a contract change.
