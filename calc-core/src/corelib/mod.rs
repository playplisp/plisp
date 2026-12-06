//! Core functions: the registry (CONTRACTS §17.3, §17.7, clj-apps-1 T0c). Contracts lane. A lane
//! adds rows to its own file's `FNS` table and never edits this file, `eval.rs` or `numbers.rs`.
//!
//! `Value::Builtin(&'static str)` holds a row's `name` (a pointer into the table); `by_builtin`
//! finds the row again. A row whose name contains `/` and is not `/` itself is **internal** in
//! `TABLES` (`"plisp.lazy/map-step"`): `cx.call` and `Value::lazy` can use it, no symbol resolves
//! to it. `NATIVE_NS` rows carry their qualified name (`"clojure.string/join"`).
//!
//! **Rules for a row (§17.3, §18.5).** Check your own arity (`arity_err`) and types (eval
//! errors). A loop over input calls `cx.step()?` once per item (`seq::Walk` and `cx.call` do it
//! already). A collection whose size the input controls reserves through `mem` first. Stack: a
//! row's frame is covered by `eval::COST_BUILTIN` / `eval::COST_CX_CALL` up to
//! `eval::BUILTIN_FRAME` bytes (thumbv8m release); a row with a bigger frame that calls back into
//! `cx` must keep its own recursion shallow and say so in its REPORT.
use crate::eval::Cx;
use crate::{Error, Result, Value};
use alloc::format;

pub mod base;
pub mod cmp;
pub mod coll;
pub mod collmore;
pub mod errors;
pub mod fns;
pub mod html;
pub mod lazy;
pub mod maps;
pub mod multi;
pub mod proto;
pub mod numsmore;
pub mod state;
pub mod textmore;
pub mod setwalk;
pub mod xform;
pub mod meta;
pub mod vars;
pub mod nsfns;
pub mod output;
pub mod repl;
pub mod random;
pub mod transients;
pub mod math;
pub mod ray;
pub mod regexfn;
pub mod seqfn;
pub mod seqmore;
pub mod sorted;
pub mod string_ns;
pub mod text;
pub mod types;

/// A core function: gets the evaluated arguments; it may take values out of `args` (leaving
/// `Nil`) so a walk can drop a seq's head.
pub type NativeFn = fn(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value>;

/// One registry row.
pub struct CoreFn {
    pub name: &'static str,
    pub f: NativeFn,
}

/// A native namespace (`clojure.string`): rows with qualified names.
pub struct NativeNs {
    pub name: &'static str,
    pub fns: &'static [CoreFn],
}

/// Every `clojure.core` table, in lookup order.
pub const TABLES: &[&[CoreFn]] = &[
    base::FNS,
    maps::FNS,
    random::FNS,
    transients::FNS,
    coll::FNS,
    lazy::FNS,
    seqfn::FNS,
    seqmore::FNS,
    sorted::FNS,
    multi::FNS,
    proto::FNS,
    collmore::FNS,
    numsmore::FNS,
    state::FNS,
    textmore::FNS,
    xform::FNS,
    meta::FNS,
    vars::FNS,
    nsfns::FNS,
    fns::FNS,
    cmp::FNS,
    types::FNS,
    math::FNS,
    text::FNS,
    errors::FNS,
    output::FNS,
    regexfn::FNS,
    repl::CORE_FNS,
];

/// The native namespaces.
pub const NATIVE_NS: &[NativeNs] = &[
    NativeNs {
        name: "clojure.string",
        fns: string_ns::FNS,
    },
    // The raycaster plisp.game draws first-person views with (DDT1; CADR proposed).
    NativeNs {
        name: "plisp.ray",
        fns: ray::FNS,
    },
    // The hiccup renderer of plisp.html, in Rust (plisp-edge/html.clj is the reference).
    NativeNs {
        name: "plisp.html.native",
        fns: html::FNS,
    },
    // Native modules, through the host (CADR-0203; calc_core::native).
    NativeNs {
        name: "plisp.native",
        fns: crate::native::FNS,
    },
    // Host functions per instance, from the program that embeds p'lisp (LIB1, CADR-0225; calc_core::host).
    NativeNs {
        name: "plisp.embed",
        fns: crate::host::FNS,
    },
    // What `defmulti` and `defmethod` expand to (CORE-7 B10, CADR-0150).
    NativeNs {
        name: "plisp.multi",
        fns: multi::NS_FNS,
    },
    // What `defprotocol` and `extend` expand to (CADR-0172).
    NativeNs {
        name: "plisp.proto",
        fns: proto::NS_FNS,
    },
    NativeNs {
        name: "plisp.vars",
        fns: vars::NS_FNS,
    },
    // CORE-7 extras.
    NativeNs {
        name: "clojure.set",
        fns: setwalk::SET_FNS,
    },
    NativeNs {
        name: "clojure.walk",
        fns: setwalk::WALK_FNS,
    },
    // What `delay` expands to (CORE-7 B5).
    NativeNs {
        name: "plisp.state",
        fns: state::NS_FNS,
    },
    // The REPL comforts (`doc` `apropos` `pst` …), and what their macros expand to.
    NativeNs {
        name: "clojure.repl",
        fns: repl::FNS,
    },
    NativeNs {
        name: "plisp.repl",
        fns: repl::NS_FNS,
    },
    // The tokenizer of the Calculator's editor (CLC1-T5, CADR-0117).
    NativeNs {
        name: "plisp.reader",
        fns: crate::tokens::FNS,
    },
];

fn rows() -> impl Iterator<Item = &'static CoreFn> {
    TABLES.iter().flat_map(|t| t.iter())
}

fn native_rows() -> impl Iterator<Item = &'static CoreFn> {
    NATIVE_NS.iter().flat_map(|n| n.fns.iter())
}

/// True for a native namespace (`clojure.string` …).
pub(crate) fn is_native_ns(name: &str) -> bool {
    NATIVE_NS.iter().any(|n| n.name == name)
}

/// True for an internal row name (contains `/`, is not `/`).
pub fn is_internal(name: &str) -> bool {
    name != "/" && name.contains('/')
}

/// The unqualified `clojure.core` row `name` (internal rows are skipped).
///
/// `ns::resolve_global` asks for every core name a form uses, each time it runs. A cache keyed by
/// the name's address (a symbol in code keeps its text) remembers the row; a hit is checked
/// against the row's own name, so a stale slot is only a miss (runtime roadmap 3.3).
pub fn core(name: &str) -> Option<&'static CoreFn> {
    use core::sync::atomic::Ordering::Relaxed;
    if is_internal(name) {
        return None;
    }
    let slot = &CORE_CACHE[(name.as_ptr() as usize >> 2) % CORE_CACHE.len()];
    let code = slot.load(Relaxed);
    if code != 0
        && let Some(r) = row_at(code - 1)
        && r.name == name
        && !is_internal(r.name)
    {
        return Some(r);
    }
    for (t, table) in TABLES.iter().enumerate() {
        if let Some(i) = table.iter().position(|r| r.name == name) {
            slot.store(((t as u32) << 16 | i as u32) + 1, Relaxed);
            return Some(&table[i]);
        }
    }
    None
}

/// `core`'s cache, as `BUILTIN_CACHE`.
static CORE_CACHE: [core::sync::atomic::AtomicU32; 128] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 128];

/// The row `name` of native namespace `ns` (`native("clojure.string", "join")`).
pub fn native(ns: &str, name: &str) -> Option<&'static CoreFn> {
    let n = NATIVE_NS.iter().find(|n| n.name == ns)?;
    n.fns.iter().find(|r| {
        r.name
            .strip_prefix(ns)
            .and_then(|rest| rest.strip_prefix('/'))
            == Some(name)
    })
}

/// The row behind `Value::Builtin(name)`: pointer compare first, then text. Searches `TABLES`
/// (internal rows included) and `NATIVE_NS`.
///
/// Every call of a core function comes here, and a scan of ~300 rows was about 5% of a game's
/// frame (runtime roadmap 3.3). A small cache keyed by the name's address remembers where the row
/// is; a hit is checked against the row itself, so a stale or raced slot is only a miss.
pub fn by_builtin(name: &str) -> Option<&'static CoreFn> {
    use core::sync::atomic::Ordering::Relaxed;
    let same =
        |r: &CoreFn| ::core::ptr::eq(r.name.as_ptr(), name.as_ptr()) && r.name.len() == name.len();
    let slot = &BUILTIN_CACHE[(name.as_ptr() as usize >> 2) % BUILTIN_CACHE.len()];
    let code = slot.load(Relaxed);
    if code != 0
        && let Some(r) = row_at(code - 1)
        && same(r)
    {
        return Some(r);
    }
    let tables = TABLES.iter().chain(NATIVE_NS.iter().map(|n| &n.fns));
    for (t, table) in tables.enumerate() {
        if let Some(i) = table.iter().position(same) {
            slot.store(((t as u32) << 16 | i as u32) + 1, Relaxed);
            return Some(&table[i]);
        }
    }
    rows()
        .find(|r| r.name == name)
        .or_else(|| native_rows().find(|r| r.name == name))
}

/// `by_builtin`'s cache: (table << 16 | row) + 1 per slot, 0 when empty. The tables after
/// `TABLES` are the `NATIVE_NS` ones, in order.
static BUILTIN_CACHE: [core::sync::atomic::AtomicU32; 64] =
    [const { core::sync::atomic::AtomicU32::new(0) }; 64];

/// The row a cache code names, if it still names one.
fn row_at(code: u32) -> Option<&'static CoreFn> {
    let (t, i) = ((code >> 16) as usize, (code & 0xffff) as usize);
    match TABLES.get(t) {
        Some(table) => table.get(i),
        None => NATIVE_NS.get(t - TABLES.len())?.fns.get(i),
    }
}

/// `Wrong number of args (n) passed to: name`.
pub fn arity_err(name: &str, n: usize) -> Error {
    Error::Eval(format!("Wrong number of args ({n}) passed to: {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// CONTRACTS §17.3: one name may not appear twice among all core-function tables and native
    /// namespaces (and no two native namespaces share a name).
    #[test]
    fn registry_core_fn_names_are_unique() {
        let all: Vec<&str> = rows().chain(native_rows()).map(|r| r.name).collect();
        for (i, a) in all.iter().enumerate() {
            assert!(
                !all[..i].contains(a),
                "core function `{a}` is defined twice"
            );
        }
        let nss: Vec<&str> = NATIVE_NS.iter().map(|n| n.name).collect();
        for (i, a) in nss.iter().enumerate() {
            assert!(
                !nss[..i].contains(a),
                "native namespace `{a}` is defined twice"
            );
        }
    }

    #[test]
    fn registry_native_rows_are_qualified_by_their_namespace() {
        for n in NATIVE_NS {
            for r in n.fns {
                let rest = r
                    .name
                    .strip_prefix(n.name)
                    .and_then(|x| x.strip_prefix('/'));
                assert!(
                    rest.is_some_and(|x| !x.is_empty()),
                    "`{}` in {} is not `{}/<name>`",
                    r.name,
                    n.name,
                    n.name
                );
            }
        }
    }

    #[test]
    fn registry_lookups() {
        let plus = core("+").expect("+");
        assert_eq!(plus.name, "+");
        assert!(::core::ptr::eq(by_builtin(plus.name).unwrap(), plus));
        // Text fallback: a `&'static str` that is not the row's own pointer.
        let other: &'static str =
            alloc::boxed::Box::leak(alloc::string::String::from("+").into_boxed_str());
        assert!(::core::ptr::eq(by_builtin(other).unwrap(), plus));
        assert!(core("nope").is_none());
        assert!(core("plisp.lazy/map-step").is_none());
        for name in crate::numbers::BUILTINS {
            assert!(core(name).is_some(), "{name}");
        }
        for name in ["=", "atom", "deref", "swap!", "reset!"] {
            assert!(core(name).is_some(), "{name}");
        }
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    /// Every row comes back from both caches, twice (miss, then hit), and a name that is no row
    /// never takes a slot's row: the check against the row makes a shared slot only a miss.
    #[test]
    fn the_lookup_caches_return_the_row_for_every_name() {
        for _ in 0..2 {
            for r in rows().chain(native_rows()) {
                assert_eq!(by_builtin(r.name).map(|x| x.name), Some(r.name));
                if !is_internal(r.name) {
                    assert_eq!(core(r.name).map(|x| x.name), Some(r.name), "{}", r.name);
                }
            }
        }
        for miss in ["no-such-fn", "", "incx"] {
            assert!(core(miss).is_none() && by_builtin(miss).is_none(), "{miss}");
        }
        // A copy of a name (another address) still finds its row by text.
        let copy = alloc::string::String::from("inc");
        assert_eq!(core(&copy).map(|x| x.name), Some("inc"));
        assert_eq!(by_builtin(&copy).map(|x| x.name), Some("inc"));
    }
}
