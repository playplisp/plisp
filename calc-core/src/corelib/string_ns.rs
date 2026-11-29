//! `clojure.string` (CONTRACTS §17.7), a native namespace: rows carry the qualified name
//! (`"clojure.string/join"`). `join` `split` `upper-case` `lower-case` `blank?` `starts-with?`
//! `ends-with?` `includes?` `trim`. Lane J8, task T18.
//!
//! Strings are runs of Unicode scalar values (§17.1). `split` takes a plain string separator
//! only: Clojure takes a regex (`#"..."`), which the reader refuses (DIVERGENCES row 8), so a
//! non-string separator is an eval error (row 100). `trim` and `blank?` use Java's
//! `Character/isWhitespace` set, not Rust's (`U+00A0` is not whitespace there, `U+001C` is).
//! Every result of input-controlled size is reserved through `mem` before it is built.
use super::{CoreFn, arity_err, core as core_row, regexfn};
use crate::eval::Cx;
use crate::seq::{Walk, type_name};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "clojure.string/join",
        f: join,
    },
    CoreFn {
        name: "clojure.string/split",
        f: split,
    },
    CoreFn {
        name: "clojure.string/upper-case",
        f: upper_case,
    },
    CoreFn {
        name: "clojure.string/lower-case",
        f: lower_case,
    },
    CoreFn {
        name: "clojure.string/blank?",
        f: blank,
    },
    CoreFn {
        name: "clojure.string/starts-with?",
        f: starts_with,
    },
    CoreFn {
        name: "clojure.string/ends-with?",
        f: ends_with,
    },
    CoreFn {
        name: "clojure.string/includes?",
        f: includes,
    },
    CoreFn {
        name: "clojure.string/trim",
        f: trim,
    },
    CoreFn {
        name: "clojure.string/replace",
        f: |cx, args| replace(cx, args, "clojure.string/replace", false),
    },
    CoreFn {
        name: "clojure.string/replace-first",
        f: |cx, args| replace(cx, args, "clojure.string/replace-first", true),
    },
    CoreFn {
        name: "clojure.string/split-lines",
        f: split_lines,
    },
    CoreFn {
        name: "clojure.string/capitalize",
        f: capitalize_fn,
    },
    CoreFn {
        name: "clojure.string/escape",
        f: escape_fn,
    },
    CoreFn {
        name: "clojure.string/index-of",
        f: index_of_fn,
    },
    CoreFn {
        name: "clojure.string/last-index-of",
        f: last_index_of_fn,
    },
    CoreFn {
        name: "clojure.string/reverse",
        f: reverse_fn,
    },
    CoreFn {
        name: "clojure.string/trim-newline",
        f: trim_newline_fn,
    },
    CoreFn {
        name: "clojure.string/triml",
        f: triml_fn,
    },
    CoreFn {
        name: "clojure.string/trimr",
        f: trimr_fn,
    },
    CoreFn {
        name: "clojure.string/re-quote-replacement",
        f: re_quote_replacement_fn,
    },
];

fn err<T>(msg: String) -> Result<T> {
    Err(Error::Eval(msg))
}

/// The error for an argument that is not a string: `nil` is a null pointer, as on the JVM.
fn not_string<T>(v: &Value) -> Result<T> {
    match v {
        Value::Nil => err(String::from("java.lang.NullPointerException")),
        other => err(format!(
            "{} cannot be cast to java.lang.CharSequence",
            type_name(other)
        )),
    }
}

/// A new string value; the copy is `s.len()` bytes, so the meter is asked first.
fn string(s: &str) -> Result<Value> {
    mem::check(s.len())?;
    Ok(Value::string(s))
}

/// `(str v)` through the registry row, so `join` and the case functions print as `str` does.
fn str_of(cx: &mut Cx<'_>, v: &Value) -> Result<Value> {
    match v {
        Value::Str(_) => Ok(v.clone()),
        Value::Nil => Ok(Value::string("")),
        other => {
            let row = core_row("str").ok_or_else(|| Error::Eval(String::from("str is missing")))?;
            let mut one = [other.clone()];
            (row.f)(cx, &mut one)
        }
    }
}

/// Java's `Character/isWhitespace`: the space separators except the no-break ones, the line and
/// paragraph separators, and `\t \n U+000B \f \r U+001C..U+001F`.
fn is_ws(c: char) -> bool {
    matches!(c,
        '\u{9}'..='\u{D}'
        | '\u{1C}'..='\u{20}'
        | '\u{1680}'
        | '\u{2000}'..='\u{2006}'
        | '\u{2008}'..='\u{200A}'
        | '\u{2028}'
        | '\u{2029}'
        | '\u{205F}'
        | '\u{3000}')
}

/// `(join coll)` and `(join sep coll)`: each item as `str` prints it (`nil` as nothing), with the
/// separator (also through `str`) between them. A string collection joins its chars.
fn join(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n != 1 && n != 2 {
        return Err(arity_err("clojure.string/join", n));
    }
    let sep = if n == 2 {
        str_of(cx, &args[0])?
    } else {
        Value::string("")
    };
    let Value::Str(sep) = sep else {
        return Ok(Value::Nil);
    };
    let coll = ::core::mem::replace(&mut args[n - 1], Value::Nil);
    let mut out = String::new();
    let mut w = Walk::new(cx, coll)?;
    let mut first = true;
    while let Some(item) = w.next_item(cx)? {
        let text = str_of(cx, &item)?;
        let Value::Str(t) = &text else { continue };
        let add = t.len().saturating_add(if first { 0 } else { sep.len() });
        mem::reserve_str(&mut out, add)?;
        if !first {
            out.push_str(&sep);
        }
        first = false;
        out.push_str(t);
    }
    // The result value is a second copy of `out`.
    mem::check(out.len())?;
    Ok(Value::string(&out))
}

/// The next place a piece of `s` ends: the start of the next match at or after byte `from`.
/// An empty separator matches between every two chars and at the end, never at the start.
fn next_match(s: &str, sep: &str, from: usize, last: usize) -> Option<(usize, usize)> {
    if sep.is_empty() {
        // `from` is the byte past the previous piece's first char; the next boundary after it.
        let start = from.max(last);
        let tail = s.get(start..)?;
        let mut it = tail.char_indices();
        let (_, c) = it.next()?;
        let p = start + c.len_utf8();
        Some((p, p))
    } else {
        let at = s.get(from..)?.find(sep)?;
        Some((from + at, from + at + sep.len()))
    }
}

/// `(split s sep)` and `(split s sep limit)`, as Java's `String.split` and Clojure do with a
/// literal separator: a limit of zero (the default) drops the trailing empty strings, a positive
/// limit gives at most that many pieces, a negative one keeps every piece.
fn split(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let n = args.len();
    if n != 2 && n != 3 {
        return Err(arity_err("clojure.string/split", n));
    }
    let Value::Str(s) = &args[0] else {
        return not_string(&args[0]);
    };
    let regex = regexfn::as_regex(&args[1]);
    let sep = match &args[1] {
        Value::Str(sep) => &**sep,
        _ if regex.is_some() => "",
        Value::Nil => return err(String::from("java.lang.NullPointerException")),
        other => {
            return err(format!(
                "{} cannot be cast to java.util.regex.Pattern",
                type_name(other)
            ));
        }
    };
    let limit = match args.get(2) {
        None => 0,
        Some(Value::Int(l)) => match i32::try_from(*l) {
            Ok(l) => i64::from(l),
            Err(_) => return err(String::from("integer overflow")),
        },
        Some(other) => {
            return err(format!(
                "split: limit must be an integer, not {}",
                type_name(other)
            ));
        }
    };
    if let Some(r) = regex {
        return regexfn::split(cx, &args[0], s, r, limit);
    }
    let mut pieces: Vec<Value> = Vec::new();
    let mut last = 0usize;
    let mut from = 0usize;
    let mut matched = false;
    while !(limit > 0 && pieces.len() as i64 + 1 >= limit) {
        cx.step()?;
        let Some((p, end)) = next_match(s, sep, from, last) else {
            break;
        };
        matched = true;
        mem::reserve(&mut pieces, 1)?;
        pieces.push(string(&s[last..p])?);
        last = end;
        from = end;
    }
    mem::reserve(&mut pieces, 1)?;
    pieces.push(if last == 0 && !matched {
        args[0].clone()
    } else {
        string(&s[last..])?
    });
    if limit == 0 && matched {
        while matches!(pieces.last(), Some(Value::Str(p)) if p.is_empty()) {
            pieces.pop();
        }
    }
    Value::vector(pieces)
}

/// `(replace s match with)`: a pattern (with a string, where `$1` is a group, or a function), or
/// two strings, or two characters, taken as they are.
fn replace(cx: &mut Cx<'_>, args: &mut [Value], name: &str, once: bool) -> Result<Value> {
    let [whole, from, with] = args else {
        return Err(arity_err(name, args.len()));
    };
    let Value::Str(s) = &*whole else {
        return not_string(whole);
    };
    if let Some(r) = regexfn::as_regex(from) {
        return regexfn::replace(cx, whole, s, r, with, once);
    }
    let (mut a, mut b) = ([0u8; 4], [0u8; 4]);
    let (from, with): (&str, &str) = match (&*from, &*with) {
        (Value::Str(f), Value::Str(w)) => (f, w),
        (Value::Char(f), Value::Char(w)) => (f.encode_utf8(&mut a), w.encode_utf8(&mut b)),
        (Value::Nil, _) | (_, Value::Nil) => return not_string(&Value::Nil),
        (Value::Str(_), other) => return not_string(other),
        (other, _) => return err(format!("Invalid match arg: {}", type_name(other))),
    };
    let mut out = String::new();
    let (mut last, mut found) = (0, false);
    for (at, _) in s.match_indices(from) {
        cx.step()?;
        mem::reserve_str(&mut out, at - last + with.len())?;
        out.push_str(&s[last..at]);
        out.push_str(with);
        last = at + from.len();
        found = true;
        if once {
            break;
        }
    }
    if !found {
        return Ok(whole.clone());
    }
    mem::reserve_str(&mut out, s.len() - last)?;
    out.push_str(&s[last..]);
    string(&out)
}

/// `(split-lines s)`: what `(split s #"\r?\n")` gives.
fn split_lines(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [whole] = args else {
        return Err(arity_err("clojure.string/split-lines", args.len()));
    };
    let Value::Str(s) = &*whole else {
        return not_string(whole);
    };
    let r = crate::regex::Regex::new("\r?\n")?;
    regexfn::split(cx, whole, s, &r, 0)
}

/// The string argument of a case function: a string as it is, `nil` an error, anything else as
/// `str` prints it (bb does the same).
fn case_arg(cx: &mut Cx<'_>, v: &Value) -> Result<Value> {
    match v {
        Value::Nil => not_string(v),
        other => str_of(cx, other),
    }
}

fn upper_case(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("clojure.string/upper-case", args.len()));
    }
    let Value::Str(s) = case_arg(cx, &args[0])? else {
        return Ok(Value::Nil);
    };
    // One mapped char is at most three times as long (`ŉ` is two bytes, `ΐ` six): reserve first.
    mem::check(s.len().saturating_mul(3))?;
    let out = s.to_uppercase();
    mem::check(out.len())?;
    Ok(Value::string(&out))
}

fn lower_case(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("clojure.string/lower-case", args.len()));
    }
    let Value::Str(s) = case_arg(cx, &args[0])? else {
        return Ok(Value::Nil);
    };
    mem::check(s.len().saturating_mul(2))?;
    let out = s.to_lowercase();
    mem::check(out.len())?;
    Ok(Value::string(&out))
}

/// `(blank? s)`: `true` for `nil`, `""` and a string of whitespace only.
fn blank(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("clojure.string/blank?", args.len()));
    }
    match &args[0] {
        Value::Nil => Ok(Value::Bool(true)),
        Value::Str(s) => Ok(Value::Bool(s.chars().all(is_ws))),
        other => not_string(other),
    }
}

/// The two string arguments of a test function.
fn two<'a>(name: &str, args: &'a [Value]) -> Result<(&'a str, &'a str)> {
    if args.len() != 2 {
        return Err(arity_err(name, args.len()));
    }
    match (&args[0], &args[1]) {
        (Value::Str(a), Value::Str(b)) => Ok((&**a, &**b)),
        (Value::Str(_), other) | (other, _) => not_string(other),
    }
}

fn starts_with(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (s, p) = two("clojure.string/starts-with?", args)?;
    Ok(Value::Bool(s.starts_with(p)))
}

fn ends_with(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (s, p) = two("clojure.string/ends-with?", args)?;
    Ok(Value::Bool(s.ends_with(p)))
}

fn includes(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (s, p) = two("clojure.string/includes?", args)?;
    Ok(Value::Bool(s.contains(p)))
}

/// `(trim s)`: without the whitespace at both ends; the same string value when nothing is cut.
fn trim(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("clojure.string/trim", args.len()));
    }
    let Value::Str(s) = &args[0] else {
        return not_string(&args[0]);
    };
    let t = s.trim_matches(is_ws);
    if t.len() == s.len() {
        return Ok(args[0].clone());
    }
    string(t)
}

// ---- CORE-7 extras: the rest of clojure.string ---------------------------------------------

fn one_str<'a>(name: &str, args: &'a [Value]) -> Result<&'a str> {
    match args {
        [Value::Str(s)] => Ok(s),
        [v] => not_string(v),
        _ => Err(arity_err(name, args.len())),
    }
}

/// `(capitalize s)`: the first char upper case, the rest lower case (`str` of a non-string).
fn capitalize_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.string/capitalize", args.len()));
    };
    let Value::Str(s) = case_arg(cx, v)? else {
        return not_string(v);
    };
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return Ok(Value::Str(s));
    };
    let mut out = String::new();
    mem::reserve_str(&mut out, s.len() * 3 + 4)?;
    out.extend(first.to_uppercase());
    out.extend(chars.flat_map(char::to_lowercase));
    string(&out)
}

/// `(escape s cmap)`: each char `c` becomes `(str (cmap c))` when that is not nil.
fn escape_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [Value::Str(s), f] = args else {
        return match args {
            [v, _] => not_string(v),
            _ => Err(arity_err("clojure.string/escape", args.len())),
        };
    };
    let (s, f) = (s.clone(), f.clone());
    let mut out = String::new();
    for c in s.chars() {
        match cx.call(&f, &mut [Value::Char(c)])? {
            // As Clojure's `if-let`: nil and false keep the char.
            Value::Nil | Value::Bool(false) => {
                mem::reserve_str(&mut out, c.len_utf8())?;
                out.push(c);
            }
            r => {
                let Value::Str(t) = str_of(cx, &r)? else { continue };
                mem::reserve_str(&mut out, t.len())?;
                out.push_str(&t);
            }
        }
    }
    string(&out)
}

/// The text `value` stands for in `index-of`: a char or a string.
fn needle(v: &Value) -> Result<String> {
    match v {
        Value::Str(t) => {
            mem::check(t.len())?;
            Ok(String::from(&**t))
        }
        Value::Char(c) => Ok(String::from(*c)),
        other => err(format!("{} cannot be cast to java.lang.String", type_name(other))),
    }
}

/// The char index of byte offset `b` of `s`.
fn char_at(s: &str, b: usize) -> usize {
    s[..b].chars().count()
}

/// The byte offset of char index `i` of `s` (the end when past it).
fn byte_at(s: &str, i: usize) -> usize {
    s.char_indices().nth(i).map_or(s.len(), |(b, _)| b)
}

fn from_arg(v: Option<&Value>) -> Result<Option<i64>> {
    match v {
        None => Ok(None),
        // As Clojure's `(int from)`: the low 32 bits.
        Some(Value::Int(i)) => Ok(Some(*i as i32 as i64)),
        Some(other) => err(format!("{} cannot be cast to java.lang.Number", type_name(other))),
    }
}

/// `(index-of s value from?)`: the char index of the first `value` at or after `from`, or nil.
fn index_of_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (Value::Str(s), v, from) = (match args {
        [s, v] => (s, v, None),
        [s, v, f] => (s, v, Some(&*f)),
        _ => return Err(arity_err("clojure.string/index-of", args.len())),
    }) else {
        return not_string(&args[0]);
    };
    let t = needle(v)?;
    let from = from_arg(from)?.unwrap_or(0).max(0) as usize;
    let start = byte_at(s, from);
    Ok(s[start..].find(&*t).map_or(Value::Nil, |b| Value::Int(char_at(s, start + b) as i64)))
}

/// `(last-index-of s value from?)`: the char index of the last `value` that starts at or before
/// `from`, or nil.
fn last_index_of_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (Value::Str(s), v, from) = (match args {
        [s, v] => (s, v, None),
        [s, v, f] => (s, v, Some(&*f)),
        _ => return Err(arity_err("clojure.string/last-index-of", args.len())),
    }) else {
        return not_string(&args[0]);
    };
    let t = needle(v)?;
    let limit = match from_arg(from)? {
        None => s.len(),
        Some(i) if i < 0 => return Ok(Value::Nil),
        // A match may start at `from` and run past it.
        Some(i) => (byte_at(s, i as usize) + t.len()).min(s.len()),
    };
    let mut end = limit;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    Ok(s[..end].rfind(&*t).map_or(Value::Nil, |b| Value::Int(char_at(s, b) as i64)))
}

fn reverse_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = one_str("clojure.string/reverse", args)?;
    let mut out = String::new();
    mem::reserve_str(&mut out, s.len())?;
    out.extend(s.chars().rev());
    string(&out)
}

/// `(trim-newline s)`: without the `\n` and `\r` chars at its end.
fn trim_newline_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = one_str("clojure.string/trim-newline", args)?;
    string(s.trim_end_matches(['\n', '\r']))
}

fn triml_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = one_str("clojure.string/triml", args)?;
    string(s.trim_start_matches(is_ws))
}

fn trimr_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = one_str("clojure.string/trimr", args)?;
    string(s.trim_end_matches(is_ws))
}

/// `(re-quote-replacement s)`: `s` with `\\` and `$` escaped, for a literal replacement.
fn re_quote_replacement_fn(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let s = one_str("clojure.string/re-quote-replacement", args)?;
    let mut out = String::new();
    mem::reserve_str(&mut out, s.len() * 2)?;
    for c in s.chars() {
        if matches!(c, '\\' | '$') {
            out.push('\\');
        }
        out.push(c);
    }
    string(&out)
}
