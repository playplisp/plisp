//! The bytecode VM against the tree evaluator (`calc_core::vm`, bytecode-vm-memo.md V1). `MODE` is
//! process-wide, so every test here holds `lock`.
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::wheel::Wheel;
use calc_core::{Env, Input, Key, MemoryServices, eval, print, read};
use std::borrow::Cow;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};

static LOCK: Mutex<()> = Mutex::new(());

struct Held(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Held {
    fn drop(&mut self) {
        MODE.store(IMAGES, Relaxed);
    }
}

fn lock() -> Held {
    Held(LOCK.lock().unwrap_or_else(|e| e.into_inner()))
}

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

/// Every line in the tree evaluator and in the VM, each in a fresh `Env`: the same results.
fn same(lines: &[&str]) {
    let go = |mode| {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        lines.iter().map(|l| run(&env, l)).collect::<Vec<_>>()
    };
    let (tree, vm) = (go(OFF), go(ALL));
    for ((l, a), b) in lines.iter().zip(&tree).zip(&vm) {
        assert_eq!(a, b, "{l}");
    }
}

#[test]
fn the_vm_and_the_tree_agree() {
    let _l = lock();
    same(&[
        "(defn f [a b] (let [c (+ a b) d (* c c)] (if (> d 10) {:a a :d d} [a (or nil b) (and a b nil)])))",
        "[(f 1 2) (f 5 6) (f 0 0)]",
        "(defn g [n] (loop [i 0 acc []] (cond (= i n) acc (even? i) (recur (inc i) (conj acc i)) :else (recur (inc i) acc))))",
        "(g 9)",
        "(defn h [x] (case x 1 :one (2 3) :few (when-not x :none)))",
        "[(h 1) (h 3) (h nil) (h 9)]",
        "(defn r [n acc] (if (zero? n) acc (recur (dec n) (+ acc n))))",
        "(r 5000 0)",
        "(defn k [xs y] (->> xs (map (fn [x] (+ x y))) (filter odd?) vec))",
        "(k [1 2 3 4] 10)",
        "(defn sh [first] (let [inc dec] [(inc first) (do first)]))",
        "(sh 4)",
        "(defn when-like [if-not] [if-not (let [x 1 x (inc x)] x)])",
        "(when-like 3)",
        "(defn nest [x] (let [f (fn [y] (let [x (* x y)] x))] [(f 2) x]))",
        "(nest 7)",
        "(defn m [a] {:k a :j {:i [a a]} :s #{a}})",
        "(m 1)",
        "(defn bad [x] (undefined-thing x))",
        "(bad 1)",
        "(defn bad2 [x] (x))",
        "(bad2 1)",
        "(defn bad3 [x] (+ x :a))",
        "(bad3 1)",
        "(f 1)",
        "(defn d [{:keys [a b]} [c & more]] [a b c more])",
        "(d {:a 1 :b 2} [3 4 5])",
        "(defn t [x] (if x (do (when x 1) (if-not x 2 3)) nil))",
        "[(t 1) (t nil)]",
        "(defn rec-in-tree [n acc] (case n 0 acc (recur (dec n) (conj acc n))))",
        "(rec-in-tree 4 [])",
        "(defn not-tail [n] (+ 1 (recur n)))",
        "(not-tail 1)",
        "(defn wrong-count [n] (recur n n))",
        "(wrong-count 1)",
        "(defn wrong-count-tree [n] (case n 0 1 (recur n n)))",
        "(wrong-count-tree 3)",
        // a pattern in a tree that hides a local which is read later
        "(defn hide [x m] (let [{:as x} m y (count x)] y))",
        "(hide 1 {:a 2})",
        "(defn hide2 [x m] [(when-let [{:as x} m] (count x)) x])",
        "(hide2 1 {:a 2})",
        "(defn hide3 [x m] [(for [{x :a} m] (inc x)) x])",
        "(hide3 1 [{:a 2}])",
        "(defn hide4 [x m] [(doseq [x m] (inc x)) x])",
        "(hide4 5 [1 2])",
        "(defn hide5 [x] [((fn [x] (inc x)) 1) x])",
        "(hide5 9)",
        "(defn hide6 [x m] [(when-let [[x & more] m] [x more]) x])",
        "(hide6 7 [1 2 3])",
        "(defn hide7 [x m] [(let [{:keys [x] :or {x 4}} m] x) x])",
        "(hide7 7 {})",
        "(defn both [a] (and a (or false (and 1 a))))",
        "[(both 2) (both nil) (both false)]",
    ]);
}

#[test]
fn a_name_means_what_it_means_at_the_call() {
    let _l = lock();
    same(&[
        "(defn f [x] (inc x))",
        "(f 1)",
        "(defn inc [x] (* 100 x))",
        "(f 1)",
        "(declare later)",
        "(defn g [x] (later x))",
        "(g 1)",
        "(defn later [x] [:later x])",
        "(g 1)",
        "(defn later [x] [:again x])",
        "(g 1)",
        "(defn when-user [x] (if-let [y x] y :no))",
        "(when-user nil)",
        "(defn h [x] (when x 1))",
        "(h 1)",
        "(defn when [& xs] :mine)",
        "(h 1)",
        "(ns other.place)",
        "(defn inc [x] :other)",
        "(defn f2 [x] (inc x))",
        "(f2 1)",
        "(in-ns 'user)",
        "(other.place/f2 1)",
        "(f 1)",
        // a name that changes while the function runs
        "(defn mid [] (def dec inc) (dec 10))",
        "(mid)",
        "(defn even? [x] :mine)",
        "(defn by-call [] (redefine) (odd? 3))",
        "(defn redefine [] (def odd? even?))",
        "(by-call)",
        "(ns a.a)",
        "(defn foo [] :a)",
        "(defn go [] (in-ns 'b.b) (foo))",
        "(ns b.b)",
        "(defn foo [] :b)",
        "(in-ns 'a.a)",
        "(go)",
    ]);
}

#[test]
fn closures_agree() {
    let _l = lock();
    same(&[
        "(defn adder [n] (fn [x] (+ x n)))",
        "[((adder 1) 10) ((adder 2) 10) (= (adder 1) (adder 1))]",
        "(defn twice [a b] (let [c (* a b)] (map (fn [x] (map (fn [y] [a c x y]) [b x])) [1 2])))",
        "(twice 3 4)",
        "(defn shadow [x] (let [x (inc x) f (fn [y] (let [y x x 5] [x y]))] [(f 0) x]))",
        "(shadow 1)",
        "(defn hides-form [when] ((fn [x] [x when]) 1))",
        "(hides-form 7)",
        "(defn hides-core [inc] ((fn [x] (inc x)) 1))",
        "(hides-core dec)",
        "(defn in-loop [n] (loop [i 0 fs []] (if (= i n) (map (fn [f] (f)) fs) (recur (inc i) (conj fs (fn [] i))))))",
        "(in-loop 4)",
        "(defn many [k] (let [f (fn ([] k) ([a] [k a]) ([a & more] [k a more]))] [(f) (f 1) (f 1 2 3)]))",
        "(many :k)",
        "(defn self [n] ((fn go [i] (if (zero? i) n (go (dec i)))) 3))",
        "(self 9)",
        "(defn pat [m] (map (fn [{:keys [a]}] [a m]) [m m]))",
        "(pat {:a 1})",
        "(defn tree-inside [k] (map (fn [x] (case x 1 k 2 [k x] :no)) [1 2 3]))",
        "(tree-inside 5)",
        "(defn recur-inside [n] (map (fn [i acc] (if (zero? i) [n acc] (recur (dec i) (+ acc n)))) [3 2] [0 0]))",
        "(recur-inside 10)",
        "(defn lazy-inside [a b] (take 3 (filter (fn [x] (> x a)) (for [y [1 2 3 4 5 6]] (+ y b)))))",
        "(lazy-inside 4 2)",
        "(def kept (adder 100))",
        "(kept 1)",
        "kept",
        "(defn bad [n] ((fn [x] (+ x n)) 1 2))",
        "(bad 1)",
        "(defn redef [n] (fn [x] (helper x n)))",
        "(def held (redef 1))",
        "(defn helper [x n] [:one x n])",
        "(held 2)",
        "(defn helper [x n] [:two x n])",
        "(held 2)",
        "(defn swap-in [a] (swap! a (fn [v] (conj v (count v)))) @a)",
        "(swap-in (atom []))",
    ]);
}

/// The results of long walks. That no register keeps a head is checked under the meter, by the lab
/// cases `cf3-*` and `frm1-*-walks-*` run with `MODE` `ALL` (HISTORY, V1).
#[test]
fn long_walks_agree() {
    let _l = lock();
    same(&[
        "(defn w [xs] (last xs))",
        "(w (range 200000))",
        "(defn w2 [xs] (when (seq xs) (reduce + xs)))",
        "(w2 (range 200000))",
        "(defn w3 [xs] (let [n 1] (loop [s xs i 0] (if (seq s) (recur (rest s) (inc i)) i))))",
        "(w3 (range 100000))",
    ]);
}

/// A function too big for the format runs in the tree evaluator.
#[test]
fn a_function_past_the_limits_agrees() {
    let _l = lock();
    let big = format!("(defn big [x] [{}])", "x ".repeat(300));
    let many = format!("(defn many [x] (+ {}))", "x ".repeat(260));
    // 63, 64, 65 and 70 registers: `last_uses` reads up to 64
    for n in [61, 62, 63, 64, 70] {
        let lets: String = (0..n).map(|i| format!("a{i} (conj [x] {i}) ")).collect();
        let sum: String = (0..n).map(|i| format!("(count (conj a{i} 1)) ")).collect();
        let f = format!("(defn wide [x] (let [{lets}] [{sum} a0 a{}]))", n - 1);
        same(&[&f, "(wide 7)", "(wide 8)"]);
    }
    same(&[&big, "(count (big 1))", "(count (big 1))", &many, "(many 2)"]);
}

type Game = (&'static str, &'static [&'static str], &'static str);

const GAMES: &[Game] = &[
    (
        "plisp/snake",
        &[
            include_str!("../../apps/snake/src/plisp/snake/art.clj"),
            include_str!("../../apps/snake/src/plisp/snake/input.clj"),
            include_str!("../../apps/snake/src/plisp/snake/rules.clj"),
            include_str!("../../apps/snake/src/plisp/snake/view.clj"),
            include_str!("../../apps/snake/src/plisp/snake/app.clj"),
        ],
        "plisp.snake.app/snake",
    ),
    ("plisp/paddle", &[include_str!("../../apps/paddle/src/plisp/paddle.clj")], "plisp.paddle/paddle"),
    (
        "plisp/snake-mini",
        &[include_str!("../../apps/snake-mini/src/plisp/snake_mini.clj")],
        "plisp.snake-mini/snake",
    ),
    ("plisp/flap", &[include_str!("../../apps/flap/src/plisp/flap.clj")], "plisp.flap/flap-app"),
    (
        "plisp/runner",
        &[include_str!("../../apps/runner-mini/src/plisp/runner_mini.clj")],
        "plisp.runner-mini/runner-app",
    ),
    (
        "plisp/flameball",
        &[include_str!("../../apps/flameball/src/plisp/flameball.clj")],
        "plisp.flameball/flameball",
    ),
    (
        "plisp/deepdive",
        &[include_str!("../../apps/deepdive/src/plisp/deepdive.clj")],
        "plisp.deepdive/deepdive",
    ),
    (
        "plisp/slipstream",
        &[
            include_str!("../../apps/slipstream/src/plisp/slipstream/view3d.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/world.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream/view.clj"),
            include_str!("../../apps/slipstream/src/plisp/slipstream.clj"),
        ],
        "plisp.slipstream/slipstream",
    ),
    ("plisp/rps", &[include_str!("../../apps/rps-mini/src/plisp/rps_mini.clj")], "plisp.rps-mini/rps"),
    ("plisp/tally", &[include_str!("../../apps/tally/src/plisp/tally.clj")], "plisp.tally/tally"),
    ("plisp/timer", &[include_str!("../../apps/timer/src/plisp/timer.clj")], "plisp.timer/timer"),
    ("plisp/converter", &[include_str!("../../apps/converter/src/plisp/converter.clj")], "plisp.converter/converter"),
    ("plisp/bits", &[include_str!("../../apps/bits/src/plisp/bits.clj")], "plisp.bits/bits"),
    ("plisp/resistor", &[include_str!("../../apps/resistor/src/plisp/resistor.clj")], "plisp.resistor/resistor"),
    ("plisp/plot", &[include_str!("../../apps/plot/src/plisp/plot.clj")], "plisp.plot/plot"),
    ("plisp/steps", &[include_str!("../../apps/steps/src/plisp/steps.clj")], "plisp.steps/steps"),
    ("plisp/beam", &[include_str!("../../apps/beam/src/plisp/beam.clj")], "plisp.beam/beam"),
    (
        "system/calculator",
        &[
            include_str!("../../apps/calc/src/plisp/calc/keys.clj"),
            include_str!("../../apps/calc/src/plisp/calc/editor.clj"),
            include_str!("../../apps/calc/src/plisp/calc/result.clj"),
            include_str!("../../apps/calc/src/plisp/calc/session.clj"),
            include_str!("../../apps/calc/src/plisp/calc/clock.clj"),
            include_str!("../../apps/calc/src/plisp/calc/save.clj"),
            include_str!("../../apps/calc/src/plisp/calc/app.clj"),
        ],
        "plisp.calc.app/calc",
    ),
];

fn start(g: &Game) -> (ClojureApp, MemoryServices) {
    let files = g.1.iter().map(|f| {
        Cow::Owned(if calc_core::expand::mentions_macros(f) {
            calc_core::expand::expand_source(f).unwrap()
        } else {
            f.to_string()
        })
    });
    let src: &'static AppSource = Box::leak(Box::new(AppSource {
        id: AppId::from_static(g.0),
        name: Cow::Borrowed("game"),
        files: Cow::Owned(files.collect()),
        app_var: Cow::Borrowed(g.2),
        screen: (128, 64),
        check_manifest: false,
    }));
    let mut svc = MemoryServices::default();
    let mut app = ClojureApp::new(src);
    app.on_resume(&mut svc);
    (app, svc)
}

/// `src/vm_code.rs` holds the code words of every function the games load. `UPDATE_IMAGES=1`
/// writes it. If a change of `vm::Op` stops the file from compiling, put two empty tables in it
/// and run this again.
#[test]
fn the_flash_code_is_current() {
    let _l = lock();
    MODE.store(IMAGES, Relaxed);
    let mut runs = std::collections::BTreeSet::new();
    let mut in_heap = 0;
    for g in GAMES {
        let app = start(g).0;
        let words = app.words();
        assert!(words.len() > 10, "{}", g.0);
        in_heap += words.iter().filter(|w| !w.1).count();
        runs.extend(words.into_iter().map(|(w, _)| {
            let w = w.trim_matches(['[', ']']).to_string();
            (w.matches("), ").count() + w.matches(" }, ").count() + 1, w)
        }));
    }
    let (mut at, mut index) = (0, Vec::new());
    for (n, _) in &runs {
        index.push(format!("({at}, {n})"));
        at += n;
    }
    let code: Vec<&str> = runs.iter().map(|r| r.1.as_str()).collect();
    let want = format!(
        "// @generated by `UPDATE_IMAGES=1 cargo test -p calc-core --test vm flash_code`.\n\
         pub static CODE: [Op; {at}] = [{}];\npub static RUNS: [(u32, u16); {}] = [{}];\n",
        code.join(",\n"),
        index.len(),
        index.join(", ")
    );
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/vm_code.rs");
    if std::env::var_os("UPDATE_IMAGES").is_some() {
        std::fs::write(path, &want).unwrap();
        return;
    }
    let have = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
    assert!(have == want, "src/vm_code.rs is stale: run `UPDATE_IMAGES=1 cargo test -p calc-core --test vm flash_code` (after the code_image generator)");
    assert_eq!(in_heap, 0, "functions whose words are not found in flash");
}

/// The screens of 200 frames with `calc-bench`'s keys.
fn play(g: &Game, mode: u8) -> Vec<String> {
    MODE.store(mode, Relaxed);
    let (mut app, mut svc) = start(g);
    app.on_wheel(Wheel::Click, calc_core::wheel::Side::Right, &mut svc);
    let mut shots = Vec::new();
    for f in 0..200 {
        match f % 16 {
            0 => app.on_key(Input::Key(Key::Digit(8)), &mut svc),
            4 => app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc),
            8 => app.on_key(Input::Key(Key::Digit(2)), &mut svc),
            12 => app.on_key(Input::KeyUp(Key::Digit(2)), &mut svc),
            // A desk utility moves by its wheel, not by time.
            14 => app.on_wheel(Wheel::Turn(1), calc_core::wheel::Side::Left, &mut svc),
            _ => {}
        }
        svc.tick(50);
        app.tick(&mut svc);
        shots.push(format!("{:?}", app.view()));
    }
    assert!(!app.failed(), "{}: {}", g.0, app.error_text());
    shots
}

#[test]
fn every_game_draws_the_same_screens() {
    let _l = lock();
    for g in GAMES {
        let tree = play(g, OFF);
        assert!(tree.iter().any(|s| *s != tree[0]), "{} did not move", g.0);
        assert!(play(g, IMAGES) == tree, "{}: image code in the VM", g.0);
        assert!(play(g, ALL) == tree, "{}: all code in the VM", g.0);
    }
}

#[test]
fn a_value_that_comes_back_to_an_empty_var_keeps_compiled_code() {
    let env = Env::new();
    run(&env, "(def r 1)");
    let before = env.epoch();
    // as the editor moves `*1`, `*2` and `*3`
    env.var("r").unwrap().root.borrow_mut().take();
    env.intern("r", calc_core::Value::Int(2));
    assert_eq!(env.epoch(), before);
}

/// Compiled code must not keep its own vars alive: an app that closes gives its heap back.
#[test]
fn a_dropped_env_frees_its_vars() {
    let _l = lock();
    MODE.store(ALL, Relaxed);
    let env = Env::new();
    run(&env, "(declare b)");
    run(&env, "(defn a [x] (if (zero? x) x (b (dec x))))");
    run(&env, "(defn b [x] (map (fn [y] (a y)) [x]))");
    assert!(!run(&env, "(a 3)").starts_with("!!"));
    let var = std::rc::Rc::downgrade(&env.var("a").unwrap());
    drop(env);
    assert!(var.upgrade().is_none(), "the var outlives its environment");
}

#[test]
fn patterns_case_and_rest_agree() {
    let _l = lock();
    same(&[
        "(defn a [{:keys [x y] :or {y (+ x 1)} :as m} [p [q & r] :as v] z] [x y m p q r v z])",
        "(a {:x 1} [2 [3 4 5]] 6)",
        "(a {:x 1 :y nil} [2 nil] 6)",
        "(a nil nil nil)",
        "(defn b [m] (let [{n :n {:strs [s] :syms [t]} :in, :x/keys [k] :user/syms [u]} m [f & more] n] [f more s t k u]))",
        "(b {:n [1 2 3] :in {\"s\" 1 't 2} :x/k 9})",
        "(defn c [x {:keys [x] :as y}] [x y])",
        "(c 1 {:x 2})",
        "(defn d [{a :a b a}] [a b])",
        "(d {:a 1})",
        "(defn e [n {:keys [k]} acc] (if (zero? n) [k acc] (recur (dec n) {:k n} (conj acc k))))",
        "(e 3 {:k 9} [])",
        "(defn f [& xs] xs)",
        "[(f) (f 1) (f 1 2)]",
        "(defn g [a & [b c :as more]] [a b c more])",
        "[(g 1) (g 1 2 3 4)]",
        "(g)",
        "(defn h [a & more] (if (seq more) (recur (+ a (first more)) (next more)) a))",
        "(h 1 2 3 4)",
        "(defn i [x] (case x 1 :one (2 :two \"two\") :few nil :nil [1 2] :vec a :sym 3/1 :ratio :other))",
        "(map i [1 2 :two \"two\" nil [1 2] 'a 3 4])",
        "(defn j [x] (case x 1 2))",
        "[(j 1)]",
        "(j 5)",
        "(defn k [n] (loop [n n acc []] (case n 0 acc 3 (recur 1 (conj acc :three)) (recur (dec n) (conj acc n)))))",
        "(k 5)",
        "(defn l [x] [(case (first x) 1 (let [[a b] x] [b a]) nil) x])",
        "(l [1 2])",
        "(defn m [[a b] f] (map (fn [[k v]] [k v a (f b)]) {:x 1}))",
        "(m [1 2] inc)",
        "(defn o [x] (let [[a a] x {:keys [a] :or {a a}} {}] a))",
        "(o [1 2])",
        "(defn p [when] (let [[when] [when]] (if when when 0)))",
        "(p 4)",
        "(defn q [x] (let [[& r :as w] x] [r w]))",
        "(q [1 2])",
        "(defn bad1 [x] (let [[a b] x] a))",
        "(bad1 5)",
        "(defn bad2 [x] (let [{:keys [a]} x] a))",
        "(bad2 5)",
        "(defn bad3 [x] (let [{:nope [a]} x] a))",
        "(bad3 {})",
        "(defn bad4 [x] (let [[a & b c] x] a))",
        "(bad4 [1])",
        "(defn dflt [x] (let [{:keys [a] :or {a (undefined-fn x)}} {}] a))",
        "(dflt 1)",
        "(defn deep [x] (case x [[[[[[[[[[1]]]]]]]]]] :deep :no))",
        "[(deep [[[[[[[[[[1]]]]]]]]]]) (deep 1)]",
        "(defn w [[x & xs]] (last xs))",
        "(w (range 100000))",
    ]);
}

/// A dynamic var read in compiled code sees the innermost `binding` frame (CADR-0166).
#[test]
fn the_vm_reads_binding_frames() {
    let _l = lock();
    same(&[
        "(def ^:dynamic *d* 1)",
        "(defn rd [] *d*)",
        "(defn twice [] (binding [*d* (* 2 *d*)] [(rd) (binding [*d* 7] (rd)) (rd)]))",
        "[(rd) (twice) (rd)]",
        "(binding [*d* 3] (twice))",
        "(defn bad [] (try (binding [*d* 9] (throw (ex-info \"x\" {}))) (catch Exception e (rd))))",
        "(bad)",
        "(declare ^:dynamic *e*)",
        "(defn via [] [(#'rd) (binding [*e* 4] *e*)])",
        "(via)",
        "(defn g0 [] 1)",
        "(defn h0 [] (g0))",
        "[(h0) (with-redefs [g0 (fn [] 2)] (h0)) (h0)]",
        "(binding [*d* 5] (set! *d* 6) (rd))",
        "(defn here [] [*ns* (resolve 'rd) (find-keyword \"k\")])",
        "(here)",
        "(defn show [x] (binding [*print-length* 1] (pr-str x)))",
        "[(show [1 2]) (pr-str [1 2])]",
    ]);
    MODE.store(ALL, Relaxed);
    let env = Env::with_prelude();
    for l in ["(def ^:dynamic *d* 1)", "(defn rd [] *d*)"] {
        run(&env, l);
    }
    assert_eq!(run(&env, "[(rd) (binding [*d* 2] (rd)) (rd)]"), "[1 2 1]");
}

/// `case` tests share the pool: every kind of test still matches, and compiling again (a new name
/// changes the epoch) adds no constant (review of the VM tables change: before the fix, 20
/// recompiles grew the pool 20 → 380).
#[test]
fn case_tests_share_the_pool_and_a_recompile_adds_nothing() {
    let _l = lock();
    MODE.store(ALL, Relaxed);
    let env = Env::new();
    run(&env, "(defn f [x] (case x add 1 :k 2 \"s\" 3 [1 2] 4 (sub mul) 5 1/2 6 99999999999999999999 7 nil 8 \\a 9 0))");
    let want = "[1 2 3 4 5 5 6 7 8 9 0]";
    let call = "[(f 'add) (f :k) (f \"s\") (f [1 2]) (f 'sub) (f 'mul) (f 1/2) (f 99999999999999999999) (f nil) (f \\a) (f 'x)]";
    assert_eq!(run(&env, call), want);
    let n = calc_core::vm::pool_len(&env);
    for i in 0..20 {
        run(&env, &format!("(def new-name-{i} {i})"));
        assert_eq!(run(&env, call), want);
    }
    assert_eq!(calc_core::vm::pool_len(&env), n, "a recompile adds no constant");
}

/// A VM call is charged its measured stack cost (`COST_FN`, CADR-0334), so plain recursion goes
/// past 200 levels under the 1500-unit guard (it stopped at 165) and still ends in a clean error.
#[test]
fn recursion_depth_under_the_measured_charge() {
    let _held = lock();
    // The charge counts thumbv8m bytes; a debug host build has far bigger frames, so run on a big stack
    // (the CLI and calc-host do the same).
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(|| {
            MODE.store(ALL, Relaxed);
            let env = Env::with_prelude();
            run(&env, "(defn d [n] (if (= n 0) 0 (+ 1 (d (- n 1)))))");
            assert_eq!(run(&env, "(d 200)"), "200");
            assert_eq!(run(&env, "(d 5000)"), "!! stack overflow");
            assert_eq!(run(&env, "(d 10)"), "10");
        })
        .unwrap()
        .join()
        .unwrap();
}
