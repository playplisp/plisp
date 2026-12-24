//! The never-crash fuzz suite (PLI-13, docs/CONTRACTS.md §18.12): random program text, at random heap
//! fill levels, must end in a value or a clean error. It must never panic, hang, abort, grow the
//! heap past its limit, or leave the environment unusable for the next form.
//!
//! Three phases share one deterministic generator (xorshift, so a failing case replays from its
//! seed and case number):
//!   1. the reader on byte soup and on truncated or spliced valid text;
//!   2. every public `clojure.core` name called with random arguments (`eval`);
//!   3. the app host: a Clojure app whose `init`, `update` and `view` bodies are random, driven by
//!      random keys, wheel gestures and ticks.
//!
//! Knobs (environment): `FUZZ_CASES` per phase (default 3000, about 2 s), `FUZZ_SEED` (default
//! 1), `FUZZ_SECS` wall-clock limit for the whole run (default 120; a hang fails the test and names
//! the case), `FUZZ_TRACE=1` prints each case before it runs (to find an abort).
//! Long run: `FUZZ_CASES=200000 FUZZ_SEED=7 cargo test -p calc-core --release --test never_crash`.
use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{ALL_KEYS, Input};
use calc_core::mem::{self, Metered};
use calc_core::wheel::{Side, Wheel};
use calc_core::{Env, Gc, MemoryServices, read, rep};

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// The meter is process-global (§18.10): each test holds this for its whole body.
static METER: Mutex<()> = Mutex::new(());

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

const SOUP: &str = "()[]{}\"'`~@#^\\;,:%$&|!?*<>=_.+-/ \n\t0123456789abcdefxyzNILtruefalse";
const WORDS: &[&str] = &[
    "nil",
    "true",
    "false",
    "0",
    "1",
    "-1",
    "2",
    "7",
    "255",
    "256",
    "65536",
    "2147483647",
    "-2147483648",
    "4294967296",
    "9223372036854775807",
    "-9223372036854775808",
    "99999999999999999999999999999999",
    "1/2",
    "-3/7",
    "0.0",
    "-0.0",
    "1.5",
    "##Inf",
    "##-Inf",
    "##NaN",
    "\"\"",
    "\"abc\"",
    "\"héllo\"",
    "\\a",
    "\\newline",
    ":k",
    ":a/b",
    "'x",
    "'a/b",
    "[]",
    "[1 2 3]",
    "{}",
    "{:a 1}",
    "#{}",
    "#{1 2}",
    "()",
    "'(1 2)",
    "(range 3)",
    "(range 1000)",
    "(repeat 5 1)",
    "(vec (range 50))",
    "(str \"a\" 1)",
    "(fn [x] x)",
    "#(inc %)",
    "(atom 0)",
    "(delay 1)",
    "(transient [])",
    "(lazy-seq nil)",
    "(range)",
    "(repeat 1)",
    "(cycle [1 2])",
    "(iterate inc 0)",
    "(sorted-map 1 2)",
    "*ns*",
];

struct Gen<'a> {
    rng: Rng,
    names: &'a [String],
}

impl Gen<'_> {
    fn soup(&mut self, max: usize) -> String {
        let n = self.rng.below(max);
        let chars: Vec<char> = SOUP.chars().collect();
        (0..n).map(|_| *self.rng.pick(&chars)).collect()
    }

    fn atom(&mut self) -> String {
        match self.rng.below(10) {
            0 => format!("{}", self.rng.next() as i64),
            1 => format!("{}", (self.rng.next() % 40) as i64 - 20),
            2 => format!("\"{}\"", "x".repeat(self.rng.below(70))),
            3 => self.names[self.rng.below(self.names.len())].clone(),
            4 => format!("(range {})", self.rng.below(300)),
            5 => format!("{}", (self.rng.next() as i64) as f64 / 7.0),
            _ => self.rng.pick(WORDS).to_string(),
        }
    }

    fn atom_key(&mut self) -> String {
        // distinct keys so the map literal always reads
        format!(":k{}", self.rng.next() % 1_000_000)
    }

    fn form(&mut self, depth: usize) -> String {
        if depth == 0 || self.rng.below(4) == 0 {
            return self.atom();
        }
        match self.rng.below(8) {
            0 => format!("[{}]", self.args(depth - 1, 4)),
            1 => {
                let n = self.rng.below(3);
                let pairs: Vec<String> = (0..n)
                    .map(|_| format!("{} {}", self.atom_key(), self.form(depth - 1)))
                    .collect();
                format!("{{{}}}", pairs.join(" "))
            }
            2 => format!("#{{{}}}", self.args(depth - 1, 3)),
            3 => format!("(fn [a b] {})", self.form(depth - 1)),
            4 => format!(
                "(let [a {}] {})",
                self.form(depth - 1),
                self.form(depth - 1)
            ),
            5 => format!(
                "(if {} {} {})",
                self.form(depth - 1),
                self.form(depth - 1),
                self.form(depth - 1)
            ),
            _ => {
                let head = self.names[self.rng.below(self.names.len())].clone();
                format!("({head} {})", self.args(depth - 1, 5))
            }
        }
    }

    fn args(&mut self, depth: usize, max: usize) -> String {
        let n = self.rng.below(max + 1);
        (0..n)
            .map(|_| self.form(depth))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Shapes that stress depth and size: nesting thousands deep, huge counts, repeated growth.
    fn stress(&mut self) -> String {
        let n = [10, 100, 1000, 5000, 20000, 100_000, 1_000_000, 100_000_000][self.rng.below(8)];
        let d = n.min(30000);
        let f = self.form(1);
        match self.rng.below(14) {
            0 => format!("{}{}", "[".repeat(d), "]".repeat(d)),
            1 => format!("{}1{}", "(".repeat(d), ")".repeat(d)),
            2 => format!("{}{}", "'".repeat(d), "x"),
            3 => format!("(apply str (repeat {n} \"xy\"))"),
            4 => format!("(count (range {n}))"),
            5 => format!("(vec (range {n}))"),
            6 => format!("(reduce (fn [a _] [a]) nil (range {n}))"),
            7 => format!("(reduce (fn [a _] (list a)) nil (range {n}))"),
            8 => format!("(str (reduce (fn [a _] {{:k a}}) nil (range {n})))"),
            9 => format!("(into [] (map (fn [x] {f}) (range {n})))"),
            10 => format!("(loop [a [] i 0] (if (< i {n}) (recur (conj a i) (inc i)) (count a)))"),
            11 => format!("(let [f (fn f [x] (f (inc x)))] (f 0))"),
            12 => format!("(pr-str (repeat {n} [1 2 3]))"),
            _ => format!("(apply + (take {n} (iterate inc 0)))"),
        }
    }

    /// Valid-looking text, cut, spliced or with a character swapped.
    fn mutated(&mut self) -> String {
        let mut s = self.form(3);
        for _ in 0..self.rng.below(3) {
            let chars: Vec<char> = s.chars().collect();
            if chars.is_empty() {
                break;
            }
            let at = self.rng.below(chars.len());
            s = match self.rng.below(3) {
                0 => chars[..at].iter().collect(),
                1 => {
                    let ins = self.soup(4);
                    chars[..at]
                        .iter()
                        .chain(ins.chars().collect::<Vec<_>>().iter())
                        .chain(chars[at..].iter())
                        .collect()
                }
                _ => {
                    let mut c = chars.clone();
                    c[at] = *self.rng.pick(&SOUP.chars().collect::<Vec<_>>());
                    c.into_iter().collect()
                }
            };
        }
        s
    }
}

/// Names that need no fuzzing: they would stop the process or touch the machine, not the language.
const SKIP: &[&str] = &[
    "exit",
    "shutdown-agents",
    "read-line",
    "Thread/sleep",
    "sleep",
];

fn public_names() -> Vec<String> {
    let env = Env::new();
    // `apropos` lists every var as `ns/name`; the printer cuts a long list, so read it item by item.
    let count: usize = rep("(count (apropos \"\"))", &env)
        .expect("apropos counts")
        .parse()
        .expect("a number");
    let mut names: Vec<String> = Vec::new();
    for i in 0..count {
        let item = rep(&format!("(str (nth (apropos \"\") {i}))"), &env).expect("nth of apropos");
        let item = item.trim_matches('"');
        let item = item.strip_prefix("clojure.core/").unwrap_or(item);
        if !SKIP.contains(&item) {
            names.push(item.to_string());
        }
    }
    for extra in [
        "def", "defn", "let", "loop", "recur", "try", "throw", "binding", "doseq", "for", "->",
        "->>", "cond", "case",
    ] {
        names.push(extra.to_string());
    }
    names.sort();
    names.dedup();
    assert!(
        names.len() > 400,
        "only {} public names found; the lister is wrong",
        names.len()
    );
    names
}

/// What a run knows about the case in flight, so the watchdog can name it.
struct Now {
    phase: &'static str,
    index: usize,
    text: String,
}

struct Report {
    failures: Vec<String>,
    cases: usize,
    ok: usize,
    err: usize,
    healthy_apps: usize,
    kinds: std::collections::BTreeMap<&'static str, usize>,
}

fn trace() -> bool {
    std::env::var_os("FUZZ_TRACE").is_some()
}

/// Run `f` once with a random heap ballast, an optional forced-low point, a step budget (the
/// cancel hook ends a loop), and the checks of the contract. Returns a failure text or None.
fn guarded(env: &Env, g: &mut Gen<'_>, now: &Arc<Mutex<Now>>, f: impl FnOnce()) -> Option<String> {
    mem::rearm();
    let base = mem::in_use();
    let overshoots = mem::overshoots();
    // Heap fill: from empty to well past the soft limit, so the low flag and the reserves are hit.
    let room = (mem::SOFT_LIMIT + 24 * 1024).saturating_sub(base);
    let ballast_n = if g.rng.below(3) == 0 {
        0
    } else {
        g.rng.below(room.max(1))
    };
    let ballast: Vec<u8> = Vec::with_capacity(ballast_n);
    let calls = Arc::new(Mutex::new(0usize));
    let (limit, force_at) = (
        60 + g.rng.below(200),
        if g.rng.below(4) == 0 {
            Some(g.rng.below(40))
        } else {
            None
        },
    );
    env.set_hooks(
        Gc::new({
            let calls = calls.clone();
            move || {
                let mut c = calls.lock().unwrap();
                *c += 1;
                if Some(*c) == force_at {
                    mem::force_low(true);
                }
                *c > limit
            }
        }),
        Gc::new(|| {}),
    );
    // One case in eight starts with the low-memory flag already on; the rest of the armed cases
    // trip it at a poll, which only a case that runs 256 steps reaches.
    if g.rng.below(8) == 0 {
        mem::force_low(true);
    }
    let r = catch_unwind(AssertUnwindSafe(f));
    env.clear_hooks();
    mem::force_low(false);
    drop(ballast);
    let mut bad = None;
    if let Err(p) = r {
        let msg = p
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        bad = Some(format!("PANIC: {msg}"));
    } else if mem::overshoots() != overshoots {
        bad = Some("OVERSHOOT: the heap went past its budget".to_string());
    }
    mem::rearm();
    if bad.is_none() {
        // The next form must still work, whatever the last one did to the heap.
        match rep("1", env) {
            Ok(s) if s == "1" => {}
            other => bad = Some(format!("WEDGED: `1` then gave {other:?}")),
        }
    }
    let n = now.lock().unwrap();
    bad.map(|b| {
        format!(
            "{b}\n  phase {} case {}\n  text: {:?}",
            n.phase, n.index, n.text
        )
    })
}

fn set_now(now: &Arc<Mutex<Now>>, phase: &'static str, index: usize, text: &str) {
    let mut n = now.lock().unwrap();
    n.phase = phase;
    n.index = index;
    n.text = text.to_string();
    if trace() {
        eprintln!("[{phase} {index}] {text:?}");
    }
}

fn run_all(cases: usize, seed: u64, now: Arc<Mutex<Now>>) -> Report {
    let names = public_names();
    let mut g = Gen {
        rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        names: &names,
    };
    let mut report = Report {
        failures: Vec::new(),
        cases: 0,
        ok: 0,
        healthy_apps: 0,
        err: 0,
        kinds: Default::default(),
    };
    mem::scoped(|| {
        // Phase 1: the reader.
        let env = Env::new();
        for i in 0..cases {
            let text = if i % 2 == 0 { g.soup(120) } else { g.mutated() };
            set_now(&now, "reader", i, &text);
            if let Some(f) = guarded(&env, &mut g, &now, || {
                let _ = read(&text);
            }) {
                report.failures.push(f);
            }
            report.cases += 1;
        }
        // Phase 2: builtins and special forms through the whole evaluator and printer.
        let mut env = Env::new();
        for i in 0..cases {
            if i % 100 == 99 {
                env = Env::new(); // a case may redefine core names; start clean now and then
            }
            let text = match i % 10 {
                0 | 5 => g.mutated(),
                3 => g.stress(),
                _ => g.form(3),
            };
            set_now(&now, "eval", i, &text);
            if i % 7 == 0 {
                // The macro expander has its own Env: random macro bodies and calls through it.
                let src = format!(
                    "(defmacro mm [a b] {})\n(mm {} {})",
                    g.form(2),
                    g.form(1),
                    g.form(1)
                );
                set_now(&now, "expand", i, &src);
                if let Some(f) = guarded(&env, &mut g, &now, || {
                    let _ = calc_core::expand::expand_source(&src);
                }) {
                    report.failures.push(f);
                }
                report.cases += 1;
            }
            if let Some(f) = guarded(&env, &mut g, &now, || match rep(&text, &env) {
                Ok(_) => report.ok += 1,
                Err(e) => {
                    report.err += 1;
                    *report.kinds.entry(e.kind()).or_insert(0) += 1;
                }
            }) {
                report.failures.push(f);
            }
            report.cases += 1;
        }
        // Phase 3: the app host.
        let env = Env::new();
        for i in 0..(cases / 10).max(20) {
            let (a, b, c) = (g.form(3), g.form(3), g.form(3));
            let text = format!(
                "(ns t)\n(defn init [cx] [{a} []])\n(defn upd [m e cx] [{b} []])\n(defn view [m screen] [[:text 0 0 (str {c})]])\n\
                 (defapp app {{:id :user/t :name \"T\" :uses #{{:link}} :input #{{:raw}}}} :init init :update upd :view view :subs (fn [m] {{:frames 20}}))"
            );
            set_now(&now, "app", i, &text);
            let seed2 = g.rng.next();
            if let Some(f) = guarded(&env, &mut g, &now, || {
                report.healthy_apps += usize::from(drive_app(&text, seed2))
            }) {
                report.failures.push(f);
            }
            report.cases += 1;
        }
    });
    report
}

fn drive_app(text: &str, seed: u64) -> bool {
    let mut rng = Rng(seed | 1);
    let mut app = ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text.to_string())].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: false,
    }));
    let mut svc = MemoryServices::default();
    let force_at = if rng.below(3) == 0 {
        rng.below(30)
    } else {
        usize::MAX
    };
    app.on_resume(&mut svc);
    let healthy = app.error_text().is_empty();
    if !healthy && std::env::var_os("FUZZ_DEBUG").is_some() {
        eprintln!("APP ERR: {}", app.error_text().lines().next().unwrap_or(""));
    }
    for step in 0..30 {
        if step == force_at {
            mem::force_low(true); // the app's own Env owns its hooks, so the heap goes low from here
        }
        svc.now += 50; // time moves, so frame subscriptions come due
        match rng.below(5) {
            0 => app.on_key(Input::Key(*rng.pick(&ALL_KEYS)), &mut svc),
            1 => app.on_key(
                Input::Text(char::from_u32(rng.below(0x3000) as u32).unwrap_or('x')),
                &mut svc,
            ),
            2 => app.on_wheel(
                match rng.below(3) {
                    0 => Wheel::Turn((rng.below(9) as i16) - 4 + 5),
                    1 => Wheel::Click,
                    _ => Wheel::DoubleClick,
                },
                if rng.below(2) == 0 {
                    Side::Left
                } else {
                    Side::Right
                },
                &mut svc,
            ),
            3 => app.tick(&mut svc),
            _ => {
                let _ = app.view();
            }
        }
        let _ = app.view();
    }
    app.on_suspend(&mut svc);
    healthy
}

#[test]
fn nothing_the_fuzzer_writes_crashes_the_core() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let var = |k: &str, d: u64| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(d)
    };
    let (cases, seed, secs) = (
        var("FUZZ_CASES", 3000) as usize,
        var("FUZZ_SEED", 1),
        var("FUZZ_SECS", 120),
    );
    let now = Arc::new(Mutex::new(Now {
        phase: "start",
        index: 0,
        text: String::new(),
    }));
    let (tx, rx) = std::sync::mpsc::channel();
    let n2 = now.clone();
    // A big stack: the evaluator's depth limit (`MAX_EVAL_DEPTH`) is sized for the device, not for a test thread.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(run_all(cases, seed, n2));
        })
        .unwrap();
    let started = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(report) => {
                eprintln!(
                    "never_crash: {} cases ({} evals ok, {} error), seed {seed}, {:?}\n  error kinds {:?}",
                    report.cases,
                    report.ok,
                    report.err,
                    started.elapsed(),
                    report.kinds
                );
                let apps = (cases / 10).max(20);
                assert!(
                    report.healthy_apps * 5 >= apps,
                    "only {} of {apps} fuzz apps loaded: the generator went stale",
                    report.healthy_apps
                );
                assert!(
                    report.ok * 5 >= cases,
                    "only {} of {cases} evals ran clean: the generator went stale",
                    report.ok
                );
                assert!(
                    report.failures.is_empty(),
                    "{} failures (replay with FUZZ_SEED={seed}):\n{}",
                    report.failures.len(),
                    report
                        .failures
                        .iter()
                        .take(10)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                return;
            }
            Err(_) if started.elapsed() > Duration::from_secs(secs) => {
                let n = now.lock().unwrap();
                panic!(
                    "HANG or too slow: still in phase {} case {} after {secs}s\n  text: {:?}",
                    n.phase, n.index, n.text
                );
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                panic!("the fuzz thread died: see its panic above")
            }
            Err(_) => {}
        }
    }
}

/// The harness itself: a panic inside a case is reported, and the next form still runs.
#[test]
fn the_harness_reports_a_panic() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let names = vec!["inc".to_string()];
    let mut g = Gen {
        rng: Rng(7),
        names: &names,
    };
    let now = Arc::new(Mutex::new(Now {
        phase: "self-test",
        index: 0,
        text: "boom".into(),
    }));
    mem::scoped(|| {
        let env = Env::new();
        let found = guarded(&env, &mut g, &now, || panic!("planted"));
        assert!(found.is_some_and(|f| f.contains("PANIC: planted") && f.contains("boom")));
        assert!(guarded(&env, &mut g, &now, || {}).is_none());
    });
}

/// The fuzz app template really runs `update` for keys, text, wheel and frame ticks (a first
/// version had no `:input #{:raw}` or `:subs`, so almost nothing reached `update`).
#[test]
fn the_fuzz_app_template_reaches_update() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    mem::scoped(|| {
        let text = "(ns t)\n(defn init [cx] [0 []])\n(defn upd [m e cx] [(inc m) []])\n(defn view [m screen] [[:text 0 0 (str m)]])\n\
                    (defapp app {:id :user/t :name \"T\" :uses #{:link} :input #{:raw}} :init init :update upd :view view :subs (fn [m] {:frames 20}))";
        let mut app = ClojureApp::installed(Rc::new(AppSource {
            id: AppId::from_static("user/t"),
            name: Cow::Borrowed("T"),
            files: vec![Cow::Owned(text.to_string())].into(),
            app_var: Cow::Borrowed("t/app"),
            screen: (128, 64),
            check_manifest: false,
        }));
        let mut svc = MemoryServices::default();
        app.on_resume(&mut svc);
        assert_eq!(app.error_text(), "");
        let before = format!("{:?}", app.model());
        for k in ALL_KEYS.iter().take(10) {
            app.on_key(Input::Key(*k), &mut svc);
        }
        app.on_key(Input::Text('x'), &mut svc);
        for _ in 0..10 {
            svc.now += 50;
            app.tick(&mut svc);
        }
        assert_ne!(
            format!("{:?}", app.model()),
            before,
            "no input or tick reached update"
        );
        let n = format!("{:?}", app.model());
        assert!(
            n.contains(char::is_numeric) && !n.contains(" 0)"),
            "model: {n}"
        );
    });
}

fn app_from(text: &str) -> ClojureApp {
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text.to_string())].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: false,
    }))
}

/// "Hang" in the contract means: an endless loop ends. An app has a step budget
/// (`clojure_app::STEP_BUDGET`) for each of `init`, `update` and `view`; the calculator's REPL
/// has the host's cancel hook (the C key), which `Evaluator::new` installs. A bare `Env` has no
/// timer, so the host must install one (`Env::set_hooks`).
#[test]
fn an_endless_loop_in_an_app_ends_in_an_error_not_a_hang() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            mem::scoped(|| {
                for (what, init, upd, view) in [
                    ("init", "(loop [] (recur))", "(inc m)", "(str m)"),
                    ("update", "0", "(loop [] (recur))", "(str m)"),
                    ("view", "0", "(inc m)", "(loop [] (recur))"),
                    ("update (deep)", "0", "(last (iterate inc 0))", "(str m)"),
                ] {
                    let text = format!(
                        "(ns t)\n(defn init [cx] [{init} []])\n(defn upd [m e cx] [{upd} []])\n(defn view [m screen] [[:text 0 0 {view}]])\n\
                         (defapp app {{:id :user/t :name \"T\" :uses #{{:link}} :input #{{:raw}}}} :init init :update upd :view view)"
                    );
                    let mut app = app_from(&text);
                    let mut svc = MemoryServices::default();
                    app.on_resume(&mut svc);
                    app.on_key(Input::Key(ALL_KEYS[8]), &mut svc);
                    let _ = app.view();
                    assert!(
                        app.error_text().contains("step budget"),
                        "{what}: the endless loop was not stopped by the step budget: {:?}",
                        app.error_text()
                    );
                }
            });
            let _ = tx.send(());
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(60))
        .expect("an app loop hung the core");
}

#[test]
fn a_host_cancel_hook_ends_an_endless_loop_in_the_repl() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            mem::scoped(|| {
                let env = Env::new();
                env.set_hooks(Gc::new(|| true), Gc::new(|| {}));
                let r = rep("(loop [] (recur))", &env);
                assert!(
                    matches!(&r, Err(e) if e.to_string().contains("cancelled")),
                    "{r:?}"
                );
                env.clear_hooks();
                assert_eq!(rep("1", &env).as_deref(), Ok("1"));
            });
            let _ = tx.send(());
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(60))
        .expect("the cancel hook did not stop the loop");
}

/// The macro expander has its own `Env`; a macro that never returns must end in an error there too.
#[test]
fn a_macro_that_never_returns_ends_in_an_error() {
    let _g = METER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            mem::scoped(|| {
                let r =
                    calc_core::expand::expand_source("(defmacro mm [] (loop [] (recur)))\n(mm)");
                assert!(
                    matches!(&r, Err(e) if e.contains("cancelled")),
                    "expanded to {r:?}"
                );
                let ok = calc_core::expand::expand_source("(defmacro two [] 2)\n(two)");
                assert!(ok.is_ok(), "a finite macro still expands: {ok:?}");
            });
            let _ = tx.send(());
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(60))
        .expect("a looping macro hung the expander");
}
