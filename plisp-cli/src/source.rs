//! Reading program text: tokens with positions, names, neighbour files.
use calc_core::clojure_app::top_level_forms;
use calc_core::value::Form;
use std::path::{Path, PathBuf};

/// A symbol-like token and its byte offset. Strings, comments and character literals are skipped.
#[derive(Debug, Clone, PartialEq)]
pub struct Tok<'a> {
    pub at: usize,
    pub text: &'a str,
    /// The token is the first thing in a list: `(text …`.
    pub head: bool,
    /// The innermost bracket around it (0 at the top level).
    pub inside: u8,
}

fn skip_line(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] != b'\n' {
        i += 1;
    }
    i
}

/// The offset after a string whose opening quote is at `i` (past the end if it never closes).
fn skip_string(b: &[u8], mut i: usize) -> usize {
    i += 1;
    while i < b.len() && b[i] != b'"' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    i + 1
}

pub fn tokens(text: &str) -> Vec<Tok<'_>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut stack: Vec<u8> = Vec::new();
    let mut head = false;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b';' => i = skip_line(b, i),
            b'"' => {
                i = skip_string(b, i);
                head = false;
            }
            b'\\' => {
                i += 1;
                i += text
                    .get(i..)
                    .and_then(|r| r.chars().next())
                    .map_or(0, char::len_utf8);
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                head = false;
            }
            c @ (b'(' | b'[' | b'{') => {
                stack.push(c);
                head = c == b'(';
                i += 1;
            }
            b')' | b']' | b'}' => {
                stack.pop();
                head = false;
                i += 1;
            }
            b'\'' | b'`' | b'~' | b'@' | b'^' | b'#' | b',' => i += 1,
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                let start = i;
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !b"()[]{}\";,@^`~".contains(&b[i])
                {
                    i += 1;
                }
                out.push(Tok {
                    at: start,
                    text: &text[start..i],
                    head,
                    inside: stack.last().copied().unwrap_or(0),
                });
                head = false;
            }
        }
    }
    out
}

/// `text` with every `#_` form and `(comment …)` replaced by spaces of the same length.
pub fn without_discards(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let end = match b[i] {
            b';' => {
                i = skip_line(b, i);
                continue;
            }
            b'"' => {
                i = skip_string(b, i);
                continue;
            }
            b'\\' => {
                i += 2;
                continue;
            }
            b'#' if b.get(i + 1) == Some(&b'_') => skip_form(b, i + 2),
            b'(' if text[i + 1..].starts_with("comment")
                && b.get(i + 8)
                    .is_none_or(|c| c.is_ascii_whitespace() || *c == b')') =>
            {
                skip_form(b, i)
            }
            _ => {
                i += 1;
                continue;
            }
        };
        for c in &mut out[i..end.min(b.len())] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
        i = end;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// The offset after the form that starts at or after `i`.
fn skip_form(b: &[u8], mut i: usize) -> usize {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b';' => i = skip_line(b, i),
            c if c.is_ascii_whitespace() || c == b',' => i += 1,
            b'#' if b.get(i + 1) == Some(&b'_') => i = skip_form(b, i + 2),
            b'\'' | b'`' | b'~' | b'@' | b'^' | b'#' => i += 1,
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
            }
            b')' | b']' | b'}' => {
                if depth <= 1 {
                    return if depth == 0 { i } else { i + 1 };
                }
                depth -= 1;
                i += 1;
            }
            b'"' => {
                i = skip_string(b, i);
                if depth == 0 {
                    return i;
                }
            }
            _ => {
                if b[i] == b'\\' {
                    i += 2;
                }
                while i < b.len() && !b[i].is_ascii_whitespace() && !b"()[]{}\";,".contains(&b[i]) {
                    i += 1;
                }
                if depth == 0 {
                    return i;
                }
            }
        }
    }
    i
}

/// 1-based line and column (in characters) of a byte offset.
pub fn line_col(text: &str, at: usize) -> (usize, usize) {
    let at = at.min(text.len());
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |n| n + 1);
    (line, text[start..at].chars().count() + 1)
}

/// The offset of a slice of `text` made by `top_level_forms`.
pub fn offset(text: &str, part: &str) -> usize {
    (part.as_ptr() as usize).saturating_sub(text.as_ptr() as usize)
}

/// A top-level part that holds no form: `#_(…)`.
pub fn discarded(part: &str) -> bool {
    part.starts_with("#_")
        && matches!(calc_core::read(part),
            Err(calc_core::Error::Read(m)) if m == "unexpected end of input")
}

/// File bytes to program text: UTF-8 with no BOM; a `#!` first line becomes a comment of the same
/// length, so offsets hold.
pub fn decode(bytes: Vec<u8>) -> Result<String, String> {
    let s = String::from_utf8(bytes).map_err(|_| "not a text file (UTF-8)".to_string())?;
    let s = s.strip_prefix('\u{feff}').unwrap_or(&s);
    Ok(match s.strip_prefix("#!") {
        Some(rest) => format!(";;{rest}"),
        None => s.to_string(),
    })
}

pub fn read_file(path: &Path) -> Result<String, String> {
    let shown = path.display();
    if path.is_dir() {
        return Err(format!("can't open {shown}: it is a folder"));
    }
    let bytes = std::fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("can't open {shown}: no such file"),
        std::io::ErrorKind::PermissionDenied => format!("can't open {shown}: no permission"),
        _ => format!("can't open {shown}: {e}"),
    })?;
    decode(bytes).map_err(|e| format!("can't read {shown}: {e}"))
}

/// Whether the brackets are closed (a REPL line that is not complete waits for more).
pub fn complete(text: &str) -> bool {
    let b = text.as_bytes();
    let (mut depth, mut i) = (0i32, 0);
    while i < b.len() {
        match b[i] {
            b';' => i = skip_line(b, i),
            b'\\' => i += 1,
            b'"' => {
                i = skip_string(b, i);
                if i > b.len() {
                    return false;
                }
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    depth <= 0
}

/// The namespaces a form requires: `(ns a (:require [b :as c] d))`, `(require '[b :as c])`.
pub fn requires(form: &Form) -> Vec<String> {
    let mut out = Vec::new();
    let Form::List(items) = form else { return out };
    let sym = |f: &Form| match f {
        Form::Symbol(s) => Some(s.to_string()),
        _ => None,
    };
    let spec = |f: &Form| match f {
        Form::Vector(v) => v.first().and_then(sym),
        f => sym(f),
    };
    match items.first() {
        Some(Form::Symbol(s)) if &**s == "ns" => {
            for clause in items.iter().skip(2) {
                if let Form::List(c) = clause
                    && let Some(Form::Keyword(k)) = c.first()
                    && matches!(&**k, "require" | "use")
                {
                    out.extend(c.iter().skip(1).filter_map(spec));
                }
            }
        }
        Some(Form::Symbol(s)) if matches!(&**s, "require" | "use") => {
            for f in items.iter().skip(1) {
                if let Form::List(q) = f
                    && q.len() == 2
                    && sym(&q[0]).as_deref() == Some("quote")
                {
                    out.extend(spec(&q[1]));
                }
            }
        }
        // `(do (require …))`
        Some(Form::Symbol(s)) if &**s == "quote" => {}
        _ => out.extend(items.iter().flat_map(requires)),
    }
    out
}

pub fn ns_name(text: &str) -> Option<String> {
    top_level_forms(text)
        .into_iter()
        .find_map(|f| match calc_core::read(f) {
            Ok(Form::List(i)) => match (i.first(), i.get(1)) {
                (Some(Form::Symbol(a)), Some(Form::Symbol(b))) if &**a == "ns" => {
                    Some(b.to_string())
                }
                _ => None,
            },
            _ => None,
        })
}

/// The app a text defines at the top level: (var name, menu name).
pub fn defapp(text: &str) -> Option<(String, Option<String>)> {
    top_level_forms(text).into_iter().find_map(|f| {
        let Ok(Form::List(i)) = calc_core::read(f) else {
            return None;
        };
        let (Some(Form::Symbol(a)), Some(Form::Symbol(b))) = (i.first(), i.get(1)) else {
            return None;
        };
        if &**a != "defapp" && !a.ends_with("/defapp") {
            return None;
        }
        let name = i.iter().find_map(|f| match f {
            Form::Map(m) => m.iter().find_map(|(k, v)| match (k, v) {
                (Form::Keyword(k), Form::Str(s)) if &**k == "name" => Some(s.to_string()),
                _ => None,
            }),
            _ => None,
        });
        Some((b.to_string(), name))
    })
}

/// The folders where the namespaces of a program are looked for: the file's own folder, and the
/// one its `ns` name says is the root (`my.game.core` in my/game/core.clj: the parent of my).
pub fn roots(file: &Path, text: &str) -> Vec<PathBuf> {
    let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut out = vec![dir.clone()];
    if let Some(ns) = ns_name(text) {
        let mut d = std::path::absolute(if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &dir
        })
        .unwrap_or(dir);
        let parts: Vec<&str> = ns.split('.').collect();
        let ok = parts[..parts.len() - 1].iter().rev().all(|p| {
            let same = d
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == p.replace('-', "_"));
            same && d.pop()
        });
        if ok && parts.len() > 1 {
            out.push(d);
        }
    }
    out
}

pub fn find_ns_file(roots: &[PathBuf], ns: &str) -> Option<PathBuf> {
    let rel: PathBuf = ns.replace('-', "_").split('.').collect();
    roots.iter().find_map(|r| {
        ["plisp", "cljc", "clj"]
            .iter()
            .map(|e| r.join(&rel).with_extension(e))
            .find(|p| p.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_skip_strings_comments_and_characters() {
        let t: Vec<_> = tokens("(foo \"(bar\" \\( [x]) ; (baz\n'q")
            .into_iter()
            .map(|t| (t.text, t.head))
            .collect();
        assert_eq!(t, [("foo", true), ("x", false), ("q", false)]);
    }

    #[test]
    fn open_brackets_wait() {
        assert!(!complete("(defn f [x]"));
        assert!(!complete("\"abc"));
        assert!(complete("(f \\( \")\") ; ("));
        assert!(complete("1)"));
    }

    #[test]
    fn requires_are_found() {
        let f = calc_core::read("(ns a.b \"doc\" (:require [c.d :as d] e))").unwrap();
        assert_eq!(requires(&f), ["c.d", "e"]);
        let f = calc_core::read("(require '[c.d :as d])").unwrap();
        assert_eq!(requires(&f), ["c.d"]);
    }

    #[test]
    fn shebang_keeps_offsets() {
        assert_eq!(
            decode(b"\xef\xbb\xbf#!/x y\n1".to_vec()).unwrap(),
            ";;/x y\n1"
        );
        assert!(decode(vec![0xff]).is_err());
    }
}
