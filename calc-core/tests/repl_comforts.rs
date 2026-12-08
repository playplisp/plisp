//! The REPL comforts (2026-11-30): `*1` `*2` `*3` `*e` `*repl*`, `*print-length*` `*print-level*`
//! `*print-namespace-maps*` at the REPL, and `clojure.repl` (`doc` `find-doc` `apropos` `dir`
//! `pst` `source`). The device REPL and the workbench are the `Editor`; the Clojure apps' REPL is
//! `eval_service`.
use calc_core::corelib::{self, repl::DOCS};
use calc_core::forms;
use calc_core::{Editor, Env, Input, Key, parse_notation, rep};
use std::cell::RefCell;
use std::rc::Rc;

fn eval(e: &mut Editor, s: &str) -> Result<String, String> {
    for i in parse_notation("AC").unwrap() {
        e.input(i);
    }
    for c in s.chars() {
        e.input(Input::Text(c));
    }
    e.press(Key::Eq);
    e.view().history.last().unwrap().output.clone()
}

fn ok(e: &mut Editor, s: &str) -> String {
    eval(e, s).unwrap_or_else(|m| panic!("{s}: {m}"))
}

/// An editor whose printed text is kept.
fn with_out() -> (Editor, Rc<RefCell<String>>) {
    let e = Editor::new();
    let out = Rc::new(RefCell::new(String::new()));
    let o = out.clone();
    e.set_out(Some(Rc::new(move |t: &str| o.borrow_mut().push_str(t))));
    (e, out)
}

#[test]
fn star_vars_start_nil_and_move_down() {
    let mut e = Editor::new();
    assert_eq!(ok(&mut e, "[*1 *2 *3 *e]"), "[nil nil nil nil]");
    ok(&mut e, "(+ 1 2)");
    ok(&mut e, "(* 10 *1)");
    assert_eq!(ok(&mut e, "[*1 *2 *3]"), "[30 3 [nil nil nil nil]]");
    assert_eq!(ok(&mut e, "(var *1)"), "#'clojure.core/*1");
}

#[test]
fn star_vars_work_in_every_namespace() {
    let mut e = Editor::new();
    ok(&mut e, "(+ 40 2)");
    ok(&mut e, "(ns foo)");
    assert_eq!(ok(&mut e, "*2"), "42");
}

#[test]
fn star_e_holds_the_last_error() {
    let mut e = Editor::new();
    assert!(eval(&mut e, "(/ 1 0)").is_err());
    assert_eq!(ok(&mut e, "(ex-message *e)"), "\"Divide by zero\"");
    assert!(eval(&mut e, "(throw (ex-info \"boom\" {:a 1}))").is_err());
    assert_eq!(ok(&mut e, "(ex-data *e)"), "{:a 1}");
    // A result leaves `*e` alone.
    assert_eq!(ok(&mut e, "(ex-message *e)"), "\"boom\"");
}

#[test]
fn the_repl_binds_its_vars() {
    let mut e = Editor::new();
    assert_eq!(ok(&mut e, "*repl*"), "true");
    assert_eq!(ok(&mut e, "{:a/x 1 :a/y {:b/z 2}}"), "#:a{:x 1, :y #:b{:z 2}}");
    assert_eq!(ok(&mut e, "(pr-str {:a/x 1})"), "\"#:a{:x 1}\"");
    // `set!` works at the REPL, and lasts.
    ok(&mut e, "(set! *print-length* 2)");
    assert_eq!(ok(&mut e, "(range 10)"), "(0 1 ...)");
    ok(&mut e, "(set! *print-namespace-maps* false)");
    assert_eq!(ok(&mut e, "{:a/x 1}"), "{:a/x 1}");
    // Outside the REPL: Clojure's roots.
    let env = Env::with_prelude();
    assert_eq!(rep("[*repl* *print-namespace-maps* *1]", &env).unwrap(), "[false false nil]");
    assert_eq!(rep("(pr-str {:a/x 1})", &env).unwrap(), "\"{:a/x 1}\"");
}

#[test]
fn namespace_maps_read_back() {
    let env = Env::with_prelude();
    assert_eq!(rep("(= #:a{:x 1 :y 2} {:a/x 1 :a/y 2})", &env).unwrap(), "true");
    assert_eq!(rep("(quote #:a{:x 1 :_/y 2 z 3 :b/w 4})", &env).unwrap(), "{:a/x 1, :y 2, a/z 3, :b/w 4}");
    let mut e = Editor::new();
    assert_eq!(ok(&mut e, "(read-string (pr-str {:a/b 1}))"), "#:a{:b 1}");
    assert_eq!(ok(&mut e, "(= {:a/b 1} (read-string (pr-str {:a/b 1})))"), "true");
}

#[test]
fn namespace_maps_lift_only_a_shared_namespace() {
    let mut e = Editor::new();
    for (form, want) in [
        ("{:a/x 1 :b/y 2}", "{:a/x 1, :b/y 2}"),
        ("{:a/x 1 :y 2}", "{:a/x 1, :y 2}"),
        ("{:a/x 1 \"s\" 2}", "{:a/x 1, \"s\" 2}"),
        ("{}", "{}"),
        ("{'a/x 1 :a/y 2}", "#:a{x 1, :y 2}"),
        ("[{:p/q 1}]", "[#:p{:q 1}]"),
    ] {
        assert_eq!(ok(&mut e, form), want, "{form}");
    }
}

#[test]
#[cfg(feature = "docs")]
fn doc_prints_builtins_user_vars_and_special_forms() {
    let (mut e, out) = with_out();
    assert_eq!(ok(&mut e, "(doc inc)"), "nil");
    assert_eq!(
        *out.borrow(),
        "-------------------------\nclojure.core/inc\n([x])\n  x plus one.\n"
    );
    out.borrow_mut().clear();
    ok(&mut e, "(doc if)");
    assert_eq!(
        *out.borrow(),
        "-------------------------\nif\n  (if test then else?)\nSpecial Form\n  Evaluates then when test is truthy, else otherwise.\n"
    );
    out.borrow_mut().clear();
    ok(&mut e, "(doc when)");
    assert!(out.borrow().contains("clojure.core/when\n([test & body])\nMacro\n"), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(defn add \"Adds two.\" [a b] (+ a b))");
    ok(&mut e, "(doc add)");
    assert_eq!(*out.borrow(), "-------------------------\nuser/add\n([a b])\n  Adds two.\n");
    out.borrow_mut().clear();
    ok(&mut e, "(require '[clojure.string :as str])");
    ok(&mut e, "(doc str/join)");
    assert!(out.borrow().contains("clojure.string/join\n"), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(doc no-such-thing)");
    assert_eq!(*out.borrow(), "");
}

#[test]
fn source_shows_what_the_person_typed() {
    let (mut e, out) = with_out();
    ok(&mut e, "(defn sq2 [x] (* x x))");
    ok(&mut e, "(source sq2)");
    assert_eq!(*out.borrow(), "(defn sq2 [x] (* x x))\n");
    assert_eq!(ok(&mut e, "(clojure.repl/source-fn 'sq2)"), "\"(defn sq2 [x] (* x x))\"");
    out.borrow_mut().clear();
    ok(&mut e, "(source map)");
    assert_eq!(*out.borrow(), "Source not found\n");
}

#[test]
fn apropos_dir_find_doc_and_pst() {
    let (mut e, out) = with_out();
    assert_eq!(
        ok(&mut e, "(apropos \"partition-\")"),
        "(clojure.core/partition-all clojure.core/partition-by)"
    );
    ok(&mut e, "(defn my-partition-helper [] 1)");
    assert!(ok(&mut e, "(apropos #\"partition-h\")").contains("user/my-partition-helper"));
    assert_eq!(
        ok(&mut e, "(clojure.repl/dir-fn 'clojure.walk)"),
        "(keywordize-keys postwalk postwalk-replace prewalk prewalk-replace stringify-keys walk)"
    );
    ok(&mut e, "(dir clojure.set)");
    assert!(out.borrow().starts_with("difference\nindex\nintersection\n"), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(find-doc \"square root\")");
    // Without the `docs` feature find-doc matches names only (`without_doc_text_doc_says_so`).
    if corelib::repl::DOCS_IN_BUILD {
        assert!(out.borrow().contains("calc/sqrt"), "{}", out.borrow());
    }
    out.borrow_mut().clear();
    assert!(eval(&mut e, "(throw (ex-info \"outer\" {:k 1} (Exception. \"inner\")))").is_err());
    ok(&mut e, "(pst)");
    assert_eq!(*out.borrow(), "ExceptionInfo outer {:k 1}\nCaused by: Exception inner\n");
    // `:refer` of the macros, and `:refer :all`, are accepted.
    ok(&mut e, "(require '[clojure.repl :refer [doc apropos]])");
    ok(&mut e, "(require '[clojure.repl :refer :all])");
}

/// Every public name the registry has, and every name in the docs: the docs cover the first and
/// name nothing else.
#[test]
fn every_builtin_has_our_own_docstring() {
    let docs: Vec<&str> = DOCS.lines().map(|l| l.split('|').next().unwrap()).collect();
    let calc_only = ["%", "sq", "pow", "sqrt"];
    let mut names: Vec<String> = Vec::new();
    for t in forms::TABLES {
        for d in t.iter() {
            if !d.name.starts_with(' ') && !d.name.contains('/') {
                let repl = corelib::repl::MACROS.contains(&d.name);
                names.push(if repl { format!("clojure.repl/{}", d.name) } else { d.name.to_string() });
            }
        }
    }
    for t in corelib::TABLES {
        for r in t.iter() {
            if corelib::is_internal(r.name) || r.name == "thank" {
                continue;
            }
            if corelib::repl::CORE_FNS.iter().any(|c| c.name == r.name) {
                continue;
            }
            names.push(if calc_only.contains(&r.name) {
                format!("calc/{}", r.name)
            } else {
                r.name.to_string()
            });
        }
    }
    for n in corelib::NATIVE_NS.iter().filter(|n| n.name.starts_with("clojure.")) {
        names.extend(n.fns.iter().map(|r| r.name.to_string()));
    }
    let missing: Vec<&String> = names.iter().filter(|n| !docs.contains(&n.as_str())).collect();
    assert!(missing.is_empty(), "no docstring in calc-core/src/corelib/docs.txt for {missing:?}");
    let vars = [
        "*1", "*2", "*3", "*e", "*repl*", "*print-length*", "*print-level*",
        "*print-namespace-maps*", "*ns*",
    ];
    let extra: Vec<&&str> = docs
        .iter()
        .filter(|d| !names.iter().any(|n| n == *d) && !vars.contains(d))
        .collect();
    assert!(extra.is_empty(), "docs.txt names what the registry has not: {extra:?}");
    for l in DOCS.lines() {
        assert_eq!(l.split('|').count(), 3, "docs line {l:?}: name|arglists|doc");
        assert!(l.len() < 240, "docs line too long: {l:?}");
    }
}

/// A build without the `docs` feature (docs/design/runtime-size.md §4): names and arglists stay, the
/// doc text is a loud note, never silence; user docstrings are unchanged. Run it with
/// `cargo test -p calc-core --no-default-features --features apps --test repl_comforts`.
#[test]
#[cfg(not(feature = "docs"))]
fn without_doc_text_doc_says_so() {
    use calc_core::corelib::repl::NO_DOC_TEXT;
    let (mut e, out) = with_out();
    ok(&mut e, "(doc inc)");
    assert_eq!(
        *out.borrow(),
        format!("-------------------------\nclojure.core/inc\n([x])\n  {NO_DOC_TEXT}\n")
    );
    out.borrow_mut().clear();
    ok(&mut e, "(doc if)");
    assert!(out.borrow().contains("  (if test then else?)\nSpecial Form\n"), "{}", out.borrow());
    assert!(out.borrow().contains(NO_DOC_TEXT), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(defn add \"Adds two.\" [a b] (+ a b))");
    ok(&mut e, "(doc add)");
    assert_eq!(*out.borrow(), "-------------------------\nuser/add\n([a b])\n  Adds two.\n");
    out.borrow_mut().clear();
    ok(&mut e, "(find-doc \"inc\")");
    assert!(out.borrow().starts_with("(This build leaves out"), "{}", out.borrow());
    assert!(out.borrow().contains("clojure.core/inc\n"), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(require '[clojure.string :as str])");
    ok(&mut e, "(doc str/join)");
    assert!(out.borrow().contains("clojure.string/join\n"), "{}", out.borrow());
    out.borrow_mut().clear();
    ok(&mut e, "(doc no-such-thing)");
    assert_eq!(*out.borrow(), "");
}
