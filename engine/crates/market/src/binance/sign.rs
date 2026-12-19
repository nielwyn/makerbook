//! HMAC-SHA256 request signing for Binance signed endpoints.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Lowercase hex HMAC-SHA256 of `query` keyed with `secret` (Binance `signature` parameter).
pub fn sign_query(secret: &[u8], query: &str) -> String {
    // HMAC accepts keys of any length, so this cannot fail.
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(secret).expect("HMAC accepts keys of any length");
    mac.update(query.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Public test vector from the Binance spot API documentation (not a real key).
    #[test]
    fn binance_public_doc_vector() {
        let secret = "NhqPtmdSJYdKjVHjA7PZj4Mge3R5YNiP1e3UZjInClVN65XAbvqqM6A7H5fATj0j";
        let query = "symbol=LTCBTC&side=BUY&type=LIMIT&timeInForce=GTC&quantity=1&price=0.1&recvWindow=5000&timestamp=1499827319559";
        assert_eq!(
            sign_query(secret.as_bytes(), query),
            "c8db56825ae71d6d79447849e617115f4a920fa2acdcab2b053c4b2838bd6b71"
        );
    }

    #[test]
    fn empty_inputs_are_fine() {
        assert_eq!(sign_query(b"", "").len(), 64);
    }
}
