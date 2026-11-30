//! The daily bundle (`docs/design/factory-test.md` §23 path 1): one `.zip` the line lead sends to
//! the WeChat group at the end of a shift. A plain zip (stored, no compression), so any phone
//! opens it. Inside:
//!
//! - `<station>-<day>.edn`, the day's signed-chain log, as written;
//! - `yield.csv`, the day's yield sheet, Chinese headings first (UTF-8 with a BOM, for Excel);
//! - `manifest.txt`, one `sha256  name` line per file, then the chain's head;
//! - `manifest.sig`, the station's Ed25519 signature of `manifest.txt`, in hex;
//! - `说明-README.txt`, what this is, both languages.
use crate::edn::{self, Edn};
use crate::log::{Log, sha256_hex};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const README: &str = "p'lisp 工位日志 / station log\r\n\
\r\n\
请把这个文件原样发到微信群。不要解压,不要修改。\r\n\
Send this file to the WeChat group as it is. Do not unzip or change it.\r\n\
\r\n\
yield.csv: 当天直通率 / the day's first-pass yield (Excel).\r\n\
manifest.sig: 工位签名 / the station's signature; a changed file fails the check.\r\n\
\r\n\
辛苦了,加油! 每一台都经过你的手。多谢晒! — 设计这块板的人\r\n\
Thank you, from the people who designed this board.\r\n";

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffffu32;
    for b in data {
        c ^= *b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
    }
    !c
}

/// A stored zip of `files` (name, bytes). Names are UTF-8 (flag bit 11).
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let off = out.len() as u32;
        let crc = crc32(data);
        let n = name.as_bytes();
        let head = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend(sig.to_le_bytes());
            if central {
                h.extend(20u16.to_le_bytes()); // made by
            }
            h.extend(20u16.to_le_bytes()); // needed
            h.extend(0x0800u16.to_le_bytes()); // UTF-8 names
            h.extend(0u16.to_le_bytes()); // stored
            h.extend(0u16.to_le_bytes()); // time
            h.extend(0x5b7du16.to_le_bytes()); // 2025-11-29: a fixed date, so a bundle is the same bytes
            h.extend(crc.to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((n.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes()); // extra
            if central {
                h.extend(0u16.to_le_bytes()); // comment
                h.extend(0u16.to_le_bytes()); // disk
                h.extend(0u16.to_le_bytes()); // internal attrs
                h.extend(0u32.to_le_bytes()); // external attrs
                h.extend(off.to_le_bytes());
            }
            h.extend(n);
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend(data);
        central.extend(head(0x0201_4b50, true));
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]);
    out.extend((files.len() as u16).to_le_bytes());
    out.extend((files.len() as u16).to_le_bytes());
    out.extend(cd_len.to_le_bytes());
    out.extend(cd_off.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// The files of a stored zip (only what `zip` writes).
pub fn unzip(bytes: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let mut i = 0;
    let mut out = Vec::new();
    let u16_at =
        |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?) as usize);
    let u32_at = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    while u32_at(i)? == 0x0403_4b50 {
        let size = u32_at(i + 18)? as usize;
        let nlen = u16_at(i + 26)?;
        let elen = u16_at(i + 28)?;
        let name = String::from_utf8(bytes.get(i + 30..i + 30 + nlen)?.to_vec()).ok()?;
        let start = i + 30 + nlen + elen;
        let data = bytes.get(start..start + size)?.to_vec();
        if crc32(&data) != u32_at(i + 14)? {
            return None;
        }
        out.push((name, data));
        i = start + size;
    }
    Some(out)
}

/// One CSV field: quoted when it holds a comma, quote or line end, and never read by a spreadsheet
/// as a formula (a leading `= + - @` gets a `'`).
fn field(s: &str) -> String {
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// The yield sheet of one day's lines: one row of totals, one column per reject code, then a row
/// per unit (its last result that day wins).
pub fn yield_csv(lines: &[&str], day: &str, station: &str) -> String {
    let mut last: BTreeMap<String, (String, String)> = BTreeMap::new();
    let mut tries: BTreeMap<String, u32> = BTreeMap::new();
    let mut first_ok = 0;
    for l in lines {
        let Ok(v) = edn::read(l) else { continue };
        let (Some(chip), Some(res)) = (
            v.get("chip").and_then(Edn::as_str),
            v.get("result").and_then(Edn::as_kw),
        ) else {
            continue;
        };
        let t = tries.entry(chip.into()).or_default();
        *t += 1;
        if *t == 1 && res == "pass" {
            first_ok += 1;
        }
        let code = v
            .get("code")
            .and_then(Edn::as_str)
            .unwrap_or("")
            .to_string();
        last.insert(chip.into(), (res.into(), code));
    }
    let total = last.len();
    let ok = last.values().filter(|(r, _)| r == "pass").count();
    let mut codes: BTreeMap<&str, usize> = BTreeMap::new();
    for (r, c) in last.values() {
        if r != "pass" {
            *codes.entry(if c.is_empty() { "?" } else { c }).or_default() += 1;
        }
    }
    let fpy = if total == 0 {
        0.0
    } else {
        100.0 * first_ok as f64 / total as f64
    };
    let mut s = String::from(
        "\u{feff}日期 Date,工位 Station,投入 In,合格 OK,不良 NG,直通率 First-pass yield",
    );
    for c in codes.keys() {
        s.push_str(&format!(",{}", field(c)));
    }
    s.push_str(&format!(
        "\r\n{day},{},{total},{ok},{},{fpy:.1}%",
        field(station),
        total - ok
    ));
    for n in codes.values() {
        s.push_str(&format!(",{n}"));
    }
    s.push_str("\r\n\r\n芯片 Chip ID,结果 Result,代码 Code\r\n");
    for (chip, (r, c)) in &last {
        s.push_str(&format!("{},{r},{}\r\n", field(chip), field(c)));
    }
    s
}

/// Write `<station>-<day>.zip` for `day` into `out_dir`. Gives its path.
pub fn write_day(
    log: &Log,
    day: &str,
    key: &SigningKey,
    out_dir: &Path,
) -> std::io::Result<PathBuf> {
    let log_name = format!("{}-{day}.edn", log.station);
    let text = fs::read_to_string(log.file(day)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let head = lines
        .last()
        .map(|l| sha256_hex(l.as_bytes()))
        .unwrap_or_default();
    let csv = yield_csv(&lines, day, &log.station).into_bytes();
    let mut files = vec![
        (log_name, text.clone().into_bytes()),
        ("yield.csv".to_string(), csv),
    ];
    let mut manifest = String::new();
    for (n, d) in &files {
        manifest.push_str(&format!("{}  {n}\n", sha256_hex(d)));
    }
    manifest.push_str(&format!(
        "head {head}\nkey {}\n",
        crate::log::hex(key.verifying_key().as_bytes())
    ));
    let sig = crate::log::hex(&key.sign(manifest.as_bytes()).to_bytes());
    files.push(("manifest.txt".into(), manifest.into_bytes()));
    files.push(("manifest.sig".into(), sig.into_bytes()));
    files.push(("说明-README.txt".into(), README.as_bytes().to_vec()));
    fs::create_dir_all(out_dir)?;
    let path = out_dir.join(format!("{}-{day}.zip", log.station));
    crate::services::write_atomic(&path, &zip(&files))?;
    Ok(path)
}

/// Check a bundle against a station's public key: the signature, then every file's hash. The
/// import's first step (it then checks the chain against the day before).
pub fn verify(bytes: &[u8], public: &VerifyingKey) -> Result<(), String> {
    let files = unzip(bytes).ok_or("not a bundle zip")?;
    let get = |n: &str| {
        files
            .iter()
            .find(|f| f.0 == n)
            .map(|f| &f.1)
            .ok_or(format!("no {n}"))
    };
    let manifest = get("manifest.txt")?;
    let sig_hex = String::from_utf8_lossy(get("manifest.sig")?).to_string();
    let sig_bytes: Vec<u8> = (0..sig_hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(sig_hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    let sig = Signature::from_slice(&sig_bytes).map_err(|_| "bad signature bytes")?;
    public
        .verify(manifest, &sig)
        .map_err(|_| "the signature does not match")?;
    for line in String::from_utf8_lossy(manifest).lines() {
        if let Some((h, n)) = line.split_once("  ") {
            if sha256_hex(get(n)?) != h {
                return Err(format!("{n} was changed"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_verifies_and_a_changed_byte_fails() {
        let d = std::env::temp_dir().join(format!("calc-linux-bundle-{}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        let mut log = Log::open(&d.join("log"), "S3").unwrap();
        let t = 1_795_900_000_000;
        for (chip, res, code) in [
            ("E1", "pass", ""),
            ("E2", "ng", "S3-21"),
            ("E2", "pass", ""),
            ("E3", "ng", "S3-04"),
        ] {
            let mut r = Edn::map([("chip", Edn::str(chip)), ("result", Edn::kw(res))]);
            if !code.is_empty() {
                r = r.with("code", Edn::str(code));
            }
            log.append(r, t).unwrap();
        }
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let day = crate::log::day_of(t, 480);
        let p = write_day(&log, &day, &key, &d.join("usb")).unwrap();
        let bytes = fs::read(&p).unwrap();
        verify(&bytes, &key.verifying_key()).unwrap();
        let files = unzip(&bytes).unwrap();
        let csv = String::from_utf8(files[1].1.clone()).unwrap();
        // E1 first pass; E2 passed on its second try; E3 failed: 3 in, 2 OK, 33.3 % first pass.
        assert!(csv.contains(",S3,3,2,1,33.3%,1"), "{csv}");
        let mut bad = bytes.clone();
        let at = bad.windows(5).position(|w| w == b"S3-21").unwrap();
        bad[at + 4] = b'2';
        assert!(verify(&bad, &key.verifying_key()).is_err());
        let other = SigningKey::from_bytes(&[8u8; 32]);
        assert!(verify(&bytes, &other.verifying_key()).is_err());
    }
}
