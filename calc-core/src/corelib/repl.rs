//! `clojure.repl` (the REPL comforts lane, 2026-11-30): `doc` `find-doc` `apropos` `dir`
//! `dir-fn` `pst` `source` `source-fn`. Clojure's REPL refers them into `user`; here `doc`, `dir`,
//! `source`, `apropos`, `find-doc` and `pst` work unqualified in every namespace, and
//! `clojure.repl/…` works too (DIVERGENCES row 139).
//!
//! The docs of the built-ins are our own one-liners (`docs.txt`, the maintainer's pick 2026-11-30:
//! never Clojure's text). One line each: `name|arglists|doc`, the name bare for `clojure.core`
//! and qualified otherwise; a special form has its usage forms, `;` between them, for arglists. A user var's doc and arglists come from its metadata (CADR-0167).
//! Read on demand, a line at a time: nothing is held in RAM.
use super::{CoreFn, arity_err, regexfn};
use crate::eval::Cx;
use crate::forms::{self, FormDef, FormFn};
use crate::value::{Obj, StoredMeta, Text, Var};
use crate::{Error, Form, Gc, Result, Value, mem, printer};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The docs of the built-ins: `name|arglists|doc`, one a line. Without the `docs` feature each
/// line keeps its name and arglists and its doc is empty (`build.rs`, docs/design/runtime-size.md §4).
pub const DOCS: &str = include_str!(concat!(env!("OUT_DIR"), "/docs.txt"));

/// Whether this build carries the built-ins' doc text (the `docs` feature).
pub const DOCS_IN_BUILD: bool = cfg!(feature = "docs");

/// What `doc` shows in place of a built-in's doc text in a build without it. It never goes silent.
pub const NO_DOC_TEXT: &str =
    "(This build leaves out doc text to save flash. A full build, such as the plisp command, shows it.)";

/// A built-in's doc text as `doc` shows it: the text, or the note that this build left it out.
fn shown_doc(d: &'static str) -> &'static str {
    if DOCS_IN_BUILD || !d.is_empty() {
        d
    } else {
        NO_DOC_TEXT
    }
}

/// The rows `clojure.repl/…` names (the public functions).
pub const FNS: &[CoreFn] = &[
    CoreFn { name: "clojure.repl/find-doc", f: find_doc },
    CoreFn { name: "clojure.repl/apropos", f: apropos },
    CoreFn { name: "clojure.repl/dir-fn", f: dir_fn },
    CoreFn { name: "clojure.repl/pst", f: pst },
    CoreFn { name: "clojure.repl/source-fn", f: source_fn },
];

/// What the macros expand to: `(doc x)` → `(plisp.repl/doc 'x)`.
pub const NS_FNS: &[CoreFn] = &[
    CoreFn { name: "plisp.repl/doc", f: doc },
    CoreFn { name: "plisp.repl/dir", f: dir },
    CoreFn { name: "plisp.repl/source", f: source },
];

/// The unqualified functions (`apropos` …): `clojure.core` rows that are `clojure.repl`'s.
pub const CORE_FNS: &[CoreFn] = &[
    CoreFn { name: "find-doc", f: find_doc },
    CoreFn { name: "apropos", f: apropos },
    CoreFn { name: "pst", f: pst },
];

macro_rules! repl_macro {
    ($name:literal, $f:ident) => {
        FormDef { name: $name, f: FormFn::Macro($f), shadowable: true, cost: 0 }
    };
}

pub const FORMS: &[FormDef] = &[
    repl_macro!("doc", expand_doc),
    repl_macro!("clojure.repl/doc", expand_doc),
    repl_macro!("dir", expand_dir),
    repl_macro!("clojure.repl/dir", expand_dir),
    repl_macro!("source", expand_source),
    repl_macro!("clojure.repl/source", expand_source),
];

/// The `clojure.repl` names that work unqualified.
const REPL_NAMES: &[&str] = &["doc", "dir", "source", "apropos", "find-doc", "pst"];

/// The names `(require '[clojure.repl :refer [doc]])` may refer that are macros here: the refer
/// is kept as a no-op, since the macros work everywhere.
pub const MACROS: &[&str] = &["doc", "dir", "source"];

fn sym(s: &'static str) -> Form {
    Form::Symbol(Text::from_static(s))
}

/// `(head 'arg)`.
fn call_quoted(head: &'static str, args: &[Form], who: &str) -> Result<Form> {
    let [arg] = args else {
        return Err(arity_err(who, args.len()));
    };
    let mut q = Vec::new();
    mem::reserve_exact(&mut q, 2)?;
    q.push(sym("quote"));
    q.push(arg.clone());
    let mut c = Vec::new();
    mem::reserve_exact(&mut c, 2)?;
    c.push(sym(head));
    c.push(Form::List(q.into()));
    Ok(Form::List(c.into()))
}

fn expand_doc(args: &[Form]) -> Result<Form> {
    call_quoted("plisp.repl/doc", args, "clojure.repl/doc")
}

fn expand_dir(args: &[Form]) -> Result<Form> {
    call_quoted("plisp.repl/dir", args, "clojure.repl/dir")
}

fn expand_source(args: &[Form]) -> Result<Form> {
    call_quoted("plisp.repl/source", args, "clojure.repl/source")
}

/// The docs line of `key`: (arglists, doc).
fn builtin_doc(key: &str) -> Option<(&'static str, &'static str)> {
    DOCS.lines().find_map(|l| {
        let mut p = l.splitn(3, '|');
        (p.next()? == key).then_some(())?;
        Some((p.next()?, p.next()?))
    })
}

/// Every docs line: (name, arglists, doc).
fn builtin_docs() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    DOCS.lines().filter_map(|l| {
        let mut p = l.splitn(3, '|');
        Some((p.next()?, p.next()?, p.next()?))
    })
}

/// Clojure's special forms, as its `doc` shows them ("Special Form", usage lines). Every other
/// form row is a macro in Clojure, whatever it is here.
const SPECIAL: &[&str] = &[
    "def", "do", "fn", "fn*", "if", "let", "letfn", "loop", "quote", "recur", "set!", "throw", "try",
    "var",
];

/// The ones of them Clojure shows bare (`if`), not as `clojure.core/let`.
const BARE: &[&str] = &["def", "do", "fn*", "if", "quote", "recur", "set!", "throw", "try", "var"];

/// The name a docs key is shown as: `clojure.core/map`, `clojure.string/join`, `if` for a
/// special form, `*1` … as `clojure.core/*1`.
fn shown_name(key: &str, out: &mut String) -> Result<()> {
    let special = BARE.contains(&key);
    let qualified = key.contains('/') && key != "/";
    let prefix = if special || qualified { "" } else { "clojure.core/" };
    mem::reserve_str(out, prefix.len() + key.len())?;
    out.push_str(prefix);
    out.push_str(key);
    Ok(())
}

/// The kind line Clojure prints under the arglists: "Macro" or "Special Form", else none.
fn kind_of(key: &str) -> Option<&'static str> {
    if SPECIAL.contains(&key) {
        return Some("Special Form");
    }
    let bare = key.strip_prefix("clojure.repl/").unwrap_or(key);
    forms::find(bare).map(|_| "Macro")
}

/// One doc block, as Clojure prints it:
/// `-------------------------\nclojure.core/map\n([f] [f coll])\n  Doc.\n`.
fn block(name: &str, arglists: &str, kind: Option<&str>, doc: &str) -> Result<String> {
    let mut s = String::new();
    mem::reserve_str(&mut s, 32 + name.len() + arglists.len() + doc.len() + 16)?;
    s.push_str("-------------------------\n");
    s.push_str(name);
    s.push('\n');
    if kind == Some("Special Form") {
        // `  (if test then else?)`: its usage lines (`;` between them in the docs), as Clojure
        // shows a special form.
        for a in arglists.split(';') {
            mem::reserve_str(&mut s, a.len() + 3)?;
            s.push_str("  ");
            s.push_str(a);
            s.push('\n');
        }
    } else if !arglists.is_empty() {
        s.push('(');
        s.push_str(arglists);
        s.push_str(")\n");
    }
    if let Some(k) = kind {
        s.push_str(k);
        s.push('\n');
    }
    if !doc.is_empty() {
        s.push_str("  ");
        s.push_str(doc);
        s.push('\n');
    }
    Ok(s)
}

fn entry<'m>(m: &'m Value, key: &str) -> Option<&'m Value> {
    let Value::Map(m) = m else { return None };
    m.entries()
        .iter()
        .find(|(k, _)| matches!(k, Value::Keyword(k) if &**k == key))
        .map(|(_, v)| v)
}

/// The doc block of a user var: its `:arglists` (printed) and `:doc`.
fn var_block(v: &Gc<Var>) -> Result<String> {
    let m = super::meta::var_meta(v)?;
    let mut name = String::new();
    mem::reserve_str(&mut name, v.ns.len() + v.name.len() + 1)?;
    name.push_str(&v.ns);
    name.push('/');
    name.push_str(&v.name);
    // `([a b] [a])` printed, without its outer parens.
    let lists = entry(&m, "arglists").map(printer::print).unwrap_or_default();
    let lists = lists.strip_prefix('(').and_then(|l| l.strip_suffix(')')).unwrap_or("");
    let doc = match entry(&m, "doc") {
        Some(Value::Str(d)) => d.clone(),
        _ => Gc::from(""),
    };
    let macro_ = matches!(entry(&m, "macro"), Some(Value::Bool(true)));
    block(&name, lists, macro_.then_some("Macro"), &doc)
}

fn symbol_text<'a>(v: &'a Value, who: &str) -> Result<&'a str> {
    match v {
        Value::Symbol(s) => Ok(s),
        Value::Str(s) => Ok(s),
        other => Err(Error::Eval(format!(
            "{who} needs a symbol, not {}",
            crate::seq::type_name(other)
        ))),
    }
}

/// The doc block for the name `s` as seen from the current namespace, if there is one.
fn doc_text(cx: &Cx<'_>, s: &str) -> Result<Option<String>> {
    let env = cx.env();
    // A special form or built-in macro first, as Clojure's `doc` (a user var cannot shadow `if`).
    if matches!(forms::find(s), Some(d) if !d.shadowable)
        && let Some((a, d)) = builtin_doc(forms::form_name(s))
    {
        let mut n = String::new();
        shown_name(forms::form_name(s), &mut n)?;
        return block(&n, a, kind_of(s), shown_doc(d)).map(Some);
    }
    if let Some(v) = crate::ns::find_var(env, s) {
        // `*1` … are `clojure.core` vars with docs of their own.
        if &*v.ns != "clojure.core" {
            return var_block(&v).map(Some);
        }
    }
    // A built-in: `map`, `clojure.core/map`, `str/join` (through an alias), `clojure.string/join`.
    let (qual, name) = crate::value::split_ns(s);
    let key: String = match qual {
        None if REPL_NAMES.contains(&name) => format!("clojure.repl/{name}"),
        None => String::from(name),
        Some("clojure.core") => String::from(name),
        Some(q) => {
            let target = env.current_ns().aliases.borrow().get(q).cloned();
            let target: &str = target.as_deref().unwrap_or(q);
            if target == "clojure.core" {
                String::from(name)
            } else {
                format!("{target}/{name}")
            }
        }
    };
    let found = builtin_doc(&key).map(|x| (key.as_str(), x)).or_else(|| {
        // The calculator's own functions (`%`, `sq` …) are `calc/` rows in the docs.
        (qual.is_none()).then(|| ()).and_then(|_| {
            DOCS.lines().find_map(|l| {
                let rest = l.strip_prefix("calc/")?.strip_prefix(name)?.strip_prefix('|')?;
                let (a, d) = rest.split_once('|')?;
                Some(("", (a, d)))
            })
        })
    });
    let Some((k, (a, d))) = found else { return Ok(None) };
    let mut n = String::new();
    if k.is_empty() {
        n = format!("calc/{name}");
    } else {
        shown_name(k, &mut n)?;
    }
    block(&n, a, kind_of(k), shown_doc(d)).map(Some)
}

/// `(doc name)`: prints the doc block, or nothing; nil.
fn doc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.repl/doc", args.len()));
    };
    let s = symbol_text(v, "doc")?;
    if let Some(t) = doc_text(cx, s)? {
        cx.env().print(&t)?;
    }
    Ok(Value::Nil)
}

/// A string or a regex to test names and docs against.
enum Pattern<'a> {
    Text(&'a str),
    Re(&'a crate::regex::Regex),
}

impl Pattern<'_> {
    fn of<'a>(v: &'a Value, who: &str) -> Result<Pattern<'a>> {
        match v {
            Value::Str(s) => Ok(Pattern::Text(s)),
            Value::Symbol(s) => Ok(Pattern::Text(s)),
            v => match regexfn::as_regex(v) {
                Some(r) => Ok(Pattern::Re(r)),
                None => Err(Error::Eval(format!("{who} needs a string or a regex"))),
            },
        }
    }

    fn hits(&self, cx: &mut Cx<'_>, text: &str) -> Result<bool> {
        match self {
            Pattern::Text(t) => Ok(text.contains(t)),
            Pattern::Re(r) => Ok(r.find_first(text, &mut || cx.step())?.is_some()),
        }
    }
}

/// Every user var of every namespace but `clojure.core`'s, public or not.
fn user_vars(cx: &Cx<'_>) -> Vec<Gc<Var>> {
    let mut out = Vec::new();
    for ns in cx.env().namespaces() {
        for v in ns.vars.borrow().values() {
            if !v.name.starts_with(' ') && mem::reserve(&mut out, 1).is_ok() {
                out.push(v.clone());
            }
        }
    }
    out
}

/// `(find-doc "re-or-string")`: prints the doc of every built-in and user var whose name or doc
/// matches; nil.
fn find_doc(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p] = args else {
        return Err(arity_err("clojure.repl/find-doc", args.len()));
    };
    let p = Pattern::of(p, "find-doc")?;
    if !DOCS_IN_BUILD {
        cx.env().print("(This build leaves out the built-ins' doc text: find-doc matches their names only.)\n")?;
    }
    for v in user_vars(cx) {
        cx.step()?;
        let m = super::meta::var_meta(&v)?;
        let doc = match entry(&m, "doc") {
            Some(Value::Str(d)) => d.clone(),
            _ => Gc::from(""),
        };
        let name = format!("{}/{}", v.ns, v.name);
        if p.hits(cx, &name)? || p.hits(cx, &doc)? {
            let t = var_block(&v)?;
            cx.env().print(&t)?;
        }
    }
    for (k, a, d) in builtin_docs() {
        cx.step()?;
        // Without doc text `d` is empty: match names only, or `#"x*"` would list every built-in.
        if p.hits(cx, k)? || (DOCS_IN_BUILD && p.hits(cx, d)?) {
            let mut n = String::new();
            shown_name(k, &mut n)?;
            let t = block(&n, a, kind_of(k), shown_doc(d))?;
            cx.env().print(&t)?;
        }
    }
    Ok(Value::Nil)
}

/// The public names of the built-ins, qualified: the docs keys (`clojure.core/map` …).
fn builtin_names() -> impl Iterator<Item = String> {
    builtin_docs().map(|(k, _, _)| {
        if k.contains('/') && k != "/" {
            String::from(k)
        } else {
            format!("clojure.core/{k}")
        }
    })
}

/// `(apropos "str-or-regex")`: the qualified names that match, sorted, as symbols.
fn apropos(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [p] = args else {
        return Err(arity_err("clojure.repl/apropos", args.len()));
    };
    let p = Pattern::of(p, "apropos")?;
    let mut names: Vec<String> = Vec::new();
    for n in builtin_names() {
        cx.step()?;
        let bare = n.rsplit_once('/').map_or(n.as_str(), |(_, b)| b);
        let bare = if n.ends_with("//") { "/" } else { bare };
        if p.hits(cx, bare)? {
            mem::reserve(&mut names, 1)?;
            names.push(n);
        }
    }
    for v in user_vars(cx) {
        cx.step()?;
        if p.hits(cx, &v.name)? {
            mem::reserve(&mut names, 1)?;
            names.push(format!("{}/{}", v.ns, v.name));
        }
    }
    names.sort();
    names.dedup();
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, names.len())?;
    out.extend(names.iter().map(|n| Value::symbol(n)));
    Value::list(out)
}

/// The public names of the namespace `ns`, sorted.
fn dir_names(cx: &Cx<'_>, v: &Value) -> Result<Vec<String>> {
    let s = symbol_text(v, "dir")?;
    let env = cx.env();
    let target = env.current_ns().aliases.borrow().get(s).cloned();
    let target: &str = target.as_deref().unwrap_or(s);
    let mut names: Vec<String> = Vec::new();
    if let Some(ns) = env.find_ns(target)
        && target != "clojure.core"
    {
        for (k, var) in ns.vars.borrow().iter() {
            let private = match var.meta.get() {
                StoredMeta::Doc { private, .. } => private,
                StoredMeta::Map(m) => m.entries().iter().any(|(k, x)| {
                    matches!(k, Value::Keyword(k) if &**k == "private")
                        && !matches!(x, Value::Nil | Value::Bool(false))
                }),
                StoredMeta::None => false,
            };
            if !private && !k.starts_with(' ') {
                mem::reserve(&mut names, 1)?;
                names.push(String::from(&**k));
            }
        }
    }
    for (k, _, _) in builtin_docs() {
        let (q, b) = match k.rsplit_once('/') {
            Some((q, b)) if k != "/" && !q.is_empty() => (q, b),
            _ => ("clojure.core", k),
        };
        if q == target && !b.is_empty() {
            mem::reserve(&mut names, 1)?;
            names.push(String::from(b));
        }
    }
    if names.is_empty() && env.find_ns(target).is_none() && !super::is_native_ns(target) && target != "clojure.core" {
        return Err(Error::Eval(format!("No namespace: {target} found")));
    }
    names.sort();
    names.dedup();
    Ok(names)
}

/// `(dir-fn 'ns)`: its public names, sorted, as symbols.
fn dir_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.repl/dir-fn", args.len()));
    };
    let names = dir_names(cx, v)?;
    let mut out = Vec::new();
    mem::reserve_exact(&mut out, names.len())?;
    out.extend(names.iter().map(|n| Value::symbol(n)));
    Value::list(out)
}

/// `(dir ns)`: prints its public names, one a line; nil.
fn dir(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.repl/dir", args.len()));
    };
    let names = dir_names(cx, v)?;
    let mut s = String::new();
    mem::reserve_str(&mut s, names.iter().map(|n| n.len() + 1).sum())?;
    for n in &names {
        s.push_str(n);
        s.push('\n');
    }
    cx.env().print(&s)?;
    Ok(Value::Nil)
}

/// `(pst)`, `(pst e-or-depth)`, `(pst e depth)`: prints an exception (`*e` by default) and its
/// causes, one line each: `ArithmeticException Divide by zero`. There are no stack frames to
/// show, so the depth is accepted and ignored. nil.
fn pst(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let e = match args {
        [] | [Value::Int(_)] => {
            let v = cx.env().core_var("*e").and_then(|v| cx.env().var_value(&v));
            v.unwrap_or(Value::Nil)
        }
        [e] | [e, Value::Int(_)] => e.clone(),
        _ => return Err(arity_err("clojure.repl/pst", args.len())),
    };
    let mut s = String::new();
    let mut at = e;
    let mut first = true;
    for _ in 0..16 {
        let Value::Obj(o) = &at else { break };
        let Obj::Ex(x) = &**o else { break };
        let data = if matches!(x.data, Value::Nil) { String::new() } else { printer::print(&x.data) };
        let msg: &str = match &x.message {
            Value::Str(m) => m,
            _ => "",
        };
        mem::reserve_str(&mut s, 11 + x.class.len() + msg.len() + data.len() + 3)?;
        if !first {
            s.push_str("Caused by: ");
        }
        s.push_str(x.class);
        if let Value::Str(m) = &x.message {
            s.push(' ');
            s.push_str(m);
        }
        if !data.is_empty() {
            s.push(' ');
            s.push_str(&data);
        }
        s.push('\n');
        first = false;
        let next = x.cause.clone();
        at = next;
    }
    if !s.is_empty() {
        cx.env().print(&s)?;
    }
    Ok(Value::Nil)
}

/// The source of a definition the person made, from the host (`Env::set_sources`).
fn source_text(cx: &Cx<'_>, v: &Value) -> Result<Option<String>> {
    let s = symbol_text(v, "source")?;
    let env = cx.env();
    let Some(var) = crate::ns::find_var(env, s) else { return Ok(None) };
    Ok(env.source_of(&var.ns, &var.name))
}

/// `(source-fn 'x)`: the source text, or nil.
fn source_fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.repl/source-fn", args.len()));
    };
    Ok(source_text(cx, v)?.map_or(Value::Nil, |t| Value::string(&t)))
}

/// `(source x)`: prints the source, or `Source not found`; nil.
fn source(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("clojure.repl/source", args.len()));
    };
    let t = source_text(cx, v)?;
    let mut s = t.unwrap_or_else(|| String::from("Source not found"));
    mem::reserve_str(&mut s, 1)?;
    s.push('\n');
    cx.env().print(&s)?;
    Ok(Value::Nil)
}
