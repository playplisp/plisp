//! The rigs' error codes, from WS-FK's one source `hw/factory/codes.toml` (shipped in the image as
//! `/etc/plisp-rig/codes.toml`). The host reads it once at start and gives the station app only its
//! own station's codes and the any-station `X0` ones, with the four actions, as the read-only file
//! `codes` (EDN): `{:codes {"U3-03" ["底部触点无法识别" "Docking pads fail" :retry] ...}
//! :actions {:retry ["重试" "Retry: reseat the unit ..."] ...}}`. With no file, or a bad one, the
//! host serves nothing and the app fails closed (no START). Never a copy in the repo or the image.
use std::collections::BTreeMap;

/// The codes this crate was built with (the harness, `--fake` and the website's simulator).
pub const BUILT_IN: &str = include_str!("../../hw/factory/codes.toml");

/// What the operator does (`codes.toml` `[actions]`).
pub const ACTIONS: [&str; 4] = ["retry", "again", "ng", "call"];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Codes {
    pub codes: BTreeMap<String, Code>,
    /// Action to its Chinese and English texts.
    pub actions: BTreeMap<String, (String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    pub zh: String,
    pub en: String,
    pub action: String,
}

/// Every code in the file, checked: the form `<letter><station digit>-<two digits>`, both texts,
/// and an action from `ACTIONS`.
pub fn parse(text: &str) -> Result<Codes, String> {
    let v: toml::Table = text.parse().map_err(|e| format!("codes.toml: {e}"))?;
    let codes = v
        .get("code")
        .and_then(|c| c.as_table())
        .ok_or("codes.toml: no [code.*] tables")?;
    let mut actions = BTreeMap::new();
    for a in ACTIONS {
        let t = v
            .get("actions")
            .and_then(|x| x.get(a))
            .and_then(|x| x.as_array())
            .and_then(|x| {
                Some((
                    x.first()?.as_str()?.to_string(),
                    x.get(1)?.as_str()?.to_string(),
                ))
            })
            .ok_or(format!("codes.toml: no [actions] {a}"))?;
        actions.insert(a.to_string(), t);
    }
    let mut out = BTreeMap::new();
    for (id, c) in codes {
        let b = id.as_bytes();
        if b.len() != 5
            || !b[0].is_ascii_uppercase()
            || !b[1].is_ascii_digit()
            || b[2] != b'-'
            || !b[3..].iter().all(u8::is_ascii_digit)
        {
            return Err(format!("codes.toml: bad code {id}"));
        }
        let s = |k: &str| {
            c.get(k)
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .ok_or(format!("codes.toml: {id} has no {k}"))
        };
        let action = s("action")?;
        if !ACTIONS.contains(&action.as_str()) {
            return Err(format!("codes.toml: {id} has action {action}"));
        }
        out.insert(
            id.clone(),
            Code {
                zh: s("zh")?,
                en: s("en")?,
                action,
            },
        );
    }
    Ok(Codes {
        codes: out,
        actions,
    })
}

fn edn_str(s: &str) -> String {
    let mut o = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The station's codes (`station` is its digit: `'3'` for S3) and the any-station ones, as EDN.
pub fn for_station(all: &Codes, station: char) -> String {
    let mut o = String::from("{:actions {");
    for (a, (zh, en)) in &all.actions {
        o.push_str(&format!(":{a} [{} {}]\n", edn_str(zh), edn_str(en)));
    }
    o.push_str("}\n:codes {");
    for (id, c) in &all.codes {
        let d = id.as_bytes()[1] as char;
        if d == station || d == '0' {
            o.push_str(&format!(
                "{} [{} {} :{}]\n",
                edn_str(id),
                edn_str(&c.zh),
                edn_str(&c.en),
                c.action
            ));
        }
    }
    o.push_str("}}");
    o
}

/// The station's digit from its name: `S3` → `'3'`, `parts` → `'4'`.
pub fn digit_of(station: &str) -> Option<char> {
    match station {
        "S1" => Some('1'),
        "S2" => Some('2'),
        "S3" => Some('3'),
        "parts" => Some('4'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edn::Edn;

    const FILE: &str = BUILT_IN;

    #[test]
    fn the_factory_file_reads_and_each_station_gets_its_own_and_the_x0_codes() {
        let all = parse(FILE).unwrap();
        assert!(all.codes.len() >= 50, "{}", all.codes.len());
        assert_eq!(all.codes["X0-11"].action, "call");
        assert_eq!(all.actions["again"].0, "重新开始");
        let s3 = crate::edn::read(&for_station(&all, '3')).unwrap();
        assert!(s3.get("actions").and_then(|a| a.get("call")).is_some());
        let Some(Edn::Map(m)) = s3.get("codes") else {
            panic!("a map")
        };
        let get = |k: &str| m.get(&Edn::Str(k.into())).cloned();
        assert!(get("U3-03").is_some() && get("X0-02").is_some());
        assert!(get("P1-01").is_none(), "no other station's codes");
        assert_eq!(
            get("U3-03"),
            Some(Edn::Vec(vec![
                Edn::Str(all.codes["U3-03"].zh.clone()),
                Edn::Str(all.codes["U3-03"].en.clone()),
                Edn::kw("retry")
            ]))
        );
        assert!(for_station(&all, '3').len() < calc_core::services::HOST_MAX_BYTES);
        let acts = "[actions]\nretry=[\"a\",\"b\"]\nagain=[\"a\",\"b\"]\nng=[\"a\",\"b\"]\ncall=[\"a\",\"b\"]\n";
        assert!(
            parse(&format!(
                "{acts}[code.X0-01]\nzh=\"a\"\nen=\"b\"\naction=\"call\""
            ))
            .is_ok()
        );
        assert!(
            parse(&format!(
                "{acts}[code.Q9-1]\nzh=\"a\"\nen=\"b\"\naction=\"call\""
            ))
            .is_err()
        );
        assert!(
            parse(&format!(
                "{acts}[code.X0-01]\nzh=\"a\"\nen=\"b\"\naction=\"panic\""
            ))
            .is_err()
        );
        assert!(
            parse("[code.X0-01]\nzh=\"a\"\nen=\"b\"\naction=\"call\"").is_err(),
            "no actions"
        );
        assert!(parse("not toml [").is_err());
        assert_eq!(digit_of("S3"), Some('3'));
    }
}
