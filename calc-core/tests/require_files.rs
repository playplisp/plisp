//! `require` loads a namespace from its file through the source hook (CADR-0199).
use calc_core::value::Gc;
use calc_core::{Env, eval, print, read};

fn run(env: &Env, src: &str) -> String {
    match eval(&read(src).unwrap(), env) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

/// An `Env` whose source hook serves `files` (path, text), counting each read.
fn with_files(files: &[(&'static str, &'static str)]) -> (Env, Gc<core::cell::Cell<u32>>) {
    let env = Env::new();
    let reads = Gc::new(core::cell::Cell::new(0));
    let r = reads.clone();
    let files: Vec<(&'static str, &'static str)> = files.to_vec();
    env.set_source(Some(Gc::new(move |path: &str| {
        let hit = files.iter().find(|(p, _)| *p == path).map(|(_, t)| t.to_string());
        if hit.is_some() {
            r.set(r.get() + 1);
        }
        hit
    })));
    (env, reads)
}

#[test]
fn the_path_comes_from_the_name() {
    assert_eq!(calc_core::ns::ns_path("plisp.snake.view"), "plisp/snake/view");
    assert_eq!(calc_core::ns::ns_path("my-app.core-art"), "my_app/core_art");
}

#[test]
fn require_loads_a_file_and_its_requires_once() {
    let (env, reads) = with_files(&[
        ("a/core.clj", "(ns a.core (:require [a.util :as u] [a.art :refer [dot]])) (def x (u/twice (dot)))"),
        ("a/util.clj", "(ns a.util (:require [a.art])) (defn twice [n] (* 2 n)) (def made ::here)"),
        ("a/art.cljc", "(ns a.art) (defn dot [] #?(:cljs 0 :default 21))"),
    ]);
    assert_eq!(run(&env, "(require '[a.core :as c])"), "nil");
    assert_eq!(run(&env, "c/x"), "42");
    // `::k` reads in the file's own namespace; `*ns*` is back to `user`.
    assert_eq!(run(&env, "a.util/made"), ":a.util/here");
    assert_eq!(run(&env, "(str *ns*)"), "\"user\"");
    assert_eq!(reads.get(), 3);
    // Loaded once: a second require reads nothing; :reload reads again.
    assert_eq!(run(&env, "(require 'a.util)"), "nil");
    assert_eq!(reads.get(), 3);
    assert_eq!(run(&env, "(require 'a.util :reload)"), "nil");
    assert_eq!(reads.get(), 4);
}

#[test]
fn ns_loads_what_it_requires() {
    let (env, _) = with_files(&[("lib/sq.clj", "(ns lib.sq) (defn sq [x] (* x x))")]);
    assert_eq!(run(&env, "(ns app (:require [lib.sq :refer [sq]]))"), "nil");
    assert_eq!(run(&env, "(sq 7)"), "49");
    assert_eq!(run(&env, "(str *ns*)"), "\"app\"");
}

#[test]
fn a_cycle_is_refused_as_clojure_says() {
    let (env, _) = with_files(&[
        ("a.clj", "(ns a (:require [b]))"),
        ("b.clj", "(ns b (:require [a]))"),
    ]);
    assert_eq!(run(&env, "(require 'a)"), "!! eval error: Cyclic load dependency: [ a ]->b->[ a ]");
    assert_eq!(run(&env, "(str *ns*)"), "\"user\"");
}

#[test]
fn a_missing_or_misnamed_file_is_refused() {
    let (env, _) = with_files(&[("x/y.clj", "(ns x.z) (def q 1)")]);
    assert!(run(&env, "(require 'nope)").contains("Could not locate nope"));
    assert_eq!(run(&env, "(require 'x.y)"), "!! eval error: namespace 'x.y' not found after loading '/x/y'");
}

#[test]
fn a_failed_load_keeps_its_defs_and_tries_again() {
    let (env, reads) = with_files(&[("f.clj", "(ns f) (def before 1) (undefined-fn) (def after 2)")]);
    assert!(run(&env, "(require 'f)").contains("Unable to resolve symbol: undefined-fn"));
    assert_eq!(run(&env, "f/before"), "1");
    assert_eq!(run(&env, "(str *ns*)"), "\"user\"");
    run(&env, "(require 'f)");
    assert_eq!(reads.get(), 2);
}

#[test]
fn without_a_hook_nothing_loads() {
    let env = Env::new();
    assert!(run(&env, "(require 'a.core)").contains("Could not locate a.core"));
}

#[test]
fn a_deep_chain_of_requires_stops_with_the_depth_error() {
    // n0 requires n1 … requires n199: each load costs stack, so the chain ends in an error, not a crash.
    let files: Vec<(&'static str, &'static str)> = (0..200)
        .map(|i| {
            let path: &'static str = Box::leak(format!("n{i}.clj").into_boxed_str());
            let text: &'static str = Box::leak(format!("(ns n{i} (:require [n{}]))", i + 1).into_boxed_str());
            (path, text)
        })
        .collect();
    let (env, _) = with_files(&files);
    let out = run(&env, "(require 'n0)");
    assert!(out.starts_with("!!"), "{out}");
    assert_eq!(run(&env, "(str *ns*)"), "\"user\"");
    // A short chain loads.
    let (env, _) = with_files(&files[190..]);
    assert!(run(&env, "(require 'n190)").contains("Could not locate n200"));
}
