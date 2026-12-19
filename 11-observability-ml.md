# Step 11 — Observability (Prometheus metrics + Grafana dashboard) and optional ONNX ML strategy

## Goal
/metrics endpoints on engine and API with the metrics below, Prometheus config + Grafana dashboard JSON; an optional `ml` strategy behind cargo feature `ml` (off by default) using ONNX via `ort`, plus an offline Python walk-forward training script.

## Depends on
- Steps 07 and 08b merged: `cd engine && cargo test --workspace` · `cd api && go test ./...`
- contracts/C2-domain.md (Candle, Signal, StrategyKind), C3-traits.md (Strategy), C8-env.md (MAKERBOOK_METRICS_LISTEN)
- Notes from 08b: export grpcclient.BadEvents() as makerbook_api_bad_events_total; API packages: internal/{httpapi,grpcclient,ws,jobs,dto,testengine}; route patterns come from httpapi/router.go.
- Test-only env var introduced here: MAKERBOOK_TEST_ONNX_MODEL (path to a model for the ignored ML test).

## Context
Engine metrics (prometheus crate; serve GET /metrics on MAKERBOOK_METRICS_LISTEN with a minimal tokio TcpListener HTTP/1.1 responder; unset → no listener):
- makerbook_tick_to_order_seconds (histogram; closed candle received → executor submit returned; buckets 0.0005…1)
- makerbook_ws_lag_seconds (histogram; local receive time − event time E from Binance)
- makerbook_ws_reconnects_total{stream}
- makerbook_orders_total{mode,status} · makerbook_fills_total{mode,liquidity} · makerbook_risk_rejections_total{code}
- makerbook_event_seq (gauge) · makerbook_halted (gauge 0/1) · makerbook_strategies_running (gauge)
API metrics (prometheus/client_golang on MAKERBOOK_METRICS_LISTEN, separate from the API listener):
- makerbook_api_http_requests_total{route,method,status} (route = ServeMux pattern, never raw path) · makerbook_api_http_request_duration_seconds{route}
- makerbook_api_engine_connected (gauge) · makerbook_api_event_stream_reconnects_total · makerbook_api_ws_clients (gauge) · makerbook_api_backtests_total{status} · makerbook_api_events_persisted_total{kind}
Floats are fine here (metrics, not money); comment once per file. No labels with unbounded cardinality (no ids, no symbols beyond the configured ones).
Grafana dashboard: panels for tick→order p50/p99, WS lag p99, reconnects rate, orders/fills rate by status/liquidity, risk rejections by code, halted, engine connected, HTTP p99 by route, WS clients.

ML strategy (feature `ml` on makerbook-strategy; build_strategy("ml") without the feature → Unsupported("ml") as before):
- MlParams (serde, deny_unknown_fields): model_path: String, window: u32 (≥ 20), buy_threshold: Decimal, sell_threshold: Decimal (0 < sell < buy < 1), quote_amount: Decimal (> 0). Lives in makerbook-strategy (not domain; params travel as JSON).
- Features per closed candle (f32, allowed: ML inputs), computed from the last `window` candles in this exact order: log returns of close (window−1 values), RSI(14)/100, EMA(9)/EMA(21) − 1, ATR(14)/close, volume / mean volume(window). Implemented in ml/features.rs as a pure fn, unit-tested without ort.
- Model: input "features" [1, n] f32, output "p_up" [1, 1] f32. on_candle: p ≥ buy_threshold and flat → buy QuoteAmount passive; p ≤ sell_threshold and holding → sell ClosePosition urgent. reason "ml p_up <p 4dp>". Model loaded once in new(); inference errors → no signal + tracing warn (rate-limited).
- Determinism: same model + inputs → same outputs on the same machine; backtests with ml are deterministic per machine (document).
- Python (offline, not run in CI): ml/train.py — reads Binance dump zips from MAKERBOOK_DATA_DIR, builds the identical features, labels = next-candle close > close, walk-forward validation only (rolling train/test windows, no shuffling, no future leakage), prints per-fold metrics, exports ONNX with the input/output names above. ml/requirements.txt pinned. ml/README.md: 5 lines on usage.

## Files
- engine/Cargo.toml — modify — workspace deps prometheus 0.14 (default-features=false), ort 2 (optional), and members unchanged
- engine/bin/engine/src/{metrics.rs, main.rs, runtime.rs, server.rs} — new/modify — registry, HTTP responder, instrumentation
- engine/crates/market/src/binance/ws.rs — modify — lag + reconnect metrics via a callback/trait injected from bin (market crate must not depend on prometheus): `pub trait WsObserver: Send + Sync { fn on_lag_ms(&self, ms: i64); fn on_reconnect(&self, stream: &str); }` with a no-op default
- engine/crates/strategy/{Cargo.toml, src/ml/{mod.rs,features.rs,model.rs}, src/build.rs} — new/modify — feature `ml`
- api/internal/metrics/metrics.go (+_test) — new; api/internal/httpapi/middleware.go, api/internal/grpcclient/events.go, api/internal/ws/hub.go, api/internal/jobs/backtests.go, api/cmd/api/main.go — modify — instrumentation + metrics listener
- deploy/prometheus.yml — new — scrape engine:9100 and api:9101 (compose names; step 12 uses them)
- deploy/grafana/provisioning/{datasources/prometheus.yml, dashboards/dashboards.yml} + deploy/grafana/dashboards/makerbook.json — new
- ml/{train.py, requirements.txt, README.md} — new
Deps: Rust prometheus, ort (optional, feature ml only); Go github.com/prometheus/client_golang; Python numpy, pandas, scikit-learn, skl2onnx (pinned in requirements.txt; offline only).

## Interfaces
```rust
// engine bin metrics.rs
pub struct EngineMetrics; impl EngineMetrics { pub fn new() -> Self; pub fn registry(&self) -> &prometheus::Registry; /* typed fields per metric */ }
pub async fn serve_metrics(addr: std::net::SocketAddr, registry: prometheus::Registry, shutdown: impl std::future::Future<Output = ()>) -> std::io::Result<()>;
// strategy::ml (cfg(feature = "ml"))
pub struct MlParams { pub model_path: String, pub window: u32, pub buy_threshold: Decimal, pub sell_threshold: Decimal, pub quote_amount: Decimal }
impl MlParams { pub fn validate(&self) -> Result<(), StrategyError>; }
pub fn features(candles: &[Candle]) -> Option<Vec<f32>>;   // None if fewer than window candles; always compiled (no ort needed)
pub struct MlStrategy; impl MlStrategy { pub fn new(id: StrategyId, symbol: Symbol, interval: Interval, params: MlParams) -> Result<Self, StrategyError>; }
```
```go
// api/internal/metrics
type Metrics struct{ /* collectors */ }; func New(reg prometheus.Registerer) *Metrics
func (m *Metrics) HTTPMiddleware(pattern string, next http.Handler) http.Handler
func Serve(ctx context.Context, addr string, reg *prometheus.Registry) error
```
(features() is compiled without the `ml` feature so its tests always run.)

## Tasks
1. Engine metrics registry + responder + tests (GET /metrics returns text format with every metric name; other paths 404).
2. Instrument runtime/server/ws (WsObserver) + test that a fake candle → submit increments the histogram count.
3. API metrics + middleware (route pattern labels) + tests (scrape after requests shows counts; no raw ids in labels).
4. deploy/prometheus.yml + Grafana provisioning + dashboard JSON (valid JSON; every panel expr references an existing metric name; checked by the python loop in Acceptance (jq is not installed; use python3)).
5. features() + tests (hand-computed small window; too few candles → None; deterministic).
6. MlParams + MlStrategy behind `ml` + build_strategy wiring + #[ignore] test with MAKERBOOK_TEST_ONNX_MODEL.
7. ml/train.py + requirements + README (python -m py_compile only).
8. Full checks.

## Acceptance
```
cd engine && cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
cd engine && cargo check -p makerbook-strategy --features ml
test "$(cd engine && cargo tree -p makerbook-strategy -e normal | grep -c ' ort v')" = 0     # ort absent without the feature
cd api && test -z "$(gofmt -l .)" && go vet ./... && go test ./...
python3 -m json.tool deploy/grafana/dashboards/makerbook.json >/dev/null
python3 - <<'PY'   # prints nothing when every dashboard metric exists in code
import json, re, pathlib
found = set()
def walk(o):
    if isinstance(o, dict):
        if isinstance(o.get("expr"), str):
            found.update(re.sub(r"_(bucket|sum|count)$", "", m) for m in re.findall(r"makerbook_[a-z_]+", o["expr"]))
        for v in o.values(): walk(v)
    elif isinstance(o, list):
        for v in o: walk(v)
walk(json.load(open("deploy/grafana/dashboards/makerbook.json")))
src = "".join(p.read_text() for d in ("engine/bin/engine/src", "api/internal/metrics") for p in pathlib.Path(d).rglob("*") if p.is_file())
for m in sorted(found):
    if m not in src: print("MISSING", m)
if not found: print("MISSING no metrics found in dashboard")
PY
python3 -m py_compile ml/train.py
```
Smoke (run + report): engine with MAKERBOOK_METRICS_LISTEN=127.0.0.1:9100 → `curl -s 127.0.0.1:9100/metrics | grep makerbook_halted`.

## Out of scope
Alerting rules · tracing/OTLP · training in CI · shipping a model file · changing strategy semantics for dca/ema_cross_rsi.
