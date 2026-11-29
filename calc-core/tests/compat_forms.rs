//! CORE-7 batch B1 (`calc-core/src/forms/compat.rs`): each new macro inside a function body, in
//! the tree evaluator and in the VM, gives the same result. The REPL results themselves are in
//! `tests/transcripts/clj-core7-b1.toml`, compared with Babashka by `lab run h1`. `MODE` is
//! process-wide, so this file has one test.
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::{Env, eval, print, read};
use std::sync::atomic::Ordering::Relaxed;

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

#[test]
fn b1_macros_agree_in_the_vm_and_the_tree() {
    let lines = [
        "(defn a [x] (as-> x v (inc v) (* v 10) [v v]))",
        "(a 1)",
        "(defn b [xs k] (cond->> xs (pos? k) (map inc) (> k 5) (filter even?) true (into [])))",
        "[(b [1 2 3] 0) (b [1 2 3] 1) (b [1 2 3] 9)]",
        "(defn c [x] (condp = x 1 :one 2 :two :many))",
        "[(c 1) (c 2) (c 3)]",
        "(defn c2 [x] (condp some [x] #{1} :>> inc #{2} :>> dec))",
        "[(c2 1) (c2 2)]",
        "(defn c3 [x] (condp = x 1 :one))",
        "(c3 7)",
        "(defn d [x] (if-some [y x] (inc y) :none))",
        "[(d 1) (d nil)]",
        "(defn d2 [x] (when-some [[p q] x] (+ p q)))",
        "[(d2 [1 2]) (d2 nil)]",
        "(defn e [xs] (when-first [y xs] (* 2 y)))",
        "[(e [4 5]) (e []) (e nil)]",
        "(defn g [] (comment (boom)) :ok)",
        "(g)",
        "(defn h [n] (let [a (atom 0)] (while (< @a n) (swap! a inc)) @a))",
        "(h 7)",
        "(defn i [x] (assert (pos? x) \"must be positive\") x)",
        "[(i 1)]",
        "(i -1)",
        "(defn j [n] (take n (lazy-cat [:a] (range))))",
        "(j 4)",
        "(defn k [] (deref (doto (atom 1) (swap! inc) (swap! * 10))))",
        "(k)",
        "(defn s [first nil? str] (if-some [v first] [v (when-first [w [nil? str]] w)] :no))",
        "[(s 1 2 3) (s nil 2 3)]",
    ];
    let go = |mode| {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        lines.iter().map(|l| run(&env, l)).collect::<Vec<_>>()
    };
    let (tree, vm) = (go(OFF), go(ALL));
    MODE.store(IMAGES, Relaxed);
    for ((l, a), b) in lines.iter().zip(&tree).zip(&vm) {
        assert_eq!(a, b, "{l}");
    }
    let want = [
        (1, "[20 20]"),
        (3, "[[1 2 3] [2 3 4] [2 4]]"),
        (5, "[:one :two :many]"),
        (7, "[2 1]"),
        (9, "!! eval error: No matching clause: 7"),
        (11, "[2 :none]"),
        (13, "[3 nil]"),
        (15, "[8 nil nil]"),
        (17, ":ok"),
        (19, "7"),
        (21, "[1]"),
        (22, "!! eval error: Assert failed: must be positive\n(pos? x)"),
        (24, "(:a 0 1 2)"),
        (26, "20"),
        (28, "[[1 2] :no]"),
    ];
    for (i, w) in want {
        assert_eq!(tree[i], w, "{}", lines[i]);
    }
}
