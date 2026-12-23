//! Printing, exceptions and regular expressions (CADR-0129 to CADR-0131): what the transcripts
//! cannot see. The output hook, what no `catch` takes, the VM, and flat drops.
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::{Env, Error, eval, print, read};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Mutex;
use std::sync::atomic::Ordering::Relaxed;

/// `MODE` is process-wide.
static LOCK: Mutex<()> = Mutex::new(());

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

#[test]
fn the_hook_gets_what_is_printed_in_order() {
    let env = Env::with_prelude();
    let got = Rc::new(RefCell::new(String::new()));
    let g = got.clone();
    env.set_out(Some(Rc::new(move |t: &str| g.borrow_mut().push_str(t))));
    run(&env, "(do (print 1) (println \"a\" \\b) (with-out-str (println :no)) (prn \"c\"))");
    assert_eq!(*got.borrow(), "1a b\n\"c\"\n");
    // a long string goes out whole
    got.borrow_mut().clear();
    run(&env, "(print (apply str (repeat 3000 \"x\")))");
    assert_eq!(got.borrow().len(), 3000);
    // a `with-out-str` that fails leaves nothing behind
    got.borrow_mut().clear();
    run(&env, "(with-out-str (print 1) (throw (Exception. \"x\")))");
    run(&env, "(print 2)");
    assert_eq!(*got.borrow(), "2");
    // no hook: the text goes nowhere
    env.set_out(None);
    assert_eq!(run(&env, "(println 1)"), "nil");
}

#[test]
fn guards_and_cancel_cannot_be_caught() {
    // Another test runs every function on the VM for a while; in a debug build this recursion then
    // overflows a test thread's stack.
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = Env::with_prelude();
    run(&env, "(def a (atom 0))");
    let wrap = |body: &str| {
        format!("(try {body} (catch Throwable e (reset! a 1)) (catch :default e (reset! a 2)) (finally (reset! a 3)))")
    };
    run(&env, "(defn deep [n] (inc (deep n)))");
    let r = read(&wrap("(deep 1)")).and_then(|f| eval(&f, &env));
    assert_eq!(r.unwrap_err(), Error::StackOverflow);
    env.set_hooks(Rc::new(|| true), Rc::new(|| ()));
    let r = read(&wrap("(loop [] (recur))")).and_then(|f| eval(&f, &env));
    assert_eq!(r.unwrap_err(), Error::Eval("cancelled".into()));
    // a pattern that never ends is cancelled too
    let r = read("(re-matches #\"(a|aa)+b\" (apply str (repeat 60 \"a\")))").and_then(|f| eval(&f, &env));
    assert_eq!(r.unwrap_err(), Error::Eval("cancelled".into()));
    env.clear_hooks();
    assert_eq!(run(&env, "@a"), "0");
    // a program cannot make a cancel of its own, and one more error is an ordinary one
    assert_eq!(run(&env, "(try (throw (Exception. \"cancelled\")) (catch Exception e :mine))"), ":mine");
}

#[test]
fn the_vm_and_the_tree_agree_on_try() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let lines = [
        "(defn f [x] (try (/ 6 x) (catch ArithmeticException e [:inf x (ex-message e)]) (finally (inc x))))",
        "[(f 2) (f 0)]",
        "(defn g [xs] (let [n (count xs)] (try (reduce + xs) (throw (ex-info \"t\" {:n n})) (catch Exception e [(ex-data e) (count xs) n]))))",
        "(g (map inc (range 5)))",
        "(defn lp [n] (loop [i 0 acc []] (if (= i n) acc (recur (inc i) (conj acc (try (if (odd? i) (throw (ex-info \"o\" {:i i})) i) (catch Exception e (:i (ex-data e)))))))))",
        "(lp 5)",
        "(defn bad [n] (loop [i n] (try (recur (dec i)) (catch Exception e :x))))",
        "(bad 3)",
        "(defn clo [a] (try (fn [b] (try (throw (ex-info \"c\" {:ab [a b]})) (catch Exception e (ex-data e)))) (finally a)))",
        "((clo 1) 2)",
        "(defn sh [e] [(try (throw (Exception. \"m\")) (catch Exception e (ex-message e))) e])",
        "(sh 7)",
        "(defn pr-it [x] (let [y (* 2 x)] (with-out-str (print x y) (doseq [i (range y)] (print i)))))",
        "(pr-it 2)",
        "(defn words [s] (mapv (fn [w] (re-find #\"^\\w\" w)) (re-seq #\"\\S+\" s)))",
        "(words \"one two\")",
        "(defn up [x] (throw (ex-info \"up\" {:x x})))",
        "(defn re-up [x] (try (up x) (catch ArithmeticException e :no)))",
        "(try (re-up 4) (catch Exception e (ex-data e)))",
        "(re-up 4)",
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
    assert_eq!(tree[5], "[0 1 2 3 4]");
    assert_eq!(tree[7], "!! eval error: Can only recur from tail position");
    assert_eq!(tree[18], "{:x 4}");
}

#[test]
fn a_thrown_value_is_never_another_errors() {
    let env = Env::with_prelude();
    // left over from an error nobody caught; then one with the same text of the language's own
    assert_eq!(run(&env, "(throw (ex-info \"not a function\" {:a 1}))"), "!! eval error: not a function");
    assert_eq!(run(&env, "(try (1 2) (catch Exception e [(ex-data e) (ex-message e)]))"), "[nil \"not a function\"]");
}

/// Under the 256 KB meter a held head is out of memory (DIVERGENCES row 60).
#[test]
fn try_holds_no_head() {
    for src in [
        "((fn [xs] (try (reduce + xs) (catch Exception e 0))) (range 100000))",
        "((fn [xs n] (try (reduce + xs) (catch Exception e n) (finally n))) (range 100000) 1)",
        "((fn [xs] (count (with-out-str (print (reduce + xs))))) (range 100000))",
        // a clause reads it: it stays
        "((fn [xs] (try (reduce + xs) (throw (Exception. \"x\")) (catch Exception e (count xs)))) (range 10))",
        "((fn [xs] (try (count xs) (finally (reduce + xs)))) (range 10))",
        "((fn [x] (try (throw (Exception. x)) (catch Exception x (ex-message x)))) \"m\")",
    ] {
        for mode in [OFF, ALL] {
            let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            MODE.store(mode, Relaxed);
            let r = calc_core::mem::scoped(|| {
                calc_core::mem::rearm();
                run(&Env::with_prelude(), src)
            });
            MODE.store(IMAGES, Relaxed);
            assert!(!r.starts_with("!!"), "{src}: {r}");
        }
    }
}

#[test]
fn an_error_no_clause_takes_keeps_its_words() {
    let env = Env::with_prelude();
    assert_eq!(run(&env, "(try (/ 1 0) (catch IllegalStateException e 1))"), "!! eval error: \u{F7} by zero");
    assert_eq!(run(&env, "(let [e (Exception. \"x\")] (try (throw e) (catch Exception f (identical? e f))))"), "true");
    for p in ["a**", "a{2}{2}", "a+++", "a?*"] {
        assert!(run(&env, &format!("(re-pattern \"{p}\")")).starts_with("!!"), "{p}");
    }
}

#[test]
fn a_long_chain_of_causes_drops_flat() {
    let env = Env::with_prelude();
    let src = "(count (ex-data (loop [i 0 e (Exception. \"x\")] (if (= i 20000) (ex-info \"\" {:e e}) (recur (inc i) (ex-info \"\" {:e e} e))))))";
    assert_eq!(run(&env, src), "1");
    let src = "(ex-message (loop [i 0 e (Exception. \"x\")] (if (= i 20000) e (recur (inc i) (RuntimeException. \"m\" e)))))";
    assert_eq!(run(&env, src), "\"m\"");
}

#[test]
fn deep_try_is_a_stack_error_not_a_crash() {
    let _l = LOCK.lock().unwrap_or_else(|e| e.into_inner()); // as in `guards_and_cancel_cannot_be_caught`
    let env = Env::with_prelude();
    run(&env, "(defn t [n] (try (inc (t (inc n))) (catch Exception e (finally n)) (finally 1)))");
    assert!(run(&env, "(t 0)").starts_with("!! "));
    run(&env, "(defn u [n] (try (inc (u (inc n))) (catch Exception e n) (finally 1)))");
    assert_eq!(run(&env, "(u 0)"), "!! stack overflow");
    run(&env, "(defn w [n] (try (throw (Exception. \"x\")) (catch Exception e (w n))))");
    assert_eq!(run(&env, "(w 0)"), "!! stack overflow");
    // text under a long backtrack is bounded by the heap, not the stack
    assert_eq!(run(&env, "(count (re-find #\"(?:a|b)*\" (apply str (repeat 3000 \"ab\"))))"), "6000");
}
