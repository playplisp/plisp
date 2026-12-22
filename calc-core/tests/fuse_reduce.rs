//! Fused `reduce` over `range`/`map`/`filter` (`corelib/fuse.rs`): the same results, the same
//! error, and the same order of every call as the plain walk. The reference run holds the seq in
//! a `def`, so the seq is shared and the fused path does not apply to its head.
use calc_core::{Env, eval, print, read};

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

const DEFS: &str = "(do (def log (atom [])) \
    (defn pe [x] (swap! log conj [:p x]) (even? x)) \
    (defn p3 [x] (swap! log conj [:q x]) (not= 0 (mod x 3))) \
    (defn sq [x] (swap! log conj [:f x]) (* x x)) \
    (defn bad [x] (swap! log conj [:b x]) (if (= x 40) (throw (ex-info \"boom\" {})) x)) \
    (defn pl [a x] (swap! log conj [:r a x]) (+ a x)) \
    (defn stop [a x] (swap! log conj [:s a x]) (if (> x 50) (reduced [:stopped a x]) (+ a x))) \
    nil)";

/// `(result, log)` of `reduce_form`, where `$S` is the seq expression.
fn go(seq: &str, form: &str, shared: bool) -> (String, String) {
    let env = Env::with_prelude();
    run(&env, DEFS);
    let src = if shared {
        run(&env, &format!("(def s {seq})"));
        form.replace("$S", "s")
    } else {
        form.replace("$S", seq)
    };
    let r = run(&env, &src);
    (r, run(&env, "@log"))
}

fn check(seq: &str, forms: &[&str]) {
    for form in forms {
        let fused = go(seq, form, false);
        let plain = go(seq, form, true);
        assert_eq!(fused, plain, "seq {seq} form {form}");
    }
}

const FORMS: &[&str] = &[
    "(reduce pl $S)",
    "(reduce pl 7 $S)",
    "(reduce stop $S)",
    "(reduce stop 0 $S)",
];

#[test]
fn ranges_and_chunk_edges() {
    for n in [0, 1, 2, 31, 32, 33, 64, 65, 70, 100] {
        check(&format!("(range {n})"), FORMS);
        check(&format!("(map sq (range {n}))"), FORMS);
        check(&format!("(filter pe (range {n}))"), FORMS);
        check(&format!("(map sq (filter pe (range {n})))"), FORMS);
        check(&format!("(filter pe (map sq (range {n})))"), FORMS);
        check(
            &format!("(map sq (filter p3 (filter pe (range {n}))))"),
            FORMS,
        );
        check(
            &format!("(filter p3 (map inc (map sq (range {n}))))"),
            FORMS,
        );
    }
}

#[test]
fn steps_and_directions() {
    for r in [
        "(range 3 90 4)",
        "(range 90 3 -5)",
        "(range 5 5)",
        "(range 5 1)",
    ] {
        check(
            &format!("(map sq (filter pe {r}))"),
            &["(reduce pl $S)", "(reduce stop 1 $S)"],
        );
    }
    // A range that ends at the edge of i64.
    check(
        "(map identity (range 9223372036854775800 9223372036854775807))",
        &["(reduce + 0 $S)"],
    );
}

#[test]
fn other_sources() {
    for src in [
        "[1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40]",
        "'(1 2 3 4 5 6)",
        "(take 45 (iterate inc 0))",
        "#{1 2 3}",
        "nil",
        "[]",
        "(seq [4 5 6])",
        "(concat (range 3) (range 40))",
        "(map sq (take 40 (range)))",
    ] {
        check(&format!("(map sq (filter pe {src}))"), FORMS);
        check(&format!("(map sq {src})"), FORMS);
    }
}

#[test]
fn errors_stop_at_the_same_item() {
    check("(map bad (range 100))", FORMS);
    check("(map sq (map bad (filter pe (range 100))))", FORMS);
    check("(map bad (filter pe (range 100)))", FORMS);
    // Not a function, wrong type, and a reducing function that throws.
    check(
        "(map sq (range 5))",
        &["(reduce (fn [a x] (throw (ex-info \"r\" {}))) $S)"],
    );
    check("(map sq [1 :a 3])", &["(reduce pl $S)"]);
    check("(map 5 (range 5))", &["(reduce pl $S)"]);
    check(
        "(filter nil? (range 5))",
        &["(reduce pl $S)", "(reduce pl 0 $S)"],
    );
}

#[test]
fn empty_and_one_item_rules() {
    check(
        "(filter pe (range 1 2))",
        &["(reduce (fn ([] :zero) ([a x] :two)) $S)"],
    );
    check(
        "(filter pe (range 1 1))",
        &["(reduce (fn ([] :zero) ([a x] :two)) $S)"],
    );
    check(
        "(map sq (range 1))",
        &["(reduce (fn ([] :zero) ([a x] :two)) $S)"],
    );
}

#[test]
fn a_shared_seq_keeps_its_cache() {
    let env = Env::with_prelude();
    run(&env, DEFS);
    run(&env, "(def s (map sq (filter pe (range 40))))");
    run(&env, "(reduce + s)");
    let after_one = run(&env, "(count @log)");
    // The second pass finds the realised cells: no new calls (Clojure caches a lazy seq).
    run(&env, "(reduce + s)");
    assert_eq!(after_one, run(&env, "(count @log)"));
    // A let-bound seq that is read again is shared too.
    let env = Env::with_prelude();
    run(&env, DEFS);
    let r = run(
        &env,
        "(let [s (map sq (range 40))] [(reduce + s) (reduce + s) (count @log)])",
    );
    assert_eq!(r, "[20540 20540 40]");
}

#[test]
fn laziness_survives() {
    let env = Env::with_prelude();
    run(&env, DEFS);
    // An infinite range is not fused, and `reduced` ends it.
    let r = run(&env, "(reduce stop 0 (map identity (range)))");
    assert!(r.starts_with("[:stopped"), "{r}");
    // Building the pipeline runs nothing.
    run(&env, "(reset! log [])");
    run(&env, "(def t (map sq (filter pe (range 100))))");
    assert_eq!(run(&env, "@log"), "[]");
}

/// Steps of `(do (def s <seq or nil>) <form>)`: the seq is held in `s` (shared) or built inside
/// the form (fused). Building the seq costs the same in both.
fn steps(seq: &str, form: &str, shared: bool) -> (String, u32) {
    let env = Env::with_prelude();
    run(&env, DEFS);
    let src = if shared {
        format!("(do (def s {seq}) {})", form.replace("$S", "s"))
    } else {
        format!("(do (def s nil) {})", form.replace("$S", seq))
    };
    let r = run(&env, &src);
    (r, env.last_steps())
}

#[test]
fn step_ticks() {
    // Plain functions: no logging, so only the walk's own steps differ.
    let forms = [
        "(reduce + $S)",
        "(reduce + 5 $S)",
        "(reduce (fn [a x] (if (> x 200) (reduced a) (+ a x))) 0 $S)",
        "(reduce (fn ([] 0) ([a x] (+ a x))) $S)",
    ];
    let mut seqs: Vec<String> = Vec::new();
    for n in [0, 1, 2, 31, 32, 33, 64, 65, 96, 100, 250] {
        for shape in [
            "(range N)",
            "(map inc (range N))",
            "(filter even? (range N))",
            "(filter odd? (range N))",
            "(filter pos? (range N))",
            "(filter neg? (range N))",
            "(map inc (filter even? (range N)))",
            "(filter even? (map inc (range N)))",
            "(filter #(> % 70) (map inc (range N)))",
            "(map inc (filter #(< % 40) (range N)))",
            "(map inc (filter #(> % 70) (range N)))",
            "(filter even? (filter #(< % 40) (map inc (range N))))",
            "(map dec (map inc (filter even? (range N))))",
        ] {
            seqs.push(shape.replace('N', &n.to_string()));
        }
    }
    seqs.push("(map inc (range 5 100 7))".into());
    seqs.push("(filter even? (range 99 3 -4))".into());
    for seq in &seqs {
        for form in forms {
            let fused = steps(seq, form, false);
            let plain = steps(seq, form, true);
            assert_eq!(fused, plain, "seq {seq} form {form}");
        }
    }
}

#[test]
fn more_shapes() {
    let forms = ["(reduce + 0 $S)", "(reduce pl $S)"];
    // A one-item chunk, a step past i64, and a 17-stage chain (over the fusion limit).
    check("(map sq (range 0 100 1000))", &forms);
    check(
        "(map identity (range 0 9223372036854775807 4611686018427387904))",
        &["(reduce + 0 $S)"],
    );
    let mut deep = String::from("(range 40)");
    for _ in 0..17 {
        deep = format!("(map inc {deep})");
    }
    check(&deep, &forms);
    // A shared inner cell: the pipeline over it must not hide its cache.
    let env = Env::with_prelude();
    run(&env, DEFS);
    let r = run(
        &env,
        "(let [r (range 40)] [(reduce + (map inc r)) (first r) (reduce + r)])",
    );
    assert_eq!(r, "[820 0 780]");
}
