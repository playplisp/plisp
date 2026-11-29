//! Syntax quote (CADR-0171): the reader rewrites `` `form `` into the plain calls that build it,
//! as Clojure's reader does, so the evaluator needs nothing new.
//!
//! - A symbol becomes `(quote sym)`: a special form stays bare, a `clojure.core` name becomes
//!   `clojure.core/name`, any other name `<ns>/name` (the namespace being read). A qualified
//!   symbol stays as written. `x#` becomes one fresh `x__N__auto__` per syntax quote.
//! - `~x` gives `x`; `~@xs` splices `xs` into the list, vector, map or set around it.
//! - A list becomes `(seq (concat …))`, a vector `(apply vector (seq (concat …)))`, a map
//!   `(apply hash-map …)`, a set `(apply hash-set …)`.
//! - Keywords, strings, numbers, characters, `nil` and booleans stay as they are.
use crate::mem;
use crate::reader::read_err;
use crate::{Form, Result, Slice, Text};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::sync::atomic::{AtomicU32, Ordering};

/// The forms Clojure itself does not qualify (its `Compiler.specials`).
const SPECIALS: [&str; 22] = [
    "def", "loop*", "recur", "if", "case*", "let*", "letfn*", "do", "fn*", "throw", "try",
    "catch", "finally", "monitor-enter", "monitor-exit", "new", "&", "quote", "var", "set!", ".",
    "import*",
];

/// The counter behind `x#`, shared by every reader.
static NEXT: AtomicU32 = AtomicU32::new(1);

/// The rewrite of `` `form `` read in namespace `ns`.
pub(crate) fn expand(form: &Form, ns: &Text) -> Result<Form> {
    let mut gensyms = Vec::new();
    sq(form, ns, &mut gensyms, 0)
}

fn sym(s: &str) -> Result<Form> {
    let mut t = String::new();
    mem::reserve_str(&mut t, s.len())?;
    t.push_str(s);
    Ok(Form::Symbol(t.into()))
}

fn list(items: Vec<Form>) -> Form {
    Form::List(Slice::from(items))
}

/// `(head args…)`, its one allocation counted by `mem`.
fn call<const N: usize>(head: &str, args: [Form; N]) -> Result<Form> {
    let mut v = mem::with_capacity(N + 1)?;
    v.push(sym(head)?);
    v.extend(args);
    Ok(list(v))
}

fn quoted(name: Form) -> Result<Form> {
    call("quote", [name])
}

/// `(head x)` when `f` is a call of `head`.
fn arg_of<'f>(f: &'f Form, head: &str) -> Option<&'f Form> {
    match f {
        Form::List(v) => match &v[..] {
            [Form::Symbol(h), x] if &**h == head => Some(x),
            _ => None,
        },
        _ => None,
    }
}

/// How deep collections may nest inside one `` ` ``. Each level costs `sq`, `coll` and
/// `seq_concat` frames (about 560 B on the device), so 32 levels stay under 18 KB.
const MAX_SQ_DEPTH: usize = 32;

fn sq(form: &Form, ns: &Text, gensyms: &mut Vec<(Text, Text)>, depth: usize) -> Result<Form> {
    match form {
        Form::Symbol(s) => quoted(symbol(s, ns, gensyms)?),
        Form::List(_) | Form::Vector(_) | Form::Set(_) | Form::Map(_) => {
            if depth >= MAX_SQ_DEPTH {
                return Err(read_err(&["syntax quote nested too deep"]));
            }
            coll(form, ns, gensyms, depth + 1)
        }
        _ => Ok(form.clone()),
    }
}

#[inline(never)]
fn coll(form: &Form, ns: &Text, gensyms: &mut Vec<(Text, Text)>, depth: usize) -> Result<Form> {
    let (head, items): (Option<&str>, Vec<&Form>) = match form {
        Form::List(items) => {
            if let Some(x) = arg_of(form, "clojure.core/unquote") {
                return Ok(x.clone());
            }
            if arg_of(form, "clojure.core/unquote-splicing").is_some() {
                return Err(read_err(&["splice not in list"]));
            }
            if items.is_empty() {
                return call("clojure.core/list", []);
            }
            (None, refs(items.iter(), items.len())?)
        }
        Form::Vector(items) => (Some("clojure.core/vector"), refs(items.iter(), items.len())?),
        Form::Set(items) => (Some("clojure.core/hash-set"), refs(items.iter(), items.len())?),
        Form::Map(pairs) => (
            Some("clojure.core/hash-map"),
            refs(pairs.iter().flat_map(|(k, v)| [k, v]), pairs.len() * 2)?,
        ),
        _ => return Ok(form.clone()),
    };
    let s = seq_concat(&items, ns, gensyms, depth)?;
    match head {
        None => Ok(s),
        Some(h) => call("clojure.core/apply", [sym(h)?, s]),
    }
}

fn refs<'f>(it: impl Iterator<Item = &'f Form>, n: usize) -> Result<Vec<&'f Form>> {
    let mut v = mem::with_capacity(n)?;
    v.extend(it);
    Ok(v)
}

/// `(seq (concat part…))`: `~@x` is `x`, `~x` is `(list x)`, anything else `(list `item)`.
#[inline(never)]
fn seq_concat(
    items: &[&Form],
    ns: &Text,
    gensyms: &mut Vec<(Text, Text)>,
    depth: usize,
) -> Result<Form> {
    let mut parts = mem::with_capacity(items.len() + 1)?;
    parts.push(sym("clojure.core/concat")?);
    for item in items {
        let part = if let Some(x) = arg_of(item, "clojure.core/unquote-splicing") {
            x.clone()
        } else if let Some(x) = arg_of(item, "clojure.core/unquote") {
            call("clojure.core/list", [x.clone()])?
        } else {
            call("clojure.core/list", [sq(item, ns, gensyms, depth)?])?
        };
        parts.push(part);
    }
    call("clojure.core/seq", [list(parts)])
}

/// The symbol `s` as syntax quote names it.
fn symbol(s: &Text, ns: &Text, gensyms: &mut Vec<(Text, Text)>) -> Result<Form> {
    let name: &str = s;
    if let Some(base) = name.strip_suffix('#')
        && !base.contains('/')
    {
        if let Some((_, g)) = gensyms.iter().find(|(k, _)| k == s) {
            return Ok(Form::Symbol(g.clone()));
        }
        let mut g = String::new();
        mem::reserve_str(&mut g, base.len() + 16)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let _ = write!(g, "{base}__{n}__auto__");
        let g: Text = g.into();
        mem::reserve(gensyms, 1)?;
        gensyms.push((s.clone(), g.clone()));
        return Ok(Form::Symbol(g));
    }
    // `/` stays bare: `clojure.core//` would not read back (DIVERGENCES 134). A `%` argument
    // of `#()` stays bare too, so the `fn*` it belongs to still binds it.
    let qualified = name != "/" && name.contains('/');
    if qualified || name == "/" || name.starts_with('.') || name.starts_with('%') || SPECIALS.contains(&name) {
        return Ok(Form::Symbol(s.clone()));
    }
    let core = crate::corelib::core(name).is_some() || crate::forms::find(name).is_some();
    let prefix: &str = if core { "clojure.core" } else { ns };
    let mut t = String::new();
    mem::reserve_str(&mut t, prefix.len() + 1 + name.len())?;
    t.push_str(prefix);
    t.push('/');
    t.push_str(name);
    Ok(Form::Symbol(t.into()))
}
