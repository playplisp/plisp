//! `plisp.html.native` (corelib/html.rs): the hiccup renderer in Rust. `plisp-edge/test.mjs`
//! checks it against the p'lisp reference (`plisp-edge/html.clj`) byte for byte; these pin the rules.
use calc_core::{Env, eval, print, read};

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

fn html(src: &str) -> String {
    let env = Env::with_prelude();
    let out = run(&env, &format!("(plisp.html.native/render {src})"));
    out.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .map(|s| s.replace("\\\"", "\""))
        .unwrap_or(out)
}

#[test]
fn elements_attributes_and_text() {
    assert_eq!(
        html(
            r#"[:p.a.b {:id "x" :hidden true :off false :z nil :title "1<2"} "a & b" nil (list [:br] [:em 3])]"#
        ),
        r#"<p id="x" hidden title="1&lt;2" class="a b">a &amp; b<br><em>3</em></p>"#
    );
    assert_eq!(
        html(r#"[:div#main.wide.dark {:class "x"} [:pre#src]]"#),
        r#"<div id="main" class="wide dark x"><pre id="src"></pre></div>"#
    );
    // An :id in the map wins, in the tag id's place.
    assert_eq!(
        html(r#"[:p#a {:title "t" :id "b"}]"#),
        r#"<p id="b" title="t"></p>"#
    );
    assert_eq!(
        html(r#"[:ul (for [i (range 2)] [:li i])]"#),
        "<ul><li>0</li><li>1</li></ul>"
    );
    assert_eq!(html(r#""<&>""#), "&lt;&amp;&gt;");
}

#[test]
fn html5_escape_and_errors() {
    let env = Env::with_prelude();
    assert_eq!(
        run(&env, r#"(plisp.html.native/html5 [:html {:lang "en"}])"#),
        r#""<!doctype html>\n<html lang=\"en\"></html>""#
    );
    assert_eq!(run(&env, r#"(plisp.html.native/escape 5)"#), r#""5""#);
    assert!(run(&env, "(plisp.html.native/render [])").starts_with("!!"));
    assert!(run(&env, "(plisp.html.native/render [1])").starts_with("!!"));
    // Deep nesting is an error (the evaluator's stack guard, or the renderer's 200 levels), never a crash.
    let deep = |n: u32| {
        run(
            &env,
            &format!("(plisp.html.native/render (reduce (fn [x _] [:b x]) \"\" (range {n})))"),
        )
    };
    assert!(deep(50).starts_with("\"<b><b>"));
    assert!(deep(1000).starts_with("!!"));
    // A chain of lazy seqs counts toward the limit too.
    assert!(
        run(
            &env,
            "(plisp.html.native/render (reduce (fn [a _] (lazy-seq (list a))) nil (range 100000)))"
        )
        .starts_with("!!")
    );
    // `name` as p'lisp has it: the namespace is the part before the first `/`.
    assert_eq!(
        run(&env, r#"(plisp.html.native/render [(keyword "a/b/c")])"#),
        r#""<b/c></b/c>""#
    );
    assert!(run(&env, "(plisp.html.native/render [:..])").starts_with("!!"));
}
