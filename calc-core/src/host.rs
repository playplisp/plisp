//! Host functions per instance: the program that embeds p'lisp gives it functions (LIB1, CADR-0223,
//! CADR-0225 proposed; `docs/integration-contracts/rt-host-contract.md` §2).
//!
//! **Stub (LIB1-T0).** This file freezes the names that the other LIB1 lanes build against. LIB1-T4 owns
//! it and builds the bodies: each `Env` holds its own table of `HostFn`s (TB-16-F3: the native-module hook
//! of `native.rs` is one per thread, so two instances on one thread would share it), `register` adds one
//! row and defines a var `ns/name` that calls `(plisp.embed/call index 'name args)`, and `plisp.embed/call`
//! looks the row up in the calling instance's table. Scripts call `(my.host/answer 1 2)`, never
//! `plisp.embed/call` themselves.
//!
//! The builtin lives in the native namespace `plisp.embed`, not `plisp.host` as the plan first said: the app
//! prelude already defines a Clojure namespace `plisp.host` (`clojure_app_prelude.clj`), and a native namespace
//! of the same name stops every app's prelude from loading.
//!
//! Until LIB1-T4 lands, `plisp.embed/call` and `register` refuse with an eval error. They never panic.
use crate::corelib::CoreFn;
use crate::eval::Cx;
use crate::value::Gc;
use crate::{Env, Error, Result, Value};
use alloc::format;

/// One host function as calc-core sees it: the evaluated arguments in, one value or an error out. `Fn`, not
/// `FnMut`, like the user-level `plisp_embed::HostFn`, so a re-entrant call never aliases a `&mut`.
///
/// calc-core never sees the instance. `plisp-embed` builds this as a trampoline that holds a weak
/// reference to its own instance and calls the user's function with it (CADR-0225 §1.6;
/// `rt-host-contract.md` §2.3). An `Error::Eval` becomes the script's error and `Error::OutOfMemory` stays
/// out of memory; the stop reasons (steps, interrupt) are `plisp-embed`'s, not calc-core's (S-502).
pub type HostFn = Gc<dyn Fn(&mut [Value]) -> Result<Value>>;

/// Register `f` as `ns/name` in `env`'s own host table (shared by clones of `env`, never by another
/// instance). Returns the row's index. Stub: refuses until LIB1-T4.
pub fn register(env: &Env, ns: &str, name: &str, f: HostFn) -> Result<u16> {
    let _ = (env, f);
    Err(Error::Eval(format!(
        "host: cannot register {ns}/{name}: host functions are not built yet (LIB1-T4)"
    )))
}

pub const FNS: &[CoreFn] = &[CoreFn {
    name: "plisp.embed/call",
    f: call,
}];

/// `(plisp.embed/call index 'name [args])`: run row `index` of the calling instance's host table (the name
/// is for errors). Stub: refuses until LIB1-T4.
fn call(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    Err(Error::Eval(format!(
        "plisp.embed/call: no host functions in this instance ({} args)",
        args.len()
    )))
}

#[cfg(test)]
mod tests {
    use crate::{Env, rep};

    #[test]
    fn the_stub_refuses_with_an_eval_error() {
        let env = Env::with_prelude();
        let err = rep("(plisp.embed/call 0 'answer [1 2])", &env).unwrap_err();
        assert_eq!(err.kind(), "eval");
    }
}
