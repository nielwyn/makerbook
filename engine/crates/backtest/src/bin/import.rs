//! makerbook-import: downloads Binance monthly 1m kline dumps from data.binance.vision
//! (public market data, mainnet allowed) into `{data_dir}/binance/spot/monthly/klines/...`.
//!
//! `makerbook-import --symbol BTCUSDT --from 2024-01 --to 2024-03 [--data-dir DIR]`
//!
//! Per month: fetch `.CHECKSUM`, skip if the local zip already matches, else download the
//! zip, verify its sha256 and write it atomically (tmp + rename). Exits non-zero on a
//! checksum mismatch.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use makerbook_backtest::month_path;
use makerbook_domain::Symbol;
use sha2::{Digest, Sha256};

const BASE_URL: &str = "https://data.binance.vision/data/spot/monthly/klines";
const USAGE: &str =
    "usage: makerbook-import --symbol BTCUSDT --from YYYY-MM --to YYYY-MM [--data-dir DIR]";

struct Args {
    symbol: Symbol,
    from: (i32, u32),
    to: (i32, u32),
    data_dir: PathBuf,
}

fn parse_month(s: &str) -> Result<(i32, u32)> {
    let (y, m) = s
        .split_once('-')
        .with_context(|| format!("bad month {s:?}, want YYYY-MM"))?;
    let y: i32 = y.parse().with_context(|| format!("bad year in {s:?}"))?;
    let m: u32 = m.parse().with_context(|| format!("bad month in {s:?}"))?;
    if !(1..=12).contains(&m) || !(2017..=9999).contains(&y) {
        bail!("month out of range: {s:?}");
    }
    Ok((y, m))
}

fn parse_args() -> Result<Args> {
    let mut symbol = None;
    let mut from = None;
    let mut to = None;
    let mut data_dir = std::env::var_os("MAKERBOOK_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./data"));
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .with_context(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag.as_str() {
            "--symbol" => symbol = Some(Symbol::parse(&value()?)?),
            "--from" => from = Some(parse_month(&value()?)?),
            "--to" => to = Some(parse_month(&value()?)?),
            "--data-dir" => data_dir = PathBuf::from(value()?),
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    let (Some(symbol), Some(from), Some(to)) = (symbol, from, to) else {
        bail!("{USAGE}");
    };
    if from > to {
        bail!("--from must not be after --to");
    }
    Ok(Args {
        symbol,
        from,
        to,
        data_dir,
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `<sha256 hex>  <filename>` → lowercase hex.
fn parse_checksum(body: &str) -> Result<String> {
    let h = body.split_whitespace().next().context("empty CHECKSUM")?;
    if h.len() != 64 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("bad CHECKSUM line {body:?}");
    }
    Ok(h.to_ascii_lowercase())
}

async fn get(client: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("GET {url}"))?
        .error_for_status()
        .with_context(|| format!("GET {url}"))?;
    Ok(resp
        .bytes()
        .await
        .with_context(|| format!("read {url}"))?
        .to_vec())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent")?;
    std::fs::create_dir_all(dir).with_context(|| format!("mkdir {}", dir.display()))?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename to {}", path.display()))?;
    Ok(())
}

fn months(from: (i32, u32), to: (i32, u32)) -> Vec<(i32, u32)> {
    let mut out = Vec::new();
    let (mut y, mut m) = from;
    while (y, m) <= to {
        out.push((y, m));
        (y, m) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    }
    out
}

async fn import_month(client: &reqwest::Client, args: &Args, y: i32, m: u32) -> Result<()> {
    let sym = &args.symbol;
    let path = month_path(&args.data_dir, sym, y, m);
    let name = format!("{sym}-1m-{y:04}-{m:02}.zip");
    let url = format!("{BASE_URL}/{sym}/1m/{name}");
    let checksum_body = get(client, &format!("{url}.CHECKSUM")).await?;
    let want = parse_checksum(&String::from_utf8_lossy(&checksum_body))?;

    if let Ok(existing) = std::fs::read(&path) {
        if sha256_hex(&existing) == want {
            println!("skip {} (checksum ok)", path.display());
            return Ok(());
        }
        println!("re-download {} (checksum differs)", path.display());
    }
    let bytes = get(client, &url).await?;
    let got = sha256_hex(&bytes);
    if got != want {
        bail!("checksum mismatch for {name}: expected {want}, got {got}");
    }
    write_atomic(&path, &bytes)?;
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = parse_args()?;
    let client = reqwest::Client::builder()
        .user_agent("makerbook-import")
        .timeout(Duration::from_secs(300))
        .build()
        .context("build http client")?;
    for (y, m) in months(args.from, args.to) {
        import_month(&client, &args, y, m).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_parsing_and_ranges() {
        assert_eq!(parse_month("2024-01").expect("ok"), (2024, 1));
        assert!(parse_month("2024-13").is_err());
        assert!(parse_month("202401").is_err());
        assert_eq!(
            months((2023, 11), (2024, 2)),
            vec![(2023, 11), (2023, 12), (2024, 1), (2024, 2)]
        );
        assert!(months((2024, 2), (2024, 1)).is_empty());
    }

    #[test]
    fn checksum_parsing_and_hash() {
        let h = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(parse_checksum(&format!("{h}  x.zip\n")).expect("ok"), h);
        assert!(parse_checksum("zz  x.zip").is_err());
        assert_eq!(sha256_hex(b""), h);
    }

    #[test]
    fn atomic_write() {
        let dir = tempfile::tempdir().expect("tmp");
        let p = dir.path().join("a/b/c.zip");
        write_atomic(&p, b"abc").expect("write");
        assert_eq!(std::fs::read(&p).expect("read"), b"abc");
        assert!(!dir.path().join("a/b/c.zip.tmp").exists());
    }
}
