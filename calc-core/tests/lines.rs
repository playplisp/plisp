//! VM step V5: an app's error names the line (docs/design/bytecode-vm-memo.md §4).
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::expand::expand_source;
use calc_core::wheel::{Side, Wheel};
use calc_core::{Input, Key, MemoryServices};
use std::borrow::Cow;

fn source(text: String) -> AppSource {
    AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: Cow::Owned(vec![Cow::Owned(text)]),
        app_var: Cow::Borrowed("my.t/app"),
        screen: (128, 64),
        check_manifest: false,
    }
}

/// An app whose `body` (from line 4 on) holds `init`, `update-fn` and `draw`, run until it fails.
fn fails(body: &str) -> String {
    let text = format!(
        "(ns my.t\n  (:require [plisp.app :refer [defapp]] [plisp.game :as g]))\n\n{body}\n(defapp app {{:id :my/t :name \"T\" :version 1 :input #{{:raw}}}} :init init :update update-fn :view draw)\n"
    );
    let text = expand_source(&text).unwrap();
    let src: &'static AppSource = Box::leak(Box::new(source(text)));
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::new(src);
    app.on_resume(&mut svc);
    if !app.failed() {
        app.on_key(Input::Key(Key::Digit(5)), &mut svc);
    }
    assert!(app.failed(), "no error: {body}");
    app.error_text().to_string()
}

const OK: &str = "(defn init [cx] [{:n 0} []])\n(defn update-fn [m ev cx] [m []])\n";

#[test]
fn an_error_names_the_line() {
    for (body, want) in [
        // line 6 is `draw`; the failing call is two lines down
        (format!("{OK}(defn draw [m s]\n  (let [a 1]\n    (nth [a] 7)))"), "Index 7 out of bounds for length 1, at draw line 8"),
        // a helper: the innermost call is named, not its caller
        (format!("{OK}(defn half [x]\n  (/ x 0))\n(defn draw [m s]\n  [[:text 0 0 (str (half 4))]])"), "÷ by zero, at half line 7"),
        // in a branch, after a comment and a blank line
        (format!("{OK}; note\n\n(defn draw [m s]\n  (if (:x m)\n    []\n    (inc :a)))"), "line 11"),
        // a threading macro has the line of its step or of itself
        (format!("{OK}(defn draw [m s]\n  (-> m\n      :n\n      (nth 3)))"), "line 9"),
        // an inner fn that a core function calls
        (format!("{OK}(defn draw [m s]\n  (mapv (fn [x]\n          (inc x))\n        [1 :a]))"), "line 8"),
        // a library function given a wrong value: the app's call
        (format!("{OK}(defn draw [m s]\n  [[:clear]]\n  (g/frame nil nil\n    [[:a]]))"), "draw line 8"),
        // :init and :update
        ("(defn init [cx]\n  [(assoc 1 :a 2) []])\n(defn update-fn [m ev cx] [m []])\n(defn draw [m s] [])".to_string(), "at init line 5"),
        ("(defn init [cx] [{} []])\n(defn update-fn [m ev cx]\n  [(no-such-fn m) []])\n(defn draw [m s] [])".to_string(), "line 6"),
        // a macro above does not move the lines
        (format!("{OK}(g/defsprite bird\n  \"XX\"\n  \"X.\")\n(defn draw [m s]\n  (first 3))"), "draw line 10"),
        // a multi-arity function, a docstring, a pattern, a loop
        (format!("{OK}(defn f\n  \"Doc\n  of two lines.\"\n  ([] 1)\n  ([{{:keys [a]}}]\n   (loop [i 0]\n     (if (= i 3)\n       (count a)\n       (recur (inc i))))))\n(defn draw [m s] (f {{:a 5}}))"), "at f line 13"),
        // the second arity of two
        (format!("{OK}(defn f\n  ([] 1)\n  ([a]\n   (inc a)))\n(defn draw [m s] (f :a))"), "at f line 9"),
        // after a macro in the same function
        (format!("{OK}(defn draw [m s]\n  (g/on-key :up\n    :up m\n    :down m)\n  (inc\n    :a))"), "draw line 10"),
        // a newline after `(ns`, two forms on a line, a string of two lines
        (format!("{OK}(def a \"x\ny\") (def b 2)\n(defn draw [m s] (inc a))"), "draw line 8"),
    ] {
        let got = fails(&body);
        assert!(got.ends_with(want), "want {want}, got {got}\n{body}");
    }
}

#[test]
fn a_load_error_names_the_line() {
    let check = |t: &str| ClojureApp::check(&source(t.to_string())).unwrap_err();
    assert!(check("(ns my.t)\n\n(def x\n  (nope))\n").ends_with("nope (line 3)"), "{}", check("(ns my.t)\n\n(def x\n  (nope))\n"));
    assert!(check("(ns my.t)\n(def a 1)\n(def b \\ab)\n").contains("line 3"));
}

/// A baked app's forms are in flash and carry no lines: its source, read again, gives them.
#[test]
fn baked_code_names_the_line_too() {
    let raw = include_str!("../../apps/flap/src/plisp/flap.clj");
    let text = expand_source(raw).unwrap();
    // a line of flap.clj keeps its number
    let at = |t: &str, what: &str| t.lines().position(|l| l.contains(what)).unwrap() + 1;
    assert_eq!(at(raw, "(defn draw"), at(&text, "(defn draw"));
    let src: &'static AppSource = Box::leak(Box::new(AppSource { app_var: Cow::Borrowed("plisp.flap/flap-app"), id: AppId::from_static("plisp/flap"), ..source(text) }));
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::new(src);
    app.on_resume(&mut svc);
    app.on_wheel(Wheel::Click, Side::Right, &mut svc);
    assert!(!app.failed(), "{}", app.error_text());
    // a screen the game cannot use: `draw` fails
    let model = app.model().unwrap().clone();
    let nil = calc_core::Value::Nil;
    let e = app.call_var("plisp.flap/draw", vec![nil, model]).unwrap_err();
    let line: usize = e.rsplit("line ").next().unwrap().parse().unwrap_or_else(|_| panic!("{e}"));
    let from = at(raw, "(defn draw");
    assert!((from + 1..from + 30).contains(&line), "{e}, draw at {from}");
}

#[test]
fn a_live_edit_of_a_whole_file_has_its_lines() {
    let body = format!("{OK}(defn draw [m s] [])");
    let text = format!("(ns my.t\n  (:require [plisp.app :refer [defapp]]))\n\n{body}\n(defapp app {{:id :my/t :name \"T\" :version 1 :input #{{:raw}}}} :init init :update update-fn :view draw)\n");
    let src: &'static AppSource = Box::leak(Box::new(source(text.clone())));
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::new(src);
    app.on_resume(&mut svc);
    assert!(!app.failed(), "{}", app.error_text());
    let e = app.live_eval(&text.replace("[m s] []", "[m s]\n  (inc\n    :a)"), &mut svc).unwrap_err();
    assert!(e.ends_with("draw line 7"), "{e}");
    // one form alone has no line of its own
    let mut app = ClojureApp::new(src);
    app.on_resume(&mut svc);
    let e = app.live_eval("(defn draw [m s]\n (inc :a))", &mut svc).unwrap_err();
    assert!(!e.contains("line"), "{e}");
}

/// The functions a caught error went through are not a later error's.
#[test]
fn a_caught_error_leaves_no_trace() {
    let body = format!("{OK}(defn bad [x]\n  (inc x))\n(defn draw [m s]\n  (try (bad :a)\n    (catch Exception e nil))\n  (nth [1] 7))");
    let got = fails(&body);
    assert!(got.ends_with("at draw line 11"), "{got}");
}
