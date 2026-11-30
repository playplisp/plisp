//! The small EDN the rig peer reads and writes: what a p'lisp app sends over the link
//! (`docs/CONTRACTS.md` §20.8: nil, booleans, integers, strings, keywords, and vectors and maps of
//! these). The peer keeps its own reader so it never runs on the app's metered heap.
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Edn {
    Nil,
    Bool(bool),
    Int(i64),
    Str(String),
    /// Without the colon: `job`, `s3/pass`.
    Kw(String),
    Vec(Vec<Edn>),
    Map(BTreeMap<Edn, Edn>),
}

impl Edn {
    pub fn kw(s: &str) -> Edn {
        Edn::Kw(s.to_string())
    }
    pub fn str(s: &str) -> Edn {
        Edn::Str(s.to_string())
    }
    /// A map from `(keyword, value)` pairs.
    pub fn map<I: IntoIterator<Item = (&'static str, Edn)>>(pairs: I) -> Edn {
        Edn::Map(pairs.into_iter().map(|(k, v)| (Edn::kw(k), v)).collect())
    }
    /// The value at keyword `k` of a map.
    pub fn get(&self, k: &str) -> Option<&Edn> {
        match self {
            Edn::Map(m) => m.get(&Edn::kw(k)),
            _ => None,
        }
    }
    pub fn as_kw(&self) -> Option<&str> {
        match self {
            Edn::Kw(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Edn::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Edn::Int(n) => Some(*n),
            _ => None,
        }
    }
    /// A copy with `k` set to `v` (a map; anything else becomes a map).
    pub fn with(mut self, k: &str, v: Edn) -> Edn {
        if !matches!(self, Edn::Map(_)) {
            self = Edn::Map(BTreeMap::new());
        }
        if let Edn::Map(m) = &mut self {
            m.insert(Edn::kw(k), v);
        }
        self
    }

    /// Printed as the core printer prints it, keys in a fixed order (so a log line hashes the same
    /// every time).
    pub fn print(&self) -> String {
        let mut s = String::new();
        self.print_to(&mut s);
        s
    }

    fn print_to(&self, s: &mut String) {
        match self {
            Edn::Nil => s.push_str("nil"),
            Edn::Bool(b) => s.push_str(if *b { "true" } else { "false" }),
            Edn::Int(n) => {
                let _ = write!(s, "{n}");
            }
            Edn::Str(t) => {
                s.push('"');
                for c in t.chars() {
                    match c {
                        '"' => s.push_str("\\\""),
                        '\\' => s.push_str("\\\\"),
                        '\n' => s.push_str("\\n"),
                        '\t' => s.push_str("\\t"),
                        '\r' => s.push_str("\\r"),
                        c => s.push(c),
                    }
                }
                s.push('"');
            }
            Edn::Kw(k) => {
                s.push(':');
                s.push_str(k);
            }
            Edn::Vec(items) => {
                s.push('[');
                for (i, v) in items.iter().enumerate() {
                    if i > 0 {
                        s.push(' ');
                    }
                    v.print_to(s);
                }
                s.push(']');
            }
            Edn::Map(m) => {
                s.push('{');
                for (i, (k, v)) in m.iter().enumerate() {
                    if i > 0 {
                        s.push_str(", ");
                    }
                    k.print_to(s);
                    s.push(' ');
                    v.print_to(s);
                }
                s.push('}');
            }
        }
    }
}

/// Read one value. `Err` names what was wrong; nothing after the value but space is allowed.
pub fn read(text: &str) -> Result<Edn, String> {
    let mut r = Reader {
        s: text.as_bytes(),
        i: 0,
        text,
    };
    let v = r.value(0)?;
    r.space();
    if r.i != r.s.len() {
        return Err(format!("text after the value at {}", r.i));
    }
    Ok(v)
}

/// Deeper than this is refused (the link allows 16).
const MAX_DEPTH: usize = 16;

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
    text: &'a str,
}

impl Reader<'_> {
    fn space(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',')
        {
            self.i += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Edn, String> {
        if depth > MAX_DEPTH {
            return Err("too deep".into());
        }
        self.space();
        let Some(&c) = self.s.get(self.i) else {
            return Err("end of text".into());
        };
        match c {
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                loop {
                    self.space();
                    match self.s.get(self.i) {
                        Some(b']') => {
                            self.i += 1;
                            return Ok(Edn::Vec(items));
                        }
                        Some(_) => items.push(self.value(depth + 1)?),
                        None => return Err("unclosed [".into()),
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut m = BTreeMap::new();
                loop {
                    self.space();
                    match self.s.get(self.i) {
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(Edn::Map(m));
                        }
                        Some(_) => {
                            let k = self.value(depth + 1)?;
                            let v = self.value(depth + 1)?;
                            m.insert(k, v);
                        }
                        None => return Err("unclosed {".into()),
                    }
                }
            }
            b'"' => {
                self.i += 1;
                let mut out = String::new();
                let start = self.i;
                let mut chars = self.text[start..].char_indices();
                while let Some((off, ch)) = chars.next() {
                    match ch {
                        '"' => {
                            self.i = start + off + 1;
                            return Ok(Edn::Str(out));
                        }
                        '\\' => match chars.next() {
                            Some((_, 'n')) => out.push('\n'),
                            Some((_, 't')) => out.push('\t'),
                            Some((_, 'r')) => out.push('\r'),
                            Some((_, e)) => out.push(e),
                            None => break,
                        },
                        ch => out.push(ch),
                    }
                }
                Err("unclosed string".into())
            }
            b':' => {
                self.i += 1;
                let t = self.token();
                if t.is_empty() {
                    return Err("empty keyword".into());
                }
                Ok(Edn::Kw(t.to_string()))
            }
            _ => {
                let t = self.token();
                match t {
                    "nil" => Ok(Edn::Nil),
                    "true" => Ok(Edn::Bool(true)),
                    "false" => Ok(Edn::Bool(false)),
                    "" => Err(format!("unexpected {:?}", c as char)),
                    t => t
                        .parse::<i64>()
                        .map(Edn::Int)
                        .map_err(|_| format!("not a value: {t}")),
                }
            }
        }
    }

    fn token(&mut self) -> &str {
        let start = self.i;
        while self.i < self.s.len() {
            let c = self.s[self.i];
            if c.is_ascii_whitespace() || b",[]{}\"".contains(&c) {
                break;
            }
            self.i += 1;
        }
        &self.text[start..self.i]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_map_round_trips() {
        let v = read(r#"{:job :flash, :id 3 :image "F" :ok? true :pins [1 -2] :note "合格\n"}"#)
            .unwrap();
        assert_eq!(v.get("job").and_then(Edn::as_kw), Some("flash"));
        assert_eq!(v.get("id").and_then(Edn::as_int), Some(3));
        assert_eq!(read(&v.print()).unwrap(), v);
    }

    #[test]
    fn bad_text_is_an_error_not_a_panic() {
        for t in ["{:a", "[1 2", "\"abc", ":", "1 2", "{:a 1 :b}", "@"] {
            assert!(read(t).is_err(), "{t}");
        }
        let deep = "[".repeat(40) + &"]".repeat(40);
        assert!(read(&deep).is_err());
    }
}
