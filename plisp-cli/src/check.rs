//! `plisp check`: what a file uses that p'lisp does not have. Runs nothing.
use crate::names;
use crate::run::unresolved;
use crate::source::{self, line_col, offset, tokens};
use calc_core::clojure_app::top_level_forms;
use calc_core::expand;
use std::collections::HashSet;
use std::path::Path;

pub struct Finding {
    pub line: usize,
    pub col: usize,
    pub message: String,
}

pub fn check(text: &str, path: &Path) -> Vec<Finding> {
    let supported: HashSet<String> = names::supported().into_iter().collect();
    let live = source::without_discards(text);
    let toks = tokens(&live);
    // Names the file itself makes: definitions, and anything that stands directly in a vector
    // (a parameter or a let binding).
    let mut own: HashSet<&str> = HashSet::new();
    for w in toks.windows(2) {
        if w[0].head && w[0].text.starts_with("def") {
            own.insert(w[1].text);
        }
    }
    own.extend(toks.iter().filter(|t| t.inside == b'[').map(|t| t.text));
    let macros = expand::mentions_macros(text);
    let mut seen = HashSet::new();
    let mut out: Vec<(usize, String)> = Vec::new();
    for t in &toks {
        let n = t.text;
        let m = if n.starts_with(':') {
            None
        } else if t.head && n.len() > 1 && n.starts_with('.') && n != ".." {
            Some(format!("{n} is a Java call. p'lisp has no Java."))
        } else if t.head && n.len() > 1 && n.ends_with('.') && n != ".." {
            Some(format!("{n} makes a Java object. p'lisp has no Java."))
        } else if n.contains('/') && n.starts_with(|c: char| c.is_ascii_uppercase()) {
            (n != "System/exit").then(|| format!("{n} is Java. p'lisp has no Java."))
        } else if names::in_clojure(n) && !supported.contains(n) && !own.contains(n) {
            Some(unresolved(n).replace("\n  ", " "))
        } else {
            None
        };
        if let Some(m) = m
            && seen.insert(n)
        {
            out.push((t.at, m));
        }
    }
    let roots = source::roots(path, text);
    for part in top_level_forms(text) {
        if source::discarded(part) {
            continue;
        }
        match calc_core::read(part) {
            Ok(f) => {
                for ns in source::requires(&f) {
                    if !names::native_ns(&ns) && source::find_ns_file(&roots, &ns).is_none() {
                        let at = tokens(part)
                            .iter()
                            .find(|t| t.text == ns)
                            .map_or(0, |t| t.at);
                        out.push((
                            offset(text, part) + at,
                            format!("{ns} is not in p'lisp, and there is no file for it here."),
                        ));
                    }
                }
            }
            // Text that only the game macros understand is read by the expander, not here.
            Err(_) if macros => {}
            Err(e) => out.push((offset(text, part), e.to_string())),
        }
    }
    out.sort();
    out.into_iter()
        .map(|(at, message)| {
            let (line, col) = line_col(text, at);
            Finding { line, col, message }
        })
        .collect()
}
