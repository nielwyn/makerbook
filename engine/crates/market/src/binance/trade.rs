//! Binance spot trading client: signed REST (HMAC-SHA256), server-time sync, idempotent
//! submit, and the [`MarketData`] + [`Exchange`] traits. By default only the testnet hosts in
//! [`ALLOWED_HOSTS`] are accepted. Mainnet (approved 2026-12-20) only through
//! [`BinanceTestnetConfig::for_venue`] with a [`Venue::Mainnet`] (double env opt-in); its hosts
//! live in [`super::venue`]. No fund movement in either venue.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use makerbook_domain::{
    Balance, BookSnapshot, Candle, ClientOrderId, Decimal, Exchange, ExchangeError, Fill, Interval,
    MarketData, MarketStream, Order, OrderRequest, OrderType, Side, StreamKind, Symbol,
    SymbolFilters, SymbolRules, TsMs,
};
use serde::Deserialize;

pub use super::parse::parse_execution_report;
use super::parse::{self, ExchangeOrder};
use super::sign::sign_query;
use super::venue::{self, ApiRestrictions, Venue};
use super::{BinanceConfig, BinanceMarketData};
use crate::MarketError;

const ENV_REST_URL: &str = "MAKERBOOK_BINANCE_TESTNET_REST_URL";
const ENV_WS_URL: &str = "MAKERBOOK_BINANCE_TESTNET_WS_URL";
const DEFAULT_REST_URL: &str = "https://testnet.binance.vision";
const DEFAULT_WS_URL: &str = "wss://stream.testnet.binance.vision";
const DEFAULT_WS_API_URL: &str = "wss://ws-api.testnet.binance.vision/ws-api/v3";
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// Hosts the trading client may talk to (01 §9). Anything else is rejected at construction.
pub const ALLOWED_HOSTS: [&str; 3] = [
    "testnet.binance.vision",
    "stream.testnet.binance.vision",
    "ws-api.testnet.binance.vision",
];
pub(crate) const RECV_WINDOW_MS: u64 = 5_000;
/// Server-time offset is refreshed this often.
const TIME_SYNC_EVERY: Duration = Duration::from_secs(600);
const DAY_MS: i64 = 86_400_000;
/// myTrades accepts at most a 24 h window; we never look back further than this.
const MAX_FILL_LOOKBACK_MS: i64 = 7 * DAY_MS;
const MY_TRADES_LIMIT: usize = 1000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Trade-only testnet API credentials. Debug never prints them.
#[derive(Clone, PartialEq, Eq)]
pub struct TestnetCredentials {
    /// API key (secret).
    pub api_key: String,
    /// API secret (secret).
    pub api_secret: String,
}

impl std::fmt::Debug for TestnetCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestnetCredentials")
            .field("api_key", &"***")
            .field("api_secret", &"***")
            .finish()
    }
}

/// Endpoints and timeouts for [`BinanceTestnet`].
#[derive(Debug, Clone)]
pub struct BinanceTestnetConfig {
    /// REST base (MAKERBOOK_BINANCE_TESTNET_REST_URL, default `https://testnet.binance.vision`).
    pub rest_url: String,
    /// Market-data stream base (MAKERBOOK_BINANCE_TESTNET_WS_URL, default
    /// `wss://stream.testnet.binance.vision`).
    pub ws_url: String,
    /// WebSocket API (user-data stream), `wss://ws-api.testnet.binance.vision/ws-api/v3`.
    pub ws_api_url: String,
    /// Per-request (and WS connect) timeout.
    pub request_timeout_ms: u64,
    /// Which host allow-list applies. Testnet unless built by [`Self::for_venue`] with a
    /// mainnet opt-in.
    pub venue: Venue,
}

impl BinanceTestnetConfig {
    /// Reads the C8 testnet variables (defaults above), timeout 10 s, and checks the hosts.
    pub fn from_env() -> Result<Self, MarketError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Testnet: [`Self::from_env`]. Mainnet: the fixed hosts of [`super::venue`] (no env
    /// override), timeout 10 s.
    pub fn for_venue(v: Venue) -> Result<Self, MarketError> {
        match v {
            Venue::Testnet => Self::from_env(),
            Venue::Mainnet(_) => {
                let cfg = Self {
                    rest_url: venue::MAINNET_REST_URL.to_string(),
                    ws_url: venue::MAINNET_WS_URL.to_string(),
                    ws_api_url: venue::MAINNET_WS_API_URL.to_string(),
                    request_timeout_ms: DEFAULT_TIMEOUT_MS,
                    venue: v,
                };
                cfg.validate()?;
                Ok(cfg)
            }
        }
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, MarketError> {
        let cfg = Self {
            rest_url: get(ENV_REST_URL).unwrap_or_else(|| DEFAULT_REST_URL.to_string()),
            ws_url: get(ENV_WS_URL).unwrap_or_else(|| DEFAULT_WS_URL.to_string()),
            ws_api_url: DEFAULT_WS_API_URL.to_string(),
            request_timeout_ms: DEFAULT_TIMEOUT_MS,
            venue: Venue::Testnet,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), MarketError> {
        let hosts: &[&str] = match self.venue {
            Venue::Testnet => &ALLOWED_HOSTS,
            Venue::Mainnet(_) => &venue::MAINNET_HOSTS,
        };
        check_host("rest_url", &self.rest_url, "https", hosts)?;
        check_host("ws_url", &self.ws_url, "wss", hosts)?;
        check_host("ws_api_url", &self.ws_api_url, "wss", hosts)?;
        if self.request_timeout_ms == 0 {
            return Err(MarketError::Config("request_timeout_ms must be > 0".into()));
        }
        Ok(())
    }
}

/// `url` must use `scheme` and a host from `hosts` (the venue's allow-list).
fn check_host(field: &str, url: &str, scheme: &str, hosts: &[&str]) -> Result<(), MarketError> {
    let parsed = reqwest::Url::parse(url)
        .map_err(|_| MarketError::Config(format!("{field}: invalid url")))?;
    if parsed.scheme() != scheme {
        return Err(MarketError::Config(format!(
            "{field}: scheme must be {scheme}"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(MarketError::Config(format!(
            "{field}: userinfo not allowed"
        )));
    }
    match parsed.host_str() {
        Some(h) if hosts.contains(&h) => Ok(()),
        Some(h) => Err(MarketError::Config(format!(
            "{field}: host {h} is not an allowed Binance host for this venue"
        ))),
        None => Err(MarketError::Config(format!("{field}: missing host"))),
    }
}

pub(crate) fn local_now_ms() -> TsMs {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Offset between Binance server time and the local clock.
#[derive(Debug, Default)]
pub(crate) struct TimeSync {
    /// (server − local ms, when measured: monotonic and wall ms). None = never synced / must
    /// resync.
    state: Mutex<Option<(i64, Instant, TsMs)>>,
}

impl TimeSync {
    pub(crate) fn current(&self) -> Option<i64> {
        self.current_at(Instant::now(), local_now_ms())
    }

    /// The offset while it is younger than [`TIME_SYNC_EVERY`] on both clocks: the monotonic
    /// clock stops while the host is suspended, the wall clock does not (and may be stepped),
    /// so a long suspend or a clock step forces a resync.
    fn current_at(&self, now: Instant, wall_ms: TsMs) -> Option<i64> {
        let every_ms = i64::try_from(TIME_SYNC_EVERY.as_millis()).unwrap_or(i64::MAX);
        lock(&self.state)
            .filter(|(_, at, wall)| {
                let wall_age = wall_ms.saturating_sub(*wall);
                now.saturating_duration_since(*at) < TIME_SYNC_EVERY
                    && (0..every_ms).contains(&wall_age)
            })
            .map(|(o, _, _)| o)
    }

    fn set(&self, offset: i64) {
        *lock(&self.state) = Some((offset, Instant::now(), local_now_ms()));
    }

    fn invalidate(&self) {
        *lock(&self.state) = None;
    }
}

/// Binance spot REST request-weight limit per minute (exchangeInfo REQUEST_WEIGHT).
const WEIGHT_LIMIT_1M: u32 = 6_000;
/// Binance spot order limits (exchangeInfo ORDERS): per 10 s and per day.
const ORDER_LIMIT_10S: u32 = 100;
const ORDER_LIMIT_1D: u32 = 200_000;
/// Share of a limit (percent) at which the gate pauses requests until the window rolls over.
const PAUSE_AT_PCT: u32 = 90;
/// Pause after a 429 without Retry-After.
const DEFAULT_429_PAUSE: Duration = Duration::from_secs(60);
/// Ban assumed after a 418 without Retry-After.
const DEFAULT_418_PAUSE: Duration = Duration::from_secs(120);

/// What a signed request does, for the [`RateGate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReqKind {
    /// Places an order (counts against the order limits).
    Order,
    /// Cancels an order: allowed through a 429 back-off (weight 1, needed to get flat), never
    /// through a 418 ban.
    Cancel,
    /// Anything else.
    Other,
}

/// Usage reported by one response (X-MBX-USED-WEIGHT-1M, X-MBX-ORDER-COUNT-10S/-1D).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) status: u16,
    pub(crate) retry_after: Option<Duration>,
    pub(crate) weight_1m: Option<u32>,
    pub(crate) orders_10s: Option<u32>,
    pub(crate) orders_1d: Option<u32>,
}

impl Usage {
    fn from_headers(status: u16, h: &reqwest::header::HeaderMap) -> Self {
        let num = |name: &str| {
            h.get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        let n32 = |name: &str| num(name).map(|v| u32::try_from(v).unwrap_or(u32::MAX));
        Self {
            status,
            retry_after: num("retry-after").map(Duration::from_secs),
            weight_1m: n32("x-mbx-used-weight-1m"),
            orders_10s: n32("x-mbx-order-count-10s"),
            orders_1d: n32("x-mbx-order-count-1d"),
        }
    }
}

/// End of a pause on both clocks. The pause is over once either says so: the monotonic clock
/// stops while the host is suspended (the wall clock keeps going), and the wall clock may be
/// stepped back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Until {
    at: Instant,
    wall_ms: TsMs,
}

#[derive(Debug, Default)]
struct GateState {
    /// 418: nothing goes out until then.
    banned_until: Option<Until>,
    /// 429 or weight near the limit: only cancels go out until then.
    backoff_until: Option<Until>,
    /// Order count near a limit: no new orders until then.
    orders_until: Option<Until>,
}

/// Account-wide request governor shared by every signed request of one client: honours
/// Retry-After on 429/418 and pauses before the weight / order-count limits are hit, so no
/// request is fired in a tight loop after a rate limit (checklist #7). A blocked request fails
/// fast with [`ExchangeError::RateLimited`] (with the remaining wait) and is never sent.
#[derive(Debug, Default)]
pub(crate) struct RateGate {
    s: Mutex<GateState>,
}

fn remaining(until: Option<Until>, now: Instant, wall_ms: TsMs) -> Option<Duration> {
    let u = until?;
    let wall_left = u.wall_ms.saturating_sub(wall_ms);
    if u.at <= now || wall_left <= 0 {
        return None;
    }
    let wall_left = Duration::from_millis(u64::try_from(wall_left).unwrap_or(0));
    Some(u.at.saturating_duration_since(now).min(wall_left))
}

fn pause(now: Instant, wall_ms: TsMs, d: Duration) -> Until {
    Until {
        at: now + d,
        wall_ms: wall_ms.saturating_add(i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
    }
}

/// Time until the next multiple of `window_ms` on the wall clock (Binance windows are aligned).
fn until_window_end(wall_ms: TsMs, window_ms: i64) -> Duration {
    let left = window_ms - wall_ms.rem_euclid(window_ms);
    Duration::from_millis(u64::try_from(left).unwrap_or(0))
}

fn later(a: Option<Until>, b: Until) -> Option<Until> {
    Some(a.map_or(b, |a| Until {
        at: a.at.max(b.at),
        wall_ms: a.wall_ms.max(b.wall_ms),
    }))
}

impl RateGate {
    /// Ok when a request of `kind` may go out now (`now` monotonic, `wall_ms` wall clock).
    pub(crate) fn check(
        &self,
        kind: ReqKind,
        now: Instant,
        wall_ms: TsMs,
    ) -> Result<(), ExchangeError> {
        let s = lock(&self.s);
        let blocked = remaining(s.banned_until, now, wall_ms)
            .or_else(|| {
                (kind != ReqKind::Cancel)
                    .then(|| remaining(s.backoff_until, now, wall_ms))
                    .flatten()
            })
            .or_else(|| {
                (kind == ReqKind::Order)
                    .then(|| remaining(s.orders_until, now, wall_ms))
                    .flatten()
            });
        match blocked {
            Some(d) => Err(ExchangeError::RateLimited {
                retry_after_ms: Some(u64::try_from(d.as_millis()).unwrap_or(u64::MAX).max(1)),
            }),
            None => Ok(()),
        }
    }

    /// Updates the gate from one response.
    pub(crate) fn record(&self, u: &Usage, now: Instant, wall_ms: TsMs) {
        let mut s = lock(&self.s);
        match u.status {
            418 => {
                let d = u.retry_after.unwrap_or(DEFAULT_418_PAUSE);
                tracing::error!(
                    pause_ms = d.as_millis() as u64,
                    "binance IP ban (418); pausing all requests"
                );
                s.banned_until = later(s.banned_until, pause(now, wall_ms, d));
            }
            429 => {
                let d = u.retry_after.unwrap_or(DEFAULT_429_PAUSE);
                tracing::warn!(
                    pause_ms = d.as_millis() as u64,
                    "binance rate limit (429); backing off"
                );
                s.backoff_until = later(s.backoff_until, pause(now, wall_ms, d));
            }
            _ => {}
        }
        if u.weight_1m
            .is_some_and(|w| w >= WEIGHT_LIMIT_1M * PAUSE_AT_PCT / 100)
        {
            let d = until_window_end(wall_ms, 60_000);
            tracing::warn!(
                weight = u.weight_1m,
                pause_ms = d.as_millis() as u64,
                "request weight near limit; pausing"
            );
            s.backoff_until = later(s.backoff_until, pause(now, wall_ms, d));
        }
        if u.orders_10s
            .is_some_and(|n| n >= ORDER_LIMIT_10S * PAUSE_AT_PCT / 100)
        {
            let d = until_window_end(wall_ms, 10_000);
            s.orders_until = later(s.orders_until, pause(now, wall_ms, d));
        }
        if u.orders_1d
            .is_some_and(|n| n >= ORDER_LIMIT_1D * PAUSE_AT_PCT / 100)
        {
            tracing::warn!(
                orders = u.orders_1d,
                "daily order count near limit; pausing new orders"
            );
            let d = until_window_end(wall_ms, DAY_MS);
            s.orders_until = later(s.orders_until, pause(now, wall_ms, d));
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerTime {
    server_time: i64,
}

#[derive(Clone, Copy)]
enum Method {
    Get,
    Post,
    Delete,
}

/// Binance spot testnet: public market data from the testnet hosts plus signed trading.
pub struct BinanceTestnet {
    cfg: BinanceTestnetConfig,
    creds: TestnetCredentials,
    http: reqwest::Client,
    md: BinanceMarketData,
    pub(crate) time: std::sync::Arc<TimeSync>,
    /// Shared request governor (429/418/weight/order count).
    gate: RateGate,
    /// Binance orderId → our client order id (myTrades only carries orderId).
    order_ids: Mutex<BTreeMap<u64, ClientOrderId>>,
}

impl std::fmt::Debug for BinanceTestnet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BinanceTestnet")
            .field("cfg", &self.cfg)
            .field("creds", &self.creds)
            .finish_non_exhaustive()
    }
}

impl BinanceTestnet {
    /// Validates `cfg` (testnet host allow-list, else [`MarketError::Config`]) and builds the
    /// HTTP client.
    pub fn new(cfg: BinanceTestnetConfig, creds: TestnetCredentials) -> Result<Self, MarketError> {
        cfg.validate()?;
        Self::build(cfg, creds)
    }

    /// Like `new` without the host check: unit tests point it at a local stub.
    #[cfg(test)]
    pub(crate) fn new_unchecked_for_tests(
        cfg: BinanceTestnetConfig,
        creds: TestnetCredentials,
    ) -> Result<Self, MarketError> {
        Self::build(cfg, creds)
    }

    fn build(cfg: BinanceTestnetConfig, creds: TestnetCredentials) -> Result<Self, MarketError> {
        if creds.api_key.is_empty() || creds.api_secret.is_empty() {
            return Err(MarketError::Config("testnet credentials are empty".into()));
        }
        let http = reqwest::Client::builder()
            .timeout(Duration::from_millis(cfg.request_timeout_ms))
            .build()
            .map_err(|e| MarketError::Config(format!("http client: {e}")))?;
        let md = BinanceMarketData::new(BinanceConfig {
            ws_url: cfg.ws_url.clone(),
            rest_url: cfg.rest_url.clone(),
            request_timeout_ms: cfg.request_timeout_ms,
        })?;
        Ok(Self {
            cfg,
            creds,
            http,
            md,
            time: std::sync::Arc::default(),
            gate: RateGate::default(),
            order_ids: Mutex::new(BTreeMap::new()),
        })
    }

    pub(crate) fn config(&self) -> &BinanceTestnetConfig {
        &self.cfg
    }

    pub(crate) fn credentials(&self) -> &TestnetCredentials {
        &self.creds
    }

    /// The venue this client trades on.
    pub fn venue(&self) -> Venue {
        self.cfg.venue
    }

    /// Mainnet only: the key's permissions (signed, read-only `GET
    /// /sapi/v1/account/apiRestrictions`). Testnet has no such endpoint → Unsupported.
    pub async fn api_restrictions(&self) -> Result<ApiRestrictions, ExchangeError> {
        if !self.cfg.venue.is_mainnet() {
            return Err(ExchangeError::Unsupported("apiRestrictions (testnet)"));
        }
        let body = self
            .signed(Method::Get, venue::API_RESTRICTIONS_PATH, &[])
            .await?;
        ApiRestrictions::parse(&body).map_err(|e| ExchangeError::Decode(e.to_string()))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.cfg.rest_url.trim_end_matches('/'))
    }

    async fn send(&self, rb: reqwest::RequestBuilder) -> Result<String, ExchangeError> {
        let net = |e: reqwest::Error| {
            if e.is_timeout() {
                ExchangeError::Timeout
            } else {
                // without_url: the URL carries the signature.
                ExchangeError::Network(e.without_url().to_string())
            }
        };
        let resp = rb.send().await.map_err(net)?;
        let status = resp.status();
        let usage = Usage::from_headers(status.as_u16(), resp.headers());
        self.gate.record(&usage, Instant::now(), local_now_ms());
        let retry_after_s = usage.retry_after.map(|d| d.as_secs());
        let body = resp.text().await.map_err(net)?;
        if status.is_success() {
            return Ok(body);
        }
        Err(
            match parse::map_http_error(status.as_u16(), retry_after_s, &body) {
                ExchangeError::Rejected {
                    code: -2014 | -2015 | -1022 | 401,
                    message,
                } => ExchangeError::Auth(message),
                e => e,
            },
        )
    }

    /// Server time now (local clock + offset), syncing the offset when stale.
    pub(crate) async fn server_now(&self) -> Result<TsMs, ExchangeError> {
        if let Some(o) = self.time.current() {
            return Ok(local_now_ms().saturating_add(o));
        }
        let before = local_now_ms();
        let body = self.send(self.http.get(self.url("/api/v3/time"))).await?;
        let after = local_now_ms();
        let st: ServerTime = serde_json::from_str(&body)
            .map_err(|e| ExchangeError::Decode(format!("server time: {e}")))?;
        let offset = st.server_time - (before + (after - before) / 2);
        self.time.set(offset);
        tracing::debug!(offset_ms = offset, "testnet server time synced");
        Ok(after.saturating_add(offset))
    }

    /// Signed request through the [`RateGate`]. A -1021 (timestamp outside recvWindow; the
    /// request was not executed) resyncs the server-time offset and retries once with a fresh
    /// timestamp and signature.
    async fn signed(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<String, ExchangeError> {
        let kind = match (method, path) {
            (Method::Delete, _) => ReqKind::Cancel,
            (Method::Post, "/api/v3/order") => ReqKind::Order,
            _ => ReqKind::Other,
        };
        self.gate.check(kind, Instant::now(), local_now_ms())?;
        match self.signed_once(method, path, params).await {
            Err(ExchangeError::Rejected { code: -1021, .. }) => {
                tracing::warn!(
                    path,
                    "timestamp outside recvWindow (-1021); resyncing and retrying once"
                );
                self.gate.check(kind, Instant::now(), local_now_ms())?;
                self.signed_once(method, path, params).await
            }
            other => other,
        }
    }

    /// One signed request: params + recvWindow + timestamp, signature over that query string.
    async fn signed_once(
        &self,
        method: Method,
        path: &str,
        params: &[(&str, String)],
    ) -> Result<String, ExchangeError> {
        let ts = self.server_now().await?;
        let mut query: String = params
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        if !query.is_empty() {
            query.push('&');
        }
        query.push_str(&format!("recvWindow={RECV_WINDOW_MS}&timestamp={ts}"));
        let sig = sign_query(self.creds.api_secret.as_bytes(), &query);
        let url = format!("{}?{query}&signature={sig}", self.url(path));
        let rb = match method {
            Method::Get => self.http.get(url),
            Method::Post => self.http.post(url),
            Method::Delete => self.http.delete(url),
        }
        .header("X-MBX-APIKEY", &self.creds.api_key);
        let out = self.send(rb).await;
        if let Err(ExchangeError::Rejected { code: -1021, .. }) = &out {
            // Timestamp outside recvWindow: resync before the next request.
            self.time.invalidate();
        }
        out
    }

    fn remember(&self, o: &ExchangeOrder) {
        lock(&self.order_ids).insert(o.order_id, o.order.client_order_id.clone());
    }

    /// Decimal as Binance accepts it: plain digits, at most 20 decimals. Arithmetic can leave
    /// rust_decimal at scale 28 (trailing zeros), which Binance rejects with -1100.
    fn wire_decimal(d: Decimal) -> String {
        d.normalize().to_string()
    }

    fn order_params(req: &OrderRequest) -> Result<Vec<(&'static str, String)>, ExchangeError> {
        let mut p = vec![
            ("symbol", req.symbol.to_string()),
            (
                "side",
                match req.side {
                    Side::Buy => "BUY",
                    Side::Sell => "SELL",
                }
                .to_string(),
            ),
            (
                "type",
                match req.order_type {
                    OrderType::Limit => "LIMIT",
                    OrderType::LimitMaker => "LIMIT_MAKER",
                    OrderType::Market => "MARKET",
                }
                .to_string(),
            ),
        ];
        if req.order_type == OrderType::Limit {
            p.push(("timeInForce", req.time_in_force.as_str().to_uppercase()));
        }
        p.push(("quantity", Self::wire_decimal(req.qty)));
        if req.order_type != OrderType::Market {
            let price = req
                .price
                .ok_or(ExchangeError::Unsupported("limit order without price"))?;
            p.push(("price", Self::wire_decimal(price)));
        }
        p.push(("newClientOrderId", req.client_order_id.as_str().to_string()));
        p.push(("newOrderRespType", "FULL".to_string()));
        Ok(p)
    }

    async fn post_order(&self, params: &[(&str, String)]) -> Result<Order, ExchangeError> {
        let body = self.signed(Method::Post, "/api/v3/order", params).await?;
        let o = parse::parse_order(&body)?;
        self.remember(&o);
        Ok(o.order)
    }

    async fn get_order_by_id(
        &self,
        symbol: &Symbol,
        order_id: u64,
    ) -> Result<ExchangeOrder, ExchangeError> {
        let body = self
            .signed(
                Method::Get,
                "/api/v3/order",
                &[
                    ("symbol", symbol.to_string()),
                    ("orderId", order_id.to_string()),
                ],
            )
            .await?;
        let o = parse::parse_order(&body)?;
        self.remember(&o);
        Ok(o)
    }
}

/// A venue that can report a symbol's status and extra filters ([`SymbolFilters`]). The
/// default answers Unsupported (callers then rely on [`SymbolRules`] and the exchange's own
/// checks).
#[async_trait::async_trait]
pub trait SymbolFilterSource: Send + Sync {
    /// Status and filters of `symbol` from exchangeInfo.
    async fn symbol_filters(&self, symbol: &Symbol) -> Result<SymbolFilters, ExchangeError> {
        let _ = symbol;
        Err(ExchangeError::Unsupported("symbol filters"))
    }
}

#[async_trait::async_trait]
impl venue::KeyPermissionSource for BinanceTestnet {
    async fn api_restrictions(&self) -> Result<ApiRestrictions, ExchangeError> {
        BinanceTestnet::api_restrictions(self).await
    }
}

#[async_trait::async_trait]
impl SymbolFilterSource for BinanceTestnet {
    async fn symbol_filters(&self, symbol: &Symbol) -> Result<SymbolFilters, ExchangeError> {
        self.md.symbol_filters(symbol).await
    }
}

fn is_duplicate(e: &ExchangeError) -> bool {
    matches!(e, ExchangeError::Rejected { code: -2010, message } if message.contains("Duplicate"))
}

#[async_trait::async_trait]
impl MarketData for BinanceTestnet {
    fn exchange(&self) -> &'static str {
        "binance"
    }

    async fn subscribe(
        &self,
        symbol: &Symbol,
        streams: &[StreamKind],
    ) -> Result<MarketStream, ExchangeError> {
        self.md.subscribe(symbol, streams).await
    }

    async fn depth_snapshot(
        &self,
        symbol: &Symbol,
        limit: u16,
    ) -> Result<BookSnapshot, ExchangeError> {
        self.md.depth_snapshot(symbol, limit).await
    }

    async fn klines(
        &self,
        symbol: &Symbol,
        interval: Interval,
        start_ms: TsMs,
        end_ms: TsMs,
        limit: u16,
    ) -> Result<Vec<Candle>, ExchangeError> {
        self.md
            .klines(symbol, interval, start_ms, end_ms, limit)
            .await
    }

    async fn symbol_rules(&self, symbol: &Symbol) -> Result<SymbolRules, ExchangeError> {
        self.md.symbol_rules(symbol).await
    }
}

#[async_trait::async_trait]
impl Exchange for BinanceTestnet {
    /// Idempotent and never sends the same order twice: on an unknown outcome (timeout,
    /// network error, 5xx, -1006/-1007) the order is looked up by client order id. Found →
    /// that order; anything else (including -2013 "does not exist", which a fast MARKET fill
    /// or a still-in-flight request also produce) → the original unknown-outcome error, so the
    /// caller keeps the order pending and reconciles it later. Rate limits are returned as-is
    /// (never blind-retried).
    async fn place_order(&self, req: &OrderRequest) -> Result<Order, ExchangeError> {
        let params = Self::order_params(req)?;
        let first = self.post_order(&params).await;
        match first {
            Ok(o) => Ok(o),
            Err(e) if is_duplicate(&e) => self.get_order(&req.symbol, &req.client_order_id).await,
            Err(e @ (ExchangeError::Timeout | ExchangeError::Network(_))) => {
                tracing::warn!(client_order_id = req.client_order_id.as_str(), error = %e, "submit outcome unknown; querying");
                match self.get_order(&req.symbol, &req.client_order_id).await {
                    Ok(o) => Ok(o),
                    Err(q) => {
                        tracing::warn!(
                            client_order_id = req.client_order_id.as_str(),
                            error = %q,
                            "submit outcome still unknown; not resubmitting (reconcile settles it)"
                        );
                        Err(e)
                    }
                }
            }
            Err(e) => Err(e),
        }
    }

    async fn cancel_order(
        &self,
        symbol: &Symbol,
        id: &ClientOrderId,
    ) -> Result<Order, ExchangeError> {
        let body = self
            .signed(
                Method::Delete,
                "/api/v3/order",
                &[
                    ("symbol", symbol.to_string()),
                    ("origClientOrderId", id.as_str().to_string()),
                ],
            )
            .await?;
        let o = parse::parse_order(&body)?;
        self.remember(&o);
        Ok(o.order)
    }

    async fn get_order(&self, symbol: &Symbol, id: &ClientOrderId) -> Result<Order, ExchangeError> {
        let body = self
            .signed(
                Method::Get,
                "/api/v3/order",
                &[
                    ("symbol", symbol.to_string()),
                    ("origClientOrderId", id.as_str().to_string()),
                ],
            )
            .await
            .map_err(|e| match e {
                ExchangeError::Rejected { code: -2013, .. } => {
                    ExchangeError::NotFound(format!("order {}", id.as_str()))
                }
                other => other,
            })?;
        let o = parse::parse_order(&body)?;
        self.remember(&o);
        Ok(o.order)
    }

    async fn open_orders(&self, symbol: &Symbol) -> Result<Vec<Order>, ExchangeError> {
        let body = self
            .signed(
                Method::Get,
                "/api/v3/openOrders",
                &[("symbol", symbol.to_string())],
            )
            .await?;
        let v = parse::parse_open_orders(&body)?;
        Ok(v.into_iter()
            .map(|o| {
                self.remember(&o);
                o.order
            })
            .collect())
    }

    async fn my_fills(&self, symbol: &Symbol, since_ms: TsMs) -> Result<Vec<Fill>, ExchangeError> {
        let now = self.server_now().await?;
        let mut start = since_ms.max(now - MAX_FILL_LOOKBACK_MS);
        let mut trades = Vec::new();
        let mut seen = BTreeSet::new();
        while start <= now {
            let end = start + DAY_MS - 1;
            let body = self
                .signed(
                    Method::Get,
                    "/api/v3/myTrades",
                    &[
                        ("symbol", symbol.to_string()),
                        ("startTime", start.to_string()),
                        ("endTime", end.to_string()),
                        ("limit", MY_TRADES_LIMIT.to_string()),
                    ],
                )
                .await?;
            let page = parse::parse_my_trades(&body)?;
            let full = page.len() >= MY_TRADES_LIMIT;
            let last_ts = page.last().map(|t| t.ts_ms);
            for t in page {
                if seen.insert(t.trade_id) {
                    trades.push(t);
                }
            }
            start = match (full, last_ts) {
                (true, Some(ts)) if ts > start => ts,
                (true, Some(_)) => start + 1,
                _ => end + 1,
            };
        }
        trades.sort_by_key(|t| (t.ts_ms, t.trade_id));
        let mut fills = Vec::with_capacity(trades.len());
        for t in trades {
            let known = lock(&self.order_ids).get(&t.order_id).cloned();
            let coid = match known {
                Some(c) => c,
                None => match self.get_order_by_id(symbol, t.order_id).await {
                    Ok(o) => o.order.client_order_id,
                    Err(e) => {
                        tracing::warn!(order_id = t.order_id, error = %e, "cannot resolve order of trade; skipping");
                        continue;
                    }
                },
            };
            fills.push(t.to_fill(coid));
        }
        Ok(fills)
    }

    async fn balances(&self) -> Result<Vec<Balance>, ExchangeError> {
        let body = self
            .signed(
                Method::Get,
                "/api/v3/account",
                &[("omitZeroBalances", "true".to_string())],
            )
            .await?;
        parse::parse_account(&body)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use makerbook_domain::{Mode, OrderStatus, TimeInForce};
    use rust_decimal_macros::dec;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn creds() -> TestnetCredentials {
        TestnetCredentials {
            api_key: "test-key".into(),
            api_secret: "test-secret".into(),
        }
    }

    #[test]
    fn credentials_debug_redacted() {
        let s = format!("{:?}", creds());
        assert!(!s.contains("test-key") && !s.contains("test-secret"), "{s}");
        assert!(s.contains("***"));
    }

    #[test]
    fn host_allow_list() {
        let c = BinanceTestnetConfig::from_lookup(|_| None).unwrap();
        assert_eq!(c.rest_url, DEFAULT_REST_URL);
        assert_eq!(c.ws_url, DEFAULT_WS_URL);
        assert_eq!(c.ws_api_url, DEFAULT_WS_API_URL);
        assert!(BinanceTestnet::new(c.clone(), creds()).is_ok());
        let s = format!("{:?}", BinanceTestnet::new(c.clone(), creds()).unwrap());
        assert!(!s.contains("test-secret"), "{s}");

        // Mainnet hosts are covered in tests/testnet.rs (keeps them out of this file).
        for (field, bad) in [
            ("rest", "https://example.com"),
            ("rest", "https://testnet.binance.vision.evil.com"),
            ("rest", "https://testnet.binance.vision@evil.com"),
            ("rest", "http://testnet.binance.vision"),
            ("rest", "not a url"),
            ("ws", "wss://example.com"),
            ("ws_api", "ws://ws-api.testnet.binance.vision/ws-api/v3"),
        ] {
            let mut cfg = c.clone();
            match field {
                "rest" => cfg.rest_url = bad.into(),
                "ws" => cfg.ws_url = bad.into(),
                _ => cfg.ws_api_url = bad.into(),
            }
            assert!(
                matches!(
                    BinanceTestnet::new(cfg, creds()),
                    Err(MarketError::Config(_))
                ),
                "{bad} must be rejected"
            );
        }
        let env = BinanceTestnetConfig::from_lookup(|k| {
            (k == ENV_REST_URL).then(|| "https://example.com".into())
        });
        assert!(matches!(env, Err(MarketError::Config(_))));
        let mut zero = c;
        zero.request_timeout_ms = 0;
        assert!(BinanceTestnet::new(zero, creds()).is_err());
        let _ = BinanceTestnetConfig::from_env();
        let empty = TestnetCredentials {
            api_key: String::new(),
            api_secret: "x".into(),
        };
        assert!(
            BinanceTestnet::new(BinanceTestnetConfig::from_lookup(|_| None).unwrap(), empty)
                .is_err()
        );
    }

    // ------------------------------------------------------------ local HTTP stub

    /// One scripted response: delay, HTTP status, body.
    pub(crate) struct Reply {
        pub delay_ms: u64,
        pub status: u16,
        pub body: String,
    }

    pub(crate) fn ok(body: &str) -> Reply {
        Reply {
            delay_ms: 0,
            status: 200,
            body: body.to_string(),
        }
    }

    /// Serves `/api/v3/time` itself and pops the next scripted reply for every other
    /// request. Records "METHOD path?query" lines.
    pub(crate) struct Stub {
        pub url: String,
        pub requests: Arc<Mutex<Vec<String>>>,
    }

    pub(crate) async fn stub(script: Vec<Reply>) -> Stub {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(std::collections::VecDeque::from(script)));
        let reqs = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let reqs = Arc::clone(&reqs);
                let script = Arc::clone(&script);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).to_string();
                    let line = head.lines().next().unwrap_or("").to_string();
                    let mut parts = line.split(' ');
                    let method = parts.next().unwrap_or("").to_string();
                    let target = parts.next().unwrap_or("").to_string();
                    assert!(
                        head.to_lowercase().contains("x-mbx-apikey: test-key")
                            || target.starts_with("/api/v3/time")
                    );
                    let reply = if target.starts_with("/api/v3/time") {
                        ok(&format!("{{\"serverTime\":{}}}", local_now_ms()))
                    } else {
                        reqs.lock().unwrap().push(format!("{method} {target}"));
                        script.lock().unwrap().pop_front().unwrap_or(Reply {
                            delay_ms: 0,
                            status: 500,
                            body: "{}".into(),
                        })
                    };
                    tokio::time::sleep(Duration::from_millis(reply.delay_ms)).await;
                    let resp = format!(
                        "HTTP/1.1 {} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.status,
                        reply.body.len(),
                        reply.body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        Stub { url, requests }
    }

    pub(crate) fn client(url: &str, timeout_ms: u64) -> BinanceTestnet {
        BinanceTestnet::new_unchecked_for_tests(
            BinanceTestnetConfig {
                rest_url: url.to_string(),
                ws_url: "ws://127.0.0.1:1".into(),
                ws_api_url: "ws://127.0.0.1:1".into(),
                request_timeout_ms: timeout_ms,
                venue: Venue::Testnet,
            },
            creds(),
        )
        .unwrap()
    }

    fn req() -> OrderRequest {
        OrderRequest {
            client_order_id: ClientOrderId::parse("mb0190a1b2c3d47e5f8a9b000000000001").unwrap(),
            strategy_id: None,
            symbol: Symbol::parse("BTCUSDT").unwrap(),
            side: Side::Buy,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            qty: dec!(0.002),
            price: Some(dec!(42000.00)),
            mode: Mode::Live,
            ts_ms: 0,
        }
    }

    /// Binance's parameter rule for quantity/price: `^([0-9]{1,20})(\.[0-9]{1,20})?$`.
    fn binance_decimal_ok(s: &str) -> bool {
        let (int, frac) = match s.split_once('.') {
            Some((i, f)) => (i, Some(f)),
            None => (s, None),
        };
        let digits = |x: &str, max: usize| {
            !x.is_empty() && x.len() <= max && x.bytes().all(|c| c.is_ascii_digit())
        };
        digits(int, 20) && frac.is_none_or(|f| digits(f, 20))
    }

    #[test]
    fn order_params_decimals_fit_binance_rule() {
        // A quantity from a division keeps rust_decimal's 28-digit scale even after
        // rounding to the step grid (the testnet rejected exactly this with -1100).
        let mut r = req();
        r.qty = (dec!(10) / dec!(47123.45)).round_dp(5);
        r.qty *= dec!(1.0000000000000000000000000);
        r.price = Some(dec!(47123.4500000000000000000000));
        assert!(r.qty.scale() > 20, "precondition: scale {}", r.qty.scale());
        let p = BinanceTestnet::order_params(&r).unwrap();
        let get = |k: &str| {
            p.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.clone())
                .unwrap()
        };
        assert!(
            binance_decimal_ok(&get("quantity")),
            "quantity {}",
            get("quantity")
        );
        assert!(binance_decimal_ok(&get("price")), "price {}", get("price"));
        assert_eq!(get("quantity"), "0.00021");
        assert_eq!(get("price"), "47123.45");
    }

    const ORDER_FULL: &str = include_str!("../../tests/fixtures/order_full.json");
    const NOT_FOUND: &str = r#"{"code":-2013,"msg":"Order does not exist."}"#;

    fn slow(status: u16, body: &str) -> Reply {
        Reply {
            delay_ms: 1_000,
            status,
            body: body.to_string(),
        }
    }

    fn mainnet_venue() -> Venue {
        Venue::from_lookup(|k| match k {
            "MAKERBOOK_VENUE" => Some("mainnet".into()),
            "MAKERBOOK_ALLOW_MAINNET" => Some("1".into()),
            _ => None,
        })
        .unwrap()
    }

    const RESTRICTIONS_OK: &str = r#"{"ipRestrict":true,"createTime":1,"enableReading":true,"enableWithdrawals":false,"enableInternalTransfer":false,"enableMargin":false,"enableFutures":false,"permitsUniversalTransfer":false,"enableSpotAndMarginTrading":true}"#;

    #[tokio::test]
    async fn api_restrictions_signed_get_on_mainnet_only() {
        // Testnet client: never calls the endpoint.
        let s = stub(vec![]).await;
        let c = client(&s.url, 2_000);
        assert_eq!(c.venue(), Venue::Testnet);
        assert!(matches!(
            c.api_restrictions().await,
            Err(ExchangeError::Unsupported(_))
        ));
        assert!(s.requests.lock().unwrap().is_empty());

        // Mainnet-venue client against the local stub (no network).
        let s = stub(vec![
            ok(RESTRICTIONS_OK),
            ok(&RESTRICTIONS_OK.replace(
                r#""enableWithdrawals":false"#,
                r#""enableWithdrawals":true"#,
            )),
            ok(r#"{"unexpected":1}"#),
        ])
        .await;
        let mut cfg = client(&s.url, 2_000).config().clone();
        cfg.venue = mainnet_venue();
        let c = BinanceTestnet::new_unchecked_for_tests(cfg, creds()).unwrap();
        let r = c.api_restrictions().await.unwrap();
        assert_eq!(r.check(), Ok(()));
        let r = c.api_restrictions().await.unwrap();
        assert!(r.check().unwrap_err().contains("enableWithdrawals"));
        assert!(matches!(
            c.api_restrictions().await,
            Err(ExchangeError::Decode(_))
        ));
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 3);
        assert!(
            reqs[0].starts_with("GET /sapi/v1/account/apiRestrictions?recvWindow=5000&timestamp="),
            "{}",
            reqs[0]
        );
        assert!(reqs[0].contains("&signature="));
    }

    #[test]
    fn mainnet_config_requires_opt_in_and_own_hosts() {
        // Testnet venue: for_venue == from_env (testnet hosts).
        let t = BinanceTestnetConfig::for_venue(Venue::Testnet).unwrap();
        assert_eq!(t.venue, Venue::Testnet);
        // Mainnet venue: fixed hosts, accepted by the client.
        let m = BinanceTestnetConfig::for_venue(mainnet_venue()).unwrap();
        assert!(m.venue.is_mainnet());
        assert!(BinanceTestnet::new(m.clone(), creds()).is_ok());
        // A mainnet config never accepts testnet or foreign hosts.
        let mut bad = m.clone();
        bad.rest_url = DEFAULT_REST_URL.into();
        assert!(BinanceTestnet::new(bad, creds()).is_err());
        let mut bad = m;
        bad.ws_url = "wss://example.com".into();
        assert!(BinanceTestnet::new(bad, creds()).is_err());
        // Mainnet hosts with a testnet venue are refused (tests/testnet.rs).
    }

    #[tokio::test]
    async fn submit_signs_and_parses() {
        let s = stub(vec![ok(ORDER_FULL)]).await;
        let c = client(&s.url, 2_000);
        let o = c.place_order(&req()).await.unwrap();
        assert_eq!(o.status, OrderStatus::PartiallyFilled);
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 1);
        let r = &reqs[0];
        assert!(r.starts_with("POST /api/v3/order?symbol=BTCUSDT&side=BUY&type=LIMIT&timeInForce=GTC&quantity=0.002&price=42000&newClientOrderId=mb0190a1b2c3d47e5f8a9b000000000001&newOrderRespType=FULL&recvWindow=5000&timestamp="), "{r}");
        // Signature = HMAC over everything before "&signature=".
        let (q, sig) = r
            .split_once('?')
            .unwrap()
            .1
            .rsplit_once("&signature=")
            .unwrap();
        assert_eq!(sig, sign_query(b"test-secret", q));
    }

    #[tokio::test]
    async fn timeout_then_found_does_not_resubmit() {
        let s = stub(vec![slow(200, ORDER_FULL), ok(ORDER_FULL)]).await;
        let c = client(&s.url, 300);
        let o = c.place_order(&req()).await.unwrap();
        assert_eq!(
            o.client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000001"
        );
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert!(reqs[1].starts_with("GET /api/v3/order?symbol=BTCUSDT&origClientOrderId=mb0190a1b2c3d47e5f8a9b000000000001&"));
    }

    fn market_req() -> OrderRequest {
        let mut r = req();
        r.order_type = OrderType::Market;
        r.side = Side::Sell;
        r.price = None;
        r
    }

    /// Regression for `bug_market_timeout_then_2013_posts_twice` (checklist #4): a timed-out
    /// MARKET submit whose lookup says -2013 "does not
    /// exist" may still have executed (filled orders, or a request still in flight). It must
    /// not be POSTed again; the caller gets the unknown outcome.
    #[tokio::test]
    async fn market_timeout_then_2013_does_not_post_twice() {
        let s = stub(vec![
            slow(200, ORDER_FULL),
            Reply {
                delay_ms: 0,
                status: 400,
                body: NOT_FOUND.into(),
            },
            ok(ORDER_FULL),
        ])
        .await;
        let c = client(&s.url, 300);
        let e = c.place_order(&market_req()).await.unwrap_err();
        assert!(matches!(e, ExchangeError::Timeout), "{e:?}");
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        let posts = reqs.iter().filter(|r| r.starts_with("POST ")).count();
        assert_eq!(posts, 1, "same order POSTed twice: {reqs:?}");
        assert!(reqs[1].starts_with("GET /api/v3/order?"));
    }

    /// Regression (checklist #4): -1007 with HTTP 400 is an unknown outcome (looked up, not
    /// reported as Rejected = "definitely not placed"), and is never resubmitted.
    #[tokio::test]
    async fn minus_1007_with_4xx_is_unknown_and_not_resubmitted() {
        let s = stub(vec![
            Reply {
                delay_ms: 0,
                status: 400,
                body: r#"{"code":-1007,"msg":"Timeout waiting for response from backend server."}"#
                    .into(),
            },
            Reply {
                delay_ms: 0,
                status: 400,
                body: NOT_FOUND.into(),
            },
        ])
        .await;
        let c = client(&s.url, 2_000);
        let e = c.place_order(&req()).await.unwrap_err();
        assert!(matches!(e, ExchangeError::Network(_)), "{e:?}");
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 2, "{reqs:?}");
        assert!(reqs[1].starts_with("GET /api/v3/order?"));
    }

    /// A lookup that fails for another reason (here 5xx) also leaves the outcome unknown.
    #[tokio::test]
    async fn timeout_then_lookup_error_stays_unknown() {
        let s = stub(vec![
            slow(200, ORDER_FULL),
            Reply {
                delay_ms: 0,
                status: 503,
                body: "{}".into(),
            },
        ])
        .await;
        let c = client(&s.url, 300);
        let e = c.place_order(&req()).await.unwrap_err();
        assert!(matches!(e, ExchangeError::Timeout), "{e:?}");
        assert_eq!(s.requests.lock().unwrap().len(), 2);
    }

    /// Was `verify_ops_429_does_not_gate_next_request` (checklist #7): after a 429 the next
    /// request went out 2 ms later. Now the gate holds every non-cancel request (fails fast,
    /// nothing sent) for the Retry-After window; a cancel still goes out.
    #[tokio::test]
    async fn after_429_requests_wait_but_cancels_go_out() {
        let cancel = r#"{"symbol":"BTCUSDT","origClientOrderId":"mb0190a1b2c3d47e5f8a9b000000000001","orderId":30,"orderListId":-1,"clientOrderId":"x1","transactTime":5,"price":"40000","origQty":"0.001","executedQty":"0","cummulativeQuoteQty":"0","status":"CANCELED","timeInForce":"GTC","type":"LIMIT_MAKER","side":"BUY"}"#;
        let s = stub(vec![
            Reply {
                delay_ms: 0,
                status: 429,
                body: r#"{"code":-1003,"msg":"Too many requests"}"#.into(),
            },
            ok(cancel),
            ok("[]"),
        ])
        .await;
        let c = client(&s.url, 2_000);
        let e = c.place_order(&req()).await.unwrap_err();
        assert!(matches!(e, ExchangeError::RateLimited { .. }), "{e:?}");
        let next = c.open_orders(&req().symbol).await;
        assert!(
            matches!(next, Err(ExchangeError::RateLimited { retry_after_ms: Some(ms) }) if ms > 50_000),
            "{next:?}"
        );
        assert!(c.place_order(&req()).await.is_err());
        assert_eq!(
            s.requests.lock().unwrap().len(),
            1,
            "request sent inside the back-off"
        );
        let o = c
            .cancel_order(&req().symbol, &req().client_order_id)
            .await
            .unwrap();
        assert_eq!(o.status, OrderStatus::Canceled);
        assert_eq!(s.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn rate_gate_honours_retry_after_ban_weight_and_order_count() {
        let g = RateGate::default();
        let t = Instant::now();
        let wall = 1_704_067_230_000; // 30 s into a minute, 0 s into a 10 s window
                                      // Both clocks move together here (no suspend).
        let blocked = |g: &RateGate, k, at: Instant| {
            let wall_at = wall + i64::try_from((at - t).as_millis()).unwrap();
            g.check(k, at, wall_at).is_err()
        };
        assert!(!blocked(&g, ReqKind::Other, t));
        // 429 with Retry-After 5 s: others wait 5 s, cancels pass.
        g.record(
            &Usage {
                status: 429,
                retry_after: Some(Duration::from_secs(5)),
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(blocked(&g, ReqKind::Other, t + Duration::from_secs(4)));
        assert!(blocked(&g, ReqKind::Order, t));
        assert!(!blocked(&g, ReqKind::Cancel, t));
        assert!(!blocked(&g, ReqKind::Other, t + Duration::from_secs(5)));
        // 418 ban: everything, cancels included.
        let g = RateGate::default();
        g.record(
            &Usage {
                status: 418,
                retry_after: None,
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(blocked(&g, ReqKind::Cancel, t + Duration::from_secs(119)));
        assert!(!blocked(&g, ReqKind::Cancel, t + Duration::from_secs(120)));
        // Weight at 90 %: pause until the minute rolls over (30 s left).
        let g = RateGate::default();
        g.record(
            &Usage {
                status: 200,
                weight_1m: Some(5_399),
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(!blocked(&g, ReqKind::Other, t));
        g.record(
            &Usage {
                status: 200,
                weight_1m: Some(5_400),
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(blocked(&g, ReqKind::Other, t + Duration::from_secs(29)));
        assert!(!blocked(&g, ReqKind::Cancel, t));
        assert!(!blocked(&g, ReqKind::Other, t + Duration::from_secs(30)));
        // Order count near the 10 s limit: only new orders wait.
        let g = RateGate::default();
        g.record(
            &Usage {
                status: 200,
                orders_10s: Some(95),
                ..Usage::default()
            },
            t,
            wall + 3_000,
        );
        assert!(blocked(&g, ReqKind::Order, t + Duration::from_secs(6)));
        assert!(!blocked(&g, ReqKind::Other, t));
        assert!(!blocked(&g, ReqKind::Order, t + Duration::from_secs(7)));
        g.record(
            &Usage {
                status: 200,
                orders_1d: Some(199_000),
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(blocked(&g, ReqKind::Order, t + Duration::from_secs(3_600)));
    }

    /// `systemctl suspend`: the monotonic clock stops, the wall clock jumps. A pause that is
    /// over on the wall clock is over (and a wall-clock step back does not extend it).
    #[test]
    fn rate_gate_pause_ends_by_either_clock() {
        let g = RateGate::default();
        let t = Instant::now();
        let wall = 1_704_067_230_000;
        g.record(
            &Usage {
                status: 429,
                retry_after: Some(Duration::from_secs(60)),
                ..Usage::default()
            },
            t,
            wall,
        );
        assert!(g.check(ReqKind::Other, t, wall + 59_000).is_err());
        // Woke 8 h later: monotonic barely moved.
        assert!(g
            .check(
                ReqKind::Other,
                t + Duration::from_secs(1),
                wall + 8 * 3_600_000
            )
            .is_ok());
        // Wall clock stepped back: the monotonic deadline still ends it.
        assert!(g
            .check(
                ReqKind::Other,
                t + Duration::from_secs(60),
                wall - 3_600_000
            )
            .is_ok());
    }

    #[test]
    fn time_offset_goes_stale_after_suspend_or_clock_step() {
        let ts = TimeSync::default();
        let t = Instant::now();
        let wall = local_now_ms();
        *lock(&ts.state) = Some((250, t, wall));
        assert_eq!(
            ts.current_at(t + Duration::from_secs(1), wall + 1_000),
            Some(250)
        );
        // Suspended for 8 h: monotonic says 1 s, the wall clock says 8 h → resync.
        assert_eq!(
            ts.current_at(t + Duration::from_secs(1), wall + 8 * 3_600_000),
            None
        );
        // Wall clock stepped back → resync.
        assert_eq!(
            ts.current_at(t + Duration::from_secs(1), wall - 5_000),
            None
        );
        // Plain age on the monotonic clock.
        assert_eq!(ts.current_at(t + TIME_SYNC_EVERY, wall + 1_000), None);
    }

    /// Was `verify_ops_cancel_minus_1021_is_not_retried` (checklist #9): -1021 means the
    /// request was not executed, so it is re-signed after a resync and retried once.
    #[tokio::test]
    async fn minus_1021_resyncs_and_retries_once() {
        let skew = || Reply {
            delay_ms: 0,
            status: 400,
            body:
                r#"{"code":-1021,"msg":"Timestamp for this request is outside of the recvWindow."}"#
                    .into(),
        };
        let s = stub(vec![skew(), ok(ORDER_FULL), skew(), skew()]).await;
        let c = client(&s.url, 2_000);
        let r = req();
        let o = c.cancel_order(&r.symbol, &r.client_order_id).await.unwrap();
        assert_eq!(o.client_order_id, r.client_order_id);
        assert_eq!(s.requests.lock().unwrap().len(), 2);
        // Twice in a row: the error comes back after one retry (no loop).
        let e = c
            .get_order(&r.symbol, &r.client_order_id)
            .await
            .unwrap_err();
        assert!(
            matches!(e, ExchangeError::Rejected { code: -1021, .. }),
            "{e:?}"
        );
        assert_eq!(s.requests.lock().unwrap().len(), 4);
        assert!(c.time.current().is_none(), "offset must be invalidated");
    }

    #[tokio::test]
    async fn rate_limited_is_not_resubmitted() {
        let s = stub(vec![Reply {
            delay_ms: 0,
            status: 429,
            body: r#"{"code":-1003,"msg":"Too many requests"}"#.into(),
        }])
        .await;
        let c = client(&s.url, 2_000);
        let e = c.place_order(&req()).await.unwrap_err();
        assert!(matches!(e, ExchangeError::RateLimited { .. }), "{e:?}");
        assert_eq!(s.requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rejections_and_auth_errors() {
        let s = stub(vec![
            Reply {
                delay_ms: 0,
                status: 400,
                body: r#"{"code":-2010,"msg":"Order would immediately match and take."}"#.into(),
            },
            Reply {
                delay_ms: 0,
                status: 401,
                body: r#"{"code":-2015,"msg":"Invalid API-key, IP, or permissions for action."}"#
                    .into(),
            },
            Reply {
                delay_ms: 0,
                status: 400,
                body: NOT_FOUND.into(),
            },
        ])
        .await;
        let c = client(&s.url, 2_000);
        let e = c.place_order(&req()).await.unwrap_err();
        assert!(
            matches!(e, ExchangeError::Rejected { code: -2010, .. }),
            "{e:?}"
        );
        let e = c.balances().await.unwrap_err();
        assert!(matches!(e, ExchangeError::Auth(_)), "{e:?}");
        let r = req();
        let e = c
            .get_order(&r.symbol, &r.client_order_id)
            .await
            .unwrap_err();
        assert!(matches!(e, ExchangeError::NotFound(_)), "{e:?}");
        assert_eq!(s.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn cancel_open_orders_balances() {
        let cancel = r#"{"symbol":"BTCUSDT","origClientOrderId":"mb0190a1b2c3d47e5f8a9b000000000002","orderId":30,"orderListId":-1,"clientOrderId":"x1","transactTime":5,"price":"40000","origQty":"0.001","executedQty":"0","cummulativeQuoteQty":"0","status":"CANCELED","timeInForce":"GTC","type":"LIMIT_MAKER","side":"BUY"}"#;
        let s = stub(vec![
            ok(cancel),
            ok(include_str!("../../tests/fixtures/open_orders.json")),
            ok(include_str!("../../tests/fixtures/account.json")),
        ])
        .await;
        let c = client(&s.url, 2_000);
        let sym = Symbol::parse("BTCUSDT").unwrap();
        let id = ClientOrderId::parse("mb0190a1b2c3d47e5f8a9b000000000002").unwrap();
        let o = c.cancel_order(&sym, &id).await.unwrap();
        assert_eq!((o.client_order_id, o.status), (id, OrderStatus::Canceled));
        assert_eq!(c.open_orders(&sym).await.unwrap().len(), 2);
        let b = c.balances().await.unwrap();
        assert_eq!(b.len(), 2);
        let reqs = s.requests.lock().unwrap().clone();
        assert!(reqs[0].starts_with("DELETE /api/v3/order?symbol=BTCUSDT&origClientOrderId="));
        assert!(reqs[1].starts_with("GET /api/v3/openOrders?symbol=BTCUSDT&"));
        assert!(reqs[2].starts_with("GET /api/v3/account?omitZeroBalances=true&"));
    }

    #[tokio::test]
    async fn my_fills_resolves_client_order_ids() {
        // Trade 501 belongs to order 28 (learned from the submit), trade 502 to order 31
        // (resolved with GET /api/v3/order?orderId=31).
        let order31 = r#"{"symbol":"BTCUSDT","orderId":31,"orderListId":-1,"clientOrderId":"mb0190a1b2c3d47e5f8a9b000000000003","price":"45000","origQty":"0.002","executedQty":"0.0005","cummulativeQuoteQty":"22.5","status":"PARTIALLY_FILLED","timeInForce":"GTC","type":"LIMIT","side":"SELL","time":1,"updateTime":2}"#;
        let s = stub(vec![
            ok(ORDER_FULL),
            ok(include_str!("../../tests/fixtures/my_trades.json")),
            ok(order31),
        ])
        .await;
        let c = client(&s.url, 2_000);
        c.place_order(&req()).await.unwrap();
        let sym = Symbol::parse("BTCUSDT").unwrap();
        // since = now - 1h: one 24 h window.
        let fills = c.my_fills(&sym, local_now_ms() - 3_600_000).await.unwrap();
        assert_eq!(fills.len(), 2);
        assert_eq!(
            fills[0].client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000001"
        );
        assert_eq!(
            fills[1].client_order_id.as_str(),
            "mb0190a1b2c3d47e5f8a9b000000000003"
        );
        let reqs = s.requests.lock().unwrap().clone();
        assert_eq!(reqs.len(), 3, "{reqs:?}");
        assert!(reqs[1].starts_with("GET /api/v3/myTrades?symbol=BTCUSDT&startTime="));
        assert!(reqs[2].starts_with("GET /api/v3/order?symbol=BTCUSDT&orderId=31&"));
    }
}
