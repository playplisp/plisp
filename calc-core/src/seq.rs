//! The `seq` API (CONTRACTS §17.6, S-006): every lane walks collections only through it. Signatures
//! by T0c; bodies by lane J4, task CLJ1-T8. A lazy seq is realised one cell at a time, only when
//! an item (or the end) is asked for: `first`, `next`, `seq` and a `Walk` realise; `rest` of a
//! cell whose rest is a lazy seq returns it unrealised, as Clojure does.
use crate::eval::Cx;
use crate::printer::MAX_PRINT_DEPTH;
use crate::value::{LazySeq, LazyState, MAX_HOPS, MAX_VALUE_DEPTH, Realise};
use crate::{Error, Result, Value, lazy, mem};
use alloc::format;
use alloc::vec::Vec;

/// `nil` when `coll` is empty, else a `List` or a `Lazy` seq over its items. A map's items are its
/// entries as 2-element vectors `[k v]`, a string's are one-character strings. A non-seqable
/// value is eval error `Don't know how to create ISeq from: <type>`.
pub fn seq(cx: &mut Cx<'_>, coll: &Value) -> Result<Value> {
    match coll {
        Value::Nil => Ok(Value::Nil),
        Value::List(s) => Ok(if s.items().is_empty() {
            Value::Nil
        } else {
            coll.clone()
        }),
        Value::Lazy(_) => {
            if uncons(cx, coll, 0)?.is_none() {
                Ok(Value::Nil)
            } else {
                Ok(coll.clone())
            }
        }
        _ => {
            if uncons(cx, coll, 0)?.is_none() {
                Ok(Value::Nil)
            } else {
                Ok(Value::seq_at(coll.clone(), 0))
            }
        }
    }
}

/// The first item, `nil` for `nil` or an empty collection.
pub fn first(cx: &mut Cx<'_>, coll: &Value) -> Result<Value> {
    Ok(uncons(cx, coll, 0)?.map_or(Value::Nil, |(item, _, _)| item))
}

/// The items after the first: `()` when nothing is left. A lazy rest is returned unrealised.
pub fn rest(cx: &mut Cx<'_>, coll: &Value) -> Result<Value> {
    match uncons(cx, coll, 0)? {
        None => Value::list(Vec::new()),
        Some((_, c, at)) => cursor(cx, c, at, true),
    }
}

/// The items after the first: `nil` when nothing is left.
pub fn next(cx: &mut Cx<'_>, coll: &Value) -> Result<Value> {
    match uncons(cx, coll, 0)? {
        None => Ok(Value::Nil),
        Some((_, c, at)) => cursor(cx, c, at, false),
    }
}

/// `nil`, `List`, `Vector`, `Map`, `Set`, `Str`, `Lazy`.
pub fn is_seqable(v: &Value) -> bool {
    matches!(
        v,
        Value::Nil
            | Value::List(_)
            | Value::Vector(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::Str(_)
            | Value::Lazy(_)
    )
}

/// A walk over the items of a seqable value. It owns the head it was given and moves forward, so
/// realised cells behind it are freed (§17.6, head retention). Each item counts one eval step.
pub struct Walk {
    coll: Value,
    at: usize,
}

impl Walk {
    /// Takes ownership of the head (`core::mem::replace(&mut args[i], Value::Nil)`).
    pub fn new(_cx: &mut Cx<'_>, coll: Value) -> Result<Walk> {
        if !is_seqable(&coll) {
            return Err(not_seqable(&coll));
        }
        Ok(Walk { coll, at: 0 })
    }

    /// The next item, or `None` at the end. Runs `cx.step()` first (§18.4: low memory, cancel,
    /// busy).
    pub fn next_item(&mut self, cx: &mut Cx<'_>) -> Result<Option<Value>> {
        cx.step()?;
        match uncons(cx, &self.coll, self.at)? {
            None => {
                self.coll = Value::Nil;
                self.at = 0;
                Ok(None)
            }
            Some((item, c, at)) => {
                self.coll = c;
                self.at = at;
                Ok(Some(item))
            }
        }
    }
}

/// Every item of `coll`, eagerly, into a `Vec` that grows through `mem` (G12).
pub fn to_vec(cx: &mut Cx<'_>, coll: Value) -> Result<Vec<Value>> {
    let mut out = Vec::new();
    let known = match &coll {
        Value::List(s) | Value::Vector(s) => s.items().len(),
        Value::Set(s) => s.items().len(),
        Value::Map(m) => m.entries().len(),
        _ => 0,
    };
    mem::reserve_exact(&mut out, known)?;
    let mut walk = Walk::new(cx, coll)?;
    while let Some(v) = walk.next_item(cx)? {
        mem::reserve(&mut out, 1)?;
        out.push(v);
    }
    Ok(out)
}

/// Realise every lazy seq inside `v`, deeply (for `=` and map keys). Items nested deeper than
/// `MAX_VALUE_DEPTH` + 1 are not visited: `equiv` refuses that depth anyway. An infinite seq
/// never ends (the step hook can cancel it, the meter can stop it), as in Clojure.
pub fn realize_all(cx: &mut Cx<'_>, v: &Value) -> Result<()> {
    realize(cx, v, MAX_VALUE_DEPTH + 2, usize::MAX, false)
}

/// Clojure `=` on two values handed over by the caller (CLJ1-CF1 part 1): `Value::try_equiv`'s
/// walk, realising each lazy cell only when the walk reaches it and counting one eval step per
/// lazy cell entered (so cancel and the low-memory flag stop an endless comparison). The same
/// object is equal at once (`(= ones ones)`); an infinite seq against a finite one is `false`
/// once the finite side ends. The walk owns `a` and `b` and moves on, so a seq that nothing
/// else holds is freed behind it: comparing two long seqs needs no more heap than one cell each.
pub fn equiv(cx: &mut Cx<'_>, a: Value, b: Value) -> Result<bool> {
    crate::value::equiv_with(a, b, &mut CxRealise { cx })
}

/// The realising `Realise` of `equiv`.
struct CxRealise<'a, 'e> {
    cx: &'a mut Cx<'e>,
}

impl Realise for CxRealise<'_, '_> {
    fn realises(&self) -> bool {
        true
    }

    fn step(&mut self) -> Result<()> {
        self.cx.step()
    }

    /// `force` with the comparison's own Rust frames charged first: `COST_EQUIV_FORCE` for the
    /// frames between the `=` row and here, `COST_EQUIV_LEVEL` per nesting level above this cell.
    fn force(&mut self, l: &LazySeq, depth: usize) -> Result<()> {
        use crate::eval::{COST_EQUIV_FORCE, COST_EQUIV_LEVEL};
        let units = depth
            .saturating_mul(COST_EQUIV_LEVEL)
            .saturating_add(COST_EQUIV_FORCE);
        lazy::force(&mut self.cx.deeper(units)?, l)
    }

    /// The same charge for a level of realised values (CLJ1-CF3): a check only, nothing runs.
    fn level(&mut self, depth: usize) -> Result<()> {
        use crate::eval::{COST_EQUIV_FORCE, COST_EQUIV_LEVEL};
        let units = depth
            .saturating_mul(COST_EQUIV_LEVEL)
            .saturating_add(COST_EQUIV_FORCE);
        self.cx.deeper(units).map(|_| ())
    }
}

/// Items `realize_for_print` realises at most: every printed item takes at least 2 of the
/// `MAX_PRINT_CHARS` (1024) chars (§17.6).
pub const PRINT_ITEMS: usize = 512;

/// Realise what the print caps can show of `v` (§17.2, §17.6): at most `PRINT_ITEMS` items in
/// all, no deeper than `MAX_PRINT_DEPTH`, and inside atoms too (the printer shows their contents).
/// `eval` calls it on its result.
pub fn realize_for_print(cx: &mut Cx<'_>, v: &Value) -> Result<()> {
    realize(cx, v, MAX_PRINT_DEPTH + 1, PRINT_ITEMS, true)
}

/// The children still to visit in one container of a deep walk.
enum Kids {
    /// The items of a `List`, `Vector` or `Set` from index `at`.
    Items(Value, usize),
    /// The keys and values of a `Map`: entry `at / 2`, its key when `at` is even.
    Entries(Value, usize),
    /// A lazy seq, realised as the walk moves on.
    Seq(Walk),
    /// An atom's value, once.
    One(Option<Value>),
}

/// The children of `v`, if it has any that could hold a lazy seq. A string has none.
fn kids(cx: &mut Cx<'_>, v: &Value, atoms: bool) -> Result<Option<Kids>> {
    Ok(match v {
        Value::List(s) | Value::Vector(s) if !s.items().is_empty() => {
            Some(Kids::Items(v.clone(), 0))
        }
        Value::Set(s) if !s.items().is_empty() => Some(Kids::Items(v.clone(), 0)),
        Value::Map(m) if !m.entries().is_empty() => Some(Kids::Entries(v.clone(), 0)),
        Value::Lazy(l) => {
            // A cursor over a realised collection needs no realising: walk it as that collection.
            let cursor = match &*l.cell.try_borrow().map_err(|_| lazy::running())? {
                LazyState::At { coll, at } => match coll {
                    Value::List(_) | Value::Vector(_) | Value::Set(_) => {
                        Some(Some(Kids::Items(coll.clone(), *at)))
                    }
                    Value::Map(_) => Some(Some(Kids::Entries(coll.clone(), 2 * *at))),
                    Value::Str(_) => Some(None),
                    _ => None,
                },
                LazyState::Empty => Some(None),
                _ => None,
            };
            match cursor {
                Some(k) => k,
                None => Some(Kids::Seq(Walk::new(cx, v.clone())?)),
            }
        }
        Value::Atom(a) | Value::Transient(a) if atoms => a.try_borrow().ok().map(|x| Kids::One(Some(x.clone()))),
        Value::Obj(o) if atoms => match &**o {
            crate::value::Obj::Ex(e) => Some(Kids::One(Some(e.data.clone()))),
            crate::value::Obj::Regex(_) => None,
            crate::value::Obj::Place(p) => p.slot.try_borrow().ok().map(|x| Kids::One(Some(x.clone()))),
            crate::value::Obj::Chunk(_) => None,
            // The printer shows only its name.
            crate::value::Obj::Inst(_) => None,
        },
        _ => None,
    })
}

/// The next child of `k`, or `None` when it has no more. A lazy seq's walk counts one eval step
/// per item (`Walk`, and `cx.call` in each realisation). Items of realised collections count no
/// step: that walk allocates nothing and realises nothing, and the print walk is bounded by
/// `PRINT_ITEMS`, so a result with no lazy seq in it costs no steps (the §18 tests count them).
fn next_kid(cx: &mut Cx<'_>, k: &mut Kids) -> Result<Option<Value>> {
    match k {
        Kids::Items(c, at) => {
            let item = match c {
                Value::List(s) | Value::Vector(s) => s.items().get(*at).cloned(),
                Value::Set(s) => s.items().get(*at).cloned(),
                _ => None,
            };
            *at += 1;
            Ok(item)
        }
        Kids::Entries(c, at) => {
            let item = match c {
                Value::Map(m) => m
                    .entries()
                    .get(*at / 2)
                    .map(|(k, v)| if *at % 2 == 0 { k.clone() } else { v.clone() }),
                _ => None,
            };
            *at += 1;
            Ok(item)
        }
        Kids::Seq(w) => w.next_item(cx),
        Kids::One(v) => Ok(v.take()),
    }
}

/// Open containers kept on the Rust stack before the walk's stack spills to the heap.
const INLINE_LEVELS: usize = 4;

/// The open containers of a deep walk, innermost last: the first `INLINE_LEVELS` in place, the
/// rest in a `mem`-checked `Vec`. Most results nest less than that, so walking them allocates
/// nothing.
struct Levels {
    inline: [Kids; INLINE_LEVELS],
    more: Vec<Kids>,
    len: usize,
}

impl Levels {
    fn new() -> Levels {
        Levels {
            inline: [const { Kids::One(None) }; INLINE_LEVELS],
            more: Vec::new(),
            len: 0,
        }
    }

    fn push(&mut self, k: Kids) -> Result<()> {
        if self.len < INLINE_LEVELS {
            self.inline[self.len] = k;
        } else {
            mem::reserve(&mut self.more, 1)?;
            self.more.push(k);
        }
        self.len += 1;
        Ok(())
    }

    fn top(&mut self) -> Option<&mut Kids> {
        match self.len {
            0 => None,
            n if n <= INLINE_LEVELS => Some(&mut self.inline[n - 1]),
            _ => self.more.last_mut(),
        }
    }

    /// Close the innermost container (its handles drop now).
    fn pop(&mut self) {
        if self.len > INLINE_LEVELS {
            self.more.pop();
        } else if self.len > 0 {
            self.inline[self.len - 1] = Kids::One(None);
        }
        self.len = self.len.saturating_sub(1);
    }
}

/// The deep walk behind `realize_all` and `realize_for_print`: depth first and iterative (one
/// `Kids` per open container, at most `max_depth` of them), visiting at most `budget` children in
/// all.
fn realize(cx: &mut Cx<'_>, v: &Value, max_depth: usize, budget: usize, atoms: bool) -> Result<()> {
    let Some(k) = kids(cx, v, atoms)? else {
        return Ok(());
    };
    let mut levels = Levels::new();
    levels.push(k)?;
    let mut left = budget;
    while left > 0 {
        let Some(top) = levels.top() else {
            break;
        };
        match next_kid(cx, top)? {
            None => levels.pop(),
            Some(item) => {
                left -= 1;
                if levels.len < max_depth {
                    if let Some(k) = kids(cx, &item, atoms)? {
                        levels.push(k)?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// The item at cursor (`coll`, `at`) and the cursor after it, or `None` at the end. `at` is an
/// index for `List`/`Vector`/`Map`/`Set`, a byte offset for `Str`, and 0 for a `Lazy`.
fn uncons(cx: &mut Cx<'_>, coll: &Value, at: usize) -> Result<Option<(Value, Value, usize)>> {
    let mut coll = coll.clone();
    let mut at = at;
    // A realised `At` cell names its collection: follow it (realised seqs never chain more than
    // one; the bound, the readers' one cap, only stops a pathological loop).
    for _ in 0..MAX_HOPS {
        match &coll {
            Value::Nil => return Ok(None),
            Value::List(s) | Value::Vector(s) => {
                return Ok(s.items().get(at).map(|v| (v.clone(), coll.clone(), at + 1)));
            }
            Value::Set(s) => {
                return Ok(s.items().get(at).map(|v| (v.clone(), coll.clone(), at + 1)));
            }
            Value::Map(m) => {
                return match m.entries().get(at) {
                    None => Ok(None),
                    Some((k, v)) => {
                        let mut e = Vec::new();
                        mem::reserve_exact(&mut e, 2)?;
                        e.push(k.clone());
                        e.push(v.clone());
                        Ok(Some((Value::vector(e)?, coll.clone(), at + 1)))
                    }
                };
            }
            Value::Str(s) => {
                let Some(c) = s.get(at..).and_then(|r| r.chars().next()) else {
                    return Ok(None);
                };
                return Ok(Some((Value::Char(c), coll.clone(), at + c.len_utf8())));
            }
            Value::Lazy(l) => {
                lazy::force(cx, l)?;
                let next = match &*l.cell.borrow() {
                    LazyState::Empty => return Ok(None),
                    LazyState::Cons { first, rest } => {
                        return Ok(Some((first.clone(), rest.clone(), 0)));
                    }
                    LazyState::At { coll, at } => (coll.clone(), *at),
                    // `force` returned `Ok`, so the cell is realised; a cell still busy is
                    // being realised further up.
                    LazyState::Pending { .. } | LazyState::Running => {
                        return Err(lazy::running());
                    }
                };
                (coll, at) = next;
            }
            // A chunk's items, then its rest (CADR-0175): no allocation per item.
            Value::Obj(_) if coll.as_chunk().is_some() => {
                #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
                let c = coll.as_chunk().expect("checked");
                if let Some(v) = c.items.get(at) {
                    return Ok(Some((v.clone(), coll.clone(), at + 1)));
                }
                let rest = c.rest.clone();
                (coll, at) = (rest, 0);
            }
            other => return Err(not_seqable(other)),
        }
    }
    Err(Error::StackOverflow)
}

/// The cursor (`coll`, `at`) as a seq value: `()` (`empty_list`, for `rest`) or `nil` (for
/// `next`) when it is at the end. A lazy `coll` (the rest of a cons cell) is returned unrealised
/// by `rest`, and realised by `next` (`seq` of it). A collection cursor is checked by length:
/// nothing is copied or realised.
fn cursor(cx: &mut Cx<'_>, coll: Value, at: usize, empty_list: bool) -> Result<Value> {
    let end = match &coll {
        Value::Lazy(_) if at == 0 => {
            return if empty_list { Ok(coll) } else { seq(cx, &coll) };
        }
        Value::Lazy(_) => uncons(cx, &coll, at)?.is_none(),
        // Past a chunk's items, the cursor is its rest.
        Value::Obj(_) if coll.as_chunk().is_some() => {
            #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
            let c = coll.as_chunk().expect("checked");
            if at >= c.items.len() {
                let rest = c.rest.clone();
                return cursor(cx, rest, 0, empty_list);
            }
            false
        }
        Value::Nil => true,
        Value::List(s) | Value::Vector(s) => at >= s.items().len(),
        Value::Set(s) => at >= s.items().len(),
        Value::Map(m) => at >= m.entries().len(),
        Value::Str(s) => at >= s.len(),
        other => return Err(not_seqable(other)),
    };
    if end {
        return if empty_list {
            Value::list(Vec::new())
        } else {
            Ok(Value::Nil)
        };
    }
    Ok(Value::seq_at(coll, at))
}

/// Clojure's name for the type of `v`, for error messages.
pub(crate) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Nil => "nil",
        Value::Bool(_) => "java.lang.Boolean",
        Value::Int(_) => "java.lang.Long",
        Value::BigInt(_) => "clojure.lang.BigInt",
        Value::Ratio(_) => "clojure.lang.Ratio",
        Value::Decimal(_) => "java.math.BigDecimal",
        Value::Double(_) => "java.lang.Double",
        Value::List(_) => "clojure.lang.PersistentList",
        Value::Vector(_) => "clojure.lang.PersistentVector",
        Value::Builtin(_) | Value::Fn(_) => "clojure.lang.IFn",
        Value::Var(_) => "clojure.lang.Var",
        Value::Atom(_) => "clojure.lang.Atom",
        Value::Transient(c) => match c.try_borrow().as_deref() {
            Ok(Value::Map(_)) => "clojure.lang.PersistentArrayMap$TransientArrayMap",
            Ok(Value::Set(_)) => "clojure.lang.PersistentHashSet$TransientHashSet",
            _ => "clojure.lang.PersistentVector$TransientVector",
        },
        Value::Str(_) => "java.lang.String",
        Value::Char(_) => "java.lang.Character",
        Value::Keyword(_) => "clojure.lang.Keyword",
        Value::Symbol(_) => "clojure.lang.Symbol",
        Value::Map(m) if m.comparator().is_some() => "clojure.lang.PersistentTreeMap",
        Value::Map(_) => "clojure.lang.PersistentArrayMap",
        Value::Set(s) if s.comparator().is_some() => "clojure.lang.PersistentTreeSet",
        Value::Set(_) => "clojure.lang.PersistentHashSet",
        Value::Lazy(_) => "clojure.lang.LazySeq",
        Value::Obj(o) => match &**o {
            crate::value::Obj::Regex(_) => "java.util.regex.Pattern",
            crate::value::Obj::Ex(_) => "java.lang.Throwable",
            crate::value::Obj::Place(p) if p.kind.get() == crate::value::PlaceKind::Volatile => "clojure.lang.Volatile",
            crate::value::Obj::Place(_) => "clojure.lang.Delay",
            crate::value::Obj::Chunk(_) => "clojure.lang.ArrayChunk",
            // Its own name is `Value::tag`; `type` and protocols read that first.
            crate::value::Obj::Inst(_) => "java.lang.Object",
        },
    }
}

pub(crate) fn not_seqable(v: &Value) -> Error {
    Error::Eval(format!(
        "Don't know how to create ISeq from: {}",
        type_name(v)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Env, print};
    use alloc::vec;

    fn v(items: Vec<Value>) -> Value {
        Value::vector(items).unwrap()
    }

    #[test]
    fn eager_stubs_walk_every_collection() {
        let env = Env::new();
        let cx = &mut Cx::new(&env);
        let vec3 = v(vec![Value::Int(1), Value::Int(2), Value::Int(3)]);
        assert_eq!(first(cx, &vec3), Ok(Value::Int(1)));
        // A cursor prints as a list since CLJ1-T3 (before: the placeholder `#<lazy>`).
        assert_eq!(print(&rest(cx, &vec3).unwrap()), "(2 3)");
        let r = rest(cx, &vec3).unwrap();
        assert_eq!(first(cx, &r), Ok(Value::Int(2)));
        let n1 = next(cx, &vec3).unwrap();
        let rr = next(cx, &n1).unwrap();
        assert_eq!(first(cx, &rr), Ok(Value::Int(3)));
        assert_eq!(next(cx, &rr), Ok(Value::Nil));
        assert_eq!(rest(cx, &rr), Value::list(vec![]));
        assert_eq!(seq(cx, &v(vec![])), Ok(Value::Nil));
        assert_eq!(seq(cx, &Value::Nil), Ok(Value::Nil));
        assert_eq!(first(cx, &Value::Nil), Ok(Value::Nil));
        // Maps yield [k v] entries, strings one-character strings, in order.
        let m = Value::map(vec![(Value::keyword_static("a"), Value::Int(1))]).unwrap();
        assert_eq!(
            first(cx, &m),
            Ok(v(vec![Value::keyword_static("a"), Value::Int(1)]))
        );
        let s = Value::string("hé!");
        assert_eq!(
            to_vec(cx, s),
            Ok(vec![
                Value::Char('h'),
                Value::Char('é'),
                Value::Char('!')
            ])
        );
        let set = Value::set(vec![Value::Int(5)]).unwrap();
        assert_eq!(to_vec(cx, set), Ok(vec![Value::Int(5)]));
        // A realised cons cell walks too; an unrealised one whose thunk is not callable fails.
        let c = Value::cons(Value::Int(0), vec3.clone()).unwrap();
        assert_eq!(to_vec(cx, c).unwrap().len(), 4);
        let pending = Value::lazy(Value::Nil, vec![]);
        assert_eq!(first(cx, &pending).unwrap_err().kind(), "eval");
        assert_eq!(seq(cx, &Value::Int(1)).unwrap_err().kind(), "eval");
        assert!(is_seqable(&Value::Nil) && !is_seqable(&Value::Int(1)));
    }

    // ---- CLJ1-T8: lazy bodies ------------------------------------------------------------------

    fn run(env: &Env, src: &str) -> core::result::Result<alloc::string::String, Error> {
        mem::rearm();
        Ok(print(&crate::eval(&crate::read(src)?, env)?))
    }

    /// An `Env` with `tcons` = the test-only row `plisp.lazy/test-cons` (`cons` is CLJ1-T12's).
    fn env_with_cons() -> Env {
        let env = Env::new();
        env.intern("tcons", Value::Builtin("plisp.lazy/test-cons"));
        env
    }

    fn root(env: &Env, name: &str) -> Value {
        env.var(name).unwrap().root.borrow().clone().unwrap()
    }

    fn pending(v: &Value) -> bool {
        matches!(v, Value::Lazy(l) if matches!(&*l.cell.borrow(), LazyState::Pending { .. }))
    }

    #[test]
    fn rest_leaves_a_lazy_rest_unrealised_and_next_realises_it() {
        let env = env_with_cons();
        run(&env, "(def c (atom 0))").unwrap();
        run(&env, "(def tail (lazy-seq (swap! c inc) [2]))").unwrap();
        let cell = Value::cons(Value::Int(1), root(&env, "tail")).unwrap();
        let cx = &mut Cx::new(&env);
        let r = rest(cx, &cell).unwrap();
        assert!(pending(&r), "rest must not realise");
        assert_eq!(run(&env, "@c").as_deref(), Ok("0"));
        let n = next(cx, &cell).unwrap();
        assert_eq!(print(&n), "(2)");
        assert_eq!(run(&env, "@c").as_deref(), Ok("1"));
        // An empty lazy rest: `rest` gives it as is (unrealised, it prints `(...`), `next` gives
        // nil (and realises it, so it prints `()` from then on).
        run(&env, "(def e (lazy-seq nil))").unwrap();
        let cell = Value::cons(Value::Int(1), root(&env, "e")).unwrap();
        assert_eq!(print(&rest(cx, &cell).unwrap()), "(...");
        assert_eq!(next(cx, &cell), Ok(Value::Nil));
        assert_eq!(print(&rest(cx, &cell).unwrap()), "()");
        // Collection cursors: checked by length, nothing copied.
        let m = Value::map(vec![(Value::Int(1), Value::Int(2))]).unwrap();
        assert_eq!(rest(cx, &m), Value::list(vec![]));
        assert_eq!(next(cx, &m), Ok(Value::Nil));
        assert_eq!(print(&rest(cx, &Value::string("ab")).unwrap()), r"(\b)");
    }

    #[test]
    fn print_realises_an_infinite_seq_up_to_the_caps() {
        let env = env_with_cons();
        run(&env, "(defn nat [n] (lazy-seq (tcons n (nat (inc n)))))").unwrap();
        let s = run(&env, "(nat 0)").unwrap();
        assert!(s.starts_with("(0 1 2 3 "), "{s}");
        assert!(s.ends_with("..."), "{s}");
        assert!(s.len() <= crate::printer::MAX_PRINT_CHARS, "{}", s.len());
        // At most PRINT_ITEMS cells were realised.
        run(&env, "(def n0 (nat 0))").unwrap();
        let n0 = root(&env, "n0");
        realize_for_print(&mut Cx::new(&env), &n0).unwrap();
        let mut cur = n0;
        let mut realised = 0;
        while let Value::Lazy(l) = cur.clone() {
            let next = match &*l.cell.borrow() {
                LazyState::Cons { rest, .. } => rest.clone(),
                _ => break,
            };
            realised += 1;
            cur = next;
        }
        assert_eq!(realised, PRINT_ITEMS);
        // Infinitely nested (each item holds the next seq): bounded by the depth cap.
        run(&env, "(defn nest [n] (lazy-seq [n (nest (inc n))]))").unwrap();
        let s = run(&env, "(nest 0)").unwrap();
        assert!(s.starts_with("(0 (1 (2 "), "{s}");
        assert!(s.contains('#'), "{s}");
        // Inside a vector, a map value and an atom.
        assert_eq!(run(&env, "[(lazy-seq [1])]").as_deref(), Ok("[(1)]"));
        assert_eq!(
            run(&env, "(atom (lazy-seq [1]))").as_deref(),
            Ok("#atom[(1)]")
        );
    }

    #[test]
    fn the_self_referencing_ones_is_a_one_cell_cycle() {
        // gc-memo §1.2, T-L5's shape: after realising, `ones` is `Cons { 1, ones }`; its thunk is
        // gone (rule 2 of the `force` invariant).
        let env = env_with_cons();
        run(&env, "(def ones (lazy-seq (tcons 1 ones)))").unwrap();
        let s = run(&env, "ones").unwrap();
        assert!(s.starts_with("(1 1 1 1 "), "{s}");
        let ones = root(&env, "ones");
        let Value::Lazy(l) = &ones else {
            panic!("{ones:?}")
        };
        match &*l.cell.borrow() {
            LazyState::Cons { first, rest } => {
                assert_eq!(*first, Value::Int(1));
                let Value::Lazy(r) = rest else {
                    panic!("{rest:?}")
                };
                assert!(core::ptr::eq(&**r, &**l), "rest is ones itself");
            }
            other => panic!("{other:?}"),
        }
        // Break the cycle so the test does not leak.
        *l.cell.borrow_mut() = LazyState::Empty;
    }

    #[test]
    fn realize_all_is_deep_and_feeds_equals() {
        let env = env_with_cons();
        assert_eq!(
            run(&env, "(= [(lazy-seq [(lazy-seq [1])])] [[[1]]])").as_deref(),
            Ok("true")
        );
        assert_eq!(
            run(&env, "(= (lazy-seq [1 2]) [1 3])").as_deref(),
            Ok("false")
        );
        let m = Value::map(vec![(
            Value::keyword_static("k"),
            Value::lazy(root(&env, "tcons"), vec![Value::Int(1), Value::Nil]),
        )])
        .unwrap();
        realize_all(&mut Cx::new(&env), &m).unwrap();
        assert_eq!(print(&m), "{:k (1)}");
        // A set item and a map key are realised before they are stored (eval_data).
        assert_eq!(run(&env, "#{(lazy-seq [1])}").as_deref(), Ok("#{(1)}"));
    }

    // ---- CLJ1-CF1 part 1: `=` walks lazy arguments item by item ----------------------------------

    #[test]
    fn equiv_walks_lazy_arguments_item_by_item() {
        let env = env_with_cons();
        run(&env, "(def ones (lazy-seq (tcons 1 ones)))").unwrap();
        run(&env, "(defn nat [n] (lazy-seq (tcons n (nat (inc n)))))").unwrap();
        // The same object: equal at once (before CF1: ran until cancel).
        assert_eq!(run(&env, "(= ones ones)").as_deref(), Ok("true"));
        // Infinite against finite, both orders: false once the finite side ends.
        assert_eq!(
            run(
                &env,
                "[(= (nat 0) [0 1]) (= [0 1] (nat 0)) (= ones [1 1]) (= [1 1 1] ones)]"
            )
            .as_deref(),
            Ok("[false false false false]")
        );
        // Nested, and through a map value.
        assert_eq!(
            run(&env, "[(= [(nat 0)] [[0 1]]) (= {:a (nat 0)} {:a [0]})]").as_deref(),
            Ok("[false false]")
        );
        // A shared tail is equal when the walks meet (Clojure walks it forever).
        assert_eq!(run(&env, "(= (lazy-seq ones) ones)").as_deref(), Ok("true"));
        // Finite seqs, every arity.
        assert_eq!(
            run(
                &env,
                "[(= (lazy-seq [1 2])) (= [1 2] (lazy-seq [1 2]) '(1 2))]"
            )
            .as_deref(),
            Ok("[true true]")
        );
        // An error in a cell the walk reaches propagates; one it does not reach is not run.
        assert_eq!(
            run(&env, "(= (tcons 1 (lazy-seq (/ 1 0))) [1 3])")
                .unwrap_err()
                .kind(),
            "eval"
        );
        assert_eq!(
            run(&env, "(= (tcons 1 (lazy-seq (/ 1 0))) [2 3])").as_deref(),
            Ok("false")
        );
    }

    #[test]
    fn equiv_of_two_endless_seqs_counts_steps_and_stops() {
        let env = env_with_cons();
        let polls = alloc::rc::Rc::new(core::cell::Cell::new(0u32));
        let p = polls.clone();
        env.set_hooks(
            alloc::rc::Rc::new(move || {
                p.set(p.get() + 1);
                p.get() > 4
            }),
            alloc::rc::Rc::new(|| {}),
        );
        let cancelled = Error::Eval("cancelled".into());
        run(&env, "(defn nat [n] (lazy-seq (tcons n (nat (inc n)))))").unwrap();
        assert_eq!(run(&env, "(= (nat 0) (nat 0))").unwrap_err(), cancelled);
        // Two separate cycles, realised already: the walk realises nothing, but still counts a
        // step per lazy cell, so it can be cancelled.
        run(&env, "(def o1 (lazy-seq (tcons 1 o1)))").unwrap();
        run(&env, "(def o2 (lazy-seq (tcons 1 o2)))").unwrap();
        run(&env, "[(first o1) (first o2)]").unwrap();
        polls.set(0);
        assert_eq!(run(&env, "(= o1 o2)").unwrap_err(), cancelled);
        env.clear_hooks();
        // The low-memory flag stops it too (§18.4), from inside the walk.
        let (o1, o2) = (root(&env, "o1"), root(&env, "o2"));
        mem::force_low(true);
        let r = equiv(&mut Cx::new(&env), o1, o2);
        mem::force_low(false);
        assert_eq!(r, Err(Error::OutOfMemory));
        // The non-realising walk (map keys, set items) never realises.
        let pend = Value::lazy(
            Value::Builtin("plisp.lazy/test-cons"),
            vec![Value::Int(1), Value::Nil],
        );
        let one = Value::vector(vec![Value::Int(1)]).unwrap();
        assert!(!pend.equiv(&one));
        assert!(pending(&pend));
        assert_eq!(equiv(&mut Cx::new(&env), pend.clone(), one), Ok(true));
        assert!(!pending(&pend));
    }

    /// Head retention (§17.6): the walk is the only holder of each head, so comparing two
    /// 20,000-item seqs needs a few cells of heap, not the 20,000 of either side.
    #[test]
    fn equiv_holds_neither_head() {
        let env = Env::new();
        mem::scoped(|| {
            let before = mem::in_use();
            mem::reset_peak();
            assert_eq!(
                run(&env, "(= (range 20000) (map inc (range -1 19999)))").as_deref(),
                Ok("true")
            );
            let used = mem::peak().saturating_sub(before);
            assert!(used < 16 * 1024, "peak {used} B");
        });
    }

    #[test]
    fn seq_row_checks_its_arity() {
        let env = Env::new();
        assert_eq!(
            run(&env, "(seq)").unwrap_err(),
            Error::Eval("Wrong number of args (0) passed to: seq".into())
        );
        assert_eq!(run(&env, "(seq [1] [2])").unwrap_err().kind(), "eval");
        assert_eq!(run(&env, "(seq \"ab\")").as_deref(), Ok(r"(\a \b)"));
    }
}
