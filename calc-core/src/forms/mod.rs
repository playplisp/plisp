//! Special forms and built-in macros: the registry (CONTRACTS §17.3, clj-apps-1 T0c). Contracts
//! lane. A lane adds rows to its own file's `FORMS` table (`bind.rs`, `cond.rs`, `iter.rs`,
//! `lazy.rs`, `crate::ns`) and never edits this file, `eval.rs` or `numbers.rs`.
//!
//! **Frame cost (S-014).** `eval_in` charges `eval::COST_FORM + row.cost` units (64 B each) of the
//! stack-cost budget (§11.3) to the `Cx` it hands a row: `COST_FORM` covers `eval_in` and
//! `eval_list` (`Cx::eval` is inlined into the row); `cost` covers the row's own Rust frames — the
//! row, any helper it calls on the way, `Cx::eval_body` if it is not inlined — down to its
//! `cx.eval` / `cx.eval_body` / `cx.call` calls. A lane measures them in the thumbv8m release
//! build (`cargo rustc --release -p calc-core --target thumbv8m.main-none-eabihf -- --emit asm`:
//! register pushes + `sub sp` of each function), adds them, rounds up to 64-byte units and sets
//! `cost`. A row that only returns `Tail::Eval` for its last sub-form pays nothing for that
//! sub-form.
use crate::eval::{self, Cx};
use crate::value::{Locals, MAX_VALUE_DEPTH};
use crate::{Error, Form, Result, Value, mem};
use alloc::string::ToString;
use alloc::vec::Vec;

pub mod bind;
pub mod compat;
pub mod multi;
pub mod state;
pub mod letfn;
pub mod macros;
pub mod protocols;
pub mod records;
pub mod dynamic;
pub mod cond;
pub mod effects;
pub mod fnarity;
pub mod iter;
pub mod lazy;
pub mod more;

/// What a special form returns.
pub enum Tail<'f> {
    /// The result.
    Value(Value),
    /// Evaluate this form next, in the caller's position (no stack growth; tail position passes
    /// through, so a `recur` in it reaches the enclosing `fn` or `loop`).
    Eval(&'f Form, Locals),
    /// Returned only by `recur` (J1): the new values for the enclosing `fn` or `loop`.
    Recur(Vec<Value>),
}

/// A special form: gets its unevaluated argument forms (the head symbol excluded).
pub type SpecialFn =
    for<'f> fn(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>>;
/// A built-in macro: the expansion is then evaluated (in tail position). Prefer `Special`: a macro
/// re-expands, and copies its forms, on every evaluation.
pub type MacroFn = fn(args: &[Form]) -> Result<Form>;

pub enum FormFn {
    Special(SpecialFn),
    Macro(MacroFn),
}

/// One registry row.
pub struct FormDef {
    pub name: &'static str,
    pub f: FormFn,
    /// `true`: a local or a current-namespace var of the same name wins over the form (§11.3).
    /// `false` for `def`, `if`, `do`, `quote`, `recur`, `fn*`, `let`, `loop`.
    pub shadowable: bool,
    /// The row's own stack cost, in 64-byte units, charged on top of `eval::COST_FORM` (S-014;
    /// see the module comment).
    pub cost: usize,
}

/// The contracts lane's forms.
pub const CORE: &[FormDef] = &[
    FormDef {
        name: "def",
        f: FormFn::Special(sf_def),
        shadowable: false,
        cost: COST_DEF,
    },
    FormDef {
        name: "if",
        f: FormFn::Special(sf_if),
        shadowable: false,
        cost: COST_IF,
    },
    // `fn*` is `fn` without the shadowing: what `defn` expands to, so a user `fn` cannot capture
    // the expansion (hygiene).
    FormDef {
        name: "fn*",
        f: FormFn::Special(sf_fn),
        shadowable: false,
        cost: 0,
    },
    FormDef {
        name: "fn",
        f: FormFn::Special(sf_fn),
        shadowable: true,
        cost: 0,
    },
    FormDef {
        name: "defn",
        f: FormFn::Macro(expand_defn),
        shadowable: true,
        cost: COST_DEFN,
    },
    FormDef {
        name: "quote",
        f: FormFn::Special(sf_quote),
        shadowable: false,
        cost: 0,
    },
];

// Row costs, measured by T0c (thumbv8m release; see the module comment). `fn`, `fn*` and `quote`
// evaluate nothing, so they pay nothing.
/// `sf_def`: 112 B → 2 units (its room check `eval::def_room` runs after the value is evaluated:
/// a leaf, not on the path).
const COST_DEF: usize = 2;
/// `sf_if` + `pick_branch`: 40 + 96 = 136 B → 3 units. (`eval_in` normally dispatches `if` itself,
/// at `eval::COST_IF`; this row's cost applies only if it is reached through `eval_list`.)
const COST_IF: usize = 3;
/// `defn` is a macro: its expansion is evaluated through `eval::expand`, 128 B → 2 units.
const COST_DEFN: usize = 2;

/// Every form table, in lookup order.
#[cfg(not(test))]
pub const TABLES: &[&[FormDef]] = &[
    CORE,
    bind::FORMS,
    cond::FORMS,
    effects::FORMS,
    iter::FORMS,
    lazy::FORMS,
    more::FORMS,
    compat::FORMS,
    multi::FORMS,
    state::FORMS,
    letfn::FORMS,
    macros::FORMS,
    protocols::FORMS,
    records::FORMS,
    dynamic::FORMS,
    crate::ns::FORMS,
    crate::corelib::repl::FORMS,
];

/// Unit tests add one row, `test-recur`, to exercise the tail-position mechanism before J1's
/// `recur` exists.
#[cfg(test)]
pub const TABLES: &[&[FormDef]] = &[
    CORE,
    bind::FORMS,
    cond::FORMS,
    effects::FORMS,
    iter::FORMS,
    lazy::FORMS,
    more::FORMS,
    compat::FORMS,
    multi::FORMS,
    state::FORMS,
    letfn::FORMS,
    macros::FORMS,
    protocols::FORMS,
    records::FORMS,
    dynamic::FORMS,
    crate::ns::FORMS,
    crate::corelib::repl::FORMS,
    tests::TEST_FORMS,
];

/// The row a list head `name` names, if any. The head is normalised first (`form_name`), so
/// `clojure.core/when` finds `when` (the B5 review's MINOR 2, CLJ1-NS2).
///
/// **The one rule for form names (CLJ1-NS2, CADR-0065 Decision 5):** code that asks which form
/// a head symbol is goes through this function, and compares the row's own `FormDef::name`,
/// never the head's text. The evaluator (`eval::eval_list`) and the locals-clearing pass
/// (`fnarity` `captures` and `Clear::head`, `more.rs` `once_at`) then agree on every spelling.
/// Shadowing is the one thing that uses the text as written: a local or var named `when` hides
/// `when` but not `clojure.core/when`, as in Clojure.
pub fn find(name: &str) -> Option<&'static FormDef> {
    let name = form_name(name);
    // Most heads are not forms (every call of a user function asks): a name whose length and
    // first and last bytes no row has is not a row, without the scan of ~140 rows (runtime
    // roadmap 3.3; the scan was ~5% of a game's frame).
    if !FORM_SHAPES.may_hold(name) {
        return None;
    }
    TABLES
        .iter()
        .flat_map(|t| t.iter())
        .find(|d| d.name == name)
}

/// The (length, first byte, last byte) of every row name, as a 1024-bit set built at compile
/// time. `may_hold` is false only for a name no row can have.
struct Shapes([u64; 16]);

impl Shapes {
    const fn slot(len: usize, first: u8, last: u8) -> usize {
        (len.wrapping_mul(31) ^ (first as usize).wrapping_mul(7) ^ (last as usize).wrapping_mul(131)) % 1024
    }

    fn may_hold(&self, name: &str) -> bool {
        let b = name.as_bytes();
        let (Some(&f), Some(&l)) = (b.first(), b.last()) else {
            return true;
        };
        let i = Shapes::slot(b.len(), f, l);
        self.0[i / 64] & (1 << (i % 64)) != 0
    }
}

const FORM_SHAPES: Shapes = {
    let mut bits = [0u64; 16];
    let mut t = 0;
    while t < TABLES.len() {
        let mut i = 0;
        while i < TABLES[t].len() {
            let b = TABLES[t][i].name.as_bytes();
            if !b.is_empty() {
                let s = Shapes::slot(b.len(), b[0], b[b.len() - 1]);
                bits[s / 64] |= 1 << (s % 64);
            }
            i += 1;
        }
        t += 1;
    }
    Shapes(bits)
};

/// The form-table name of a head symbol: `clojure.core/x` is `x`, because Clojure's macros are
/// vars of `clojure.core`; any other text is itself. `quote` and `recur` keep the prefix (bb:
/// `Unable to resolve symbol: clojure.core/quote`): they are special forms, not vars. An alias of
/// `clojure.core` (`(require '[clojure.core :as c])`, then `(c/when …)`) is not followed: the
/// clearing pass has no namespace to read it in (DIVERGENCES row 84). Every other row is reached
/// this way (the test-only `test-recur` too): a future row that is not a `clojure.core` macro
/// or function must be added to `UNQUALIFIED_ONLY` below.
///
/// An excluded name is not a row when qualified, so it is an ordinary symbol head: the call
/// fails at run time (`Unable to resolve`), and the clearing pass sees an opaque call, which
/// keeps every local (CLJ1-FRM2).
pub fn form_name(name: &str) -> &str {
    match name.strip_prefix("clojure.core/") {
        Some(bare) if !bare.is_empty() && !UNQUALIFIED_ONLY.contains(&bare) => bare,
        _ => name,
    }
}

/// The rows that `clojure.core/` does not reach, the one place (CLJ1-FRM2). Taken from
/// `bb tools/oracle.bb` (bb 1.13): these two give `Unable to resolve symbol: clojure.core/…`.
/// bb accepts `clojure.core/if`, `def`, `do` and `fn*` (and the macros `let`, `loop`, `fn`, …),
/// where JVM Clojure gives `No such var` for the special forms among them: DIVERGENCES row 102.
/// Other special forms (`let*`, `loop*`, `throw`, `letfn*`, …) have no row here at all.
pub const UNQUALIFIED_ONLY: &[&str] = &["quote", "recur"];

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

// ---- CORE rows ------------------------------------------------------------------------------

/// `(if test then else?)`: evaluates `test`; the chosen branch is evaluated next, in tail
/// position (no stack); a missing else is `nil`.
fn sf_if<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    Ok(match pick_branch(args, cx, locals)? {
        Some(f) => Tail::Eval(f, locals.clone()),
        None => Tail::Value(Value::Nil),
    })
}

/// The body of `if`: evaluates `test` and returns the branch form to evaluate next (`None` =
/// missing else, value `nil`). `eval_in` calls it directly for `if` (its hottest form), so an
/// `if` test costs only `eval_in` + this frame (`eval::COST_IF`).
#[inline(never)]
pub(crate) fn pick_branch<'f>(
    args: &'f [Form],
    cx: &mut Cx<'_>,
    locals: &Locals,
) -> Result<Option<&'f Form>> {
    if args.len() < 2 || args.len() > 3 {
        return err("if requires 2 or 3 arguments");
    }
    let t = cx.eval(&args[0], locals)?;
    let truthy = !matches!(t, Value::Nil | Value::Bool(false));
    Ok(if truthy { Some(&args[1]) } else { args.get(2) })
}

/// `(def name expr)` and `(def name)`: interns `name` in the current namespace (§17.3).
fn sf_def<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    // `(def x)`: a var with no value, as `declare` (Clojure keeps an existing root).
    if let [Form::Symbol(_)] = args {
        return more::sf_declare(args, cx, locals);
    }
    if let [Form::Symbol(_), Form::Str(_), _] = args {
        return def_doc(args, cx, locals);
    }
    let [Form::Symbol(full), expr] = args else {
        return err("def requires a symbol and a value");
    };
    let env = cx.env();
    let name = match crate::value::split_ns(full) {
        (Some(ns), name) => {
            if *env.current_ns().name != *ns {
                return err("Can't create defs outside of current ns");
            }
            crate::value::Name::try_from_str(name)?
        }
        (None, _) => full.clone(),
    };
    let mut v = cx.eval(expr, locals)?;
    // No store after the low flag, and no allocation after the last check (§18.4): a refused
    // `def` creates no var and keeps the old root. The check covers the label, the `Var`, its
    // name, the table key and one BTreeMap node, so the store below cannot trip the flag.
    eval::def_room(env, &name, &mut v)?;
    let var = env.intern_name(&name, v);
    // A new `def` replaces the metadata (CADR-0167); `" dynamic"` then adds the name's.
    var.meta.clear();
    Ok(Tail::Value(Value::Var(var)))
}

/// `(def name "doc" value)`: the `def`, then `{:doc "doc"}` as the var's metadata (CADR-0167).
#[inline(never)]
fn def_doc<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [name, Form::Str(doc), expr] = args else {
        return err("def requires a symbol and a value");
    };
    let mut two = mem::with_capacity(2)?;
    two.push(name.clone());
    two.push(expr.clone());
    // `def_doc` 160 B + `sf_def` 112 B = 272 B down to its `cx.eval`, over `def`'s units: 3 more.
    let made = match sf_def(&two, &mut cx.deeper(3)?, locals)? {
        Tail::Value(v) => v,
        _ => return err("def requires a symbol and a value"),
    };
    if let Value::Var(var) = &made {
        // Kept as the text (WS-RT-17): `meta` builds `{:doc …}`.
        var.meta.set(crate::value::StoredMeta::Doc { doc: Some(doc.clone()), private: false });
    }
    Ok(Tail::Value(made))
}

/// `(fn name? [params*] body*)` and `(fn name? ([params*] body*)+)` (the arities through
/// `fnarity::parse`).
/// A hidden self-name (a leading space: only a threading step can put one here, as in
/// `(some-> 5 (fn [] 1))`, CLJ1-FRM1) is refused, as Clojure refuses `(fn 5 [] 1)`. Internal
/// closures (`for`'s step) call `make_fn` directly and may use one.
fn sf_fn<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    if matches!(args.first(), Some(Form::Symbol(s)) if s.starts_with(' ')) {
        return err("fn requires a parameter vector");
    }
    eval::make_fn(cx.env(), args, locals).map(Tail::Value)
}

/// `(quote x)` → `x` as data. Its recursion (`QUOTE_LEVEL` bytes per nesting level) is charged
/// to the eval depth first, so a deep quoted form at the bottom of a deep recursion is a stack
/// overflow error, never a real one.
fn sf_quote<'f>(args: &'f [Form], cx: &mut Cx<'_>, _locals: &Locals) -> Result<Tail<'f>> {
    let [x] = args else {
        return err("Wrong number of args passed to quote");
    };
    let units = (nesting(x, 0) * QUOTE_LEVEL).div_ceil(64);
    if cx.depth() + units >= eval::MAX_EVAL_DEPTH {
        return Err(Error::StackOverflow);
    }
    form_to_value(x).map(Tail::Value)
}

/// `(defn name doc? attr-map? [params*] body*)` or `(defn name doc? attr-map? ([params*] body*)+)`
/// → `(def name (fn* …))`; the arity part passes through unchanged. No self-name: a recursive
/// call goes through the var (and so sees a redefinition); `def` labels the fn. A docstring or an
/// attribute map becomes the var's metadata (CADR-0167): the `def` is wrapped in
/// `(" dynamic" [name [{:doc …} attr-map]] …)`.
fn expand_defn(args: &[Form]) -> Result<Form> {
    expand_defn_meta(args, None)
}

/// `expand_defn`, with `extra` (`:private` for `defn-`) added to the var's metadata.
pub(super) fn expand_defn_meta(args: &[Form], extra: Option<Form>) -> Result<Form> {
    let [Form::Symbol(name), rest @ ..] = args else {
        return err("defn requires a name symbol");
    };
    // A hidden name (a leading space; `(some-> 5 (defn [] 1))`, CLJ1-FRM1) is not a name.
    if name.starts_with(' ') {
        return err("defn requires a name symbol");
    }
    let mut metas: Vec<Form> = Vec::new();
    let rest = match rest {
        [Form::Str(doc), more @ ..] if !more.is_empty() => {
            let mut e = mem::with_capacity(1)?;
            e.push((Form::Keyword("doc".to_string().into()), Form::Str(doc.clone())));
            mem::reserve(&mut metas, 1)?;
            metas.push(Form::Map(e.into()));
            more
        }
        _ => rest,
    };
    let rest = match rest {
        [m @ Form::Map(_), more @ ..] if !more.is_empty() => {
            mem::reserve(&mut metas, 1)?;
            metas.push(m.clone());
            more
        }
        _ => rest,
    };
    if let Some(x) = extra {
        mem::reserve(&mut metas, 1)?;
        metas.push(x);
    }
    match rest.first() {
        Some(Form::Vector(_) | Form::List(_)) => {}
        _ => return err("defn requires a parameter vector"),
    }
    // The expansion `(def name (fn* rest…))` nests `rest` two levels down, one more than the
    // `(defn …)` form did. Refuse before building anything a form deeper than the reader's limit
    // (CLJ1-CF1 part 5, as `->`/`->>` do: `forms/cond.rs` `thread`, DIVERGENCES row 54):
    // `forms_bytes`, `quote` and the recursive drop of `Form` assume it. `StackOverflow`, the
    // static error a too-deep value is.
    let deepest = rest.iter().map(|f| defn_nest(f, 0)).max().unwrap_or(0);
    // The `(" dynamic" …)` wrapper for metadata puts `rest` one level deeper still.
    let levels = if metas.is_empty() { 2 } else { 3 };
    if deepest.saturating_add(levels) > DEFN_MAX_DEPTH {
        return Err(Error::StackOverflow);
    }
    // The expansion copies the body (and `make_fn` copies it again): refuse before the copy.
    mem::check(eval::forms_bytes(rest) + 3 * mem::block_size(name.len()) + 256)?;
    let mut f = mem::with_capacity(rest.len() + 1)?;
    f.push(Form::Symbol("fn*".to_string().into()));
    f.extend_from_slice(rest);
    let def = Form::List(
        alloc::vec![
            Form::Symbol("def".to_string().into()),
            Form::Symbol(name.clone()),
            Form::List(f.into())
        ]
        .into(),
    );
    if metas.is_empty() {
        return Ok(def);
    }
    let named = alloc::vec![Form::Symbol(name.clone()), Form::Vector(metas.into())];
    Ok(Form::List(
        alloc::vec![
            Form::Symbol(" dynamic".to_string().into()),
            Form::Vector(named.into()),
            def
        ]
        .into(),
    ))
}

/// The deepest a form built by `defn` may nest: the reader's `MAX_DEPTH` (`reader.rs`, private;
/// the same value as `forms/cond.rs` `THREAD_MAX_DEPTH`).
const DEFN_MAX_DEPTH: usize = 256;

/// Nesting levels of `form` below `depth` plus `depth` (a leaf at 0 is 0, `[1]` is 1), counted
/// only up to `DEFN_MAX_DEPTH + 1`, so the recursion is bounded whatever the input. The same
/// count as `forms/cond.rs` `nest` (private there).
///
/// Stack (CLJ1-CF1 review): the recursion is bounded by the cap, at most `DEFN_MAX_DEPTH` + 2 =
/// 258 frames, whatever the input (the reader already refuses a form deeper than 256). One level
/// is `defn_nest` 36 B + its `max` fold closure 20 B (32 B for a map level), thumbv8m release,
/// measured 2026-11-20: at most 68 B × 258 ≈ 17.5 KB, in the worst case. It is a leaf (it
/// returns before the expansion is built and before `make_fn`'s deep clone, ~9 KB), so it fits
/// the ~32 KB of the 128 KB guard that `eval.rs` `MAX_EVAL_DEPTH` keeps for leaf frames, even at
/// the eval depth limit. So it is not charged to the depth budget; `cond.rs` `nest` is the same.
fn defn_nest(form: &Form, depth: usize) -> usize {
    if depth > DEFN_MAX_DEPTH {
        return depth;
    }
    match form {
        Form::List(v) | Form::Vector(v) | Form::Set(v) => v
            .iter()
            .map(|f| defn_nest(f, depth + 1))
            .max()
            .unwrap_or(depth + 1)
            .max(depth + 1),
        Form::Map(p) => p
            .iter()
            .map(|(k, v)| defn_nest(k, depth + 1).max(defn_nest(v, depth + 1)))
            .max()
            .unwrap_or(depth + 1)
            .max(depth + 1),
        _ => depth,
    }
}

// ---- quote ----------------------------------------------------------------------------------

/// A form as data (`quote`): symbols become `Value::Symbol`, lists stay lists (not evaluated),
/// and the rest as their literal values. Fails with `StackOverflow` past `MAX_VALUE_DEPTH` levels.
/// Two map keys or set items that are `=` as values (`{1 :a 2/2 :b}`) are `Duplicate key`.
///
/// Stack: it recurses once per nesting level (at most `MAX_VALUE_DEPTH` + 1), `QUOTE_LEVEL` bytes
/// a level (thumbv8m release, T0c); `quote` charges that to the eval depth before it starts.
pub fn form_to_value(form: &Form) -> Result<Value> {
    quote_at(form, 0)
}

/// `form_to_value`, with the stack charge `quote` makes first (`read-string`).
pub(crate) fn quote_charged(cx: &mut Cx<'_>, form: &Form) -> Result<Value> {
    let units = (nesting(form, 0) * QUOTE_LEVEL).div_ceil(64);
    if cx.depth() + units >= eval::MAX_EVAL_DEPTH {
        return Err(Error::StackOverflow);
    }
    form_to_value(form)
}

/// Bytes of stack one nesting level of `form_to_value` takes at worst: `quote_at` 120 +
/// `quote_coll` 144 (a map or set level; a list or vector level is `quote_at` alone), thumbv8m
/// release, measured by T0c. (`nesting`, which sizes the charge first, is ~90 B a level, a leaf
/// like `forms_bytes`.)
const QUOTE_LEVEL: usize = 264;

fn quote_at(form: &Form, depth: usize) -> Result<Value> {
    if depth > MAX_VALUE_DEPTH {
        return Err(Error::StackOverflow);
    }
    match form {
        Form::List(items) | Form::Vector(items) => {
            let mut out = Vec::new();
            mem::reserve_exact(&mut out, items.len())?;
            for f in items {
                out.push(quote_at(f, depth + 1)?);
            }
            if matches!(form, Form::List(_)) {
                Value::list(out)
            } else {
                Value::vector(out)
            }
        }
        Form::Map(_) | Form::Set(_) => quote_coll(form, depth),
        _ => quote_leaf(form),
    }
}

/// A map or set level of `quote`.
#[inline(never)]
fn quote_coll(form: &Form, depth: usize) -> Result<Value> {
    match form {
        Form::Map(pairs) => {
            let mut out: Vec<(Value, Value)> = Vec::new();
            mem::reserve_exact(&mut out, pairs.len())?;
            for (k, v) in pairs {
                let k = quote_at(k, depth + 1)?;
                for (k2, _) in &out {
                    if k.try_equiv(k2)? {
                        return Err(eval::duplicate_key(&k));
                    }
                }
                let v = quote_at(v, depth + 1)?;
                out.push((k, v));
            }
            Value::map(out)
        }
        Form::Set(items) => {
            let mut out: Vec<Value> = Vec::new();
            mem::reserve_exact(&mut out, items.len())?;
            for f in items {
                let v = quote_at(f, depth + 1)?;
                for w in &out {
                    if v.try_equiv(w)? {
                        return Err(eval::duplicate_key(&v));
                    }
                }
                out.push(v);
            }
            Value::set(out)
        }
        _ => quote_leaf(form),
    }
}

/// A scalar, symbol, string or keyword as data (no recursion).
#[inline(never)]
fn quote_leaf(form: &Form) -> Result<Value> {
    Ok(match form {
        Form::Nil => Value::Nil,
        Form::Bool(b) => Value::Bool(*b),
        Form::Int(n) => Value::Int(*n),
        Form::Char(c) => Value::Char(*c),
        Form::BigInt(b) => {
            mem::check(b.bits() as usize / 8 + 32)?;
            Value::BigInt((**b).clone())
        }
        Form::Ratio(n, d) => Value::ratio((**n).clone(), (**d).clone())?,
        Form::Decimal(u, s) => Value::decimal((**u).clone(), *s, false)?,
        Form::Double(b) => Value::Double(f64::from_bits(*b)),
        // A name shares the form's text: no copy, and none for a name in flash (CADR-0238).
        Form::Symbol(s) => Value::symbol_text(s.clone()),
        Form::Keyword(s) => Value::keyword_text(s.clone()),
        Form::Str(s) => {
            mem::check(s.len() + 16)?;
            Value::string(s)
        }
        Form::List(_) | Form::Vector(_) | Form::Map(_) | Form::Set(_) => {
            return Err(Error::Eval("not a leaf form".to_string()));
        }
    })
}

/// Nesting levels of `form` (1 for a leaf), stopping at `MAX_VALUE_DEPTH` + 2.
fn nesting(form: &Form, depth: usize) -> usize {
    if depth > MAX_VALUE_DEPTH {
        return depth;
    }
    match form {
        Form::List(v) | Form::Vector(v) | Form::Set(v) => v
            .iter()
            .map(|f| nesting(f, depth + 1))
            .max()
            .unwrap_or(depth + 1),
        Form::Map(p) => p
            .iter()
            .map(|(k, v)| nesting(k, depth + 1).max(nesting(v, depth + 1)))
            .max()
            .unwrap_or(depth + 1),
        _ => depth + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Env, eval, print, read};
    use alloc::string::String;
    use alloc::vec;

    /// `(test-recur x*)`: J1's `recur`, minimally (no arity check here: the `fn` does it).
    fn test_recur<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
        let mut vals = Vec::new();
        for a in args {
            vals.push(cx.eval(a, locals)?);
        }
        Ok(Tail::Recur(vals))
    }

    pub(super) const TEST_FORMS: &[FormDef] = &[FormDef {
        name: "test-recur",
        f: FormFn::Special(test_recur),
        shadowable: false,
        cost: 1,
    }];

    /// `rep`, except that the symbol `AMP` stands for `&` (the reader learns `&` in T2).
    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        let form = amp(read(src)?);
        Ok(print(&eval(&form, env)?))
    }

    fn amp(f: Form) -> Form {
        match f {
            Form::Symbol(s) if s == "AMP" => Form::Symbol("&".into()),
            Form::List(v) => Form::List(v.into_iter().map(amp).collect()),
            Form::Vector(v) => Form::Vector(v.into_iter().map(amp).collect()),
            other => other,
        }
    }

    /// Runs `f` on a big stack (debug frames are large; §11.3 "Host stacks").
    fn big_stack(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn quote_returns_forms_as_data() {
        let env = Env::new();
        let q = |f: Form| {
            eval(
                &Form::List((vec![Form::Symbol("quote".into()), f]).into()),
                &env,
            )
        };
        assert_eq!(q(Form::Symbol("a/b".into())), Ok(Value::symbol_static("a/b")));
        let list = Form::List((vec![Form::Symbol("+".into()), Form::Int(1), Form::Int(2)]).into());
        let want = Value::list(vec![Value::symbol_static("+"), Value::Int(1), Value::Int(2)]).unwrap();
        assert_eq!(q(list), Ok(want));
        assert_eq!(
            q(Form::Vector(vec![].into())),
            Ok(Value::vector(vec![]).unwrap())
        );
        assert_eq!(q(Form::Nil), Ok(Value::Nil));
        // One argument only.
        assert_eq!(run(&env, "(quote)").unwrap_err().kind(), "eval");
        assert_eq!(run(&env, "(quote 1 2)").unwrap_err().kind(), "eval");
        // Not shadowable, and not a value.
        let x = Form::List(
            (vec![
                Form::List(
                    (vec![
                        Form::Symbol("fn".into()),
                        Form::Vector(vec![Form::Symbol("quote".into())].into()),
                        Form::List(
                            (vec![Form::Symbol("quote".into()), Form::Symbol("x".into())]).into(),
                        ),
                    ])
                    .into(),
                ),
                Form::Int(1),
            ])
            .into(),
        );
        assert_eq!(eval(&x, &env), Ok(Value::symbol_static("x")));
        assert_eq!(run(&env, "quote").unwrap_err().kind(), "eval");
        // Too deep a quoted form is a stack overflow (MAX_VALUE_DEPTH), never a crash.
        let mut deep = Form::Int(1);
        for _ in 0..200 {
            deep = Form::List(vec![deep].into());
        }
        assert_eq!(q(deep), Err(Error::StackOverflow));
    }

    #[test]
    fn equals_is_clojure_equiv() {
        let env = Env::new();
        for (src, want) in [
            ("(= 1 1)", "true"),
            ("(= 1 2)", "false"),
            ("(= 1 1 1)", "true"),
            ("(= 1 1 2)", "false"),
            ("(= 1)", "true"),
            ("(= 1/2 2/4)", "true"),
            ("(= 1 1.0)", "false"),
            ("(= 1.5 1.50)", "true"),
            ("(= [1 2] [1 2])", "true"),
            ("(= [1 [2]] [1 [3]])", "false"),
            ("(= nil false)", "false"),
            ("(= + +)", "true"),
            ("(= 9223372036854775807 (dec 9223372036854775808))", "true"),
        ] {
            assert_eq!(run(&env, src).as_deref(), Ok(want), "{src}");
        }
        assert_eq!(
            run(&env, "(=)").unwrap_err(),
            Error::Eval("Wrong number of args (0) passed to: =".into())
        );
        // Lists and vectors are both sequential.
        let l = Value::list(vec![Value::Int(1)]).unwrap();
        let v = Value::vector(vec![Value::Int(1)]).unwrap();
        env.intern("l", l);
        env.intern("v", v);
        assert_eq!(run(&env, "(= l v)").as_deref(), Ok("true"));
        // Quoted data compares by value.
        let q = |f: Form| Form::List((vec![Form::Symbol("quote".into()), f]).into());
        let form = Form::List(
            (vec![
                Form::Symbol("=".into()),
                q(Form::Symbol("a".into())),
                q(Form::Symbol("a".into())),
            ])
            .into(),
        );
        assert_eq!(eval(&form, &env), Ok(Value::Bool(true)));
    }

    #[test]
    fn defn_docstrings_are_kept() {
        let env = Env::new();
        let src = Form::List(
            (vec![
                Form::Symbol("defn".into()),
                Form::Symbol("f".into()),
                Form::Str("Adds one.".into()),
                Form::Vector(vec![Form::Symbol("x".into())].into()),
                Form::List((vec![Form::Symbol("inc".into()), Form::Symbol("x".into())]).into()),
            ])
            .into(),
        );
        assert_eq!(print(&eval(&src, &env).unwrap()), "#'user/f");
        assert_eq!(run(&env, "(f 1)").as_deref(), Ok("2"));
        // A lone string after the name is not a docstring: there is no parameter vector.
        let bad = Form::List(
            (vec![
                Form::Symbol("defn".into()),
                Form::Symbol("g".into()),
                Form::Str("doc".into()),
            ])
            .into(),
        );
        assert_eq!(eval(&bad, &env).unwrap_err().kind(), "eval");
        // An attribute map is the var's metadata (CADR-0167).
        let meta = Form::List(
            (vec![
                Form::Symbol("defn".into()),
                Form::Symbol("h".into()),
                Form::Map(vec![].into()),
                Form::Vector(vec![].into()),
            ])
            .into(),
        );
        assert_eq!(print(&eval(&meta, &env).unwrap()), "#'user/h");
        assert_eq!(run(&env, "(:doc (meta #'f))").as_deref(), Ok("\"Adds one.\""));
    }

    /// CLJ1-CF1 part 5: `(defn f [] body)` expands to `(def f (fn* [] body))`, one level deeper.
    /// A body that would make the expansion deeper than the reader's limit (256) is refused before
    /// anything is built; one level less still works. A multi-arity body counts the same way.
    #[test]
    fn defn_refuses_an_expansion_deeper_than_the_reader_limit() {
        let nested = |levels: usize| {
            let mut f = Form::Int(1);
            for _ in 0..levels {
                f = Form::Vector(vec![f].into());
            }
            f
        };
        let defn = |body: Form| vec![Form::Symbol("f".into()), Form::Vector(vec![].into()), body];
        big_stack(move || {
            // The expansion nests `body` 2 levels down: 254 + 2 = 256 fits, 255 + 2 does not.
            assert!(expand_defn(&defn(nested(DEFN_MAX_DEPTH - 2))).is_ok());
            assert_eq!(
                expand_defn(&defn(nested(DEFN_MAX_DEPTH - 1))).unwrap_err(),
                Error::StackOverflow
            );
            assert_eq!(
                expand_defn(&defn(nested(1000))).unwrap_err(),
                Error::StackOverflow
            );
            // Multi-arity: `([] body)` is one level more than `[] body`.
            let multi = |levels: usize| {
                vec![
                    Form::Symbol("f".into()),
                    Form::List((vec![Form::Vector(vec![].into()), nested(levels)]).into()),
                ]
            };
            assert!(expand_defn(&multi(DEFN_MAX_DEPTH - 3)).is_ok());
            assert_eq!(
                expand_defn(&multi(DEFN_MAX_DEPTH - 2)).unwrap_err(),
                Error::StackOverflow
            );
            // Through eval: the refusal is the static stack error, and the env survives.
            let env = Env::new();
            let mut src = vec![Form::Symbol("defn".into())];
            src.extend(defn(nested(DEFN_MAX_DEPTH - 1)));
            assert_eq!(
                eval(&Form::List(src.into()), &env),
                Err(Error::StackOverflow)
            );
            assert!(env.var("f").is_none());
            assert_eq!(run(&env, "(defn g [] [[1]])").as_deref(), Ok("#'user/g"));
            assert_eq!(run(&env, "(g)").as_deref(), Ok("[[1]]"));
        });
    }

    #[test]
    /// The contract (§17.3, S-012): `fn`, `fn*` and so `defn` hand their arities to the
    /// multi-arity hook (`forms::fnarity`, CLJ1-T21's bodies), which picks the arity by the
    /// argument count; variadic params bind the rest as a list. (Before T21 the hook was a stub
    /// that refused every multi-arity form; CLJ1-CF1 item 7 rewrote this test for the real hook.
    /// Since CF1 item 6 the reader reads `&`, so the cases below use it directly; `AMP` is still
    /// the same symbol through `amp`.)
    fn multi_arity_goes_through_the_hook_and_variadic_params_bind_a_list() {
        let env = Env::new();
        // The hook picks the arity by count, for `fn` and `defn`.
        assert_eq!(
            run(&env, "[((fn ([] 0) ([x] x)) ) ((fn ([] 0) ([x] x)) 7)]").as_deref(),
            Ok("[0 7]")
        );
        run(&env, "(defn f ([] 1) ([a b] (+ a b)) ([a b & r] r))").unwrap();
        assert_eq!(
            run(&env, "[(f) (f 1 2) (f 1 2 3 4)]").as_deref(),
            Ok("[1 3 (3 4)]")
        );
        assert_eq!(
            run(&env, "(f 1)").unwrap_err(),
            Error::Eval("Wrong number of args (1) passed to: f".into())
        );
        // The hook's own rules (fnarity::parse): one variadic overload, distinct arities.
        assert_eq!(
            run(&env, "(fn ([& a] 1) ([& b] 2))").unwrap_err(),
            Error::Eval("Can't have more than 1 variadic overload".into())
        );
        assert_eq!(
            run(&env, "(fn ([a] 1) ([b] 2))").unwrap_err(),
            Error::Eval("Can't have 2 overloads with same arity".into())
        );
        // One arity, variadic: the rest binds a list (nil when empty).
        assert_eq!(
            run(&env, "((fn [x & xs] xs) 1 2 3)").as_deref(),
            Ok("(2 3)")
        );
        run(&env, "(defn v [a AMP r] r)").unwrap();
        assert_eq!(run(&env, "(v 1)").as_deref(), Ok("nil"));
        assert_eq!(run(&env, "(v 1 2 3)").as_deref(), Ok("(2 3)"));
        assert_eq!(
            run(&env, "(v)").unwrap_err(),
            Error::Eval("Wrong number of args (0) passed to: v".into())
        );
        assert_eq!(run(&env, "((fn [AMP r] r))").as_deref(), Ok("nil"));
        for bad in [
            "(fn [AMP])",
            "(fn [a AMP])",
            "(fn [AMP a b])",
            "(fn [AMP a AMP b])",
            "(fn [1])",
        ] {
            assert_eq!(run(&env, bad).unwrap_err().kind(), "eval", "{bad}");
        }
    }

    #[test]
    fn recur_in_tail_position_runs_in_constant_stack() {
        big_stack(|| {
            let env = Env::new();
            run(
                &env,
                "(defn sum [n acc] (if (zero? n) acc (test-recur (dec n) (+ acc n))))",
            )
            .unwrap();
            assert_eq!(run(&env, "(sum 100000 0)").as_deref(), Ok("5000050000"));
            // Variadic: the rest pattern takes the recur value as given.
            run(
                &env,
                "(defn cnt [n AMP r] (if (zero? n) r (test-recur (dec n) [n])))",
            )
            .unwrap();
            assert_eq!(run(&env, "(cnt 3)").as_deref(), Ok("[1]"));
        });
    }

    #[test]
    fn recur_outside_tail_position_is_an_error() {
        let env = Env::new();
        let not_tail = Error::Eval("Can only recur from tail position".into());
        assert_eq!(run(&env, "(test-recur 1)").unwrap_err(), not_tail);
        assert_eq!(
            run(&env, "((fn [n] (inc (test-recur n))) 1)").unwrap_err(),
            not_tail
        );
        assert_eq!(
            run(&env, "((fn [n] (if (test-recur n) 1 2)) 1)").unwrap_err(),
            not_tail
        );
        assert_eq!(run(&env, "[(test-recur 1)]").unwrap_err(), not_tail);
        assert_eq!(
            run(&env, "((fn [n] (test-recur 1 2)) 1)").unwrap_err(),
            Error::Eval("Mismatched argument count to recur, expected: 1 args, got: 2".into())
        );
        // The env still works.
        assert_eq!(run(&env, "(+ 1 1)").as_deref(), Ok("2"));
    }

    #[test]
    fn def_rejects_other_namespaces() {
        let env = Env::new();
        assert_eq!(
            eval(
                &Form::List(
                    (vec![
                        Form::Symbol("def".into()),
                        Form::Symbol("other/x".into()),
                        Form::Int(1),
                    ])
                    .into()
                ),
                &env
            )
            .unwrap_err(),
            Error::Eval("Can't create defs outside of current ns".into())
        );
        let ok = eval(
            &Form::List(
                (vec![
                    Form::Symbol("def".into()),
                    Form::Symbol("user/x".into()),
                    Form::Int(1),
                ])
                .into(),
            ),
            &env,
        );
        assert_eq!(print(&ok.unwrap()), "#'user/x");
    }

    #[test]
    fn registry_form_names_are_unique() {
        let all: Vec<&str> = TABLES
            .iter()
            .flat_map(|t| t.iter())
            .map(|d| d.name)
            .collect();
        for (i, a) in all.iter().enumerate() {
            assert!(!all[..i].contains(a), "special form `{a}` is defined twice");
        }
    }

    /// The prefilter never hides a row, and turns most other names away before the scan.
    #[test]
    fn find_prefilter_keeps_every_row_and_rejects_most_names() {
        for t in TABLES {
            for d in t.iter() {
                assert!(FORM_SHAPES.may_hold(d.name), "{}", d.name);
                assert_eq!(find(d.name).map(|f| f.name), Some(d.name));
            }
        }
        let names = ["update", "assoc", "g/frame", "move-ball", "inc", "first", "conj", "tick",
            "draw", "keys-in", "new-game", "plisp.rand/int", "reduce", "count", "get"];
        let kept = names.iter().filter(|n| FORM_SHAPES.may_hold(n)).count();
        assert!(kept <= names.len() / 2, "{kept} of {} kept", names.len());
    }

    #[test]
    fn registry_core_rows_and_shadowing() {
        for (name, shadowable) in [
            ("def", false),
            ("if", false),
            ("fn*", false),
            ("quote", false),
            ("fn", true),
            ("defn", true),
        ] {
            let d = find(name).unwrap_or_else(|| panic!("{name} missing"));
            assert_eq!(d.shadowable, shadowable, "{name}");
        }
        assert!(find("nope").is_none());
    }

    /// CLJ1-NS2: `find` reads `clojure.core/x` as the row `x`, except `quote` and `recur`.
    #[test]
    fn qualified_form_names_find_the_row() {
        for name in [
            "when", "fn", "fn*", "lazy-seq", "for", "->>", "if", "def", "do", "let", "loop", "ns",
        ] {
            let q = alloc::format!("clojure.core/{name}");
            assert_eq!(form_name(&q), name);
            assert_eq!(find(&q).map(|d| d.name), Some(name), "{q}");
        }
        for name in [
            "clojure.core/quote",
            "clojure.core/recur",
            "other/when",
            "c/fn",
            "when",
        ] {
            assert_eq!(form_name(name), name);
        }
        assert!(find("clojure.core/quote").is_none());
        assert!(find("clojure.core/recur").is_none());
        assert!(find("other/when").is_none());
    }

    /// CLJ1-FRM2: bb refuses `clojure.core/quote` and `clojure.core/recur`, one test per name of
    /// `UNQUALIFIED_ONLY`; the bare name stays a row, the qualified one is an ordinary head.
    #[test]
    fn excluded_names_stay_unqualified_rows() {
        assert_eq!(UNQUALIFIED_ONLY, &["quote", "recur"]);
        for bare in UNQUALIFIED_ONLY {
            let q = alloc::format!("clojure.core/{bare}");
            assert_eq!(form_name(&q), q, "{q}");
            assert!(find(&q).is_none(), "{q}");
            assert_eq!(form_name(bare), *bare);
        }
        assert!(find("quote").is_some());
        assert!(find("clojure.core/quote").is_none());
        assert!(find("clojure.core/recur").is_none());
        // bb accepts these four, so they are rows (the JVM refuses them: DIVERGENCES row 102).
        for kept in ["if", "def", "do", "fn*"] {
            let q = alloc::format!("clojure.core/{kept}");
            assert_eq!(find(&q).map(|d| d.name), Some(kept), "{q}");
        }
        // A name that no row has stays as written.
        for none in [
            "clojure.core/let*",
            "clojure.core/throw",
            "clojure.core/",
            "clojure.core/x",
        ] {
            assert!(find(none).is_none(), "{none}");
        }
    }
}
