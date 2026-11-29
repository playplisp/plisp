//! The multi-arity hook (CONTRACTS §17.3, S-012). `fn`, `fn*` and so `defn` build their arities
//! only through `parse`, and a call picks its arity only through `select`. Stub by T0c; lane J1,
//! task CLJ1-T21, adds several arities, with Clojure's rules: at most one variadic arity, no two
//! fixed arities with the same count, and no fixed arity with more parameters than the variadic
//! one's `required` (eval errors when the `fn` is made). A call takes the fixed arity of its
//! count, else the variadic one; a `recur` goes back to the arity that is running (`eval.rs`).
//!
//! `parse` also runs **locals clearing** over every arity body (CLJ1-CF3, CADR-0065; the section
//! at the end of this file).
use super::iter;
use crate::destructure;
use crate::eval::is_local;
use crate::value::{Arity, Closure, Locals, Name, Slice};
use crate::{Error, Form, Result, mem};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

/// `(fn name? [params*] body*)` or `(fn name? ([params*] body*)+)`, without the head symbol.
/// The caller has checked `mem` for a copy of `args` (§18.5). `captured` is the scope the closure
/// will capture: its names shadow `shadowable` forms in the body, which the locals-clearing
/// analysis must know.
pub fn parse(args: &[Form], captured: &Locals) -> Result<(Option<Name>, Vec<Arity>)> {
    let (self_name, rest) = match args.split_first() {
        Some((Form::Symbol(n), rest)) => (Some(n.as_str()), rest),
        _ => (None, args),
    };
    let name = self_name.map(Name::from);
    match rest.split_first() {
        Some((Form::Vector(ps), body)) => {
            let mut arities = Vec::new();
            mem::reserve_exact(&mut arities, 1)?;
            arities.push(arity(self_name, ps, body, captured)?);
            Ok((name, arities))
        }
        Some((Form::List(_), _)) => {
            let mut arities = Vec::new();
            mem::reserve_exact(&mut arities, rest.len())?;
            for f in rest {
                let Form::List(items) = f else {
                    return err("Invalid signature: each arity of a multi-arity fn must be a list");
                };
                let Some((Form::Vector(ps), body)) = items.split_first() else {
                    return err("Parameter declaration missing: an arity must start with a vector");
                };
                arities.push(arity(self_name, ps, body, captured)?);
            }
            check(&arities)?;
            Ok((name, arities))
        }
        _ => err("fn requires a parameter vector"),
    }
}

/// One arity from its parameter vector and body (both copied; the body with its locals-clearing
/// forms, `clear_body`).
fn arity<'f>(
    name: Option<&'f str>,
    ps: &'f [Form],
    body: &'f [Form],
    captured: &Locals,
) -> Result<Arity> {
    let (required, variadic) = destructure::param_arity(ps)?;
    Ok(Arity {
        params: copy(ps)?,
        required,
        variadic,
        body: clear_body(name, ps, body, captured)?,
        proto: Default::default(),
    })
}

/// Clojure's overload rules for a multi-arity `fn` (`Compiler.FnExpr`).
fn check(arities: &[Arity]) -> Result<()> {
    let mut variadic: Option<usize> = None;
    for a in arities.iter().filter(|a| a.variadic) {
        if variadic.is_some() {
            return err("Can't have more than 1 variadic overload");
        }
        variadic = Some(a.required);
    }
    let fixed = || arities.iter().filter(|a| !a.variadic);
    for (i, a) in fixed().enumerate() {
        if fixed().skip(i + 1).any(|b| b.required == a.required) {
            return err("Can't have 2 overloads with same arity");
        }
        if variadic.is_some_and(|v| a.required > v) {
            return err("Can't have fixed arity function with more params than variadic function");
        }
    }
    Ok(())
}

/// A shared copy of `forms`. The slice is reserved through `mem` first (a refusal is
/// `OutOfMemory`, never an abort), then moved into the `Gc`: for a moment the top-level slice
/// exists twice, which the caller's `mem` check covers.
pub fn copy(forms: &[Form]) -> Result<Slice<Form>> {
    // Code from an image is shared where it lies (runtime roadmap 4.1): no copy at all.
    if let Some(s) = crate::image::share(forms) {
        return Ok(s);
    }
    let mut v = mem::with_capacity(forms.len())?;
    v.extend_from_slice(forms);
    Ok(v.into())
}

/// The arity for a call with `n` arguments, or the `Wrong number of args (n) passed to: <label>`
/// eval error. The fixed arity of count `n` wins; else the variadic one, if `n` reaches its
/// `required`.
pub fn select(c: &Closure, n: usize) -> Result<&Arity> {
    let fixed = c.arities.iter().find(|a| !a.variadic && a.required == n);
    let found = fixed.or_else(|| c.arities.iter().find(|a| a.variadic && n >= a.required));
    found.ok_or_else(|| {
        Error::Eval(format!(
            "Wrong number of args ({n}) passed to: {}",
            c.label.as_deref().unwrap_or("fn")
        ))
    })
}

// ---- Locals clearing (CLJ1-CF3, CADR-0065) ----------------------------------------------------
//
// A call frame keeps its locals alive until the frame ends. Without more, a function that walks a
// seq it was given holds the seq's head while it walks: `(defn r [xs] (reduce + xs))` then
// `(r (range 100000))` ran out of memory (DIVERGENCES row 60). Clojure's compiler clears a local
// after its last use; this is the same rule for p'lisp's evaluator.
//
// **The mechanism.** When a `fn` is made, `clear_body` analyses each arity body (a backward
// liveness pass over the forms) and copies it with every *last use* of a clearable local written
// as `( clear name)` instead of `name`. That internal form (`forms/bind.rs`, its name starts with a
// space so the reader cannot produce it) evaluates to the local's value and takes the value out of
// its frame (`value::clear_local`), so nothing but the callee holds it from then on. A top-level
// `let` (no `fn` around it) runs the same analysis on itself (`clear_top_let`).
//
// **What is clearable.** A plain-symbol binding of a `fn` parameter (the rest parameter too), of
// `let` and of `loop`; and of `if-let` / `when-let` when no other binding of that name is in scope.
//
// **What is never cleared** (each is a limit, recorded in CADR-0065):
// - a local that a closure-making form names anywhere in the body: `fn`, `fn*`, `defn`,
//   `lazy-seq`, `for` (its first collection excepted: it is evaluated at once), and any registry
//   row this analysis does not know (a later unit's form is opaque until it is added here). The
//   closure may read it later, any number of times;
// - a local from outside a loop, used inside the loop: a `loop` body, a `doseq` and a `dotimes`
//   run many times. A `loop` *init* runs once and can clear (`(loop [s xs] …)` clears `xs`);
// - a local used inside a threading form (`->`, `->>`, `cond->`, `some->`, `some->>`): the
//   threaded order is not the source order;
// - a local named by a destructuring pattern, a `doseq` or a `dotimes` binding;
// - a `fn`'s self-name, and the closure's captured locals (only the call's own frames clear);
// - the forms nested deeper than `MAX_CLEAR_DEPTH` below the body (they count as uses only).
//
// **Why it is safe.** A use is marked only when no later evaluation in the same frame can read
// the binding: the pass walks the forms in reverse evaluation order with the set of locals that
// are still needed ("live"). `if` branches are exclusive. A `shadowable` form (`when`, `cond`,
// `case`, `and`, `or`, `if-let`, `when-let`, `doseq`, `dotimes`, `for`) is modelled as its
// sub-forms evaluated at most once each in source order, which is also what a call is: so the
// marks stay right if a var of the same name turns the form into a call at run time. Every
// symbol of a form the pass does not understand counts as a use; if the form could make a
// closure, its locals are never cleared.

/// The internal form `( clear name)` (`forms/bind.rs`).
pub const CLEAR: &str = " clear";

/// The deepest nesting below a body at which a use can be cleared. Deeper forms count as uses
/// only, walked with a heap stack, so the analysis and the copy recurse at most this deep. 16
/// levels is far deeper than app code nests a local's last use.
///
/// Stack (thumbv8m release, measured by CLJ1-CF3, 2026-11-20). The analysis recursion is at most
/// 504 B a nesting level (`Clear::expr` 72 + `list` 112 + `form` 128 + `let_loop` 136 + `seq`
/// 56), so about 8 KB at 16 levels, plus a leaf `opaque` (136) and `resolve` (80). The copy is
/// `rewrite` 92 + `rewrite_all` 152 = 244 B a level, about 3.9 KB, then a plain `Form` clone below
/// (about 35 B a level, the ~9 KB that `copy` took for a 256-deep body before CF3), so about
/// 12.3 KB at the worst. The two run one after the other, on top of `make_fn` 168 + `parse` 168
/// + `arity` 88 + `clear_body` 200 B: a leaf of the `fn` form, never on the recursion path, and
/// inside the ~32 KB that `eval::MAX_EVAL_DEPTH` leaves for leaf frames.
pub const MAX_CLEAR_DEPTH: usize = 16;

/// Bytes `mem::check` reserves for each `( clear name)` the copy builds (a 2-slot list, the head
/// name and the symbol's copy).
const MARK_BYTES: usize = 2 * core::mem::size_of::<Form>() + 96;

/// Rows that never make a closure and whose sub-forms evaluate at most once (or in a loop that
/// the pass models). Any other registry row inside an opaque form makes its locals unclearable.
/// CLJ1-FRM1 added `if-not`, `declare`, `cond->`, `some->` and `some->>`, each with its model in
/// `Clear::form` (`defn-` makes a closure and stays out).
const NO_CAPTURE: &[&str] = &[
    "def", "if", "quote", "do", "let", "loop", "recur", "when", "when-not", "cond", "case", "and",
    "or", "if-let", "when-let", "->", "->>", "doseq", "dotimes", CLEAR, "if-not", "declare",
    "cond->", "some->", "some->>", "try", "with-out-str",
];

/// What a name in the analysed scope is bound to.
#[derive(Clone, Copy)]
enum Bind {
    /// A clearable binding (`fn` parameter, `let`, `loop`): its id.
    Cand(u32),
    /// An `if-let` / `when-let` binding: cleared only when no other binding of the name is in
    /// scope (so a var that turns the form into a call cannot make a mark clear an outer local).
    Weak(u32),
    /// Bound by a destructuring pattern, `doseq` or `dotimes`: never cleared, and a use also
    /// counts as a use of any outer binding of the name (it may not bind it).
    Pass,
    /// The self-name: never cleared; hides the outer bindings.
    Hard,
}

/// A set of binding ids, as a bitset. Ids count up from 1, one per binding the pass meets, so
/// under `MAX_CLEAR_NODES` there are at most about 2048 of them: id 2048 is in word 64, so at
/// most 65 words (260 B; bit 0 of word 0 is never used), and
/// only as many words as the highest id needs. A test or an insert is O(1); a copy or a join
/// (each `if`) is O(words), not O(|set|²) as the sorted-`Vec` set before it was (the B4 merge
/// review's MINOR 1, CLJ1-FRM1).
#[derive(Default)]
struct Ids(Vec<u32>);

impl Ids {
    fn contains(&self, id: u32) -> bool {
        self.0
            .get((id / 32) as usize)
            .is_some_and(|w| w & (1 << (id % 32)) != 0)
    }

    /// At least `words` words (new ones zero).
    fn grow(&mut self, words: usize) -> Result<()> {
        let have = self.0.len();
        if words > have {
            mem::reserve_exact(&mut self.0, words - have)?;
            self.0.resize(words, 0);
        }
        Ok(())
    }

    fn add(&mut self, id: u32) -> Result<()> {
        let i = (id / 32) as usize;
        self.grow(i + 1)?;
        self.0[i] |= 1 << (id % 32);
        Ok(())
    }

    fn union(&mut self, other: &Ids) -> Result<()> {
        self.grow(other.0.len())?;
        for (w, o) in self.0.iter_mut().zip(&other.0) {
            *w |= *o;
        }
        Ok(())
    }

    fn try_clone(&self) -> Result<Ids> {
        let mut v = mem::with_capacity(self.0.len())?;
        v.extend_from_slice(&self.0);
        Ok(Ids(v))
    }
}

/// The ids the pass still needs.
type Live = Ids;

fn add(live: &mut Ids, id: u32) -> Result<()> {
    live.add(id)
}

fn union(live: &mut Ids, other: &Ids) -> Result<()> {
    live.union(other)
}

fn clone_live(live: &Ids) -> Result<Ids> {
    live.try_clone()
}

/// The bindings a use of `s` reads, innermost first: `visit(id, markable)` for each clearable one.
fn resolve(
    scope: &[(&str, Bind)],
    captured: &Locals,
    s: &str,
    visit: &mut dyn FnMut(u32, bool) -> Result<()>,
) -> Result<()> {
    let mut markable = true;
    for (i, (n, b)) in scope.iter().enumerate().rev() {
        if *n != s {
            continue;
        }
        match *b {
            Bind::Hard => return Ok(()),
            Bind::Cand(id) => return visit(id, markable),
            Bind::Weak(id) => {
                let alone = !scope[..i].iter().any(|(m, _)| *m == s) && !is_local(s, captured);
                visit(id, markable && alone)?;
                if alone {
                    return Ok(());
                }
                markable = false;
            }
            Bind::Pass => markable = false,
        }
    }
    Ok(())
}

/// True for a head symbol whose row may make a closure (or is unknown to this pass). The row's
/// own name is compared, never the text: `clojure.core/fn` is `fn` (CLJ1-NS2, `forms::find`).
fn captures(h: &str) -> bool {
    super::find(h).is_some_and(|d| !NO_CAPTURE.contains(&d.name))
}

/// How the pass reads a list headed by a symbol.
enum Head {
    Call,
    /// A `shadowable` row that only a `Pass` or `Weak` binding of the same name may shadow: it
    /// may be a call or the form at run time.
    Unsure,
    Form(&'static str),
}

/// The pass over one body (see the section comment).
struct Clear<'f, 'l> {
    scope: Vec<(&'f str, Bind)>,
    /// The closure's captured scope (its names shadow forms; its locals are never cleared).
    captured: &'l Locals,
    next: u32,
    /// Ids a closure may read later: never cleared.
    pins: Ids,
    /// (address of a symbol form, id): a last use of that binding.
    marks: Vec<(usize, u32)>,
}

impl<'f, 'l> Clear<'f, 'l> {
    fn new(captured: &'l Locals) -> Self {
        Clear {
            scope: Vec::new(),
            captured,
            next: 0,
            pins: Ids::default(),
            marks: Vec::new(),
        }
    }

    fn push(&mut self, name: &'f str, b: Bind) -> Result<()> {
        mem::reserve(&mut self.scope, 1)?;
        self.scope.push((name, b));
        Ok(())
    }

    fn fresh(&mut self) -> u32 {
        self.next += 1;
        self.next
    }

    /// Bind a pattern: a plain symbol as `kind` (a fresh id), anything else as `Pass` names.
    fn bind(&mut self, pat: &'f Form, weak: bool) -> Result<()> {
        match pat {
            Form::Symbol(s) if s != "&" && !s.contains('/') => {
                let id = self.fresh();
                self.push(s, if weak { Bind::Weak(id) } else { Bind::Cand(id) })
            }
            _ => self.bind_pass(pat),
        }
    }

    /// Every name `pat` may bind, as a `Pass` name: each symbol (but `&`), and for a qualified
    /// symbol or any keyword also the part after the `/`. Clojure's map patterns bind
    /// `{:keys [a/b]}` and `{:keys [:b]}` as `b`, and `:ns/keys` likewise; a destructuring row
    /// (CLJ1-T6) may bind such a name, so it must count as possibly bound here. Extra names
    /// (`:keys` itself gives `keys`, `:or` gives `or`) only block marks, which is safe: a `Pass`
    /// name is never cleared and a use of it also counts as a use of the outer binding.
    fn bind_pass(&mut self, pat: &'f Form) -> Result<()> {
        let mut names: Vec<&'f str> = Vec::new();
        iter::walk(&[pat], |g| {
            let (whole, bare) = match g {
                Form::Symbol(s) if s != "&" => (Some(s.as_str()), crate::value::split_ns(s).1),
                Form::Keyword(k) => (None, crate::value::split_ns(k).1),
                _ => return Ok(()),
            };
            mem::reserve(&mut names, 2)?;
            names.extend(whole);
            if whole != Some(bare) {
                names.push(bare);
            }
            Ok(())
        })?;
        for n in names {
            self.push(n, Bind::Pass)?;
        }
        Ok(())
    }

    /// The row through `forms::find` (so `clojure.core/when` is `when`, CLJ1-NS2) and its own
    /// name for `form`; the shadowing tests below use the text as written, as `eval::shadowed`
    /// does (a local `when` does not hide `clojure.core/when`).
    fn head(&self, h: &str) -> Head {
        let Some(def) = super::find(h) else {
            return Head::Call;
        };
        if !def.shadowable {
            return Head::Form(def.name);
        }
        let sure = self
            .scope
            .iter()
            .any(|(n, b)| *n == h && matches!(b, Bind::Cand(_) | Bind::Hard));
        if sure || is_local(h, self.captured) {
            return Head::Call;
        }
        if self.scope.iter().any(|(n, _)| *n == h) {
            return Head::Unsure;
        }
        Head::Form(def.name)
    }

    /// The clearable ids `forms` name (every symbol, inner bindings ignored), below id `below`.
    fn uses_in(&self, forms: &[&'f Form], below: u32, out: &mut Ids) -> Result<()> {
        let (scope, captured) = (&self.scope, self.captured);
        iter::walk(forms, |g| match g {
            Form::Symbol(s) => resolve(scope, captured, s, &mut |id, _| {
                if id < below { add(out, id) } else { Ok(()) }
            }),
            _ => Ok(()),
        })?;
        Ok(())
    }

    /// Forms the pass does not take apart: every symbol in them is a use (never a mark). With
    /// `pin`, or if the name of a closure-making row appears *anywhere* in them, their locals
    /// are never cleared. Anywhere, not only at a list head: a macro can move a symbol into head
    /// position (`(->> xs lazy-seq)` expands to `(lazy-seq xs)`, the B4 merge review's MAJOR 1).
    /// The name in quoted data or as a plain value only pins more than needed, which is safe.
    fn opaque(&mut self, forms: &'f [Form], live: &mut Live, pin: bool) -> Result<()> {
        let mut roots: Vec<&'f Form> = mem::with_capacity(forms.len())?;
        roots.extend(forms.iter());
        let mut ids = Ids::default();
        let mut capture = pin;
        let (scope, captured) = (&self.scope, self.captured);
        iter::walk(&roots, |g| match g {
            Form::Symbol(s) => {
                capture |= captures(s);
                resolve(scope, captured, s, &mut |id, _| add(&mut ids, id))
            }
            _ => Ok(()),
        })?;
        if capture {
            union(&mut self.pins, &ids)?;
        }
        union(live, &ids)
    }

    fn opaque1(&mut self, f: &'f Form, live: &mut Live, pin: bool) -> Result<()> {
        self.opaque(core::slice::from_ref(f), live, pin)
    }

    /// `forms` evaluated in order, each once (at most): processed last to first.
    fn seq(&mut self, forms: &'f [Form], live: &mut Live, d: usize) -> Result<()> {
        for f in forms.iter().rev() {
            self.expr(f, live, d)?;
        }
        Ok(())
    }

    /// One form at nesting `d`: on entry `live` is what is needed after it, on return before it.
    fn expr(&mut self, f: &'f Form, live: &mut Live, d: usize) -> Result<()> {
        if d > MAX_CLEAR_DEPTH {
            return self.opaque1(f, live, false);
        }
        match f {
            Form::Symbol(s) => {
                let marks = &mut self.marks;
                resolve(&self.scope, self.captured, s, &mut |id, markable| {
                    if live.contains(id) {
                        return Ok(());
                    }
                    if markable {
                        mem::reserve(marks, 1)?;
                        marks.push((f as *const Form as usize, id));
                    }
                    add(live, id)
                })
            }
            Form::Vector(items) | Form::Set(items) => self.seq(items, live, d + 1),
            Form::Map(pairs) => {
                for (k, v) in pairs.iter().rev() {
                    self.expr(v, live, d + 1)?;
                    self.expr(k, live, d + 1)?;
                }
                Ok(())
            }
            Form::List(items) => self.list(f, items, live, d),
            _ => Ok(()),
        }
    }

    #[inline(never)]
    fn list(&mut self, f: &'f Form, items: &'f [Form], live: &mut Live, d: usize) -> Result<()> {
        let Some((head, args)) = items.split_first() else {
            return Ok(());
        };
        if let Form::Symbol(h) = head {
            match self.head(h) {
                Head::Call => {}
                Head::Unsure => return self.opaque1(f, live, true),
                Head::Form(name) => return self.form(name, f, args, live, d),
            }
        }
        // A call: the head, then the arguments in order.
        self.seq(args, live, d + 1)?;
        self.expr(head, live, d + 1)
    }

    /// A registry row (`name`) with argument forms `args`; `f` is the whole form, at nesting `d`.
    #[inline(never)]
    fn form(
        &mut self,
        name: &str,
        f: &'f Form,
        args: &'f [Form],
        live: &mut Live,
        d: usize,
    ) -> Result<()> {
        match name {
            "quote" => Ok(()),
            "if" => match args {
                [t, a, rest @ ..] if rest.len() <= 1 => {
                    let mut other = clone_live(live)?;
                    self.expr(a, live, d + 1)?;
                    if let Some(b) = rest.first() {
                        self.expr(b, &mut other, d + 1)?;
                    }
                    union(live, &other)?;
                    self.expr(t, live, d + 1)
                }
                _ => self.opaque1(f, live, true),
            },
            // `if-not` (CLJ1-FRM1) is `shadowable`: a var may turn it into a call, which
            // evaluates every sub-form, so its branches are not modelled as exclusive.
            "do" | "recur" | "when" | "when-not" | "cond" | "and" | "or" | "if-not" => {
                self.seq(args, live, d + 1)
            }
            "def" => match args {
                [Form::Symbol(_), e] => self.expr(e, live, d + 1),
                _ => self.opaque1(f, live, true),
            },
            "with-out-str" => self.seq(args, live, d + 1),
            "try" => self.try_form(args, live, d),
            "let" | "loop" => self.let_loop(f, args, live, d, name == "loop"),
            "case" => {
                let Some((e, clauses)) = args.split_first() else {
                    return Ok(());
                };
                let n = clauses.len();
                for (i, c) in clauses.iter().enumerate().rev() {
                    if i % 2 == 0 && i + 1 < n {
                        // A test constant: not evaluated (but it would be, as a call).
                        self.opaque1(c, live, false)?;
                    } else {
                        self.expr(c, live, d + 1)?;
                    }
                }
                self.expr(e, live, d + 1)
            }
            "if-let" | "when-let" => self.if_let(f, name == "if-let", args, live, d),
            "doseq" | "dotimes" => self.repeat(f, name == "doseq", args, live, d),
            "for" => match args {
                [Form::Vector(b), body] if b.len() >= 2 => {
                    // What the step closure captures is never cleared (`iter::for_free_symbols`).
                    let mut ids = Ids::default();
                    let (scope, captured) = (&self.scope, self.captured);
                    iter::for_free_symbols(b, body, &mut |s| {
                        resolve(scope, captured, s, &mut |id, _| add(&mut ids, id))
                    })?;
                    union(&mut self.pins, &ids)?;
                    // The rest of the form is a use (and is evaluated, as a call). The step
                    // closure binds the first pattern per item, after the first collection, so a
                    // pattern's forms count after it; a plain symbol evaluates nothing as the
                    // form and, as a call, is read before the first collection (as `if_let`).
                    self.opaque1(body, live, false)?;
                    self.opaque(&b[2..], live, false)?;
                    if matches!(b[0], Form::Symbol(_)) {
                        // The first collection is evaluated now, once.
                        self.expr(&b[1], live, d + 2)?;
                        self.opaque1(&b[0], live, false)
                    } else {
                        self.opaque1(&b[0], live, false)?;
                        self.expr(&b[1], live, d + 2)
                    }
                }
                _ => self.opaque1(f, live, true),
            },
            // Opaque without a pin: each makes no closure and evaluates its sub-forms now, at most
            // once each; a closure-making name anywhere in them still pins (`opaque`). `declare`
            // evaluates nothing, but as a call (a var named `declare`) it would.
            CLEAR | "->" | "->>" | "declare" => self.opaque1(f, live, false),
            // CLJ1-FRM1 (`forms/more.rs`): the value form is evaluated first, once, as itself,
            // and its value is handed to the steps in a hidden local, never as the form: so the
            // value form is an expression (it can clear), and the rest is opaque without a pin.
            // A closure a step makes reads the hidden local, or a local the rest names (pinned
            // by `opaque`). As a call (a var of the same name) the order is the same: the value
            // form first, then the rest, each once.
            "cond->" | "some->" | "some->>" => match args.split_first() {
                Some((x, rest)) => {
                    self.opaque(rest, live, false)?;
                    self.expr(x, live, d + 1)
                }
                None => Ok(()),
            },
            // `fn`, `fn*`, `defn`, `defn-`, `lazy-seq`, the `for` step row, and any row added
            // later.
            _ => self.opaque1(f, live, true),
        }
    }

    /// `(let [p e …] body*)` / `(loop [p e …] body*)`: each init in the scope of the bindings
    /// before it, then the body. A `loop` body runs many times: what it reads from outside stays
    /// live in all of it.
    #[inline(never)]
    fn let_loop(
        &mut self,
        f: &'f Form,
        args: &'f [Form],
        live: &mut Live,
        d: usize,
        is_loop: bool,
    ) -> Result<()> {
        let Some((Form::Vector(b), body)) = args.split_first() else {
            return self.opaque1(f, live, true);
        };
        if b.len() % 2 != 0 {
            return self.opaque1(f, live, true);
        }
        let first = self.next + 1;
        let base = self.scope.len();
        let mut lens: Vec<usize> = mem::with_capacity(b.len() / 2)?;
        for pair in b.chunks_exact(2) {
            lens.push(self.scope.len());
            self.bind(&pair[0], false)?;
        }
        // A `loop` with a pattern binds in `let` order on entry, then again as a `recur` target
        // does (`bind.rs` `loop_entry`, `rebind`): every plain-symbol local first, then each
        // pattern in order. The body sees that second scope, and the patterns' forms run again
        // before every pass of the body.
        let patterns = is_loop && b.chunks_exact(2).any(|p| !matches!(p[0], Form::Symbol(_)));
        let mut let_order: Vec<(&'f str, Bind)> = Vec::new();
        if patterns {
            let_order = mem::with_capacity(self.scope.len() - base)?;
            let_order.extend_from_slice(&self.scope[base..]);
            self.scope.truncate(base);
            for &(n, k) in &let_order {
                if !matches!(k, Bind::Pass) {
                    self.push(n, k)?;
                }
            }
            for &(n, k) in &let_order {
                if matches!(k, Bind::Pass) {
                    self.push(n, k)?;
                }
            }
        }
        if is_loop {
            // The repeated part: the body, and the patterns (`rebind` evaluates them each pass).
            let mut roots: Vec<&'f Form> = mem::with_capacity(body.len() + b.len() / 2)?;
            roots.extend(body.iter());
            roots.extend(
                b.chunks_exact(2)
                    .map(|p| &p[0])
                    .filter(|p| !matches!(p, Form::Symbol(_))),
            );
            let mut outer = Ids::default();
            self.uses_in(&roots, first, &mut outer)?;
            union(live, &outer)?;
        }
        self.seq(body, live, d + 1)?;
        if patterns {
            // The patterns' forms before the body (backward: after it), last pattern first.
            for pair in b.chunks_exact(2).rev() {
                if !matches!(pair[0], Form::Symbol(_)) {
                    self.opaque1(&pair[0], live, false)?;
                }
            }
            self.scope.truncate(base);
            for &(n, k) in &let_order {
                self.push(n, k)?;
            }
        }
        // The entry, in `let` order: each init, then its pattern's forms; backward, the reverse.
        for (pair, len) in b.chunks_exact(2).zip(lens).rev() {
            self.scope.truncate(len);
            if !matches!(pair[0], Form::Symbol(_)) {
                self.opaque1(&pair[0], live, false)?;
            }
            self.expr(&pair[1], live, d + 2)?;
        }
        Ok(())
    }

    /// `(try body* (catch C e body*)* (finally body*))`. The body can stop at any point, so what a
    /// clause reads is live in all of it. A `catch` that fails goes on to the `finally`.
    #[inline(never)]
    fn try_form(&mut self, args: &'f [Form], live: &mut Live, d: usize) -> Result<()> {
        let clause = |f: &'f Form| match f {
            Form::List(v) => match &v[..] {
                [Form::Symbol(h), rest @ ..] if h == "catch" => Some((true, rest)),
                [Form::Symbol(h), rest @ ..] if h == "finally" => Some((false, rest)),
                _ => None,
            },
            _ => None,
        };
        let n = args.iter().position(|f| clause(f).is_some()).unwrap_or(args.len());
        let (body, clauses) = args.split_at(n);
        for c in clauses.iter().rev() {
            match clause(c) {
                Some((true, [_, name, forms @ ..])) => {
                    let mut own = clone_live(live)?;
                    let base = self.scope.len();
                    self.bind_pass(name)?;
                    self.seq(forms, &mut own, d + 2)?;
                    self.scope.truncate(base);
                    union(live, &own)?;
                }
                Some((false, forms)) => self.seq(forms, live, d + 2)?,
                _ => self.opaque1(c, live, true)?,
            }
        }
        self.seq(body, live, d + 1)
    }

    /// `(if-let [p test] then else?)` / `(when-let [p test] body*)`, in source order.
    #[inline(never)]
    fn if_let(
        &mut self,
        f: &'f Form,
        is_if: bool,
        args: &'f [Form],
        live: &mut Live,
        d: usize,
    ) -> Result<()> {
        let Some((Form::Vector(b), rest)) = args.split_first() else {
            return self.opaque1(f, live, true);
        };
        let [pat, test] = &b[..] else {
            return self.opaque1(f, live, true);
        };
        if is_if && !(1..=2).contains(&rest.len()) {
            return self.opaque1(f, live, true);
        }
        let (then, other) = if is_if {
            rest.split_at(1)
        } else {
            (rest, &rest[rest.len()..])
        };
        // Run time: the test, then the pattern binds (its key expressions and `:or` defaults are
        // evaluated now, in the scope outside the form), then a branch. Backward: the branches,
        // the pattern's forms, then the test, so a local that the test and the pattern both read
        // is never cleared at the test (the B7 review's BLOCKER B1). As a call (a var of the same
        // name) the binding vector is evaluated pattern first, then test: a pattern's forms
        // counted after the test cover that order too (an opaque use never marks). A plain-symbol
        // pattern evaluates nothing as the form, and as a call it is read before the test, so it
        // counts there (the test may clear an outer local of the same name).
        let base = self.scope.len();
        self.seq(other, live, d + 1)?;
        self.bind(pat, true)?;
        self.seq(then, live, d + 1)?;
        self.scope.truncate(base);
        if matches!(pat, Form::Symbol(_)) {
            self.expr(test, live, d + 2)?;
            self.opaque1(pat, live, false)
        } else {
            self.opaque1(pat, live, false)?;
            self.expr(test, live, d + 2)
        }
    }

    /// `(doseq [p coll …] body*)` / `(dotimes [p n] body*)`: the first collection (count) once,
    /// the rest many times, its outer locals live throughout.
    #[inline(never)]
    fn repeat(
        &mut self,
        f: &'f Form,
        is_doseq: bool,
        args: &'f [Form],
        live: &mut Live,
        d: usize,
    ) -> Result<()> {
        let Some((Form::Vector(b), body)) = args.split_first() else {
            return self.opaque1(f, live, true);
        };
        if b.len() % 2 != 0 || (!is_doseq && b.len() != 2) {
            return self.opaque1(f, live, true);
        }
        if b.is_empty() {
            return self.seq(body, live, d + 1);
        }
        // The repeated part: every binding but the first collection, and the body.
        let mut roots: Vec<&'f Form> = mem::with_capacity(b.len() + body.len())?;
        roots.push(&b[0]);
        roots.extend(b[2..].iter());
        roots.extend(body.iter());
        let mut outer = Ids::default();
        self.uses_in(&roots, u32::MAX, &mut outer)?;
        drop(roots);
        union(live, &outer)?;
        let base = self.scope.len();
        for pair in b.chunks_exact(2) {
            match (&pair[0], &pair[1]) {
                (Form::Keyword(k), Form::Vector(v)) if k == "let" => {
                    for bp in v.chunks(2) {
                        self.bind_pass(&bp[0])?;
                    }
                }
                (Form::Keyword(_), _) => {}
                (pat, _) => self.bind_pass(pat)?,
            }
        }
        self.seq(body, live, d + 1)?;
        self.scope.truncate(base);
        // Run time: the first collection once, then per item the first pattern, the rest of the
        // binding vector and the body. Backward, the reverse; the pattern and the rest are already
        // live through all of it (`outer`), so this only keeps the model in order.
        self.opaque(&b[2..], live, false)?;
        self.opaque1(&b[0], live, false)?;
        self.expr(&b[1], live, d + 2)
    }

    /// The marks whose binding no closure reads, as sorted form addresses.
    fn finish(self) -> Result<Vec<usize>> {
        let mut out: Vec<usize> = mem::with_capacity(self.marks.len())?;
        for (at, id) in self.marks {
            if !self.pins.contains(id) {
                out.push(at);
            }
        }
        out.sort_unstable();
        out.dedup();
        Ok(out)
    }
}

/// `f` (at nesting `d`) with each marked symbol written `( clear name)`, or `None` if nothing
/// in it is marked: the caller then keeps `f` itself, so only the containers on the way to a
/// mark are new. Code from an image (runtime roadmap 4.1) stays in flash that way, and a clone
/// of an unchanged heap subtree costs what it did before. Below `MAX_CLEAR_DEPTH` there are no
/// marks. The recursion is `rewrite` + `rewrite_all` a level (the map case and the mark are out
/// of line, to keep the frames small).
fn rewrite(f: &Form, marks: &[usize], d: usize) -> Result<Option<Form>> {
    if d > MAX_CLEAR_DEPTH {
        return Ok(None);
    }
    Ok(match f {
        Form::Symbol(_) => return rewrite_leaf(f, marks),
        Form::List(items) => rewrite_all(items, marks, d)?
            .map(|v| Form::List(crate::value::Slice::from(v).at_line(items.line()))),
        Form::Vector(items) => rewrite_all(items, marks, d)?.map(|v| Form::Vector(v.into())),
        Form::Set(items) => rewrite_all(items, marks, d)?.map(|v| Form::Set(v.into())),
        Form::Map(pairs) => return rewrite_map(pairs, marks, d),
        _ => None,
    })
}

/// A symbol: `( clear name)` if it is marked, else `None`.
#[inline(never)]
fn rewrite_leaf(f: &Form, marks: &[usize]) -> Result<Option<Form>> {
    match f {
        Form::Symbol(s) if marks.binary_search(&(f as *const Form as usize)).is_ok() => {
            let mut v: Vec<Form> = mem::with_capacity(2)?;
            v.push(Form::Symbol(crate::value::Text::from_static(CLEAR)));
            v.push(Form::Symbol(s.clone()));
            Ok(Some(Form::List(v.into())))
        }
        _ => Ok(None),
    }
}

#[inline(never)]
fn rewrite_map(pairs: &[(Form, Form)], marks: &[usize], d: usize) -> Result<Option<Form>> {
    let mut new: Vec<(Option<Form>, Option<Form>)> = mem::with_capacity(pairs.len())?;
    let mut any = false;
    for (k, v) in pairs {
        let (k2, v2) = (rewrite(k, marks, d + 1)?, rewrite(v, marks, d + 1)?);
        any |= k2.is_some() || v2.is_some();
        new.push((k2, v2));
    }
    if !any {
        return Ok(None);
    }
    let mut out = mem::with_capacity(pairs.len())?;
    for ((k, v), (k2, v2)) in pairs.iter().zip(new) {
        out.push((k2.unwrap_or_else(|| k.clone()), v2.unwrap_or_else(|| v.clone())));
    }
    Ok(Some(Form::Map(out.into())))
}

/// The children of a container at nesting `d`, or `None` if none of them changed.
fn rewrite_all(items: &[Form], marks: &[usize], d: usize) -> Result<Option<Vec<Form>>> {
    let mut first = None;
    for (i, it) in items.iter().enumerate() {
        if let Some(new) = rewrite(it, marks, d + 1)? {
            first = Some((i, new));
            break;
        }
    }
    let Some((i, new)) = first else {
        return Ok(None);
    };
    let mut out = mem::with_capacity(items.len())?;
    out.extend(items[..i].iter().cloned());
    out.push(new);
    for it in &items[i + 1..] {
        out.push(rewrite(it, marks, d + 1)?.unwrap_or_else(|| it.clone()));
    }
    Ok(Some(out))
}

/// A shared copy of a `fn` arity body with its last uses cleared (see the section comment).
/// `name` is the self-name, `ps` the parameter vector, `captured` the closure's scope. A
/// top-level `defn` from a code image (no self-name, no captured scope) takes the cleared body
/// the image made on the host (runtime roadmap 4.1): the same forms, in flash.
pub fn clear_body<'f>(
    name: Option<&'f str>,
    ps: &'f [Form],
    body: &'f [Form],
    captured: &Locals,
) -> Result<Slice<Form>> {
    if name.is_none()
        && captured.is_none()
        && let Some(c) = crate::image::cleared(ps, body)
    {
        return Ok(c);
    }
    clear_body_here(name, ps, body, captured)
}

/// `clear_body` without the image lookup: the analysis and the rewrite, here and now. The image
/// generator calls it.
pub fn clear_body_here<'f>(
    name: Option<&'f str>,
    ps: &'f [Form],
    body: &'f [Form],
    captured: &Locals,
) -> Result<Slice<Form>> {
    if !small(ps, body) {
        return copy(body);
    }
    let mut c = Clear::new(captured);
    if let Some(n) = name {
        c.push(n, Bind::Hard)?;
    }
    // The call binds every plain-symbol parameter first, then each pattern in order, as
    // Clojure's `fn` does (`eval::bind_call`, the B7 review's MAJOR M1): the scope here is the
    // same, so a pattern's names hide a plain parameter of the same name wherever it stands.
    for p in ps {
        if matches!(p, Form::Symbol(s) if s != "&") {
            c.bind(p, false)?;
        }
    }
    for p in ps {
        if !matches!(p, Form::Symbol(_)) {
            c.bind_pass(p)?;
        }
    }
    let mut live = Live::default();
    c.seq(body, &mut live, 1)?;
    // The patterns' forms run before the body (each call and each `recur`): backward, after it.
    // Nothing earlier can be marked, so this only pins a closure a default makes.
    for p in ps.iter().rev() {
        if !matches!(p, Form::Symbol(_)) {
            c.opaque1(p, &mut live, false)?;
        }
    }
    let marks = c.finish()?;
    if marks.is_empty() {
        return copy(body);
    }
    mem::check(marks.len().saturating_mul(MARK_BYTES))?;
    match rewrite_all(body, &marks, 0)? {
        Some(v) => Ok(v.into()),
        None => copy(body),
    }
}

/// A top-level `let` (`(let [p e …] body*)` without its head, outside any `fn`): its argument
/// forms with the last uses of its own locals cleared, or `None` when there is nothing to clear.
pub fn clear_top_let(args: &[Form]) -> Result<Option<Vec<Form>>> {
    if !small(&[], args) {
        return Ok(None);
    }
    let none: Locals = None;
    let mut c = Clear::new(&none);
    let mut live = Live::default();
    // The `let` list itself is at nesting 0; its argument forms at 1.
    c.let_loop(&args[0], args, &mut live, 0, false)?;
    let marks = c.finish()?;
    if marks.is_empty() {
        return Ok(None);
    }
    mem::check(eval_bytes(args).saturating_add(marks.len().saturating_mul(MARK_BYTES)))?;
    rewrite_all(args, &marks, 0)
}

/// The most form nodes (parameters and body together) the pass analyses. A larger body is
/// copied plainly, with nothing cleared: the pass is about O(symbols × bindings in scope) and
/// runs every time a `fn` is made (every lazy thunk, every `for`), with no eval step inside it,
/// so a cancel could not stop it. CADR-0065 has the measured cost at this size.
pub const MAX_CLEAR_NODES: usize = 2048;

/// True when `ps` and `body` together have at most `MAX_CLEAR_NODES` nodes (counted with a heap
/// stack; it stops at the limit). Any refusal of the count (memory) is "not small".
fn small(ps: &[Form], body: &[Form]) -> bool {
    let Ok(mut roots) = mem::with_capacity::<&Form>(ps.len() + body.len()) else {
        return false;
    };
    roots.extend(ps.iter());
    roots.extend(body.iter());
    let mut n = 0usize;
    iter::walk(&roots, |_| {
        n += 1;
        if n > MAX_CLEAR_NODES {
            Err(Error::OutOfMemory)
        } else {
            Ok(())
        }
    })
    .is_ok()
}

/// Heap a deep copy of `forms` takes.
fn eval_bytes(forms: &[Form]) -> usize {
    crate::eval::forms_bytes(forms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Env, eval, print, read};
    use alloc::string::String;

    /// `rep`, except that the symbol `AMP` stands for `&` (the reader does not read `&` yet).
    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        Ok(print(&eval(&amp(read(src)?), env)?))
    }

    fn amp(f: Form) -> Form {
        match f {
            Form::Symbol(s) if s == "AMP" => Form::Symbol("&".into()),
            Form::List(v) => Form::List(v.into_iter().map(amp).collect()),
            Form::Vector(v) => Form::Vector(v.into_iter().map(amp).collect()),
            other => other,
        }
    }

    fn msg(env: &Env, src: &str) -> String {
        match run(env, src) {
            Err(Error::Eval(m)) => m,
            other => panic!("{src}: {other:?}"),
        }
    }

    /// The body of a one-arity `(fn …)` as the analysis copied it, printed (`( clear x)` marks a
    /// cleared use).
    fn cleared(src: &str) -> String {
        let Form::List(items) = read(src).unwrap() else {
            panic!("{src}")
        };
        let (_, arities) = parse(&items[1..], &None).unwrap();
        let body: Vec<String> = arities[0]
            .body
            .iter()
            .map(|f| print(&super::super::form_to_value(f).unwrap()))
            .collect();
        body.join(" ")
    }

    /// CLJ1-CF3 (CADR-0065): where the analysis clears, and where it must not.
    #[test]
    fn last_uses_are_cleared_and_nothing_else() {
        for (src, want) in [
            ("(fn [xs] (reduce + xs))", "(reduce + ( clear xs))"),
            ("(fn [xs] (last xs))", "(last ( clear xs))"),
            // A later use keeps it; only the last one clears.
            (
                "(fn [xs] [(reduce + xs) (last xs)])",
                "[(reduce + xs) (last ( clear xs))]",
            ),
            ("(fn [x] [x x])", "[x ( clear x)]"),
            // Each branch of an `if` clears on its own.
            (
                "(fn [xs] (if (seq xs) (reduce + xs) (last xs)))",
                "(if (seq xs) (reduce + ( clear xs)) (last ( clear xs)))",
            ),
            // `let` and `loop` locals, and a `loop` init.
            (
                "(fn [xs] (let [s (seq xs)] (last s)))",
                "(let [s (seq ( clear xs))] (last ( clear s)))",
            ),
            (
                "(fn [xs n] (loop [i n] (if (zero? i) xs (recur (dec i)))))",
                "(loop [i ( clear n)] (if (zero? i) xs (recur (dec ( clear i)))))",
            ),
            (
                "(fn [xs] (loop [s xs n 0] (if (seq s) (recur (next s) (inc n)) n)))",
                "(loop [s ( clear xs) n 0] (if (seq s) (recur (next ( clear s)) (inc ( clear n))) ( clear n)))",
            ),
            // `recur` in a fn: the parameters are fresh at each pass.
            (
                "(fn [xs acc] (if (seq xs) (recur (next xs) (+ acc (first xs))) acc))",
                "(if (seq xs) (recur (next xs) (+ ( clear acc) (first ( clear xs)))) ( clear acc))",
            ),
            // `doseq`: its first collection once; an outer local read in the body never.
            (
                "(fn [xs ys] (doseq [x xs] (f x ys)))",
                "(doseq [x ( clear xs)] (f x ys))",
            ),
            // `when-let` alone clears; with an outer binding of the same name it does not.
            (
                "(fn [xs] (when-let [s (seq xs)] (reduce + s)))",
                "(when-let [s (seq ( clear xs))] (reduce + ( clear s)))",
            ),
            (
                "(fn [s] (when-let [s (seq s)] (reduce + s)))",
                "(when-let [s (seq s)] (reduce + s))",
            ),
            // A closure, a lazy seq, a `for` body: never cleared.
            (
                "(fn [xs] (let [f (fn [] xs)] (f)))",
                "(let [f (fn [] xs)] (( clear f)))",
            ),
            (
                "(fn [xs] (do (lazy-seq xs) (last xs)))",
                "(do (lazy-seq xs) (last xs))",
            ),
            (
                "(fn [xs ys] (for [x xs] [x ys]))",
                "(for [x ( clear xs)] [x ys])",
            ),
            // A macro: its order is not the source order.
            (
                "(fn [xs] (->> xs (map inc) (reduce +)))",
                "(->> xs (map inc) (reduce +))",
            ),
            // `quote`, the self-name, a `case` constant: not uses that clear.
            ("(fn [x] (quote x))", "(quote x)"),
            ("(fn f [x] (f x))", "(f ( clear x))"),
            ("(fn [x] (case 1 x 2 3))", "(case 1 x 2 3)"),
            // A form shadowed by a parameter is a call.
            ("(fn [when] (when 1 2))", "(( clear when) 1 2)"),
            // B4 merge review MAJOR 1: a macro can move a bare closure-making symbol into head
            // position, `(->> xs lazy-seq)` is `(lazy-seq xs)`: its locals are pinned.
            (
                "(fn [xs] [(->> xs lazy-seq) (last xs)])",
                "[(->> xs lazy-seq) (last xs)]",
            ),
            (
                "(fn [xs] [(-> xs (fn* [])) (last xs)])",
                "[(-> xs (fn* [])) (last xs)]",
            ),
            (
                "(fn [xs] [(-> xs for) (last xs)])",
                "[(-> xs for) (last xs)]",
            ),
            // CLJ1-FRM1: a new threading form hands its value to the steps in a hidden local,
            // never as the form, so a step's closure does not read `xs` and the later use clears.
            (
                "(fn [xs] [(cond-> xs true lazy-seq) (last xs)])",
                "[(cond-> xs true lazy-seq) (last ( clear xs))]",
            ),
            (
                "(fn [xs] [(some-> xs lazy-seq) (last xs)])",
                "[(some-> xs lazy-seq) (last ( clear xs))]",
            ),
            // The value form is the last use: it clears.
            ("(fn [xs] (some-> xs last))", "(some-> ( clear xs) last)"),
            // A use in a test or a step is a use only (the rest is opaque), and keeps the value
            // form from clearing.
            (
                "(fn [xs] (cond-> xs (seq xs) rest))",
                "(cond-> xs (seq xs) rest)",
            ),
            // A closure a step makes that names a local pins it.
            (
                "(fn [xs] [(some->> 1 (fn* [] xs)) (last xs)])",
                "[(some->> 1 (fn* [] xs)) (last xs)]",
            ),
            (
                "(fn [xs] [(cond-> 1 true (->> xs lazy-seq)) (last xs)])",
                "[(cond-> 1 true (->> xs lazy-seq)) (last xs)]",
            ),
            // `if-not` is a sequence (a var may make it a call); `defn-` makes a closure.
            (
                "(fn [xs] (if-not (seq xs) 0 (reduce + xs)))",
                "(if-not (seq xs) 0 (reduce + ( clear xs)))",
            ),
            (
                "(fn [xs] [(defn- g [] xs) (last xs)])",
                "[(defn- g [] xs) (last xs)]",
            ),
            // A destructured name, its bare `/` part and a `:keys` keyword's name are `Pass`.
            (
                "(fn [b] (let [{:keys [a/b]} {}] b))",
                "(let [{:keys [a/b]} {}] b)",
            ),
            (
                "(fn [b] (let [{:keys [:b]} {}] b))",
                "(let [{:keys [:b]} {}] b)",
            ),
            // Without the pattern, the same `b` is cleared.
            ("(fn [b] (let [c {}] b))", "(let [c {}] ( clear b))"),
            // CLJ1-CLR1 (the B7 review's BLOCKER B1): an `if-let` pattern's forms run after the
            // test, so the test is not the last use of a local the pattern reads.
            (
                "(fn [x] (if-let [{:keys [a] :or {a (count x)}} x] a 0))",
                "(if-let [{:keys [a], :or {a (count x)}} x] a 0)",
            ),
            (
                "(fn [x] (when-let [{v (first (keys x))} x] v))",
                "(when-let [{v (first (keys x))} x] v)",
            ),
            // A plain-symbol pattern reads nothing: the test still clears.
            (
                "(fn [x] (if-let [y x] y 0))",
                "(if-let [y ( clear x)] ( clear y) 0)",
            ),
            // MAJOR M1: plain parameters bind first, then the patterns, so a pattern's name
            // hides a plain parameter of the same name, wherever it stands.
            ("(fn [[x] x] x)", "x"),
            ("(fn [x [y]] [x y])", "[( clear x) y]"),
        ] {
            assert_eq!(cleared(src), want, "{src}");
        }
    }

    /// A use nested deeper than `MAX_CLEAR_DEPTH` is a use, never a mark; the body still works.
    #[test]
    fn uses_below_the_depth_limit_are_not_cleared() {
        let nested = |levels: usize| {
            let mut s = String::from("x");
            for _ in 0..levels {
                s = alloc::format!("[{s}]");
            }
            alloc::format!("(fn [x] {s})")
        };
        // The body form is at nesting 1, so `x` inside `levels` vectors is at 1 + levels.
        assert!(cleared(&nested(MAX_CLEAR_DEPTH - 1)).contains(CLEAR));
        assert!(!cleared(&nested(MAX_CLEAR_DEPTH)).contains(CLEAR));
        let env = Env::new();
        let src = alloc::format!("({} 7)", nested(40));
        let want = alloc::format!("{}7{}", "[".repeat(40), "]".repeat(40));
        assert_eq!(run(&env, &src), Ok(want));
    }

    /// A body of `let` bindings that each read the one before, with `n` bindings (about 4 nodes
    /// each): every symbol resolved against a long scope. (CF3 called this the worst shape; the
    /// B4 merge review found `ifs` below about 11× slower before CLJ1-FRM1's bitset. Since then
    /// the two cost about the same: CADR-0065, Measured.)
    fn chain(n: usize) -> String {
        let mut b = String::from("a0 0");
        for i in 1..n {
            b.push_str(&alloc::format!(" a{i} (inc a{})", i - 1));
        }
        alloc::format!("(fn [] (let [{b}] a{}))", n - 1)
    }

    /// MINOR 1 (B4 merge review): a body over `MAX_CLEAR_NODES` is copied plainly; it still runs.
    #[test]
    fn a_body_over_the_node_limit_is_not_analysed() {
        // The edge: a vector of k items is k + 1 nodes; parameters count too.
        let vec_of = |k: usize| Form::Vector((0..k as i64).map(Form::Int).collect());
        assert!(small(&[], &[vec_of(MAX_CLEAR_NODES - 1)]));
        assert!(!small(&[], &[vec_of(MAX_CLEAR_NODES)]));
        let p = [Form::Symbol("x".into())];
        assert!(small(&p, &[vec_of(MAX_CLEAR_NODES - 2)]));
        assert!(!small(&p, &[vec_of(MAX_CLEAR_NODES - 1)]));
        assert!(cleared(&chain(100)).contains(CLEAR));
        assert!(!cleared(&chain(MAX_CLEAR_NODES / 3)).contains(CLEAR));
        let env = Env::new();
        let src = alloc::format!("({})", chain(MAX_CLEAR_NODES / 3));
        assert_eq!(
            run(&env, &src),
            Ok(alloc::format!("{}", MAX_CLEAR_NODES / 3 - 1))
        );
    }

    /// The cost of the pass at the node limit (run with `--release --nocapture`; CADR-0065).
    /// Host, release, x86-64, 2026-11-20 (CLJ1-FRM1): the chain 0.43 ms before the bitset and
    /// 0.33 ms after; the `ifs` shape 4.89 ms before and 0.30 ms after, per `fn` made.
    #[test]
    fn the_cost_of_the_pass_at_the_node_limit() {
        // The largest chain under the limit: 5 nodes a binding (`a1`, `(inc a0)` = 3) + the rest.
        let mut n = MAX_CLEAR_NODES / 4;
        while !small(&[], &[read(&chain(n)).unwrap()]) {
            n -= 1;
        }
        let Form::List(items) = read(&chain(n)).unwrap() else {
            panic!()
        };
        let t = std::time::Instant::now();
        for _ in 0..10 {
            let (_, a) = parse(&items[1..], &None).unwrap();
            assert!(a[0].body.len() == 1);
        }
        std::eprintln!(
            "clear_body at the limit ({n} bindings): {:?} a fn",
            t.elapsed() / 10
        );
        // The B4 merge review's MINOR 1 shape: many live locals and many `if`s. Each `if` copies
        // the live set and joins the two branches' sets.
        let (n, k) = (455, 135);
        let src = ifs(n, k);
        assert!(small(&[], &[read(&src).unwrap()]), "{src}");
        let Form::List(items) = read(&src).unwrap() else {
            panic!()
        };
        let t = std::time::Instant::now();
        for _ in 0..10 {
            let (_, a) = parse(&items[1..], &None).unwrap();
            assert!(a[0].body.len() == 1);
        }
        std::eprintln!(
            "clear_body, {n} live locals and {k} ifs: {:?} a fn",
            t.elapsed() / 10
        );
    }

    /// `(fn [] (let [a0 0 … a<n-1> 0] (if 0 0 0) …×k… [a0 … a<n-1>]))`: `n` locals live across
    /// `k` `if`s (the B4 merge review's MINOR 1 repro).
    fn ifs(n: usize, k: usize) -> String {
        let mut b = String::new();
        let mut v = String::new();
        for i in 0..n {
            b.push_str(&alloc::format!(" a{i} 0"));
            v.push_str(&alloc::format!(" a{i}"));
        }
        let body = " (if 0 0 0)".repeat(k);
        alloc::format!("(fn [] (let [{b}]{body} [{v}]))")
    }

    /// A top-level `let` clears its own locals (`clear_top_let`); no marks gives `None`.
    #[test]
    fn a_top_level_let_clears_its_locals() {
        let args = |src: &str| {
            let Form::List(items) = read(src).unwrap() else {
                panic!("{src}")
            };
            items[1..].to_vec()
        };
        let a = args("(let [xs (range 10)] (last xs))");
        let copy = clear_top_let(&a).unwrap().unwrap();
        let shown: Vec<String> = copy
            .iter()
            .map(|f| print(&super::super::form_to_value(f).unwrap()))
            .collect();
        assert_eq!(shown.join(" "), "[xs (range 10)] (last ( clear xs))");
        assert!(
            clear_top_let(&args("(let [x 1] (fn [] x))"))
                .unwrap()
                .is_none()
        );
        let env = Env::new();
        assert_eq!(
            run(&env, "(let [xs [1 2]] [(first xs) (last xs)])").as_deref(),
            Ok("[1 2]")
        );
        // A `recur` in its tail reaches the `loop` around it.
        run(&env, "(def c (atom 0))").unwrap();
        assert_eq!(
            run(
                &env,
                "(loop [] (let [n (swap! c inc)] (if (= n 3) n (recur))))"
            )
            .as_deref(),
            Ok("3")
        );
    }

    /// Clojure's overload rules. bb (the oracle) accepts the last two, so they are unit tests,
    /// not transcript cases.
    #[test]
    fn overload_rules_are_checked_when_the_fn_is_made() {
        let env = Env::new();
        assert!(msg(&env, "(fn ([AMP x] 1) ([y AMP z] 2))").contains("more than 1 variadic"));
        assert!(msg(&env, "(fn ([x] 1) ([y] 2))").contains("2 overloads with same arity"));
        assert!(msg(&env, "(fn ([x y] 1) ([x AMP r] 2))").contains("more params than variadic"));
        // A fixed arity with exactly the variadic one's `required` is allowed, and wins.
        assert_eq!(
            run(&env, "((fn ([x] :f) ([x AMP r] :v)) 1)").as_deref(),
            Ok(":f")
        );
        assert!(msg(&env, "(fn ([x] 1) [y] 2)").contains("must be a list"));
        assert!(msg(&env, "(fn (1 2))").contains("Parameter declaration missing"));
        assert!(msg(&env, "(fn f)").contains("parameter vector"));
    }

    #[test]
    fn select_picks_by_count_and_labels_the_error() {
        let env = Env::new();
        run(&env, "(defn g ([] :zero) ([a b] :two) ([a b c AMP r] r))").unwrap();
        assert_eq!(run(&env, "(g)").as_deref(), Ok(":zero"));
        assert_eq!(run(&env, "(g 1 2)").as_deref(), Ok(":two"));
        assert_eq!(run(&env, "(g 1 2 3)").as_deref(), Ok("nil"));
        assert_eq!(run(&env, "(g 1 2 3 4 5)").as_deref(), Ok("(4 5)"));
        assert_eq!(
            run(&env, "(g 1)").unwrap_err(),
            Error::Eval("Wrong number of args (1) passed to: g".into())
        );
        // `recur` goes back to the arity that is running, with its own count.
        run(
            &env,
            "(defn h ([] (h 3 0)) ([n acc] (if (zero? n) acc (recur (dec n) (+ acc n)))))",
        )
        .unwrap();
        assert_eq!(run(&env, "(h)").as_deref(), Ok("6"));
        assert!(msg(&env, "((fn ([] (recur 1)) ([x] x)))").contains("Mismatched argument count"));
    }
}
