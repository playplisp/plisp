//! Text (CONTRACTS §17.7): `str` `subs` `name` `namespace` `keyword` `symbol` `pr-str`. Lane J8,
//! task T17. Output is reserved through `mem` (S-014 item 5).
//!
//! `str` of a value that is not a string goes through the printer, so its caps apply (DIVERGENCES
//! row 25); `str` of strings joins them in full, bounded by the heap: the total length is worked
//! out first and reserved once (`mem::reserve_str`) before any text is copied. A string is a run
//! of Unicode scalar values (§17.1): `subs` counts chars, not bytes, and checks its indices with
//! `coll::to_index`, so 4294967296 is out of range on a 32-bit target as on this one.
use super::coll::to_index;
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::{self, type_name};
use crate::value::{Obj, split_ns};
use crate::{Error, Result, Value, mem, printer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "str",
        f: str_fn,
    },
    CoreFn {
        name: "subs",
        f: subs,
    },
    CoreFn {
        name: "name",
        f: name,
    },
    CoreFn {
        name: "namespace",
        f: namespace,
    },
    CoreFn {
        name: "keyword",
        f: keyword,
    },
    CoreFn {
        name: "symbol",
        f: symbol,
    },
    CoreFn {
        name: "pr-str",
        f: pr_str,
    },
];

fn err<T>(msg: String) -> Result<T> {
    Err(Error::Eval(msg))
}

/// A new string value; the copy is `s.len()` bytes, so the meter is asked first.
fn string(s: &str) -> Result<Value> {
    mem::check(s.len())?;
    Ok(Value::string(s))
}

/// The printed form of `v` (what `str` shows): a lazy seq is realised as far as the print caps
/// can show first, as the top level does (§17.2). `str` ignores `*print-length*` and
/// `*print-level*`, as Clojure's `toString` does.
fn printed(cx: &mut Cx<'_>, v: &Value) -> Result<String> {
    realized(cx, v)?;
    Ok(printer::print(v))
}

/// `printed` under `*print-length*` and `*print-level*` (`pr-str`, CADR-0166 Decision 6).
fn pr_printed(cx: &mut Cx<'_>, v: &Value) -> Result<String> {
    realized(cx, v)?;
    Ok(printer::print_with(v, false, cx.env().print_caps()))
}

pub(super) fn realized(cx: &mut Cx<'_>, v: &Value) -> Result<()> {
    match v {
        Value::Nil
        | Value::Bool(_)
        | Value::Int(_)
        | Value::BigInt(_)
        | Value::Ratio(_)
        | Value::Decimal(_)
        | Value::Double(_)
        | Value::Str(_)
        | Value::Char(_)
        | Value::Keyword(_)
        | Value::Symbol(_)
        | Value::Builtin(_) => {}
        _ => seq::realize_for_print(cx, v)?,
    }
    Ok(())
}

/// `(str x)` of one value (`format`'s `%s`).
pub(super) fn str_of(cx: &mut Cx<'_>, v: &Value) -> Result<Value> {
    str_fn(cx, &mut [v.clone()])
}

/// `(str x ...)`: strings as they are, `nil` as nothing, anything else as `pr-str` prints it.
fn str_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    // One string alone is returned as it is: no copy.
    if let [Value::Str(_)] = args {
        return Ok(args[0].clone());
    }
    // Pass 1: the printed text of each non-string argument, and the total length.
    let mut texts: Vec<String> = Vec::new();
    let mut total = 0usize;
    for a in args.iter() {
        cx.step()?;
        match a {
            Value::Str(s) => total = total.saturating_add(s.len()),
            Value::Char(c) => total = total.saturating_add(c.len_utf8()),
            Value::Nil => {}
            other => {
                let mut t = match other {
                    Value::Obj(o) => match &**o {
                        Obj::Regex(r) => {
                            mem::check(r.source().len())?;
                            r.source().into()
                        }
                        Obj::Ex(e) => super::errors::describe(cx, e)?,
                        Obj::Place(_) | Obj::Chunk(_) | Obj::Inst(_) => printed(cx, other)?,
                    },
                    // `str` of a symbolic double is Java's text; `pr-str` keeps `##Inf`.
                    Value::Double(d) if d.is_nan() => "NaN".into(),
                    Value::Double(d) if d.is_infinite() => {
                        (if *d > 0.0 { "Infinity" } else { "-Infinity" }).into()
                    }
                    other => printed(cx, other)?,
                };
                // `str` of a BigInt has no `N` (`pr-str` has it); inside a collection both do.
                if matches!(other, Value::BigInt(_)) && t.ends_with('N') {
                    t.pop();
                }
                total = total.saturating_add(t.len());
                mem::reserve(&mut texts, 1)?;
                texts.push(t);
            }
        }
    }
    // Reserve the whole result, then the final copy, before any text is built.
    let mut out = String::new();
    mem::reserve_str(&mut out, total)?;
    mem::check(total)?;
    let mut next = texts.iter();
    for a in args.iter() {
        match a {
            Value::Str(s) => out.push_str(s),
            Value::Char(c) => out.push(*c),
            Value::Nil => {}
            _ => {
                if let Some(t) = next.next() {
                    out.push_str(t);
                }
            }
        }
    }
    drop(texts);
    Ok(Value::string(&out))
}

/// `(pr-str x ...)`: each argument as the printer shows it, joined by a space; none gives `""`.
fn pr_str(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let mut texts: Vec<String> = Vec::new();
    let mut total = 0usize;
    for a in args.iter() {
        cx.step()?;
        let t = pr_printed(cx, a)?;
        total = total.saturating_add(t.len()).saturating_add(1);
        mem::reserve(&mut texts, 1)?;
        texts.push(t);
    }
    let mut out = String::new();
    mem::reserve_str(&mut out, total)?;
    mem::check(total)?;
    for (i, t) in texts.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(t);
    }
    drop(texts);
    Ok(Value::string(&out))
}

/// The byte offset of char number `n` in `s` (`s.len()` when `n` is the char count), or `None`
/// when `n` is past the end.
fn byte_offset(s: &str, n: usize) -> Option<usize> {
    if n == 0 {
        return Some(0);
    }
    match s.char_indices().nth(n) {
        Some((i, _)) => Some(i),
        None => (s.chars().count() == n).then_some(s.len()),
    }
}

/// An index of `subs`: an `Int` only (as `nth` takes it). A ratio, a decimal or a BigInt is an
/// error, as in Clojure (a BigInt is out of range anyway).
fn index_arg(v: &Value) -> Result<i64> {
    match v {
        Value::Int(i) => Ok(*i),
        other => err(format!(
            "subs: index must be an integer, not {}",
            type_name(other)
        )),
    }
}

/// `(subs s start)` and `(subs s start end)`, in chars. A start or end that is negative, past the
/// string, or out of order is an eval error, as in Clojure.
fn subs(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 2 && args.len() != 3 {
        return Err(arity_err("subs", args.len()));
    }
    let Value::Str(s) = &args[0] else {
        return err(format!(
            "{} cannot be cast to java.lang.String",
            type_name(&args[0])
        ));
    };
    let bad = |n: i64| Error::Eval(format!("String index out of range: {n}"));
    let start_n = index_arg(&args[1])?;
    let start = to_index(start_n).ok_or_else(|| bad(start_n))?;
    let from = byte_offset(s, start).ok_or_else(|| bad(start_n))?;
    let to = match args.get(2) {
        None => s.len(),
        Some(e) => {
            let end_n = index_arg(e)?;
            let end = to_index(end_n).ok_or_else(|| bad(end_n))?;
            if end < start {
                return Err(bad(end_n));
            }
            byte_offset(s, end).ok_or_else(|| bad(end_n))?
        }
    };
    if from == 0 && to == s.len() {
        return Ok(args[0].clone());
    }
    string(&s[from..to])
}

/// `(name x)`: a string as it is; a keyword or symbol without its namespace.
fn name(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("name", args.len()));
    }
    match &args[0] {
        Value::Str(_) => Ok(args[0].clone()),
        Value::Keyword(k) | Value::Symbol(k) => string(split_ns(k).1),
        other => err(format!(
            "{} cannot be cast to clojure.lang.Named",
            type_name(other)
        )),
    }
}

/// `(namespace x)`: the namespace of a keyword or symbol, or `nil`.
fn namespace(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    if args.len() != 1 {
        return Err(arity_err("namespace", args.len()));
    }
    match &args[0] {
        Value::Keyword(k) | Value::Symbol(k) => match split_ns(k).0 {
            Some(ns) => string(ns),
            None => Ok(Value::Nil),
        },
        other => err(format!(
            "{} cannot be cast to clojure.lang.Named",
            type_name(other)
        )),
    }
}

/// `ns/name` (or `name` alone) of two string arguments; `nil` as the namespace means none.
fn qualified(f: &str, ns: &Value, nm: &Value) -> Result<String> {
    let Value::Str(n) = nm else {
        return err(format!(
            "{} cannot be cast to java.lang.String",
            type_name(nm)
        ));
    };
    let ns = match ns {
        Value::Nil => None,
        Value::Str(s) => Some(s),
        other => {
            return err(format!(
                "{} cannot be cast to java.lang.String ({f})",
                type_name(other)
            ));
        }
    };
    let mut out = String::new();
    let extra = ns.map_or(0, |s| s.len().saturating_add(1));
    mem::reserve_str(&mut out, n.len().saturating_add(extra))?;
    if let Some(s) = ns {
        out.push_str(s);
        out.push('/');
    }
    out.push_str(n);
    Ok(out)
}

/// `(keyword x)` and `(keyword ns name)`: a string, symbol or keyword gives a keyword; anything else
/// (a number, `nil`) gives `nil`.
fn keyword(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a] => match a {
            Value::Keyword(_) => Ok(a.clone()),
            Value::Str(_) | Value::Symbol(_) => {
                let s = a.name_str().unwrap_or("");
                mem::check(s.len())?;
                Ok(Value::keyword(s))
            }
            _ => Ok(Value::Nil),
        },
        [ns, nm] => {
            let full = qualified("keyword", ns, nm)?;
            mem::check(full.len())?;
            Ok(Value::keyword(&full))
        }
        _ => Err(arity_err("keyword", args.len())),
    }
}

/// `(symbol x)` and `(symbol ns name)`: a string, keyword or symbol gives a symbol.
fn symbol(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    match args {
        [a] => match a {
            Value::Symbol(_) => Ok(a.clone()),
            Value::Str(_) | Value::Keyword(_) => {
                let s = a.name_str().unwrap_or("");
                mem::check(s.len())?;
                Ok(Value::symbol(s))
            }
            other => err(format!("no conversion to symbol: {}", type_name(other))),
        },
        [ns, nm] => {
            let full = qualified("symbol", ns, nm)?;
            mem::check(full.len())?;
            Ok(Value::symbol(&full))
        }
        _ => Err(arity_err("symbol", args.len())),
    }
}
