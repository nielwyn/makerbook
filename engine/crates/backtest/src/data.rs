//! Binance monthly 1m kline dumps (data.binance.vision): paths, month ranges and CSV parsing.

use std::io::Read;
use std::path::{Path, PathBuf};

use makerbook_domain::{Candle, Decimal, Interval, Symbol, TsMs};

use crate::BacktestError;

/// Timestamps at or above this are microseconds (Binance dumps from 2025 on).
const MICROS_THRESHOLD: i64 = 100_000_000_000_000;
const DAY_MS: i64 = 86_400_000;

/// `{data_dir}/binance/spot/monthly/klines/{SYM}/1m/{SYM}-1m-{YYYY}-{MM}.zip`.
pub fn month_path(data_dir: &Path, symbol: &Symbol, year: i32, month: u32) -> PathBuf {
    data_dir
        .join("binance")
        .join("spot")
        .join("monthly")
        .join("klines")
        .join(symbol.to_string())
        .join("1m")
        .join(month_file_name(symbol, year, month))
}

/// `{SYM}-1m-{YYYY}-{MM}.zip`.
pub(crate) fn month_file_name(symbol: &Symbol, year: i32, month: u32) -> String {
    format!("{symbol}-1m-{year:04}-{month:02}.zip")
}

/// (year, month) of a day count since 1970-01-01 (proleptic Gregorian, UTC).
fn civil_from_days(days: i64) -> (i32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        i32::try_from(y).unwrap_or(i32::MAX),
        u32::try_from(m).unwrap_or(1),
    )
}

fn year_month(ts_ms: TsMs) -> (i32, u32) {
    civil_from_days(ts_ms.div_euclid(DAY_MS))
}

/// Every (year, month) that overlaps `[start_ms, end_ms)`, oldest first. Empty if
/// `end_ms <= start_ms`.
pub fn months_covering(start_ms: TsMs, end_ms: TsMs) -> Vec<(i32, u32)> {
    if end_ms <= start_ms {
        return Vec::new();
    }
    let first = year_month(start_ms);
    let last = year_month(end_ms - 1);
    let mut out = Vec::new();
    let (mut y, mut m) = first;
    while (y, m) <= last {
        out.push((y, m));
        if m == 12 {
            y += 1;
            m = 1;
        } else {
            m += 1;
        }
    }
    out
}

fn bad(file: &str, msg: impl Into<String>) -> BacktestError {
    BacktestError::BadData {
        file: file.to_string(),
        msg: msg.into(),
    }
}

fn parse_ts(s: &str) -> Option<TsMs> {
    let v: i64 = s.trim().parse().ok()?;
    Some(if v >= MICROS_THRESHOLD { v / 1000 } else { v })
}

fn parse_dec(file: &str, line: u64, name: &str, s: &str) -> Result<Decimal, BacktestError> {
    Decimal::from_str_exact(s.trim())
        .map_err(|e| bad(file, format!("line {line}: {name} {s:?}: {e}")))
}

fn sort_dedup(candles: &mut Vec<Candle>) {
    candles.sort_by_key(|c| c.open_time_ms);
    candles.dedup_by_key(|c| c.open_time_ms);
}

/// Reads one monthly dump (a zip holding one header-less CSV) into closed 1m candles,
/// sorted by open time and deduplicated. A first row whose first field is not an integer
/// is treated as a header and skipped. Microsecond timestamps are converted to ms.
pub fn read_month_zip(path: &Path, symbol: &Symbol) -> Result<Vec<Candle>, BacktestError> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(BacktestError::MissingData(path.to_path_buf()))
        }
        Err(e) => return Err(e.into()),
    };
    let mut archive = zip::ZipArchive::new(file).map_err(|e| bad(&file_name, e.to_string()))?;
    if archive.len() != 1 {
        return Err(bad(
            &file_name,
            format!("expected 1 file in zip, found {}", archive.len()),
        ));
    }
    let mut csv_bytes = Vec::new();
    archive
        .by_index(0)
        .map_err(|e| bad(&file_name, e.to_string()))?
        .read_to_end(&mut csv_bytes)
        .map_err(|e| bad(&file_name, e.to_string()))?;

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(csv_bytes.as_slice());
    let minute = Interval::M1.duration_ms();
    let mut out = Vec::new();
    for (i, rec) in reader.records().enumerate() {
        let rec = rec.map_err(|e| bad(&file_name, e.to_string()))?;
        let line = u64::try_from(i).unwrap_or(u64::MAX) + 1;
        let field = |idx: usize| rec.get(idx).unwrap_or("");
        let Some(open_time_ms) = parse_ts(field(0)) else {
            if i == 0 {
                continue; // header row
            }
            return Err(bad(
                &file_name,
                format!("line {line}: open_time {:?}", field(0)),
            ));
        };
        if rec.len() < 9 {
            return Err(bad(
                &file_name,
                format!("line {line}: expected >= 9 fields, got {}", rec.len()),
            ));
        }
        let trades = field(8).trim().parse::<u64>().map_err(|e| {
            bad(
                &file_name,
                format!("line {line}: trades {:?}: {e}", field(8)),
            )
        })?;
        out.push(Candle {
            symbol: symbol.clone(),
            interval: Interval::M1,
            open_time_ms,
            close_time_ms: open_time_ms + minute - 1,
            open: parse_dec(&file_name, line, "open", field(1))?,
            high: parse_dec(&file_name, line, "high", field(2))?,
            low: parse_dec(&file_name, line, "low", field(3))?,
            close: parse_dec(&file_name, line, "close", field(4))?,
            volume: parse_dec(&file_name, line, "volume", field(5))?,
            quote_volume: parse_dec(&file_name, line, "quote_volume", field(7))?,
            trades,
            closed: true,
        });
    }
    sort_dedup(&mut out);
    Ok(out)
}

/// Loads closed 1m candles with open time in `[start_ms, end_ms)` from the monthly dumps
/// under `data_dir`, sorted and deduplicated. Any missing month → `MissingData`.
pub fn load_1m(
    data_dir: &Path,
    symbol: &Symbol,
    start_ms: TsMs,
    end_ms: TsMs,
) -> Result<Vec<Candle>, BacktestError> {
    let mut out = Vec::new();
    for (y, m) in months_covering(start_ms, end_ms) {
        let path = month_path(data_dir, symbol, y, m);
        if !path.is_file() {
            return Err(BacktestError::MissingData(path));
        }
        out.extend(
            read_month_zip(&path, symbol)?
                .into_iter()
                .filter(|c| c.open_time_ms >= start_ms && c.open_time_ms < end_ms),
        );
    }
    sort_dedup(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;
    use std::io::Write;

    fn btc() -> Symbol {
        Symbol::parse("BTCUSDT").expect("valid")
    }

    fn write_zip(path: &Path, csv: &str) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        let f = std::fs::File::create(path).expect("create");
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default());
        w.start_file("data.csv", opts).expect("start");
        w.write_all(csv.as_bytes()).expect("write");
        w.finish().expect("finish");
    }

    const JAN_2024: i64 = 1_704_067_200_000; // 2024-01-01T00:00:00Z

    fn row(ts: i64, close: &str) -> String {
        format!(
            "{ts},100.5,101,99.5,{close},2.5,{},250,7,1,100,0\n",
            ts + 59_999
        )
    }

    #[test]
    fn month_path_layout() {
        let p = month_path(Path::new("/d"), &btc(), 2024, 3);
        assert_eq!(
            p,
            PathBuf::from("/d/binance/spot/monthly/klines/BTCUSDT/1m/BTCUSDT-1m-2024-03.zip")
        );
    }

    #[test]
    fn civil_dates() {
        assert_eq!(year_month(0), (1970, 1));
        assert_eq!(year_month(JAN_2024), (2024, 1));
        assert_eq!(year_month(JAN_2024 - 1), (2023, 12));
        // 2024-02-29T23:59:59.999Z (leap day)
        assert_eq!(year_month(1_709_251_199_999), (2024, 2));
        assert_eq!(year_month(1_709_251_200_000), (2024, 3));
    }

    #[test]
    fn months_covering_year_boundary() {
        // 2023-11-15 .. 2024-02-01 (exclusive)
        let start = 1_700_006_400_000;
        let end = 1_706_745_600_000;
        assert_eq!(
            months_covering(start, end),
            vec![(2023, 11), (2023, 12), (2024, 1)]
        );
        assert_eq!(months_covering(start, end + 1), {
            let mut v = vec![(2023, 11), (2023, 12), (2024, 1)];
            v.push((2024, 2));
            v
        });
        assert!(months_covering(end, end).is_empty());
        assert!(months_covering(end, start).is_empty());
    }

    #[test]
    fn parses_header_micros_dedup_and_sort() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("x.zip");
        let t1 = JAN_2024 + 60_000;
        let csv = format!(
            "open_time,open,high,low,close,volume,close_time,quote_volume,count,tbb,tbq,ignore\n{}{}{}",
            row(t1 * 1000, "100.7"), // µs
            row(JAN_2024, "100.6"),
            row(t1, "999"), // duplicate open time
        );
        write_zip(&path, &csv);
        let c = read_month_zip(&path, &btc()).expect("read");
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].open_time_ms, JAN_2024);
        assert_eq!(c[0].close_time_ms, JAN_2024 + 59_999);
        assert_eq!(c[0].close, dec!(100.6));
        assert_eq!(c[1].open_time_ms, t1);
        assert_eq!(c[1].close, dec!(100.7));
        assert_eq!(c[0].open, dec!(100.5));
        assert_eq!(c[0].high, dec!(101));
        assert_eq!(c[0].low, dec!(99.5));
        assert_eq!(c[0].volume, dec!(2.5));
        assert_eq!(c[0].quote_volume, dec!(250));
        assert_eq!(c[0].trades, 7);
        assert!(c[0].closed);
        assert_eq!(c[0].interval, Interval::M1);
    }

    #[test]
    fn bad_rows_error() {
        let dir = tempfile::tempdir().expect("tmp");
        let path = dir.path().join("x.zip");
        write_zip(
            &path,
            &format!("{}abc,1,1,1,1,1,1,1,1\n", row(JAN_2024, "1")),
        );
        assert!(matches!(
            read_month_zip(&path, &btc()),
            Err(BacktestError::BadData { .. })
        ));
        write_zip(&path, &format!("{JAN_2024},x,1,1,1,1,1,1,1\n"));
        assert!(matches!(
            read_month_zip(&path, &btc()),
            Err(BacktestError::BadData { .. })
        ));
        std::fs::write(&path, b"not a zip").expect("write");
        assert!(matches!(
            read_month_zip(&path, &btc()),
            Err(BacktestError::BadData { .. })
        ));
    }

    #[test]
    fn missing_data() {
        let dir = tempfile::tempdir().expect("tmp");
        let p = dir.path().join("nope.zip");
        assert!(matches!(read_month_zip(&p, &btc()), Err(BacktestError::MissingData(x)) if x == p));
        let err = load_1m(dir.path(), &btc(), JAN_2024, JAN_2024 + 60_000).unwrap_err();
        assert!(
            matches!(err, BacktestError::MissingData(x) if x == month_path(dir.path(), &btc(), 2024, 1))
        );
    }

    #[test]
    fn load_filters_range_across_months() {
        let dir = tempfile::tempdir().expect("tmp");
        let dec_last = JAN_2024 - 60_000;
        write_zip(
            &month_path(dir.path(), &btc(), 2023, 12),
            &format!("{}{}", row(dec_last - 60_000, "1"), row(dec_last, "2")),
        );
        write_zip(
            &month_path(dir.path(), &btc(), 2024, 1),
            &format!(
                "{}{}{}",
                row(JAN_2024 + 120_000, "5"),
                row(JAN_2024, "3"),
                row(JAN_2024 + 60_000, "4")
            ),
        );
        let c = load_1m(dir.path(), &btc(), dec_last, JAN_2024 + 120_000).expect("load");
        let closes: Vec<Decimal> = c.iter().map(|c| c.close).collect();
        assert_eq!(closes, vec![dec!(2), dec!(3), dec!(4)]);
    }
}
