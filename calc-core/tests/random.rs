//! `rand`, `rand-int` and `rand-nth` (CADR-0102): the range, the spread, and what a host controls.
use calc_core::{Env, eval, print, read};

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

#[test]
fn ranges_and_spread() {
    let env = Env::new();
    for src in [
        "(every? (fn [x] (and (<= 0 x) (< x 6))) (map (fn [_] (rand-int 6)) (range 2000)))",
        "(= 6 (count (set (map (fn [_] (rand-int 6)) (range 200)))))",
        "(every? (fn [x] (and (<= x 0) (< -6 x))) (map (fn [_] (rand-int -6)) (range 500)))",
        "(every? (fn [x] (and (<= 0 x) (< x 1))) (map (fn [_] (rand)) (range 500)))",
        "(every? (fn [x] (and (<= 0 x) (< x 5/2))) (map (fn [_] (rand 5/2)) (range 500)))",
        "(= #{0 1 2} (set (map (fn [_] (rand-int 2.5)) (range 200))))",
        "(= #{:a :b :c} (set (map (fn [_] (rand-nth [:a :b :c])) (range 200))))",
        "(= 1 (count (distinct (map (fn [_] (rand-int 1)) (range 50)))))",
        // each face of a die within a quarter of the mean
        "(every? (fn [[_ n]] (and (< 750 n) (< n 1250))) (frequencies (map (fn [_] (rand-int 6)) (range 6000))))",
        "(< 450 (reduce + (map (fn [_] (rand)) (range 1000))) 550)",
        "(let [b (rand-int 9000000000000000000)] (and (<= 0 b) (< b 9000000000000000000)))",
        "(neg? (rand-int (- (- 9223372036854775807) 1)))",
    ] {
        assert_eq!(run(&env, src), "true", "{src}");
    }
}

#[test]
fn a_fresh_environment_repeats() {
    let go = || run(&Env::new(), "(vec (map (fn [_] (rand-int 1000)) (range 5)))");
    assert_eq!(go(), go());
}
