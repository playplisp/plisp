//! User macros on the host (CADR-0171): `expand_source` takes the `defmacro` forms out and
//! expands every call; the device evaluator then runs plain code.
use calc_core::expand::{Expander, expand_source, expand_source_with};
use calc_core::{Env, Form, eval, print, read};

/// Expand `text` as the host does, then evaluate what the device would get; the last value.
fn run(text: &str) -> String {
    let code = match expand_source(text) {
        Ok(c) => c,
        Err(e) => return format!("!! {e}"),
    };
    run_plain(&code)
}

fn run_plain(code: &str) -> String {
    let env = Env::new();
    let Form::List(v) = read(&format!("(do {code}\n)")).expect("reads") else { panic!() };
    let mut last = String::from("nil");
    for f in v.iter().skip(1) {
        last = match eval(f, &env) {
            Ok(v) => print(&v),
            Err(e) => format!("!! {e}"),
        };
    }
    last
}

#[test]
fn a_macro_expands_before_the_device_sees_it() {
    let src = "(defmacro unless [c & body] `(if ~c nil (do ~@body)))\n(unless false 1 2)";
    let code = expand_source(src).unwrap();
    assert!(!code.contains("defmacro"), "{code}");
    assert!(!code.contains("unless"), "{code}");
    assert_eq!(run(src), "2");
}

#[test]
fn macros_nest_and_call_helpers() {
    let src = "(defn twice-form [x] `(do ~x ~x))
(defmacro twice [x] (twice-form x))
(defmacro inc-twice [a] `(twice (swap! ~a inc)))
(def a (atom 0))
(inc-twice a)
@a";
    assert_eq!(run(src), "2");
}

#[test]
fn gensyms_arities_docstrings_and_form() {
    let src = "(defmacro my-or \"or, two ways\"
  ([] nil)
  ([x] x)
  ([x & more] `(let [v# ~x] (if v# v# (my-or ~@more)))))
(defmacro whole [& _] (list 'quote &form))
[(my-or) (my-or nil false 3) (whole 1 2)]";
    assert_eq!(run(src), "[nil 3 (whole 1 2)]");
}

#[test]
fn macroexpand_with_a_quoted_form() {
    let src = "(defmacro unless [c x] `(if ~c nil ~x))
[(macroexpand-1 '(unless a b)) (macroexpand '(when a b)) (macroexpand '(unless (unless p q) r))]";
    assert_eq!(run(src), "[(if a nil b) (when a b) (if (unless p q) nil r)]");
}

#[test]
fn quoted_calls_and_namespaces() {
    let src = "(ns my.lib)
(defmacro sq [x] `(* ~x ~x))
['(sq 3) (sq 3) (my.lib/sq 4)]";
    assert_eq!(run(src), "[(sq 3) 9 16]");
}

#[test]
fn a_session_keeps_its_macros() {
    let mut ex = Expander::new();
    let a = expand_source_with(&mut ex, "(defmacro m [x] `[~x ~x])").unwrap();
    let b = expand_source_with(&mut ex, "(m 5)").unwrap();
    assert_eq!(a.trim(), "");
    assert_eq!(run_plain(&b), "[5 5]");
}

#[test]
fn errors_name_the_macro() {
    assert!(run("(defmacro bad [x] (throw (ex-info \"no\" {})))\n(bad 1)").contains("bad"));
    assert!(run("(defmacro loopy [] '(loopy))\n(loopy)").contains("more than 1000"));
}

#[test]
fn the_device_refuses_defmacro() {
    assert_eq!(
        run_plain("(defmacro m [x] x)"),
        format!("!! eval error: {}", calc_core::forms::macros::ON_DEVICE)
    );
    assert_eq!(run_plain("(macroexpand '(when a b))"), "(when a b)");
}

#[test]
fn review_cases() {
    // A long expansion is not cut at the printer's 1024 characters.
    let nums: Vec<String> = (1..400).map(|n| n.to_string()).collect();
    let src = format!("(defmacro my-defn [n & body] `(defn ~n [] ~@body))\n(my-defn big (+ {}))\n(big)", nums.join(" "));
    assert_eq!(run(&src), "79800");
    // `/` and `#()` inside a syntax quote.
    assert_eq!(run("(defmacro inv [x] `(/ 1 ~x))\n(inv 4)"), "1/4");
    assert_eq!(run("(defmacro m [] `(#(+ % 1) 2))\n(m)"), "3");
    // A macro body may use a macro defined above it.
    let src = "(defmacro my-when [c & b] `(if ~c (do ~@b)))
(defmacro m2 [x] (my-when true `(+ ~x 1)))
(m2 5)";
    assert_eq!(run(src), "6");
    // A file with a macro keeps `^:dynamic` on its defs.
    assert_eq!(run("(def ^:dynamic *x* 2)\n(defmacro m [] `*x*)\n(binding [*x* 3] (m))"), "3");
    // The expansion of a top-level call stays on its line.
    let code = expand_source("(def x 1)\n\n(defmacro m [x] `(+ ~x 1))\n\n\n(m 1)").unwrap();
    let at = code.lines().position(|l| l.contains("clojure.core/+")).unwrap();
    assert_eq!(at + 1, 6, "{code}");
}
