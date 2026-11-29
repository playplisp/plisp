//! `for`, `doseq`, `dotimes` (CONTRACTS §17.3, §17.6, §17.7, S-012). Lane J1, task CLJ1-T21.
//!
//! **One iteration machine.** `for` and `doseq` share `Mach`: a stack of binding levels, each with
//! the rest of its seq and the scope it binds in, run one item at a time. Its modes are restart
//! points: the machine changes its state only after an operation succeeds, so after an error it
//! can run again from where it stopped. `doseq` runs it to the end, evaluating its body at every
//! item. `dotimes` is a plain counted loop.
//!
//! **`for` is lazy.** `(for bindings body)` evaluates the first (outermost) collection at once, as
//! Clojure's expansion does (it does not take its `seq`: that waits for the first realisation).
//! Then it makes one step closure `(fn* <self> [<box>] (<step> bindings body))` (the only copy of
//! the forms, as `lazy-seq` makes) and returns `Value::lazy(step-closure, [box])`. The box is an
//! atom that holds the machine's position; the first box holds the first collection, in mode
//! `Advance`. Realising a cell runs the internal `<step>` row: it **takes** the position out of
//! the box, runs the machine to the next item, evaluates `body`, and returns
//! `(cons item <lazy cell with a new box>)`, or `nil` at the end.
//!
//! **What holds the input, and what does not** (CONTRACTS §17.6).
//! - The step closure's scope is **not** the `for`'s scope: it is one frame that binds only the
//!   outer locals that the inner collections, the modifiers and the body name
//!   (`for_free_symbols`, an over-approximation: every symbol in those forms that is a local,
//!   less the names a plain-symbol pattern of the `for` bound before them, CLJ1-CF3). The first
//!   collection is not among them, so `(defn f [xs] (for [x xs] x))` does not keep `xs` alive
//!   through the seq, and neither does `(defn f [xs] (for [xs (partition 2 xs)] xs))`.
//! - `force` keeps a cell's `f` and `args` until the step returns (lazy.rs rule 3), so they must
//!   not name the input at the old position: the box is emptied first, and only the machine holds
//!   the input, at the current item. A long `:when` skip frees the items behind it as it goes.
//! - The old box is refilled at the end (on success with the position *at* the item, on an error
//!   with the restart point), so a retry after an error, or after `force` refuses the store,
//!   resumes where it stopped (as `filter` does, DIVERGENCES row 48). Once the body has run, the
//!   restart point holds its value (mode `Emitted`), so a retry never runs the body again.
//! - The position frame holds the rests; the scopes the body sees hold only bindings (each level
//!   frame starts with a `<level>` marker bound to `nil`), so a closure made in the body does not
//!   hold the rest of the input.
//! - **Still held**: an unrealised cell holds the first collection until it is realised, as in
//!   Clojure. A call frame releases a local after its last use (locals clearing, CLJ1-CF3,
//!   CADR-0065), but a local that a `for` names from outside is never cleared in the enclosing
//!   body (the step closure may read it later): see `forms::fnarity` for the rule.
//!
//! The internal names start with a space, so the reader can never produce them.
use super::{FormDef, FormFn, Tail};
use crate::destructure;
use crate::eval::{self, Cx};
use crate::value::{AtomCell, Closure, Frame, Gc, Locals, Name};
use crate::{Error, Form, Result, Value, mem, seq};
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use num_bigint::BigInt;

pub const FORMS: &[FormDef] = &[
    FormDef {
        name: "for",
        f: FormFn::Special(sf_for),
        shadowable: true,
        // It evaluates the first collection; the rest runs later, through `lazy::force` and the
        // step row.
        cost: COST_FOR,
    },
    FormDef {
        name: "doseq",
        f: FormFn::Special(sf_doseq),
        shadowable: true,
        cost: COST_DOSEQ,
    },
    FormDef {
        name: "dotimes",
        f: FormFn::Special(sf_dotimes),
        shadowable: true,
        cost: COST_DOTIMES,
    },
    FormDef {
        name: STEP,
        f: FormFn::Special(sf_for_step),
        shadowable: false,
        cost: COST_STEP,
    },
];

// Row costs in 64-byte units (see `forms/mod.rs`): the row's own Rust frames down to its
// `cx.eval` calls. Measured 2026-11-20 on thumbv8m release (register pushes + `sub sp`):
// - `<step>`: `sf_for_step` 224 B + `Mach::run` 168 B (a level's seq) + `Mach::mods` 136 B (a
//   modifier) = 528 B -> 9. The body evaluates below `sf_for_step` + `emit` 232 B = 456 B.
//   `decode`, `encode`, `levels` and `refill` are leaves, off the recursive path.
//   Re-measured by CLJ1-CF3 (2026-11-20): `sf_for_step` 272 B, so 576 B -> still 9; the body now
//   evaluates below `sf_for_step` + `emit` 48 B = 320 B; `build` (240 B) is a leaf.
// - `doseq`: `sf_doseq` 176 B + `Mach::run` 168 B + `Mach::mods` 136 B = 480 B -> 8; its body
//   forms evaluate from `sf_doseq` itself (176 B). CF3: `sf_doseq` 192 B, 496 B -> still 8.
// - `dotimes`: `sf_dotimes` 152 B -> 3; `bind_frame` (88 B) and `to_long` (168 B) are leaves off
//   the recursive path.
// - `for` (review fix 2026-11-20): `sf_for` 312 B evaluates the first collection -> 5. Its form
//   walks (`walk`, inlined into `sf_for` and `free_locals` 96 B, a leaf) use a heap stack, not
//   recursion, so a 256-deep form costs no more Rust stack than a flat one. CLJ1-CF3: `sf_for`
//   328 B -> 6.
// A `destructure::bind` `:or` default (T6) evaluates below `bind_frame`; J2 must account for that
// frame (`eval::COST_BIND`), as for `let`.
const COST_FOR: usize = 6;
const COST_STEP: usize = 9;
const COST_DOSEQ: usize = 8;
const COST_DOTIMES: usize = 3;

/// The internal step row: `(<step> [bindings] body)`, the body of a `for` step closure.
const STEP: &str = " for-step";
/// The step closure's self-name: the next cell's `f`.
const SELF: &str = " for-self";
/// The step closure's one parameter: the box.
const BOX: &str = " for-box";
/// The first binding of every level frame (value `nil`), and the names in a position frame.
const MARK: &str = " for-level";

/// The deepest a built form may nest: the reader's `MAX_DEPTH` (`reader.rs`, private), as
/// `cond.rs` `thread` (DIVERGENCES row 54).
const BUILT_MAX_DEPTH: usize = 256;

/// Bytes `mem::check` reserves before a step builds the next cell (a cons cell, a lazy cell, its
/// args array and an atom; about 100 B each).
const CELL: usize = 384;

/// What a box holds besides a position: the end of the seq, and a position lost because an error
/// path could not allocate it (forcing that cell again is an eval error, never a wrong result).
const END: Value = Value::Bool(false);
const LOST: Value = Value::Bool(true);

fn err<T>(msg: &str) -> Result<T> {
    Err(Error::Eval(msg.to_string()))
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Bool(false))
}

// ---- Binding vectors ----------------------------------------------------------------------------

/// One binding of a `for` / `doseq` vector: `pattern coll`, then its modifiers (`:let [...]`,
/// `:when test`, `:while test`) as keyword-form pairs.
struct Level<'f> {
    pat: &'f Form,
    coll: &'f Form,
    mods: &'f [Form],
}

/// The levels of a binding vector, checked as Clojure checks them when it expands the macro.
fn levels<'f>(form: &str, b: &'f [Form]) -> Result<Vec<Level<'f>>> {
    if b.len() % 2 != 0 {
        return err(&format!(
            "{form} requires an even number of forms in binding vector"
        ));
    }
    let mut out: Vec<Level<'f>> = mem::with_capacity(b.len() / 2)?;
    let mut start = 0;
    for (i, pair) in b.chunks_exact(2).enumerate() {
        let at = 2 * i;
        match &pair[0] {
            Form::Keyword(k) => {
                let Some(last) = out.last_mut() else {
                    return err(&format!("{form} requires a binding before :{k}"));
                };
                match k.as_str() {
                    "let" => match &pair[1] {
                        Form::Vector(v) if v.len() % 2 == 0 => {}
                        _ => {
                            return err("let requires an even number of forms in binding vector");
                        }
                    },
                    "when" | "while" => {}
                    _ => return err(&format!("Invalid '{form}' keyword :{k}")),
                }
                last.mods = &b[start..at + 2];
            }
            pat => {
                start = at + 2;
                out.push(Level {
                    pat,
                    coll: &pair[1],
                    mods: &[],
                });
            }
        }
    }
    Ok(out)
}

/// Bind `pattern` to `value` in a new frame on `scope`, the frame starting with `mark` (if any).
#[inline(never)]
fn bind_frame(
    cx: &mut Cx<'_>,
    scope: &Locals,
    mark: Option<&Name>,
    pattern: &Form,
    value: Value,
) -> Result<Locals> {
    let mut out = Vec::new();
    if let Some(m) = mark {
        mem::reserve(&mut out, 1)?;
        out.push((m.clone(), Value::Nil));
    }
    destructure::bind(cx, scope, pattern, value, &mut out)?;
    mem::check(core::mem::size_of::<Frame>() + 64)?;
    Ok(Some(Gc::new(Frame::new(out, scope.clone()))))
}

// ---- The machine --------------------------------------------------------------------------------

/// The machine's restart points (see the module comment).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Evaluate the next level's seq in `cur` and push it.
    Enter = 0,
    /// Take the next item of the top level (pop it when it is empty).
    Advance = 1,
    /// Run the top level's modifiers; `cur` is its item's frame.
    Mods = 2,
    /// Every level is bound; `cur` is the body's scope.
    Emit = 3,
    /// No more items.
    End = 4,
    /// `for` only: the body ran at this item and its value is `Mach::item`; only the cell is left
    /// to build. A failure after the body (out of memory while the cell is built, or `force`
    /// refusing the store) restarts here, so the body's side effects never run twice (CLJ1-CF3,
    /// the B3 merge review's MINOR 3).
    Emitted = 5,
}

impl Mode {
    fn from_int(n: i64) -> Option<Mode> {
        Some(match n {
            0 => Mode::Enter,
            1 => Mode::Advance,
            2 => Mode::Mods,
            3 => Mode::Emit,
            4 => Mode::End,
            5 => Mode::Emitted,
            _ => return None,
        })
    }
}

/// One entered level: the rest of its seq (after the item bound now) and the scope it binds in.
struct Lvl {
    rest: Value,
    parent: Locals,
}

/// What the modifiers of a level said.
enum Mods {
    Pass(Locals),
    /// `:when` was false: the next item of this level.
    Skip,
    /// `:while` was false: this level is done.
    Stop,
}

struct Mach<'f> {
    levels: Vec<Level<'f>>,
    stack: Vec<Lvl>,
    cur: Locals,
    mode: Mode,
    /// The level marker (`for` only; `doseq` frames need none).
    mark: Option<Name>,
    /// In mode `Emitted`: the body's value at the current item.
    item: Option<Value>,
}

impl<'f> Mach<'f> {
    fn new(levels: Vec<Level<'f>>, base: Locals, mark: Option<Name>) -> Mach<'f> {
        Mach {
            levels,
            stack: Vec::new(),
            cur: base,
            mode: Mode::Enter,
            mark,
            item: None,
        }
    }

    /// Run to the next full binding (`true`: `cur` is the body's scope, mode `Emit`) or to the end
    /// (`false`). An error leaves the machine at a restart point.
    fn run(&mut self, cx: &mut Cx<'_>) -> Result<bool> {
        loop {
            match self.mode {
                Mode::End => return Ok(false),
                Mode::Emit | Mode::Emitted => return Ok(true),
                Mode::Enter => {
                    let i = self.stack.len();
                    let Some(level) = self.levels.get(i) else {
                        return err("for: no such binding level");
                    };
                    let v = cx.eval(level.coll, &self.cur)?;
                    let s = seq::seq(cx, &v)?;
                    drop(v);
                    mem::reserve(&mut self.stack, 1)?;
                    self.stack.push(Lvl {
                        rest: s,
                        parent: self.cur.clone(),
                    });
                    self.mode = Mode::Advance;
                }
                Mode::Advance => {
                    cx.step()?;
                    let Some(top) = self.stack.last() else {
                        self.mode = Mode::End;
                        continue;
                    };
                    let s = seq::seq(cx, &top.rest)?;
                    if matches!(s, Value::Nil) {
                        self.pop();
                        continue;
                    }
                    let item = seq::first(cx, &s)?;
                    let rest = seq::rest(cx, &s)?;
                    drop(s);
                    let t = self.stack.len() - 1;
                    let frame = bind_frame(
                        cx,
                        &self.stack[t].parent,
                        self.mark.as_ref(),
                        self.levels[t].pat,
                        item,
                    )?;
                    // Commit: the old rest drops here, so nothing holds the item behind it.
                    self.stack[t].rest = rest;
                    self.cur = frame;
                    self.mode = Mode::Mods;
                }
                Mode::Mods => {
                    let t = self.stack.len() - 1;
                    match self.mods(cx, t)? {
                        Mods::Pass(scope) => {
                            self.cur = scope;
                            self.mode = if t + 1 == self.levels.len() {
                                Mode::Emit
                            } else {
                                Mode::Enter
                            };
                        }
                        Mods::Skip => self.mode = Mode::Advance,
                        Mods::Stop => self.pop(),
                    }
                }
            }
        }
    }

    /// The top level is done: the next item of the one below, or the end.
    fn pop(&mut self) {
        self.stack.pop();
        self.mode = if self.stack.is_empty() {
            Mode::End
        } else {
            Mode::Advance
        };
    }

    /// The modifiers of level `t`, in order, from its item's frame (`cur`, left unchanged).
    #[inline(never)]
    fn mods(&self, cx: &mut Cx<'_>, t: usize) -> Result<Mods> {
        let mut scope = self.cur.clone();
        for pair in self.levels[t].mods.chunks_exact(2) {
            let (Form::Keyword(k), f) = (&pair[0], &pair[1]) else {
                return err("for: bad modifier");
            };
            match (k.as_str(), f) {
                ("let", Form::Vector(b)) => {
                    for bp in b.chunks_exact(2) {
                        let v = cx.eval(&bp[1], &scope)?;
                        scope = bind_frame(cx, &scope, None, &bp[0], v)?;
                    }
                }
                ("when", _) => {
                    if !truthy(&cx.eval(f, &scope)?) {
                        return Ok(Mods::Skip);
                    }
                }
                ("while", _) => {
                    if !truthy(&cx.eval(f, &scope)?) {
                        return Ok(Mods::Stop);
                    }
                }
                _ => return err("for: bad modifier"),
            }
        }
        Ok(Mods::Pass(scope))
    }

    /// The machine's position as a value for a box: `END`, or a closure (never called) whose
    /// scope is a position frame `[mark mode, mark rest_0, …]` on top of the scope to restart in.
    /// In mode `Advance` that scope is the top level's parent (it holds one marker fewer). In
    /// mode `Emitted` the body's value follows the mode: `[mark mode, mark item, mark rest_0, …]`.
    #[inline(never)]
    fn encode(&self, step: &Closure) -> Result<Value> {
        if self.mode == Mode::End {
            return Ok(END);
        }
        let Some(mark) = &self.mark else {
            return err("for: no level marker");
        };
        let scope = match (self.mode, self.stack.last()) {
            (Mode::Advance, Some(top)) => top.parent.clone(),
            _ => self.cur.clone(),
        };
        let mut b = mem::with_capacity(self.stack.len() + 2)?;
        b.push((mark.clone(), Value::Int(self.mode as i64)));
        if self.mode == Mode::Emitted {
            let Some(item) = &self.item else {
                return err("for: no item");
            };
            b.push((mark.clone(), item.clone()));
        }
        for l in &self.stack {
            b.push((mark.clone(), l.rest.clone()));
        }
        mem::check(core::mem::size_of::<Frame>() + core::mem::size_of::<Closure>() + 128)?;
        let env = Some(Gc::new(Frame::new(b, scope)));
        let holder = Closure::new(None, step.arities.clone(), env)?;
        Ok(Value::Fn(Gc::new(holder)))
    }

    /// The machine at the position `pos` (from a box; `nil` is the start, in `base`).
    #[inline(never)]
    fn decode(&mut self, pos: Value) -> Result<()> {
        let h = match pos {
            Value::Nil => return Ok(()),
            Value::Bool(false) => {
                self.mode = Mode::End;
                return Ok(());
            }
            Value::Fn(h) => h,
            _ => return err("for: the position was lost after an error"),
        };
        let lost = || Error::Eval("for: bad position".to_string());
        let pf = h.env().as_ref().ok_or_else(lost)?;
        let pb = pf.bindings.borrow();
        let mode = match pb.first() {
            Some((_, Value::Int(m))) => Mode::from_int(*m).ok_or_else(lost)?,
            _ => return Err(lost()),
        };
        let skip = if mode == Mode::Emitted {
            self.item = Some(pb.get(1).ok_or_else(lost)?.1.clone());
            2
        } else {
            1
        };
        let rests = pb.get(skip..).ok_or_else(lost)?;
        let d = rests.len();
        if d > self.levels.len() || (mode == Mode::Advance && d == 0) {
            return Err(lost());
        }
        let scope = pf.parent.clone();
        // The parents, innermost first: one per level marker frame found walking up `scope`.
        let mut parents: Vec<Locals> = mem::with_capacity(d)?;
        let markers = if mode == Mode::Advance { d - 1 } else { d };
        let mut frame = &scope;
        while parents.len() < markers {
            let f = frame.as_ref().ok_or_else(lost)?;
            if is_marker(f) {
                parents.push(f.parent.clone());
            }
            frame = &f.parent;
        }
        parents.reverse();
        if mode == Mode::Advance {
            parents.push(scope.clone());
        }
        mem::reserve(&mut self.stack, d)?;
        for ((_, rest), parent) in rests.iter().zip(parents) {
            self.stack.push(Lvl {
                rest: rest.clone(),
                parent,
            });
        }
        self.cur = scope;
        self.mode = mode;
        Ok(())
    }
}

/// A level frame: its first binding is the marker, bound to `nil`.
fn is_marker(f: &Frame) -> bool {
    matches!(f.bindings.borrow().first(), Some((n, Value::Nil)) if &**n == MARK)
}

/// A level marker name, checked through `mem`.
fn mark_name() -> Result<Name> {
    mem::check(MARK.len() + 32)?;
    Ok(Name::from(MARK))
}

// ---- for ----------------------------------------------------------------------------------------

/// Visit every node of `roots`, depth first, with an explicit stack on the heap (`mem`-checked),
/// so the walk uses no Rust recursion whatever the nesting. Returns the nesting of the deepest
/// root (0 for a leaf, 1 for a list of leaves), or `StackOverflow` as soon as a container lies
/// deeper than `BUILT_MAX_DEPTH`.
pub(crate) fn walk<'f>(
    roots: &[&'f Form],
    mut visit: impl FnMut(&'f Form) -> Result<()>,
) -> Result<usize> {
    let mut stack: Vec<(&'f Form, usize)> = mem::with_capacity(roots.len())?;
    stack.extend(roots.iter().map(|r| (*r, 0)));
    let mut deepest = 0;
    while let Some((f, d)) = stack.pop() {
        visit(f)?;
        let kids: &'f [Form] = match f {
            Form::List(v) | Form::Vector(v) | Form::Set(v) => v,
            Form::Map(p) => {
                deepest = deepest.max(d + 1);
                mem::reserve(&mut stack, 2 * p.len())?;
                for (k, v) in p {
                    stack.push((k, d + 1));
                    stack.push((v, d + 1));
                }
                if d + 1 > BUILT_MAX_DEPTH {
                    return Err(Error::StackOverflow);
                }
                continue;
            }
            _ => continue,
        };
        deepest = deepest.max(d + 1);
        if d + 1 > BUILT_MAX_DEPTH {
            return Err(Error::StackOverflow);
        }
        mem::reserve(&mut stack, kids.len())?;
        stack.extend(kids.iter().map(|k| (k, d + 1)));
    }
    Ok(deepest)
}

/// The binding of local `s` in `locals`, if it is one (innermost frame first, last binding wins).
fn local(s: &str, locals: &Locals) -> Option<(Name, Value)> {
    let mut frame = locals;
    while let Some(f) = frame {
        if let Some(b) = f.bindings.borrow().iter().rev().find(|(n, _)| &**n == s) {
            return Some(b.clone());
        }
        frame = &f.parent;
    }
    None
}

/// Every symbol of a `for` form that can name a local from outside the `for`: the symbols of the
/// binding vector after the first collection, and of the body, except those that a plain-symbol
/// pattern (or `:let` pattern) of the `for` bound before them. `(for [xs (partition 2 xs)] xs)`
/// therefore names no outer `xs` (CLJ1-CF3, the B3 merge review's MINOR 2: the step closure
/// kept the caller's head). A pattern that is not a plain symbol (destructuring, T6) binds nothing
/// here and all its symbols count, so an `:or` default that names an outer local still keeps it.
/// Inner forms are not analysed (a symbol that an inner `let` shadows counts too): an
/// over-approximation, which only keeps a value alive longer. The first collection is evaluated
/// when the `for` is, so it is not part of this. Shared by `free_locals` (what the step closure
/// captures) and the locals-clearing analysis (`forms::fnarity`, what it must not clear).
pub(crate) fn for_free_symbols<'f>(
    bindings: &'f [Form],
    body: &'f Form,
    visit: &mut dyn FnMut(&'f str) -> Result<()>,
) -> Result<()> {
    let mut bound: Vec<&'f str> = Vec::new();
    for (i, pair) in bindings.chunks(2).enumerate() {
        let (key, val) = (&pair[0], pair.get(1));
        match (key, val) {
            (Form::Keyword(k), Some(Form::Vector(v))) if k == "let" => {
                for bp in v.chunks(2) {
                    if let Some(e) = bp.get(1) {
                        free_refs(e, &bound, visit)?;
                    }
                    bind_name(&bp[0], &mut bound, visit)?;
                }
            }
            (Form::Keyword(_), Some(e)) => free_refs(e, &bound, visit)?,
            (Form::Keyword(_), None) => {}
            (pat, coll) => {
                if let (true, Some(c)) = (i > 0, coll) {
                    free_refs(c, &bound, visit)?;
                }
                bind_name(pat, &mut bound, visit)?;
            }
        }
    }
    free_refs(body, &bound, visit)
}

/// The symbols of `f` that `bound` does not hold.
fn free_refs<'f>(
    f: &'f Form,
    bound: &[&'f str],
    visit: &mut dyn FnMut(&'f str) -> Result<()>,
) -> Result<()> {
    walk(&[f], |g| match g {
        Form::Symbol(s) if !bound.contains(&s.as_str()) => visit(s),
        _ => Ok(()),
    })
    .map(|_| ())
}

/// A `for` pattern: a plain symbol binds its name; any other pattern binds nothing here and its
/// symbols are references (see `for_free_symbols`).
fn bind_name<'f>(
    pat: &'f Form,
    bound: &mut Vec<&'f str>,
    visit: &mut dyn FnMut(&'f str) -> Result<()>,
) -> Result<()> {
    match pat {
        Form::Symbol(s) if s != "&" => {
            mem::reserve(bound, 1)?;
            bound.push(s);
            Ok(())
        }
        _ => free_refs(pat, bound, visit),
    }
}

/// The locals of `locals` that the `for` names from outside (`for_free_symbols`), once each.
fn free_locals(bindings: &[Form], body: &Form, locals: &Locals) -> Result<Vec<(Name, Value)>> {
    let mut out: Vec<(Name, Value)> = Vec::new();
    for_free_symbols(bindings, body, &mut |s| {
        if !out.iter().any(|(n, _)| &**n == s) {
            if let Some(b) = local(s, locals) {
                mem::reserve(&mut out, 1)?;
                out.push(b);
            }
        }
        Ok(())
    })?;
    Ok(out)
}

/// `(for [bindings] body)`: a lazy seq (see the module comment). The bindings are checked and the
/// first collection is evaluated now.
fn sf_for<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [b @ Form::Vector(bindings), body] = args else {
        return err(&format!(
            "for requires a binding vector and one body form, got {} forms",
            args.len()
        ));
    };
    let lv = levels("for", bindings)?;
    let Some(first) = lv.first() else {
        return err("for requires at least one binding");
    };
    // The step closure's body `(<step> b body)` nests as deep as this `for` form. Refuse what the
    // reader would refuse before building anything (`forms_bytes`, `quote` and the drop of `Form`
    // assume it). The walk is iterative: it costs no stack at any depth.
    if 1 + walk(&[b, body], |_| Ok(()))? > BUILT_MAX_DEPTH {
        return Err(Error::StackOverflow);
    }
    // The first collection, now (Clojure evaluates it when the `for` is evaluated).
    let coll = cx.eval(first.coll, locals)?;
    // The step closure's scope: only the outer locals the rest of the form names (module comment).
    let captured = free_locals(bindings, body, locals)?;
    mem::check(core::mem::size_of::<Frame>() + 64)?;
    let env: Locals = Some(Gc::new(Frame::new(captured, None)));
    // A temporary copy of `b` and `body` (dropped once `make_fn`, which checks and makes its own
    // copy, returns), the three names and the `fn*` arguments. Refuse before the copy (§18.5).
    mem::check(eval::forms_bytes(args) + 8 * core::mem::size_of::<Form>() + 3 * 64)?;
    let mut step = mem::with_capacity(3)?;
    step.push(Form::Symbol(STEP.to_string().into()));
    step.push(b.clone());
    step.push(body.clone());
    let mut fn_args = mem::with_capacity(3)?;
    fn_args.push(Form::Symbol(SELF.to_string().into()));
    fn_args.push(Form::Vector(
        alloc::vec![Form::Symbol(BOX.to_string().into())].into(),
    ));
    fn_args.push(Form::List(step.into()));
    // Made in the current namespace: each step runs there when it is realised (CLJ1-NS2).
    let f = eval::make_fn(cx.env(), &fn_args, &env)?;
    drop(fn_args);
    let Value::Fn(step_fn) = &f else {
        return err("for: no step closure");
    };
    // The first position: level 0 entered with its collection, its first item not yet taken.
    let mut m = Mach::new(lv, env.clone(), Some(mark_name()?));
    mem::reserve(&mut m.stack, 1)?;
    m.stack.push(Lvl {
        rest: coll,
        parent: env,
    });
    m.mode = Mode::Advance;
    let pos = m.encode(step_fn)?;
    drop(m);
    mem::check(CELL)?;
    let mut cell_args = mem::with_capacity(1)?;
    cell_args.push(Value::atom(pos));
    Ok(Tail::Value(Value::lazy(f, cell_args)))
}

/// Put `v` into the box. No allocation; it runs on error paths too (like `lazy.rs` `put_back`).
fn refill(bx: &AtomCell, v: Value) {
    if let Ok(mut c) = bx.try_borrow_mut() {
        *c = v;
    }
}

/// `(<step> [bindings] body)`: one realisation of a `for` cell. Its locals are the step closure's
/// call frame `[<self> step-closure, <box> box]`, on the `for`'s own scope.
fn sf_for_step<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let [Form::Vector(bindings), body] = args else {
        return err("for: bad step form");
    };
    let Some(call) = locals.as_ref() else {
        return err("for: no step frame");
    };
    let (Some(Value::Fn(step)), Some(Value::Atom(bx))) = (call.get(SELF), call.get(BOX)) else {
        return err("for: no step frame");
    };
    let (step, bx) = (&step, &*bx);
    let mut m = Mach::new(
        levels("for", bindings)?,
        call.parent.clone(),
        Some(mark_name()?),
    );
    // Take the position out: from here only the machine holds the input (module comment).
    let pos = match bx.try_borrow_mut() {
        Ok(mut c) => core::mem::replace(&mut *c, LOST),
        Err(_) => return Err(crate::lazy::running()),
    };
    // A bad position leaves the box `LOST`.
    m.decode(pos)?;
    // The body ran at this item already (a failure after it): only the cell is left to build.
    let item = match (m.mode, m.item.take()) {
        (Mode::Emitted, Some(item)) => item,
        _ => {
            let found = match m.run(cx) {
                Ok(found) => found,
                Err(e) => {
                    refill(bx, m.encode(step).unwrap_or(LOST));
                    return Err(e);
                }
            };
            if !found {
                refill(bx, END);
                return Ok(Tail::Value(Value::Nil));
            }
            match emit(cx, &m, body) {
                Ok(item) => item,
                Err(e) => {
                    // Restart at the item: the body failed, so it runs again.
                    m.mode = Mode::Emit;
                    refill(bx, m.encode(step).unwrap_or(LOST));
                    return Err(e);
                }
            }
        }
    };
    match build(&mut m, step, item) {
        Ok((cell, here)) => {
            refill(bx, here);
            Ok(Tail::Value(cell))
        }
        Err(e) => {
            // `build` left the machine in mode `Emitted` with the body's value: a retry builds
            // the cell from it and does not run the body again.
            refill(bx, m.encode(step).unwrap_or(LOST));
            Err(e)
        }
    }
}

/// The body at the machine's item.
#[inline(never)]
fn emit(cx: &mut Cx<'_>, m: &Mach<'_>, body: &Form) -> Result<Value> {
    cx.eval(body, &m.cur)
}

/// The next cell, `(cons item <cell>)`, and the position at this item in mode `Emitted` (for the
/// old box, in case `force` refuses the store and the cell runs again: it then rebuilds from the
/// value, never re-running the body). Any failure leaves the machine in mode `Emitted` with
/// `item`, for the caller's refill.
#[inline(never)]
fn build(m: &mut Mach<'_>, step: &Gc<Closure>, item: Value) -> Result<(Value, Value)> {
    m.item = Some(item.clone());
    m.mode = Mode::Emitted;
    #[cfg(test)]
    tests::maybe_fail_build()?;
    let here = m.encode(step)?;
    m.mode = Mode::Advance;
    let next = m.encode(step);
    m.mode = Mode::Emitted;
    let next = next?;
    mem::check(CELL)?;
    let mut cell_args = mem::with_capacity(1)?;
    cell_args.push(Value::atom(next));
    let cell = Value::cons(item, Value::lazy(Value::Fn(step.clone()), cell_args))?;
    Ok((cell, here))
}

// ---- doseq, dotimes -----------------------------------------------------------------------------

/// `(doseq [bindings] body*)`: the body at every item, for effect; `nil`. With no bindings the body
/// runs once, as a `do` (Clojure).
fn sf_doseq<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((Form::Vector(b), body)) = args.split_first() else {
        return err("doseq requires a vector for its binding");
    };
    let lv = levels("doseq", b)?;
    if lv.is_empty() {
        return match body.split_last() {
            None => Ok(Tail::Value(Value::Nil)),
            Some((last, init)) => {
                for f in init {
                    cx.eval(f, locals)?;
                }
                Ok(Tail::Eval(last, locals.clone()))
            }
        };
    }
    let mut m = Mach::new(lv, locals.clone(), None);
    while m.run(cx)? {
        for f in body {
            cx.eval(f, &m.cur)?;
        }
        m.mode = Mode::Advance;
    }
    Ok(Tail::Value(Value::Nil))
}

/// The count of `dotimes` as Clojure's `(long n)` makes it: a ratio or a decimal is truncated
/// toward zero; a number outside the `long` range, or a value that is not a number, is an error.
#[inline(never)]
fn to_long(v: &Value) -> Result<i64> {
    let range = || Error::Eval("dotimes: value out of range for long".to_string());
    let big = match v {
        Value::Int(n) => return Ok(*n),
        Value::BigInt(b) => return i64::try_from(b).map_err(|_| range()),
        Value::Ratio(r) => &r.num / &r.den,
        Value::Decimal(d) => {
            if d.scale >= 0 {
                // |unscaled| < 10^scale gives 0; a scale past the digits needs no power at all.
                let digits = d.unscaled.bits() as i64 / 3 + 1;
                if d.scale > digits {
                    return Ok(0);
                }
                mem::check(d.scale as usize / 2 + 64)?;
                &d.unscaled / BigInt::from(10).pow(d.scale as u32)
            } else {
                // More than 19 zeros cannot fit a `long` (unless the value is 0).
                if d.unscaled.bits() == 0 {
                    return Ok(0);
                }
                if d.scale < -19 {
                    return Err(range());
                }
                &d.unscaled * BigInt::from(10).pow((-d.scale) as u32)
            }
        }
        _ => return err("dotimes requires a number as its count"),
    };
    i64::try_from(&big).map_err(|_| range())
}

/// `(dotimes [pattern n] body*)`: the body with the pattern bound to 0 … n-1, for effect; `nil`.
fn sf_dotimes<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    let Some((Form::Vector(b), body)) = args.split_first() else {
        return err("dotimes requires a vector for its binding");
    };
    let [pattern, count] = &b[..] else {
        return err("dotimes requires exactly 2 forms in binding vector");
    };
    let n = to_long(&cx.eval(count, locals)?)?;
    for i in 0..n.max(0) {
        cx.step()?;
        let scope = bind_frame(cx, locals, None, pattern, Value::Int(i))?;
        for f in body {
            cx.eval(f, &scope)?;
        }
    }
    Ok(Tail::Value(Value::Nil))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Env, print, read};
    use alloc::string::String;

    fn run(env: &Env, src: &str) -> core::result::Result<String, Error> {
        crate::mem::rearm();
        Ok(print(&crate::eval(&read(src)?, env)?))
    }

    #[test]
    fn internal_names_cannot_be_read() {
        for name in [STEP, SELF, BOX, MARK] {
            assert!(name.starts_with(' '), "{name}");
        }
        assert!(find_row(STEP).is_some());
    }

    fn find_row(name: &str) -> Option<&'static FormDef> {
        FORMS.iter().find(|d| d.name == name)
    }

    /// An error in the body, a `:when` or an inner seq leaves the cell pending; forcing it again
    /// resumes at the item that failed (the items before it are not run again).
    #[test]
    fn a_failing_step_resumes_where_it_stopped() {
        let env = Env::new();
        run(&env, "(def boom (atom true))").unwrap();
        run(&env, "(def seen (atom 0))").unwrap();
        run(
            &env,
            "(def s (for [x (range 6) :when (do (swap! seen inc) (if @boom (= x 4) true)) \
             :let [y (if (= x 4) (if @boom (/ 1 0) x) x)]] y))",
        )
        .unwrap();
        // The first cell skips 0..3 and fails at 4.
        assert_eq!(run(&env, "(first s)").unwrap_err().kind(), "eval");
        assert_eq!(run(&env, "@seen").as_deref(), Ok("5"));
        run(&env, "(reset! boom false)").unwrap();
        assert_eq!(run(&env, "s").as_deref(), Ok("(4 5)"));
        // Only 4 (again) and 5 ran the `:when`.
        assert_eq!(run(&env, "@seen").as_deref(), Ok("7"));
        // A failing body runs again at its item.
        run(&env, "(def k (atom 0))").unwrap();
        run(
            &env,
            "(def t (for [x [1 2]] (do (swap! k inc) (if (= @k 2) (/ 1 0) x))))",
        )
        .unwrap();
        assert_eq!(run(&env, "(first t)").as_deref(), Ok("1"));
        assert_eq!(run(&env, "(second t)").unwrap_err().kind(), "eval");
        assert_eq!(run(&env, "t").as_deref(), Ok("(1 2)"));
    }

    #[test]
    fn binding_vectors_are_checked_when_the_form_is_made() {
        let env = Env::new();
        for (src, want) in [
            ("(for [x] x)", "even number"),
            ("(for [:when true x [1]] x)", "binding before"),
            ("(for [x [1] :let [y]] y)", "even number"),
            ("(for [] 1)", "at least one binding"),
            ("(for x 1)", "binding vector"),
            ("(doseq [x [1] :until 1] x)", "Invalid 'doseq' keyword"),
            ("(dotimes [i 1 j 2] i)", "exactly 2 forms"),
            ("(dotimes [i nil] i)", "requires a number"),
        ] {
            match run(&env, src) {
                Err(Error::Eval(m)) => assert!(m.contains(want), "{src}: {m}"),
                other => panic!("{src}: {other:?}"),
            }
        }
        // `for` checks before it makes its closure; nothing runs.
        assert_eq!(run(&env, "(doseq [] 1 2)").as_deref(), Ok("2"));
        assert_eq!(run(&env, "(dotimes [i -3] (/ 1 0))").as_deref(), Ok("nil"));
    }

    #[test]
    fn a_too_deep_for_is_refused_before_it_is_built() {
        let mut body = Form::Int(1);
        for _ in 0..BUILT_MAX_DEPTH {
            body = Form::Vector(alloc::vec![body].into());
        }
        let args = [
            Form::Vector(
                (alloc::vec![Form::Symbol("x".into()), Form::Vector(alloc::vec![].into())]).into(),
            ),
            body,
        ];
        let env = Env::new();
        let r = sf_for(&args, &mut Cx::new(&env), &None);
        assert!(matches!(r, Err(Error::StackOverflow)));
    }

    #[test]
    fn body_closures_do_not_hold_the_rest_of_the_input() {
        let env = Env::new();
        // The scope a body closure captures holds level markers bound to nil, never a rest.
        run(&env, "(def fs (for [x (range 3)] (fn [] x)))").unwrap();
        assert_eq!(run(&env, "(map (fn [f] (f)) fs)").as_deref(), Ok("(0 1 2)"));
        let Some(Value::Lazy(_)) = env.var("fs").and_then(|v| v.root.borrow().clone()) else {
            panic!("fs")
        };
        let Ok(Value::Fn(c)) = crate::eval(&read("(first fs)").unwrap(), &env) else {
            panic!("first fs")
        };
        let mut frame = c.env().as_ref();
        while let Some(f) = frame {
            for (_, v) in f.bindings.borrow().iter() {
                assert!(!matches!(v, Value::Lazy(_)), "a body scope holds a seq");
            }
            frame = f.parent.as_ref();
        }
    }

    std::thread_local! {
        /// How many of the next `build` calls fail with `OutOfMemory` (this thread only).
        static FAIL_BUILD: core::cell::Cell<u32> = const { core::cell::Cell::new(0) };
    }

    /// `build`'s test hook: a failure after the body ran, as an out-of-memory there would be.
    pub(super) fn maybe_fail_build() -> Result<()> {
        FAIL_BUILD.with(|c| match c.get() {
            0 => Ok(()),
            n => {
                c.set(n - 1);
                Err(Error::OutOfMemory)
            }
        })
    }

    /// CLJ1-CF3 (the B3 merge review's MINOR 3): a failure after the body ran (building the cell
    /// ran out of memory) restarts from the body's value, so the body's side effect runs once per
    /// item, as in Clojure, however often the cell is retried.
    #[test]
    fn a_failure_after_the_body_does_not_run_the_body_again() {
        let env = Env::new();
        run(&env, "(def k (atom 0))").unwrap();
        run(
            &env,
            "(def t (for [x [1 2 3]] (do (swap! k inc) (* 10 x))))",
        )
        .unwrap();
        FAIL_BUILD.with(|c| c.set(2));
        assert_eq!(run(&env, "(first t)"), Err(Error::OutOfMemory));
        assert_eq!(run(&env, "(first t)"), Err(Error::OutOfMemory));
        assert_eq!(run(&env, "@k").as_deref(), Ok("1"));
        assert_eq!(run(&env, "(first t)").as_deref(), Ok("10"));
        assert_eq!(run(&env, "@k").as_deref(), Ok("1"));
        assert_eq!(run(&env, "t").as_deref(), Ok("(10 20 30)"));
        assert_eq!(run(&env, "@k").as_deref(), Ok("3"));
    }

    /// CLJ1-CF3 (MINOR 2): a name that a `for` pattern binds before its use is not captured from
    /// outside, so the step closure does not keep the caller's value under that name.
    #[test]
    fn a_rebound_name_is_not_captured() {
        let names = |src: &str| {
            let Form::List(f) = read(src).unwrap() else {
                panic!("{src}")
            };
            let [_, Form::Vector(b), body] = &f[..] else {
                panic!("{src}")
            };
            let mut out: Vec<String> = Vec::new();
            for_free_symbols(b, body, &mut |s| {
                out.push(s.to_string());
                Ok(())
            })
            .unwrap();
            out.sort();
            out.dedup();
            out
        };
        assert_eq!(
            names("(for [xs (partition 2 xs)] xs)"),
            Vec::<String>::new()
        );
        assert_eq!(names("(for [x xs y ys] [x y])"), ["ys"]);
        // `xs` in the second collection is the outer one: the third level binds it later.
        assert_eq!(names("(for [x (range 3) y xs xs [1]] [y xs])"), ["xs"]);
        assert_eq!(
            names("(for [x a :let [b (inc x)] :when (odd? b)] [b c])"),
            ["c", "inc", "odd?"]
        );
        // A pattern that is not a plain symbol binds nothing here: all of its symbols count.
        assert_eq!(names("(for [[p q] ps] [p q])"), ["p", "q"]);
        let env = Env::new();
        run(&env, "(defn f [xs] (for [xs (map inc xs)] xs))").unwrap();
        assert_eq!(run(&env, "(f [1 2 3])").as_deref(), Ok("(2 3 4)"));
        // The step closure's scope holds no `xs` from the caller.
        run(&env, "(def s (f [1 2 3]))").unwrap();
        let Some(Value::Lazy(l)) = env.var("s").and_then(|v| v.root.borrow().clone()) else {
            panic!("s")
        };
        let st = l.cell.borrow();
        let crate::value::LazyState::Pending {
            f: Value::Fn(c), ..
        } = &*st
        else {
            panic!("a pending cell")
        };
        let captured = c.env().as_ref().unwrap().bindings.borrow();
        assert!(captured.iter().all(|(n, _)| &**n != "xs"), "{captured:?}");
    }
}
