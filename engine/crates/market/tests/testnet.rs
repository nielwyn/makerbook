//! Binance spot **testnet** round trip (network, #[ignore]). Needs
//! MAKERBOOK_TESTNET_API_KEY / MAKERBOOK_TESTNET_API_SECRET (trade-only testnet keys; never
//! committed or logged). Run: `cargo test -p makerbook-market --test testnet -- --ignored`.

use std::time::Duration;

use futures_util::StreamExt;
use makerbook_domain::{
    ClientOrderId, Exchange, MarketData, Mode, OrderRequest, OrderStatus, OrderType, Side, Symbol,
    TimeInForce,
};
use makerbook_market::{
    BinanceTestnet, BinanceTestnetConfig, TestnetCredentials, UserDataSource, UserStreamEvent,
    Venue,
};
use rust_decimal::Decimal;

fn client() -> Option<BinanceTestnet> {
    let api_key = std::env::var("MAKERBOOK_TESTNET_API_KEY").ok()?;
    let api_secret = std::env::var("MAKERBOOK_TESTNET_API_SECRET").ok()?;
    let cfg = BinanceTestnetConfig::from_env().expect("testnet config");
    Some(
        BinanceTestnet::new(
            cfg,
            TestnetCredentials {
                api_key,
                api_secret,
            },
        )
        .expect("client"),
    )
}

/// Offline: mainnet hosts are refused by the trading client (01 §9).
#[test]
fn mainnet_hosts_rejected() {
    let creds = TestnetCredentials {
        api_key: "k".into(),
        api_secret: "s".into(),
    };
    let ok = BinanceTestnetConfig {
        rest_url: "https://testnet.binance.vision".into(),
        ws_url: "wss://stream.testnet.binance.vision".into(),
        ws_api_url: "wss://ws-api.testnet.binance.vision/ws-api/v3".into(),
        request_timeout_ms: 1_000,
        venue: Venue::Testnet,
    };
    assert!(BinanceTestnet::new(ok.clone(), creds.clone()).is_ok());
    let mut c = ok.clone();
    c.rest_url = "https://api.binance.com".into();
    assert!(BinanceTestnet::new(c, creds.clone()).is_err());
    let mut c = ok.clone();
    c.ws_url = "wss://stream.binance.com:9443".into();
    assert!(BinanceTestnet::new(c, creds.clone()).is_err());
    let mut c = ok;
    c.ws_api_url = "wss://ws-api.binance.com/ws-api/v3".into();
    assert!(BinanceTestnet::new(c, creds).is_err());
}

#[tokio::test]
#[ignore = "network: Binance spot testnet, needs MAKERBOOK_TESTNET_API_KEY/SECRET"]
async fn limit_maker_far_from_market_query_cancel_and_balances() {
    let Some(ex) = client() else {
        eprintln!("MAKERBOOK_TESTNET_API_KEY/SECRET not set; skipping");
        return;
    };
    let sym = Symbol::parse("BTCUSDT").unwrap();
    let balances = ex.balances().await.expect("balances readable");
    assert!(balances.iter().all(|b| b.free >= Decimal::ZERO));

    let mut user = ex.user_stream().await.expect("user stream");
    assert_eq!(user.next().await, Some(UserStreamEvent::Subscribed));

    let rules = ex.symbol_rules(&sym).await.unwrap();
    let book = ex.depth_snapshot(&sym, 5).await.unwrap();
    let best_bid = book.bids.first().expect("bid").price;
    // Half the best bid: never fills.
    let price = rules.round_price(best_bid / Decimal::from(2), Side::Buy);
    let mut qty = rules.round_qty(rules.min_notional * Decimal::from(2) / price);
    if qty < rules.min_qty {
        qty = rules.min_qty;
    }
    let id = ClientOrderId::new_random();
    let req = OrderRequest {
        client_order_id: id.clone(),
        strategy_id: None,
        symbol: sym.clone(),
        side: Side::Buy,
        order_type: OrderType::LimitMaker,
        time_in_force: TimeInForce::Gtc,
        qty,
        price: Some(price),
        mode: Mode::Live,
        ts_ms: 0,
    };
    let placed = ex.place_order(&req).await.expect("place");
    assert_eq!(placed.status, OrderStatus::New);
    let got = ex.get_order(&sym, &id).await.expect("query");
    assert_eq!(got.client_order_id, id);
    assert!(ex
        .open_orders(&sym)
        .await
        .unwrap()
        .iter()
        .any(|o| o.client_order_id == id));
    let canceled = ex.cancel_order(&sym, &id).await.expect("cancel");
    assert_eq!(canceled.status, OrderStatus::Canceled);

    // The stream reports our order.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw = false;
    while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, user.next()).await {
        if let UserStreamEvent::Execution { order, .. } = ev {
            if order.client_order_id == id && order.status == OrderStatus::Canceled {
                saw = true;
                break;
            }
        }
    }
    assert!(saw, "no canceled executionReport on the user stream");
}
