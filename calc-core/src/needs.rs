//! An app's needs list (CADR-0153): the `clojure.core` and native-namespace names its code calls
//! or passes as a value, for the package manifest's `:core`. The package build calls
//! [`core_needs`] on the app's files; the install path compares the list with the device's
//! [`registry_names`] ([`missing`]) and refuses early, with a message, when a name is absent.
//!
//! **A hint, never a guard** (CADR-0153 decision 2). The walk is textual over the expanded code:
//! it knows the binding forms (`fn`, `let`, `loop`, `defn`, the `-let`/`-some` forms, `for`,
//! `doseq`, `dotimes`, `letfn`, `as->`, `catch`) and skips `quote`, so a local named `first` does
//! not list `first`. A name the app itself defines (`def`, `defn`, …) is not listed either. A
//! list that says too little only means the device finds the gap when the call runs, as before.
//!
//! The list is deterministic: sorted, one entry per name, qualified names for native namespaces
//! (`clojure.string/join`), bare names for `clojure.core`.
use crate::corelib;
use crate::expand::expand_source;
use crate::forms;
use crate::reader::read;
use crate::value::Form;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// The core names the app's files need, sorted. An error is a read or expansion error.
pub fn core_needs(files: &[&str]) -> Result<Vec<String>, String> {
    let mut forms_all = Vec::new();
    for text in files {
        let expanded = expand_source(text)?;
        match read(&format!("(do {expanded}\n)")) {
            Ok(Form::List(v)) => forms_all.extend(v.iter().skip(1).cloned()),
            Ok(_) => return Err("read error".to_string()),
            Err(e) => return Err(format!("read error: {e:?}")),
        }
    }
    let mut w = Walk::default();
    // First pass: what the app defines, and its aliases, so order in the file does not matter.
    for f in &forms_all {
        w.top(f);
    }
    let mut scope = Vec::new();
    for f in &forms_all {
        w.form(f, &mut scope);
    }
    Ok(w.found.into_iter().collect())
}

/// Every name a device with this build can run, in the same spelling as [`core_needs`].
pub fn registry_names() -> Vec<String> {
    let mut out = BTreeSet::new();
    for t in forms::TABLES {
        for r in t.iter() {
            out.insert(r.name.to_string());
        }
    }
    for t in corelib::TABLES {
        for r in t.iter() {
            if !corelib::is_internal(r.name) {
                out.insert(r.name.to_string());
            }
        }
    }
    for n in corelib::NATIVE_NS {
        for r in n.fns.iter() {
            out.insert(r.name.to_string());
        }
    }
    out.into_iter().collect()
}

/// The names of `needs` that `have` lacks, in order. `have` is a device's [`registry_names`].
pub fn missing<'a>(needs: &'a [String], have: &[String]) -> Vec<&'a str> {
    needs
        .iter()
        .filter(|n| have.binary_search(n).is_err())
        .map(|n| n.as_str())
        .collect()
}

#[derive(Default)]
struct Walk {
    found: BTreeSet<String>,
    defined: BTreeSet<String>,
    aliases: BTreeMap<String, String>,
    /// `:refer`red names: local name to `lib/name`.
    refers: BTreeMap<String, String>,
}

/// The defining forms whose second element is a name the app gives a value.
const DEFINING: &[&str] = &[
    "def", "defn", "defn-", "defonce", "declare", "defmulti", "defapp",
];

fn sym(f: &Form) -> Option<&str> {
    match f {
        Form::Symbol(s) => Some(s.as_ref()),
        _ => None,
    }
}

impl Walk {
    /// Record a top-level definition or alias.
    fn top(&mut self, f: &Form) {
        let Form::List(items) = f else { return };
        let Some(head) = items.first().and_then(sym) else {
            return;
        };
        match forms::form_name(head) {
            "do" => {
                for g in items.iter().skip(1) {
                    self.top(g);
                }
            }
            h if DEFINING.contains(&h) => {
                for g in items.iter().skip(1) {
                    if let Some(n) = sym(g) {
                        self.defined.insert(n.to_string());
                    }
                    if h != "declare" {
                        break;
                    }
                }
            }
            "ns" => {
                for clause in items.iter().skip(2) {
                    if let Form::List(c) = clause
                        && matches!(c.first(), Some(Form::Keyword(k)) if k.as_ref() == "require")
                    {
                        for spec in c.iter().skip(1) {
                            self.alias_spec(spec);
                        }
                    }
                }
            }
            "require" => {
                for spec in items.iter().skip(1) {
                    // `(require '[lib :as a])`
                    let spec = match spec {
                        Form::List(q) if q.len() == 2 && sym(&q[0]) == Some("quote") => &q[1],
                        s => s,
                    };
                    self.alias_spec(spec);
                }
            }
            _ => {}
        }
    }

    /// `[lib :as a]`.
    fn alias_spec(&mut self, spec: &Form) {
        let Form::Vector(v) = spec else { return };
        let Some(lib) = v.first().and_then(sym) else {
            return;
        };
        let mut i = 1;
        while i + 1 < v.len() {
            if matches!(&v[i], Form::Keyword(k) if k.as_ref() == "as")
                && let Some(a) = sym(&v[i + 1])
            {
                self.aliases.insert(a.to_string(), lib.to_string());
            }
            if matches!(&v[i], Form::Keyword(k) if k.as_ref() == "refer")
                && let Form::Vector(names) = &v[i + 1]
            {
                for n in names.iter().filter_map(sym) {
                    self.refers.insert(n.to_string(), format!("{lib}/{n}"));
                }
            }
            i += 2;
        }
    }

    /// A symbol in a use position.
    fn symbol(&mut self, s: &str, scope: &[String]) {
        // A hidden name (` dynamic`, the reader's form for `^meta` on a def name) is no call.
        if s.starts_with(' ') {
            return;
        }
        if let Some((ns, name)) = s.split_once('/')
            && !ns.is_empty()
            && !name.is_empty()
        {
            let lib = self.aliases.get(ns).map(|l| l.as_str()).unwrap_or(ns);
            if lib == "clojure.core" {
                let bare = forms::form_name(s);
                if bare != s && (forms::find(bare).is_some() || corelib::core(bare).is_some()) {
                    self.found.insert(bare.to_string());
                }
            } else if corelib::NATIVE_NS.iter().any(|n| n.name == lib)
                || lib.starts_with("clojure.")
            {
                // A native namespace, or a `clojure.*` one this build may not have yet: the
                // install check reports it.
                self.found.insert(format!("{lib}/{name}"));
            }
            return;
        }
        if scope.iter().any(|l| l == s) || self.defined.contains(s) {
            return;
        }
        if let Some(q) = self.refers.get(s) {
            let q = q.clone();
            return self.symbol(&q, scope);
        }
        if forms::find(s).is_some() || corelib::core(s).is_some() {
            self.found.insert(s.to_string());
        }
    }

    fn form(&mut self, f: &Form, scope: &mut Vec<String>) {
        match f {
            Form::Symbol(s) => self.symbol(s, scope),
            Form::Vector(v) | Form::Set(v) => {
                for g in v.iter() {
                    self.form(g, scope);
                }
            }
            Form::Map(p) => {
                for (k, v) in p.iter() {
                    self.form(k, scope);
                    self.form(v, scope);
                }
            }
            Form::List(items) => self.list(items, scope),
            _ => {}
        }
    }

    fn body(&mut self, forms: &[Form], scope: &mut Vec<String>) {
        for g in forms {
            self.form(g, scope);
        }
    }

    fn list(&mut self, items: &[Form], scope: &mut Vec<String>) {
        let Some(head) = items.first() else { return };
        let rest = &items[1..];
        let Some(h) = sym(head) else {
            self.body(items, scope);
            return;
        };
        let shadowed = scope.iter().any(|l| l == h) || self.defined.contains(h);
        let name = if shadowed { "" } else { forms::form_name(h) };
        let mark = scope.len();
        match name {
            // `ns` clauses are names and options, read by `top`, not calls.
            "quote" | "ns" => {
                self.symbol(h, scope);
            }
            "fn" | "fn*" => {
                self.symbol(h, scope);
                let mut r = rest;
                if let Some((Form::Symbol(n), more)) = r.split_first() {
                    scope.push(n.to_string());
                    r = more;
                }
                self.arities(r, scope);
            }
            "defn" | "defn-" | "defmethod" => {
                self.symbol(h, scope);
                // name (and the dispatch value of `defmethod`), docstring, attr map, then arities.
                let mut r = rest.get(1..).unwrap_or(&[]);
                if name == "defmethod" {
                    if let Some(d) = r.first() {
                        self.form(d, scope);
                    }
                    r = r.get(1..).unwrap_or(&[]);
                }
                while let Some((g, more)) = r.split_first() {
                    if matches!(g, Form::Str(_) | Form::Map(_)) {
                        r = more;
                    } else {
                        break;
                    }
                }
                self.arities(r, scope);
            }
            // The binding is not in scope in the else branch.
            "if-let" | "if-some" => {
                self.symbol(h, scope);
                if let Some((Form::Vector(b), body)) = rest.split_first() {
                    self.bindings(b, scope);
                    if let Some(then) = body.first() {
                        self.form(then, scope);
                    }
                    scope.truncate(mark);
                    self.body(body.get(1..).unwrap_or(&[]), scope);
                } else {
                    self.body(rest, scope);
                }
            }
            // The targets are vars, not new locals: each is a use.
            "binding" | "with-redefs" => {
                self.symbol(h, scope);
                self.body(rest, scope);
            }
            "let" | "loop" | "when-let" | "when-some" | "when-first" | "dotimes" => {
                self.symbol(h, scope);
                if let Some((Form::Vector(b), body)) = rest.split_first() {
                    self.bindings(b, scope);
                    self.body(body, scope);
                } else {
                    self.body(rest, scope);
                }
            }
            "for" | "doseq" => {
                self.symbol(h, scope);
                if let Some((Form::Vector(b), body)) = rest.split_first() {
                    let mut i = 0;
                    while i + 1 < b.len() {
                        match &b[i] {
                            Form::Keyword(k) if k.as_ref() == "let" => {
                                if let Form::Vector(lb) = &b[i + 1] {
                                    self.bindings(lb, scope);
                                }
                            }
                            Form::Keyword(_) => self.form(&b[i + 1], scope),
                            pat => {
                                self.form(&b[i + 1], scope);
                                self.pattern(pat, scope);
                            }
                        }
                        i += 2;
                    }
                    self.body(body, scope);
                } else {
                    self.body(rest, scope);
                }
            }
            "letfn" => {
                self.symbol(h, scope);
                if let Some((Form::Vector(fs), body)) = rest.split_first() {
                    for f in fs.iter() {
                        if let Form::List(l) = f
                            && let Some(n) = l.first().and_then(sym)
                        {
                            scope.push(n.to_string());
                        }
                    }
                    for f in fs.iter() {
                        if let Form::List(l) = f {
                            let m = scope.len();
                            self.arities(l.get(1..).unwrap_or(&[]), scope);
                            scope.truncate(m);
                        }
                    }
                    self.body(body, scope);
                }
            }
            "as->" => {
                self.symbol(h, scope);
                if let [e, n, steps @ ..] = rest {
                    self.form(e, scope);
                    self.pattern(n, scope);
                    self.body(steps, scope);
                }
            }
            "catch" => {
                // `(catch Class e body*)` inside `try`.
                if let [_, e, body @ ..] = rest {
                    self.pattern(e, scope);
                    self.body(body, scope);
                }
            }
            _ => {
                if !shadowed {
                    self.symbol(h, scope);
                }
                self.body(rest, scope);
            }
        }
        scope.truncate(mark);
    }

    /// `[params] body*` or `([params] body*)+`.
    fn arities(&mut self, r: &[Form], scope: &mut Vec<String>) {
        match r.first() {
            Some(Form::Vector(params)) => {
                let m = scope.len();
                for p in params.iter() {
                    self.pattern(p, scope);
                }
                self.body(&r[1..], scope);
                scope.truncate(m);
            }
            _ => {
                for a in r {
                    if let Form::List(l) = a {
                        self.arities(l, scope);
                    }
                }
            }
        }
    }

    /// `[pat expr …]`: each expression sees the patterns before it.
    fn bindings(&mut self, b: &[Form], scope: &mut Vec<String>) {
        let mut i = 0;
        while i + 1 < b.len() {
            self.form(&b[i + 1], scope);
            self.pattern(&b[i], scope);
            i += 2;
        }
    }

    /// Bind the symbols of a destructuring pattern. `:or` defaults are expressions: walked, never
    /// bound. In a map pattern `{a :a}` the value is a lookup key, not code.
    fn pattern(&mut self, p: &Form, scope: &mut Vec<String>) {
        match p {
            Form::Symbol(s) if s.as_ref() != "&" => scope.push(s.to_string()),
            Form::Vector(v) => {
                for g in v.iter() {
                    self.pattern(g, scope);
                }
            }
            Form::Map(m) => {
                let mut defaults = Vec::new();
                for (k, v) in m.iter() {
                    match k {
                        Form::Keyword(kw) if kw.as_ref() == "or" => defaults.push(v),
                        Form::Keyword(kw) if kw.as_ref() == "as" => self.pattern(v, scope),
                        Form::Keyword(_) => {
                            // `:keys [a b/c]`, `:strs`, `:syms`, `:ns/keys`: bare names.
                            if let Form::Vector(names) = v {
                                for n in names.iter() {
                                    if let Form::Symbol(s) | Form::Keyword(s) = n {
                                        let bare = s.rsplit('/').next().unwrap_or(s);
                                        scope.push(bare.to_string());
                                    }
                                }
                            }
                        }
                        _ => self.pattern(k, scope),
                    }
                }
                for d in defaults {
                    if let Form::Map(dm) = d {
                        for (_, e) in dm.iter() {
                            self.form(e, scope);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn needs(src: &str) -> Vec<String> {
        core_needs(&[src]).unwrap()
    }

    #[test]
    fn lists_core_calls_and_values_sorted() {
        assert_eq!(
            needs("(defn f [xs] (map inc (filter odd? xs)))"),
            vec!["defn", "filter", "inc", "map", "odd?"]
        );
    }

    #[test]
    fn locals_and_own_definitions_are_not_needs() {
        assert_eq!(
            needs("(defn first [x] x) (defn g [inc] (let [map 1] (first (inc map))))"),
            vec!["defn", "let"]
        );
    }

    #[test]
    fn meta_on_a_def_name_is_no_need() {
        // A game macro sends the file through the expander, which prints `^:dynamic` back.
        let src = "(def ^:dynamic *x* 1) (on-key :up (inc *x*))";
        assert!(!needs(src).iter().any(|n| n.contains("dynamic")), "{:?}", needs(src));
    }

    #[test]
    fn quoted_forms_are_data() {
        assert_eq!(needs("(def q '(cycle partition-by))"), vec!["def", "quote"]);
    }

    #[test]
    fn aliases_and_qualified_names() {
        let src = "(ns a.b (:require [clojure.string :as str] [clojure.set :as set]))
                   (defn f [x] (str/join (set/union x) (clojure.core/inc 1)))";
        assert_eq!(
            needs(src),
            vec![
                "clojure.set/union",
                "clojure.string/join",
                "defn",
                "inc",
                "ns"
            ]
        );
    }

    #[test]
    fn binding_forms_scope_their_names() {
        let src = "(for [x (range 3) :let [y (inc x)] :when (odd? y)] (cycle [x y]))
                   (letfn [(even? [n] n)] (even? 1))
                   (as-> 1 v (dec v))
                   (try 1 (catch Exception ex (ex-message ex)))";
        assert_eq!(
            needs(src),
            vec![
                "as->",
                "cycle",
                "dec",
                "ex-message",
                "for",
                "inc",
                // A registry name since CORE-7 added the macro.
                "letfn",
                "odd?",
                "range",
                "try"
            ]
        );
    }

    #[test]
    fn review_cases() {
        // `:or` defaults are calls; their symbols are not locals.
        assert_eq!(
            needs("(fn [{:keys [a] :or {a (inc 0)}}] a)"),
            vec!["fn", "inc"]
        );
        assert_eq!(
            needs("(let [{:keys [n] :or {n count}} {}] (count [1]))"),
            vec!["count", "let"]
        );
        // The else branch is outside the binding.
        assert_eq!(
            needs("(if-let [first (rand)] 1 (first [2]))"),
            vec!["first", "if-let", "rand"]
        );
        // `binding` targets are uses.
        assert_eq!(
            needs("(with-redefs [rand (fn [] 4)] (rand))"),
            vec!["fn", "rand", "with-redefs"]
        );
        // `:refer`.
        assert_eq!(
            needs("(ns a (:require [clojure.string :refer [join]])) (join \",\" [1])"),
            vec!["clojure.string/join", "ns"]
        );
        // No panic on a malformed letfn.
        assert!(core_needs(&["(letfn [()] 1)"]).is_ok());
    }

    #[test]
    fn missing_names_against_a_registry() {
        let have = registry_names();
        assert!(have.windows(2).all(|w| w[0] < w[1]), "sorted and unique");
        let needs = vec!["inc".to_string(), "no-such-fn".to_string()];
        assert_eq!(missing(&needs, &have), vec!["no-such-fn"]);
    }
}
