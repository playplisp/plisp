//! `(plisp.reader/tokens s)`, a native namespace: a lexer over the reader's syntax (CLC1-T5,
//! CADR-0117 decision 5). The rules are `apps/calc/CONTRACT.md` §5; the reference is
//! `plisp-ref/src/plisp/reader.clj` and the answers are the same, in a flat vector. Total: the tokens tile the text,
//! and nothing is validated.
use crate::corelib::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Error, Result, Value, mem};
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[CoreFn {
    name: "plisp.reader/tokens",
    f: tokens_fn,
}];

/// How many kinds there are.
const KINDS: usize = 17;

/// One token: its kind, and where it is in the text, in chars, `end` exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: &'static str,
    pub start: usize,
    pub end: usize,
}

/// The tokens of `src`, in order.
pub fn tokens(src: &str) -> Tokens<'_> {
    Tokens { rest: src, at: 0 }
}

#[derive(Clone)]
pub struct Tokens<'a> {
    rest: &'a str,
    at: usize,
}

fn is_space(c: char) -> bool {
    c.is_ascii_whitespace() || c == ','
}

/// Ends a word once it has started. Not the reader's own rule: `^` does not end one here.
fn ends_word(c: char) -> bool {
    is_space(c) || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '@' | '"' | ';')
}

/// The bytes of `s` up to the first char that fails `ok`.
fn span(s: &str, ok: impl Fn(char) -> bool) -> usize {
    s.find(|c| !ok(c)).unwrap_or(s.len())
}

/// The bytes of the string that opens `s`, or `None` when it has no closing quote.
fn string_len(s: &str) -> Option<usize> {
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some(i + 1),
            '\\' => {
                chars.next();
            }
            _ => {}
        }
    }
    None
}

/// The kind and the length in bytes of the token that `s` starts with. `s` starts with `c`.
fn first(s: &str, c: char) -> (&'static str, usize) {
    match c {
        c if is_space(c) => ("space", span(s, is_space)),
        '(' => ("open", 1),
        ')' => ("close", 1),
        '[' => ("open-vector", 1),
        ']' => ("close-vector", 1),
        '{' => ("open-map", 1),
        '}' => ("close-map", 1),
        '#' if s.starts_with("#{") => ("open-set", 2),
        '"' => match string_len(s) {
            Some(n) => ("string", n),
            None => ("unterminated-string", s.len()),
        },
        ';' => ("comment", span(s, |c| c != '\n')),
        '\'' => ("quote", 1),
        '@' => ("deref", 1),
        '#' | '\\' | '^' | '~' | '`' => ("invalid", 1),
        _ => {
            let second = s[c.len_utf8()..].chars().next();
            let kind = match c {
                ':' => "keyword",
                '0'..='9' => "number",
                '+' | '-' if second.is_some_and(|d| d.is_ascii_digit()) => "number",
                _ => "symbol",
            };
            let rest = &s[c.len_utf8()..];
            (kind, c.len_utf8() + span(rest, |c| !ends_word(c)))
        }
    }
}

impl Iterator for Tokens<'_> {
    type Item = Token;
    fn next(&mut self) -> Option<Token> {
        let c = self.rest.chars().next()?;
        let (kind, len) = first(self.rest, c);
        let start = self.at;
        self.at += self.rest[..len].chars().count();
        self.rest = &self.rest[len..];
        Some(Token {
            kind,
            start,
            end: self.at,
        })
    }
}

/// `(plisp.reader/tokens s)` -> `[kind start kind start ...]`, flat: a map a token would take more
/// than the heap for an entry of 1024 parens. A token ends where the next one starts.
fn tokens_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let src = match args {
        [Value::Str(s)] => s.clone(),
        [_] => return Err(Error::Eval("plisp.reader/tokens: needs a string".into())),
        _ => return Err(arity_err("plisp.reader/tokens", args.len())),
    };
    let mut out = mem::with_capacity(2 * tokens(&src).count())?;
    // One of each kind, shared.
    let mut kinds: Vec<(&str, Value)> = mem::with_capacity(KINDS)?;
    for t in tokens(&src) {
        // A step a token, and one more for each 64 chars of a long one.
        for _ in 0..=(t.end - t.start) / 64 {
            cx.step()?;
        }
        let seen = kinds.iter().find(|(k, _)| *k == t.kind);
        out.push(match seen {
            Some((_, v)) => v.clone(),
            None => {
                let v = Value::keyword(t.kind);
                kinds.push((t.kind, v.clone()));
                v
            }
        });
        out.push(Value::Int(t.start as i64));
    }
    Value::vector(out)
}
