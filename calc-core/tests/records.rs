//! Records and types (CADR-0172 parts 2 and 3). The cases Babashka agrees with are in
//! `tests/transcripts/clj-records.toml` (`lab run h1`); these are where Babashka and Clojure on
//! the JVM differ, the errors, and p'lisp's own choices (DIVERGENCES 138). They run in the tree
//! evaluator and in the VM, which must agree. `MODE` is process-wide, so this file has one test.
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::{Env, eval, print, read};
use std::sync::atomic::Ordering::Relaxed;

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

/// Each line, and what it prints. A `!!` expectation is a prefix of the error.
const CASES: &[(&str, &str)] = &[
    ("(defrecord R [a b])", "user.R"),
    ("(defprotocol P (m [x]) (m2 [x y]))", "P"),
    // The JVM: a record without a field is a plain map (Babashka keeps the record).
    ("(dissoc (->R 1 2) :a)", "{:b 2}"),
    ("(dissoc (assoc (->R 1 2) :c 3) :c)", "#user.R{:a 1, :b 2}"),
    ("(meta (dissoc (with-meta (->R 1 2) {:k 1}) :a))", "{:k 1}"),
    ("(let [r (with-meta (->R 1 2) {:k 1})] [(meta r) (type r) (record? r) (meta (assoc r :a 5))])", "[{:k 1} user.R true {:k 1}]"),
    ("(select-keys (->R 1 2) [:a])", "{:a 1}"),
    // A record is not a function; a map is.
    ("((->R 1 2) :a)", "!! user.R cannot be cast to clojure.lang.IFn"),
    ("[(ifn? (->R 1 2)) (ifn? {})]", "[false true]"),
    ("(empty (->R 1 2))", "!! Can't create empty: user.R"),
    ("(->R 1)", "!! Wrong number of args (1)"),
    ("(map->R nil)", "#user.R{:a nil, :b nil}"),
    // A record and a plain map are different keys.
    ("[(get {(->R 1 2) :r} {:a 1 :b 2}) (get {(->R 1 2) :r} (->R 1 2)) (contains? #{{:a 1 :b 2}} (->R 1 2))]", "[nil :r false]"),
    // p'lisp prints a record for `str` too (the JVM gives `user.R@1f2e3d`, an address).
    ("(str (->R 1 2))", "\"#user.R{:a 1, :b 2}\""),
    // Records past 8 entries (the hash index, CADR-0175) keep their type.
    ("(type (reduce (fn [r i] (assoc r i i)) (->R 1 2) (range 12)))", "user.R"),
    ("(count (dissoc (reduce (fn [r i] (assoc r i i)) (->R 1 2) (range 12)) 3 4))", "12"),
    // deftype and reify values print by type name only (no address).
    ("(deftype T [x] P (m [_] x))", "user.T"),
    ("[(->T 1) (m (->T 5)) (type (->T 1))]", "[#object[user.T] 5 user.T]"),
    ("(m (reify P (m [_] :r)))", ":r"),
    ("(type (reify P (m [_] :r)))", "user.reify"),
    ("(m2 (reify P (m [_] :r)) 1)", "!! No implementation of method: :m2 of protocol: #'user/P found for class: user.reify"),
    ("(m (->R 1 2))", "!! No implementation of method: :m of protocol: #'user/P found for class: user.R"),
    ("(reify Object (toString [_] \"x\"))", "!! reify: Object methods"),
    ("(defrecord Bad [a] P (m []))", "!! defrecord: method m needs at least one parameter"),
    // The `extend-type` style, all arities in one method, works too.
    ("(defrecord S [a] P (m2 ([this y] [a y])))", "user.S"),
    ("(m2 (->S 1) 2)", "[1 2]"),
    // A record of a type defined again is equal to one of the old definition.
    ("(def old (->S 1))", "#'user/old"),
    ("(defrecord S [a])", "user.S"),
    ("(= old (->S 1))", "true"),
    // A record method can call itself through the protocol.
    ("(defprotocol Cnt (cnt [x n]))", "Cnt"),
    ("(defrecord C [] Cnt (cnt [this n] (if (zero? n) :done (cnt this (dec n)))))", "user.C"),
    ("(cnt (->C) 40)", ":done"),
    // Inside a method its own name is the protocol function, which dispatches on its argument.
    ("(defprotocol Sz (size [x]))", "Sz"),
    ("(defrecord Leaf [] Sz (size [_] 1))", "user.Leaf"),
    ("(defrecord Node [l r] Sz (size [_] (+ (size l) (size r))))", "user.Node"),
    ("(size (->Node (->Leaf) (->Node (->Leaf) (->Leaf))))", "3"),
    ("(do (extend-type Long Sz (size [x] (size (str x)))) (extend-type String Sz (size [s] (count s))) (size 12345))", "5"),
    // A reify value answers only to the protocol it names, not to one of the same name elsewhere.
    ("(ns other)", "nil"),
    ("(defprotocol P (m [x]))", "P"),
    ("(def w (reify P (m [_] :other)))", "#'other/w"),
    ("[(m w) (satisfies? user/P w) (satisfies? P w)]", "[:other false true]"),
    ("(user/m w)", "!! No implementation of method: :m of protocol: #'user/P found for class: other.reify"),
    ("(ns user)", "nil"),
    ("(defrecord D [a a])", "!! defrecord: duplicate field a"),
    ("(transient (->R 1 2))", "!! cannot be cast to clojure.lang.IEditableCollection"),
    ("(let [r (with-meta (->R 1 2) {:k 1}) u (update-vals r inc)] [u (meta u) (record? u)])", "[{:a 2, :b 3} {:k 1} false]"),
];

#[test]
fn records_and_types_agree_in_the_vm_and_the_tree() {
    let go = |mode| {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        CASES.iter().map(|(l, _)| run(&env, l)).collect::<Vec<_>>()
    };
    let (tree, vm) = (go(OFF), go(ALL));
    MODE.store(IMAGES, Relaxed);
    for (((l, want), a), b) in CASES.iter().zip(&tree).zip(&vm) {
        assert_eq!(a, b, "tree and VM differ on {l}");
        if let Some(prefix) = want.strip_prefix("!! ") {
            assert!(a.starts_with("!! ") && a.contains(prefix), "{l}: got {a}, want an error with {prefix}");
        } else {
            assert_eq!(a, want, "{l}");
        }
    }
}
