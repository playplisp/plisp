//! The station log (`docs/design/factory-test.md` §23): one EDN map a line, each carrying the
//! SHA-256 of the line before it, so a missing or changed line breaks the chain. A day's file is
//! `<station>-<YYYY-MM-DD>.edn`, the day in the factory's time zone (UTC+8 unless set).
//!
//! Records are keyed by chip ID and never carry a name (an operator is a card number).
use crate::edn::{self, Edn};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The chain's first `:prev`.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `YYYY-MM-DD` of a Unix time in ms, at `offset_min` from UTC (Howard Hinnant's civil date).
pub fn day_of(unix_ms: i64, offset_min: i32) -> String {
    let days = (unix_ms / 1000 + offset_min as i64 * 60).div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

pub struct Log {
    dir: PathBuf,
    pub station: String,
    pub offset_min: i32,
    n: i64,
    head: String,
}

impl Log {
    /// Open the log in `dir`, finding the chain's head from the newest file.
    pub fn open(dir: &Path, station: &str) -> std::io::Result<Log> {
        fs::create_dir_all(dir)?;
        let mut log = Log {
            dir: dir.into(),
            station: station.into(),
            offset_min: 8 * 60,
            n: 0,
            head: GENESIS.into(),
        };
        if let Some(last) = log.days().last() {
            let path = log.file(last);
            let mut text = fs::read_to_string(&path)?;
            // A power cut mid-line: drop the torn tail, so the chain goes on from the last whole line.
            if !text.is_empty() && !text.ends_with('\n') {
                let keep = text.rfind('\n').map_or(0, |i| i + 1);
                text.truncate(keep);
                fs::OpenOptions::new()
                    .write(true)
                    .open(&path)?
                    .set_len(keep as u64)?;
            }
            if let Some(line) = text.lines().last() {
                log.head = sha256_hex(line.as_bytes());
                log.n = edn::read(line)
                    .ok()
                    .and_then(|v| v.get("n").and_then(Edn::as_int))
                    .unwrap_or(0);
            }
        }
        Ok(log)
    }

    pub fn file(&self, day: &str) -> PathBuf {
        self.dir.join(format!("{}-{day}.edn", self.station))
    }

    /// The days that have a file, oldest first.
    pub fn days(&self) -> Vec<String> {
        let pre = format!("{}-", self.station);
        let mut v: Vec<String> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().into_string().ok()?;
                n.strip_prefix(&pre)?
                    .strip_suffix(".edn")
                    .map(str::to_string)
            })
            .collect();
        v.sort();
        v
    }

    /// Append `rec` (a map) at `unix_ms`, synced before this returns. Gives the line written.
    pub fn append(&mut self, rec: Edn, unix_ms: i64) -> std::io::Result<String> {
        self.n += 1;
        let line = rec
            .with("n", Edn::Int(self.n))
            .with("at", Edn::Int(unix_ms))
            .with("station", Edn::str(&self.station))
            .with("prev", Edn::str(&self.head))
            .print();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.file(&day_of(unix_ms, self.offset_min)))?;
        // One write, so a cut never leaves a line without its end.
        f.write_all(format!("{line}\n").as_bytes())?;
        f.sync_all()?;
        self.head = sha256_hex(line.as_bytes());
        Ok(line)
    }

    /// True if the newest record for `chip` (today and yesterday) is a pass (the OTP guard asks).
    pub fn passed(&self, chip: &str) -> bool {
        let mut newest = None;
        for d in self.days().iter().rev().take(2).rev() {
            for l in fs::read_to_string(self.file(d)).unwrap_or_default().lines() {
                if let Ok(v) = edn::read(l)
                    && v.get("chip").and_then(Edn::as_str) == Some(chip)
                    && let Some(r) = v.get("result").and_then(Edn::as_kw)
                {
                    newest = Some(r == "pass");
                }
            }
        }
        newest == Some(true)
    }
}

/// Check that `lines` chain from `prev`: each line's `:prev` is the hash of the one before.
/// Gives the hash of the last line, or the number of the first line that breaks.
pub fn verify_chain(lines: &[&str], prev: &str) -> Result<String, usize> {
    let mut head = prev.to_string();
    for (i, l) in lines.iter().enumerate() {
        let ok = edn::read(l)
            .ok()
            .and_then(|v| v.get("prev").and_then(Edn::as_str).map(|p| p == head));
        if ok != Some(true) {
            return Err(i + 1);
        }
        head = sha256_hex(l.as_bytes());
    }
    Ok(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_civil_dates_in_china_time() {
        // 2026-11-28 16:30 UTC is 2026-11-29 00:30 in China.
        let t = 1_795_883_400_000;
        assert_eq!(day_of(t, 0), "2026-11-28");
        assert_eq!(day_of(t, 480), "2026-11-29");
        assert_eq!(day_of(0, 0), "1970-01-01");
    }

    #[test]
    fn the_chain_holds_and_an_edit_breaks_it() {
        let d = std::env::temp_dir().join(format!("calc-linux-log-{}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        let mut log = Log::open(&d, "S3").unwrap();
        let t = 1_795_900_000_000;
        log.append(
            Edn::map([("chip", Edn::str("E1")), ("result", Edn::kw("pass"))]),
            t,
        )
        .unwrap();
        log.append(
            Edn::map([("chip", Edn::str("E2")), ("result", Edn::kw("ng"))]),
            t + 1,
        )
        .unwrap();
        // Reopened, it carries on the same chain.
        let mut log = Log::open(&d, "S3").unwrap();
        log.append(Edn::map([("chip", Edn::str("E3"))]), t + 2)
            .unwrap();
        let text = fs::read_to_string(log.file(&day_of(t, 480))).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(verify_chain(&lines, GENESIS).is_ok());
        assert!(log.passed("E1") && !log.passed("E2"));
        // A later fail wins over an earlier pass.
        log.append(
            Edn::map([("chip", Edn::str("E1")), ("result", Edn::kw("ng"))]),
            t + 3,
        )
        .unwrap();
        assert!(!log.passed("E1"));
        // A torn last line is dropped on open.
        let f = log.file(&day_of(t, 480));
        let mut torn = fs::read_to_string(&f).unwrap();
        torn.push_str("{:chip \"E9\" :resu");
        fs::write(&f, torn).unwrap();
        let mut log = Log::open(&d, "S3").unwrap();
        log.append(Edn::map([("chip", Edn::str("E4"))]), t + 4)
            .unwrap();
        let all = fs::read_to_string(&f).unwrap();
        let all: Vec<&str> = all.lines().collect();
        assert!(verify_chain(&all, GENESIS).is_ok() && !all.iter().any(|l| l.contains("E9")));
        let edited = lines[0].replace(":pass", ":ng");
        assert_eq!(
            verify_chain(&[&edited, lines[1], lines[2]], GENESIS),
            Err(2)
        );
        assert_eq!(verify_chain(&[lines[0], lines[2]], GENESIS), Err(2));
    }
}
