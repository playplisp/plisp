//! Bug hunt: the bytecode VM and the tree evaluator must give the same answer for every line of a
//! corpus (one expression per line, each in a fresh environment).
use calc_core::vm::{ALL, MODE, OFF};
use calc_core::{Env, eval, print, read};
use std::sync::atomic::Ordering::Relaxed;

fn run(src: &str) -> String {
    let env = Env::with_prelude();
    let pre = "(require '[clojure.string :as str])";
    let go = |s: &str| match read(s).and_then(|f| eval(&f, &env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    };
    let _ = go(pre);
    go(src)
}

#[test]
fn vm_and_tree_agree_on_the_corpus() {
    let corpus = include_str!("data/bughunt_corpus.txt");
    let mut diffs = Vec::new();
    for line in corpus.lines().filter(|l| !l.trim().is_empty()) {
        MODE.store(OFF, Relaxed);
        let t = run(line);
        MODE.store(ALL, Relaxed);
        let v = run(line);
        if t != v && !(t.starts_with("!!") && v.starts_with("!!")) {
            diffs.push(format!("{line}\n    tree: {t:.80}\n    vm:   {v:.80}"));
        }
    }
    MODE.store(calc_core::vm::IMAGES, Relaxed);
    assert!(diffs.is_empty(), "{} differ:\n{}", diffs.len(), diffs.iter().take(15).cloned().collect::<Vec<_>>().join("\n"));
}
