//! `plisp.html.native`, a native namespace: the hiccup renderer of `plisp.html`
//! (`plisp-edge/html.clj`) in Rust, so a page renders in microseconds instead of milliseconds
//! (the p'lisp one costs about 12 ms of CPU per teapot page on Cloudflare,
//! `docs/design/plisp-edge-memo.md` §9). Same API, same output, byte for byte; the p'lisp file
//! stays the reference and `plisp-edge/test.mjs` compares the two.
//!
//! - `(render node)`: one node as HTML text. A string is escaped; `nil` and `false` render
//!   nothing; a vector `[:tag attrs? & children]` is an element; a seq renders each item; any
//!   other value renders as its `str`, escaped.
//! - `(html5 page)`: `"<!doctype html>\n"` and the page.
//! - `(escape s)`: `s` as text, with `& < > "` escaped.
//!
//! A tag keyword may carry an id and classes, `:pre#src.code.wide`, as in hiccup: the id comes
//! before the classes; an `:id` in the attribute map wins, and a map `:class` comes after the
//! tag's classes. Attributes print in the map's order, after the tag's id; `nil` and `false`
//! values are dropped and `true` prints the bare name. Tag and attribute names are written as
//! they are, so they must come from code, never from a request.
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::seq::{Walk, type_name};
use crate::{Error, Result, Value, mem};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

pub const FNS: &[CoreFn] = &[
    CoreFn {
        name: "plisp.html.native/render",
        f: |cx, args| one(cx, args, "plisp.html.native/render", ""),
    },
    CoreFn {
        name: "plisp.html.native/html5",
        f: |cx, args| one(cx, args, "plisp.html.native/html5", "<!doctype html>\n"),
    },
    CoreFn {
        name: "plisp.html.native/escape",
        f: escape_fn,
    },
];

/// Elements with no closing tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// How deep elements may nest before the renderer refuses (the Rust stack, not the heap).
const MAX_DEPTH: usize = 200;

fn one(cx: &mut Cx<'_>, args: &mut [Value], name: &str, prefix: &str) -> Result<Value> {
    let [node] = args else {
        return Err(arity_err(name, args.len()));
    };
    let mut out = String::new();
    push(&mut out, prefix)?;
    render(cx, &mut out, node, 0)?;
    Ok(Value::string(&out))
}

fn escape_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("plisp.html.native/escape", args.len()));
    };
    let mut out = String::new();
    escape_value(cx, &mut out, v)?;
    Ok(Value::string(&out))
}

fn push(out: &mut String, s: &str) -> Result<()> {
    mem::reserve_str(out, s.len())?;
    out.push_str(s);
    Ok(())
}

fn escape_into(out: &mut String, s: &str) -> Result<()> {
    mem::reserve_str(out, s.len())?;
    let mut from = 0;
    for (i, b) in s.bytes().enumerate() {
        let rep = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            _ => continue,
        };
        push(out, &s[from..i])?;
        push(out, rep)?;
        from = i + 1;
    }
    push(out, &s[from..])
}

fn escape_value(cx: &mut Cx<'_>, out: &mut String, v: &Value) -> Result<()> {
    match super::text::str_of(cx, v)? {
        Value::Str(s) => escape_into(out, &s),
        _ => Err(Error::Eval("str returned a non-string".into())),
    }
}

/// `(name x)` of a keyword, symbol or string.
fn name_of(v: &Value) -> Result<&str> {
    match v {
        Value::Keyword(t) | Value::Symbol(t) => Ok(crate::value::split_ns(t).1),
        Value::Str(s) => Ok(s),
        other => Err(Error::Eval(format!(
            "Doesn't support name: {}",
            type_name(other)
        ))),
    }
}

fn render(cx: &mut Cx<'_>, out: &mut String, node: &Value, depth: usize) -> Result<()> {
    cx.step()?;
    // Elements and seqs both nest, and a lazy seq can hold another without limit: count both.
    if matches!(node, Value::Vector(_) | Value::List(_) | Value::Lazy(_)) && depth >= MAX_DEPTH {
        return Err(Error::Eval(format!(
            "plisp.html: elements nest deeper than {MAX_DEPTH}"
        )));
    }
    match node {
        Value::Nil | Value::Bool(false) => Ok(()),
        Value::Str(s) => escape_into(out, s),
        Value::Vector(items) => element(cx, out, items.items(), depth + 1),
        Value::List(_) | Value::Lazy(_) => {
            let mut w = Walk::new(cx, node.clone())?;
            while let Some(item) = w.next_item(cx)? {
                render(cx, out, &item, depth + 1)?;
            }
            Ok(())
        }
        other => escape_value(cx, out, other),
    }
}

fn element(cx: &mut Cx<'_>, out: &mut String, items: &[Value], depth: usize) -> Result<()> {
    let Some(tag) = items.first() else {
        return Err(Error::Eval("plisp.html: an element needs a tag".into()));
    };
    let tag = name_of(tag)?;
    // `(str/split (name tag) #"\.")`, which drops trailing empty parts, then `#` once.
    let mut parts: Vec<&str> = tag.split('.').collect();
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    // Java's split leaves nothing of a tag made only of dots, and html.clj then fails on `(str/split nil ...)`.
    if !tag.is_empty() && parts == [""] {
        return Err(Error::Eval(format!(
            "plisp.html: no element name in tag {tag}"
        )));
    }
    let (el, id) = match parts[0].split_once('#') {
        Some((el, id)) => (el, Some(id)),
        None => (parts[0], None),
    };
    let classes = &parts[1..];
    let (attrs, children) = match items.get(1) {
        Some(Value::Map(m)) => (m.entries(), &items[2..]),
        _ => (&[][..], &items[1..]),
    };
    let is_kw = |k: &Value, n: &str| matches!(k, Value::Keyword(t) if &**t == n);
    push(out, "<")?;
    push(out, el)?;
    // `(merge (when id {:id id}) attrs (when classes {:class ...}))`: the tag's id first unless
    // the map has `:id`, then the map in order, with `:class` merged where it stands or at the end.
    // With a tag id, `:id` is the merged map's first key, holding the map's value if it has one.
    let map_id = attrs.iter().find(|(k, _)| is_kw(k, "id")).map(|(_, v)| v);
    if let Some(id) = id {
        match map_id {
            Some(v) => attr(cx, out, "id", v)?,
            None => {
                push(out, " id=\"")?;
                escape_into(out, id)?;
                push(out, "\"")?;
            }
        }
    }
    let mut class_done = classes.is_empty();
    for (k, v) in attrs {
        cx.step()?;
        if id.is_some() && is_kw(k, "id") {
            continue;
        }
        if !classes.is_empty() && is_kw(k, "class") {
            class_attr(cx, out, classes, Some(v))?;
            class_done = true;
            continue;
        }
        attr(cx, out, name_of(k)?, v)?;
    }
    if !class_done {
        class_attr(cx, out, classes, None)?;
    }
    push(out, ">")?;
    if VOID.contains(&el) {
        return Ok(());
    }
    for child in children {
        render(cx, out, child, depth)?;
    }
    push(out, "</")?;
    push(out, el)?;
    push(out, ">")
}

/// ` class="tag classes map-class"`: `(str/join " " (remove nil? [classes (:class attrs)]))`.
fn class_attr(
    cx: &mut Cx<'_>,
    out: &mut String,
    classes: &[&str],
    map_class: Option<&Value>,
) -> Result<()> {
    push(out, " class=\"")?;
    escape_into(out, &classes.join(" "))?;
    if let Some(v) = map_class.filter(|v| !matches!(v, Value::Nil)) {
        push(out, " ")?;
        escape_value(cx, out, v)?;
    }
    push(out, "\"")
}

fn attr(cx: &mut Cx<'_>, out: &mut String, name: &str, v: &Value) -> Result<()> {
    match v {
        Value::Nil | Value::Bool(false) => Ok(()),
        Value::Bool(true) => {
            push(out, " ")?;
            push(out, name)
        }
        v => {
            push(out, " ")?;
            push(out, name)?;
            push(out, "=\"")?;
            escape_value(cx, out, v)?;
            push(out, "\"")
        }
    }
}
