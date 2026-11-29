//! Which Clojure names p'lisp has.
use calc_core::{Env, corelib, forms};

/// Every public name of clojure.core, and the special forms. Made once with bb:
/// `(keys (ns-publics 'clojure.core))`.
const CLOJURE: &str = include_str!("clojure_core_names.txt");

pub fn clojure() -> impl Iterator<Item = &'static str> {
    CLOJURE.lines()
}

pub fn in_clojure(name: &str) -> bool {
    clojure().any(|l| l == name)
}

/// Every name p'lisp supports with no prefix: special forms, functions and the prelude.
pub fn supported() -> Vec<String> {
    let mut v: Vec<String> = forms::TABLES
        .iter()
        .flat_map(|t| t.iter())
        .map(|f| f.name.to_string())
        .collect();
    v.extend(
        corelib::TABLES
            .iter()
            .flat_map(|t| t.iter())
            .map(|f| f.name.to_string()),
    );
    let env = Env::with_prelude();
    v.extend(
        CLOJURE
            .lines()
            .filter(|l| env.var(l).is_some())
            .map(str::to_string),
    );
    // Parts of `try`, which has the only table row.
    if v.iter().any(|n| n == "try") {
        v.extend(["catch", "finally"].map(str::to_string));
    }
    // The command itself defines these (run::Session).
    v.extend(["*command-line-args*", "*file*"].map(str::to_string));
    v.retain(|n| !n.contains("plisp."));
    v.sort();
    v.dedup();
    v
}

/// Namespaces the runtime itself has.
pub fn native_ns(ns: &str) -> bool {
    ns == "clojure.core"
        || ns.starts_with("plisp.")
        || corelib::NATIVE_NS.iter().any(|n| n.name == ns)
}

pub fn hint(name: &str) -> Option<&'static str> {
    Some(match name {
        "defmulti" | "defmethod" => "Use case, or a map of functions.",
        "defrecord" | "deftype" => "Use a map.",
        "defprotocol" | "reify" => "Use a map of functions.",
        "ref" | "agent" | "dosync" | "send" => "Use an atom.",
        "slurp" | "spit" => "p'lisp programs do not read or write files.",
        "future" | "promise" | "pmap" => "p'lisp runs one thing at a time.",
        _ => return None,
    })
}
