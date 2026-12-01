//! `re-pattern` `re-find` `re-matches` `re-seq` (CADR-0131), and what `clojure.string` needs of a
//! pattern. The engine is `crate::regex`.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::regex::{Regex, group};
use crate::seq::type_name;
use crate::value::Obj;
use crate::{Error, Gc, Result, Value, mem};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "re-pattern", f: re_pattern },
    CoreFn { name: "re-find", f: |cx, args| one(cx, args, "re-find", Regex::find_first) },
    CoreFn { name: "re-matches", f: |cx, args| one(cx, args, "re-matches", Regex::matches) },
    CoreFn { name: "re-seq", f: re_seq },
];

/// Patterns an `Env` keeps compiled, so that a literal in a loop is compiled once, and the most
/// words of one it keeps.
const KEPT: usize = 4;
const KEPT_SIZE: usize = 200;

pub fn as_regex(v: &Value) -> Option<&Regex> {
    match v {
        Value::Obj(o) => match &**o {
            Obj::Regex(r) => Some(r),
            Obj::Ex(_) | Obj::Place(_) | Obj::Chunk(_) | Obj::Inst(_) => None,
        },
        _ => None,
    }
}

/// The pattern of `source`: one the `Env` keeps, or a new one.
fn compile(cx: &mut Cx<'_>, source: &str) -> Result<Value> {
    let kept = &cx.env().hooks().patterns;
    let same = |v: &Value| as_regex(v).is_some_and(|r| r.source() == source);
    if let Some(v) = kept.borrow().iter().find(|v| same(v)) {
        return Ok(v.clone());
    }
    let r = Regex::new(source)?;
    let small = r.size() <= KEPT_SIZE;
    mem::check(core::mem::size_of::<Obj>() + 16)?;
    let v = Value::Obj(Gc::new(Obj::Regex(r)));
    if small {
        let mut k = kept.borrow_mut();
        if k.len() == KEPT {
            k.remove(0);
        }
        if mem::reserve(&mut k, 1).is_ok() {
            k.push(v.clone());
        }
    }
    Ok(v)
}

fn re_pattern(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [v] if as_regex(v).is_some() => Ok(v.clone()),
        [Value::Str(s)] => compile(cx, s),
        [v] => Err(cast(v, "java.lang.String")),
        _ => Err(arity_err("re-pattern", args.len())),
    }
}

fn cast(v: &Value, to: &str) -> Error {
    match v {
        Value::Nil => Error::Eval("java.lang.NullPointerException".to_string()),
        v => Error::Eval(format!("{} cannot be cast to {to}", type_name(v))),
    }
}

fn two<'a>(args: &'a [Value], name: &str) -> Result<(&'a Regex, &'a str)> {
    let [re, s] = args else {
        return Err(arity_err(name, args.len()));
    };
    let Some(r) = as_regex(re) else {
        return Err(cast(re, "java.util.regex.Pattern"));
    };
    match s {
        Value::Str(s) => Ok((r, s)),
        s => Err(cast(s, "java.lang.CharSequence")),
    }
}

fn string(s: &str) -> Result<Value> {
    mem::check(s.len() + 16)?;
    Ok(Value::string(s))
}

/// A match as Clojure gives it: the text, or with groups a vector of the text and each group.
fn match_value(r: &Regex, text: &str, m: &[usize]) -> Result<Value> {
    let item = |k| match group(text, m, k) {
        Some(t) => string(t),
        None => Ok(Value::Nil),
    };
    if r.groups() == 1 {
        return item(0);
    }
    let mut out = mem::with_capacity(r.groups())?;
    for k in 0..r.groups() {
        out.push(item(k)?);
    }
    Value::vector(out)
}

type Finder = fn(&Regex, &str, &mut dyn FnMut() -> Result<()>) -> Result<Option<Vec<usize>>>;

fn one(cx: &mut Cx<'_>, args: &mut [Value], name: &str, f: Finder) -> Result<Value> {
    let (r, s) = two(args, name)?;
    match f(r, s, &mut || cx.step())? {
        Some(m) => match_value(r, s, &m),
        None => Ok(Value::Nil),
    }
}

/// Every match in order, as Java's `find` gives them, until `f` says false.
fn each(
    cx: &mut Cx<'_>,
    r: &Regex,
    s: &str,
    f: &mut dyn FnMut(&mut Cx<'_>, &[usize]) -> Result<bool>,
) -> Result<()> {
    let mut from = 0;
    while let Some(m) = r.find(s, from, &mut || cx.step())? {
        cx.step()?;
        if !f(cx, &m)? {
            break;
        }
        from = m[1];
        if m[0] == m[1] {
            // after an empty match, one character on
            match s[from..].chars().next() {
                Some(c) => from += c.len_utf8(),
                None => break,
            }
        }
    }
    Ok(())
}

/// `(re-seq re s)`: the matches, all found at once (DIVERGENCES row 120), or `nil`.
fn re_seq(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (r, s) = two(args, "re-seq")?;
    let mut out = Vec::new();
    each(cx, r, s, &mut |_, m| {
        mem::reserve(&mut out, 1)?;
        out.push(match_value(r, s, m)?);
        Ok(true)
    })?;
    if out.is_empty() {
        return Ok(Value::Nil);
    }
    Value::list(out)
}

/// `(split s re limit)`, as Java's `Pattern.split`.
pub fn split(cx: &mut Cx<'_>, whole: &Value, s: &str, r: &Regex, limit: i64) -> Result<Value> {
    let mut out: Vec<Value> = Vec::new();
    let (mut last, mut found) = (0, false);
    if limit != 1 {
        each(cx, r, s, &mut |_, m| {
            // no empty piece before an empty match at the start
            if m[1] == 0 {
                return Ok(true);
            }
            mem::reserve(&mut out, 1)?;
            out.push(string(&s[last..m[0]])?);
            last = m[1];
            found = true;
            Ok(limit <= 0 || (out.len() as i64) < limit - 1)
        })?;
    }
    mem::reserve(&mut out, 1)?;
    out.push(if found { string(&s[last..])? } else { whole.clone() });
    if limit == 0 && found {
        while matches!(out.last(), Some(Value::Str(p)) if p.is_empty()) {
            out.pop();
        }
    }
    Value::vector(out)
}

fn add(out: &mut String, t: &str) -> Result<()> {
    mem::reserve_str(out, t.len())?;
    out.push_str(t);
    Ok(())
}

/// The replacement text of one match: `$1` is a group, a backslash takes the next as it is.
fn expand(out: &mut String, with: &str, s: &str, r: &Regex, m: &[usize]) -> Result<()> {
    let bad = |m: &str| Err(Error::Eval(m.to_string()));
    let mut it = with.chars().peekable();
    while let Some(c) = it.next() {
        let mut one = [0u8; 4];
        match c {
            '\\' => match it.next() {
                Some(c) => add(out, c.encode_utf8(&mut one))?,
                None => return bad("character to be escaped is missing"),
            },
            '$' => {
                let Some(d) = it.next().and_then(|c| c.to_digit(10)) else {
                    return bad("Illegal group reference");
                };
                let mut k = d as usize;
                if k >= r.groups() {
                    return Err(Error::Eval(format!("No group {k}: out of bounds")));
                }
                // more digits only while that group is there
                while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                    if k * 10 + d as usize >= r.groups() {
                        break;
                    }
                    k = k * 10 + d as usize;
                    it.next();
                }
                add(out, group(s, m, k).unwrap_or(""))?;
            }
            c => add(out, c.encode_utf8(&mut one))?,
        }
    }
    Ok(())
}

/// The frames from `string_ns::replace` to the call of the function, past `BUILTIN_FRAME`
/// (thumbv8m release): 76 + 96 + 96 + 224 B.
const COST_REPLACE: usize = 5;

/// `(replace s re with)`, and `replace-first` with `once`.
pub fn replace(cx: &mut Cx<'_>, whole: &Value, s: &str, r: &Regex, with: &Value, once: bool) -> Result<Value> {
    if matches!(with, Value::Nil) {
        return Err(cast(with, ""));
    }
    let mut out = String::new();
    let (mut last, mut found) = (0, false);
    each(cx, r, s, &mut |cx, m| {
        add(&mut out, &s[last..m[0]])?;
        match with {
            Value::Str(w) => expand(&mut out, w, s, r, m)?,
            f => match cx.deeper(COST_REPLACE)?.call(f, &mut [match_value(r, s, m)?])? {
                // what a function gives goes in as it is
                Value::Str(t) => add(&mut out, &t)?,
                v => return Err(cast(&v, "java.lang.String")),
            },
        }
        last = m[1];
        found = true;
        Ok(!once)
    })?;
    if !found {
        return Ok(whole.clone());
    }
    add(&mut out, &s[last..])?;
    string(&out)
}
