//! `assoc`, `conj` and `update` change a collection in place when nothing else holds it
//! (runtime roadmap, 2026-11-24). No program may see the difference: every value that a name, a
//! closure, an atom or another collection still holds keeps its old contents.
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::{Env, eval, print, read};
use std::sync::atomic::Ordering::Relaxed;

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

/// One test, as `MODE` is process-wide: both evaluators.
#[test]
fn old_values_stay_as_they_were() {
    for mode in [OFF, ALL] {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        for (src, want) in [
            ("(def v [1 2 3])", "#'user/v"),
            ("[(assoc v 0 9) v]", "[[9 2 3] [1 2 3]]"),
            ("[(conj v 4) v (assoc v 3 7) v]", "[[1 2 3 4] [1 2 3] [1 2 3 7] [1 2 3]]"),
            ("(defn f [x] (let [y (assoc x 0 :a) z (assoc x 1 :b)] [x y z]))", "#'user/f"),
            ("(f [1 2])", "[[1 2] [:a 2] [1 :b]]"),
            ("(defn g [x] (assoc (assoc x 0 1) 1 2))", "#'user/g"),
            ("(g [0 0])", "[1 2]"),
            ("(defn h [x] (let [c (fn [] x)] [(assoc x 0 5) (c)]))", "#'user/h"),
            ("(h [1])", "[[5] [1]]"),
            ("(def a (atom [1 2]))", "#'user/a"),
            ("[(assoc @a 0 8) @a (swap! a conj 3) @a]", "[[8 2] [1 2] [1 2 3] [1 2 3]]"),
            ("(let [m {:v [1]}] [(update m :v conj 2) m (assoc-in m [:v 0] 9) m])", "[{:v [1 2]} {:v [1]} {:v [9]} {:v [1]}]"),
            ("(let [x [1] y [x x]] [(assoc y 0 (conj x 2)) x y])", "[[[1 2] [1]] [1] [[1] [1]]]"),
            ("(let [m {:a 1}] [(assoc m :a 2 :b 3) (update m :a inc) (update m :z vector) m])", "[{:a 2, :b 3} {:a 2} {:a 1, :z [nil]} {:a 1}]"),
            ("(let [v [1 2] s (seq v) v2 (conj v 3)] [s v v2 (first s)])", "[(1 2) [1 2] [1 2 3] 1]"),
            ("(defn self-in [x] (assoc x 0 x))", "#'user/self-in"),
            ("(self-in [1 2])", "[[1 2] 2]"),
            ("(def steps (loop [i 0 v [0] all []] (if (= i 3) all (recur (inc i) (conj v i) (conj all v)))))", "#'user/steps"),
            ("steps", "[[0] [0 0] [0 0 1]]"),
            ("(defn build [n] (loop [i 0 v []] (if (= i n) (count v) (recur (inc i) (conj v i)))))", "#'user/build"),
            ("(build 500)", "500"),
            ("(reduce (fn [acc x] (conj acc x)) [] [1 2 3])", "[1 2 3]"),
            ("(reduce (fn [m x] (update m (mod x 2) (fn [xs] (conj (or xs []) x)))) {} [1 2 3 4])", "{1 [1 3], 0 [2 4]}"),
            ("(assoc [1 2] 5 0)", "!! eval error: Index 5 out of bounds [0,2]"),
            ("(assoc [1 2] :k 0)", "!! eval error: Key must be integer"),
            ("(update {:a [1]} :a (fn [x] (assoc x 9 0)))", "!! eval error: Index 9 out of bounds [0,1]"),
            ("(assoc {:a 1} :b 2 :c (undefined-name))", "!! eval error: Unable to resolve symbol: undefined-name"),
            ("(assoc [1 2] 0 5 9 9)", "!! eval error: Index 9 out of bounds [0,2]"),
            ("(def kept {:n [1]})", "#'user/kept"),
            ("(update kept :n (fn [x] (conj x (count (:n kept)))))", "{:n [1 1]}"),
            ("kept", "{:n [1]}"),
            // the depth of a value that shrank is right: it may nest deep again
            ("(defn deep [n v] (if (zero? n) v (deep (dec n) [v])))", "#'user/deep"),
            ("(let [v (assoc [(deep 50 1)] 0 1)] (count (deep 60 (deep 50 v))))", "1"),
            ("(count (deep 100 (update {:a (deep 60 1)} :a (fn [x] 1))))", "1"),
            // transients: the source, a key, a captured transient; the depth that shrank
            ("(def src [1 2])", "#'user/src"),
            ("(let [t (transient src)] (conj! t 3) (assoc! t 0 9) [src (persistent! t) src])", "[[1 2] [9 2 3] [1 2]]"),
            ("(def t1 (transient {:a src}))", "#'user/t1"),
            ("(conj! t1 [:b 2])", "#transient[{:a [1 2], :b 2}]"),
            ("(assoc! t1 (map inc src) 1 :a)", "#transient[{:a nil, :b 2, (2 3) 1}]"),
            ("(get t1 '(2 3))", "1"),
            ("(assoc! (transient [0 1]) 0 :a 9 :b)", "!! eval error: Index 9 out of bounds [0,2]"),
            ("(def t2 (transient [0 1]))", "#'user/t2"),
            ("(assoc! t2 0 :a 9 :b)", "!! eval error: Index 9 out of bounds [0,2]"),
            ("t2", "#transient[[:a 1]]"),
            ("(assoc! t2 0 (deep 64 (deep 64 1)))", "!! stack overflow"),
            ("(persistent! t2)", "[:a 1]"),
            ("t2", "#transient[nil]"),
            ("(def t3 (transient [(deep 60 1)]))", "#'user/t3"),
            ("(count (deep 100 (persistent! (pop! t3))))", "1"),
            ("(def t4 (transient {:a (deep 60 1)}))", "#'user/t4"),
            ("(count (deep 100 (persistent! (dissoc! t4 :a))))", "1"),
            ("(def t5 (transient #{(deep 60 1)}))", "#'user/t5"),
            ("(count (deep 100 (persistent! (disj! t5 (deep 60 1)))))", "1"),
            // a lazy item that uses the transient while it is being added
            ("(def t6 (transient #{}))", "#'user/t6"),
            ("(conj! t6 (map (fn [x] (count t6)) [1]))", "!! eval error: Transient used after persistent! call"),
            ("(count t6)", "0"),
            ("(def t7 (transient []))", "#'user/t7"),
            ("(do (conj! t7 t7) (count t7))", "1"),
            ("(count (persistent! t7))", "1"),
        ] {
            assert_eq!(run(&env, src), want, "mode {mode}: {src}");
        }
    }
    MODE.store(IMAGES, Relaxed);
}
