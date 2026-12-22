//! PLI-349 Phases 1–3: Bytecode VM Equivalence Oracle & MCU Bounding Box (`calc-core`).
//!
//! Enforces four independent gates over the register VM and Phase 3 unboxed `i64` loop lane (`calc_core::vm`):
//! - **Gate A**: Lean 4 soundness proof check (`calc-core/formal/VmEquiv.lean`, >= 27 audited theorems),
//!   pure-Rust comment-stripping keyword scanner, and `#print axioms` trust-boundary verification.
//! - **Gate B**: Differential equivalence oracle (`MODE = OFF` tree vs `MODE = ALL` boxed/unboxed VM)
//!   over >= 200 seeded generated Clojure programs + >= 30 curated edge-case sessions, `Env::set_hooks`
//!   preemption/busy-hook parity, per-mode CADR-0065 locals-clearing heap parity, and 3-way unboxed
//!   speculative deopt, `ClojureApp` error-line, and mid-loop low-memory (`OutOfMemory`) parity.
//! - **Gate C**: Layout & flash-table bounds (`Op`, `Proto`, `COST_*`, `table::CODE`/`RUNS`),
//!   toolchain-pinned pure-Rust `ar` + ELF32 `thumbv8m.main-none-eabihf` `calc_core::vm`
//!   `.text`/`.rodata` Pareto Flash check (`<= 275,590 B`), and `vm::run` (`<= 248 B`),
//!   `run_unboxed_loop` (`<= 192 B`), and full `dispatch_unboxed` leaf-chain stack audits.
//! - **Gate D**: Deterministic 5-workload MCU throughput & allocation scorecard plus Phase 3
//!   interleaved A/B (`UNBOXED = false` vs `UNBOXED = true`) fixnum/float/BigInt-tail benchmarks.

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::env::{self, BUSY_AFTER, CANCEL_EVERY};
use calc_core::expand::expand_source;
use calc_core::mem;
use calc_core::vm::{self, ALL, IMAGES, MODE, OFF, UNBOXED};
use calc_core::{Cx, Env, Error, Gc, MemoryServices, Value, eval, print, read};
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

#[global_allocator]
static HEAP: mem::Metered<std::alloc::System> = mem::Metered::new(std::alloc::System);

/// Process-wide serialization guard for `vm::MODE`, `mem::METER`, and Gate C / Gate D isolation.
static BOX_LOCK: Mutex<()> = Mutex::new(());

struct BoxGuard(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for BoxGuard {
    fn drop(&mut self) {
        MODE.store(IMAGES, Relaxed);
        UNBOXED.store(true, Relaxed);
        vm::reset_unboxed_stats();
        mem::force_low(false);
    }
}

fn box_lock() -> BoxGuard {
    let guard = BOX_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    MODE.store(IMAGES, Relaxed);
    UNBOXED.store(true, Relaxed);
    vm::reset_unboxed_stats();
    mem::force_low(false);
    BoxGuard(guard)
}

const LEAN_PROOF_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/formal/VmEquiv.lean");
const MANIFEST_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");

// ============================================================================
// Gate A: Lean 4 Soundness Proof Check & Pure-Rust Scanner
// ============================================================================

const FORBIDDEN_LEAN_TOKENS: &[&str] = &[
    "sorry",
    "admit",
    "axiom",
    "native_decide",
    "unsafe",
    "partial",
    "extern",
    "sorryAx",
    "ofReduceBool",
    "ofReduceNat",
    "axiomDecl",
    "addDecl",
    "addAndCompile",
    "skipKernelTC",
];

const ALLOWED_LEAN_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];

/// Strip `--` line comments and nested `/- ... -/` block comments from Lean 4 source,
/// replacing comment bytes with spaces (preserving newlines) so token boundaries never fuse.
fn strip_lean_comments(src: &str) -> String {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut i = 0usize;
    let mut block_depth = 0usize;
    let mut in_string = false;

    while i < len {
        if block_depth > 0 {
            if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'-' {
                block_depth += 1;
                out.push_str("  ");
                i += 2;
            } else if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'/' {
                block_depth -= 1;
                out.push_str("  ");
                i += 2;
            } else if bytes[i] == b'\n' {
                out.push('\n');
                i += 1;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }

        if in_string {
            if bytes[i] == b'\\' && i + 1 < len {
                out.push(' ');
                out.push(' ');
                i += 2;
            } else if bytes[i] == b'"' {
                in_string = false;
                out.push(' ');
                i += 1;
            } else if bytes[i] == b'\n' {
                out.push('\n');
                i += 1;
            } else {
                out.push(' ');
                i += 1;
            }
            continue;
        }

        if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'-' {
            block_depth = 1;
            out.push_str("  ");
            i += 2;
        } else if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
        } else if bytes[i] == b'"' {
            in_string = true;
            out.push(' ');
            i += 1;
        } else {
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_lean_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '\''
}

#[derive(Debug)]
struct LeanScanReport {
    forbidden_hits: Vec<(usize, String)>,
    print_axioms_count: usize,
}

/// Scan Lean 4 source after comment stripping for forbidden whole identifier tokens
/// and count `#print axioms` directives.
fn scan_lean_source(src: &str) -> LeanScanReport {
    let cleaned = strip_lean_comments(src);
    let mut forbidden_hits = Vec::new();
    let mut print_axioms_count = 0usize;

    for (line_idx, line) in cleaned.lines().enumerate() {
        let line_no = line_idx + 1;
        let bytes = line.as_bytes();
        let mut i = 0usize;
        let mut tokens: Vec<(bool, &str)> = Vec::new(); // (preceded_by_hash, token)

        while i < bytes.len() {
            let ch = line[i..].chars().next().unwrap();
            if is_lean_ident_char(ch) {
                let preceded_by_hash = i > 0 && bytes[i - 1] == b'#';
                let start = i;
                while i < bytes.len() {
                    let c = line[i..].chars().next().unwrap();
                    if is_lean_ident_char(c) {
                        i += c.len_utf8();
                    } else {
                        break;
                    }
                }
                let tok = &line[start..i];
                if FORBIDDEN_LEAN_TOKENS.contains(&tok) {
                    forbidden_hits.push((line_no, tok.to_string()));
                }
                tokens.push((preceded_by_hash, tok));
            } else {
                i += ch.len_utf8();
            }
        }

        for pair in tokens.windows(2) {
            if pair[0].0 && pair[0].1 == "print" && !pair[1].0 && pair[1].1 == "axioms" {
                print_axioms_count += 1;
            }
        }
    }

    LeanScanReport {
        forbidden_hits,
        print_axioms_count,
    }
}

/// Parse Lean's `#print axioms` stdout diagnostics, including multi-line wrapped `[...]` lists
/// (Lean pretty-prints long axiom lists across continuation lines at ~120 columns). Splits on
/// `"depends on axioms:"` so Windows `C:\...` path prefixes never interfere, and accepts
/// `"does not depend on any axioms"`.
fn verify_lean_axioms_output(stdout: &str) -> Result<usize, String> {
    let mut checked = 0usize;
    let mut lines = stdout.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.contains("does not depend on any axioms") {
            checked += 1;
            continue;
        }
        if let Some((_, rhs)) = trimmed.split_once("depends on axioms:") {
            let mut buf = rhs.trim().to_string();
            if !buf.starts_with('[') {
                return Err(format!(
                    "malformed `#print axioms` list (missing '['): {trimmed}"
                ));
            }
            while !buf.contains(']') {
                let Some(next_line) = lines.next() else {
                    return Err(format!(
                        "unterminated `#print axioms` bracket list starting at: {trimmed}"
                    ));
                };
                buf.push(' ');
                buf.push_str(next_line.trim());
            }
            let open_idx = buf.find('[').unwrap();
            let close_idx = buf.find(']').unwrap();
            let inner = &buf[open_idx + 1..close_idx];
            for raw_ax in inner.split(',') {
                let ax = raw_ax.trim();
                if ax.is_empty() {
                    continue;
                }
                if !ALLOWED_LEAN_AXIOMS.contains(&ax) {
                    return Err(format!("disallowed Lean axiom '{ax}' in: {trimmed}"));
                }
            }
            checked += 1;
        }
    }
    Ok(checked)
}

fn find_lean_binary() -> Option<PathBuf> {
    if let Some(env_bin) = std::env::var_os("LEAN_BIN") {
        let p = PathBuf::from(env_bin);
        if !p.as_os_str().is_empty() && p.is_file() {
            return Some(p);
        }
    }

    if let Ok(out) = Command::new("lean").arg("--version").output() {
        if out.status.success() {
            return Some(PathBuf::from("lean"));
        }
    }

    if let Some(profile) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(profile).join(".elan").join("bin").join("lean.exe");
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home).join(".elan").join("bin").join("lean");
        if p.is_file() {
            return Some(p);
        }
    }

    None
}

#[test]
fn gate_a_lean_scanner_unit_controls() {
    let _g = box_lock();

    // Positive controls: `#print axioms`, comments containing forbidden words, and unrelated idents.
    let good = r#"
        -- comment mentioning sorry, axiom, native_decide, Lean.ofReduceBool
        /- nested /- block comment with sorry and axiom foo : False -/ still comment -/
        def my_axiom := 1
        theorem ok : True := trivial
        #print axioms ok
    "#;
    let rep = scan_lean_source(good);
    assert!(rep.forbidden_hits.is_empty(), "unexpected hits: {:?}", rep.forbidden_hits);
    assert_eq!(rep.print_axioms_count, 1);

    // Negative controls: every forbidden construct must be rejected.
    let bad_cases = [
        ("sorry", "theorem t : False := by sorry"),
        ("admit", "theorem t : False := by admit"),
        ("axiom", "axiom foo : False"),
        ("native_decide", "theorem t : true = true := by native_decide"),
        ("unsafe", "unsafe def bad : Nat := 0"),
        ("partial", "partial def loop : Nat := loop"),
        ("extern", "@[extern \"c_fn\"] def f : Nat := 0"),
        ("sorryAx", "theorem t : False := sorryAx False false"),
        ("ofReduceBool", "theorem t : True := Lean.ofReduceBool"),
        ("axiomDecl", "def d := Declaration.axiomDecl val"),
        ("addDecl", "run_elab Lean.addDecl d"),
        ("skipKernelTC", "set_option debug.skipKernelTC true"),
    ];
    for (expected_tok, snippet) in bad_cases {
        let r = scan_lean_source(snippet);
        assert!(
            r.forbidden_hits.iter().any(|(_, tok)| tok == expected_tok),
            "scanner failed to catch {expected_tok:?} in {snippet:?}, got {:?}",
            r.forbidden_hits
        );
    }

    // `#print axioms` output parser controls (Windows `C:\` prefixes, 0-axiom theorems, and wrapped lists).
    let good_out = "\
C:\\Users\\dev\\VmEquiv.lean:10:0: info: 'Foo.bar' depends on axioms: [propext, Classical.choice, Quot.sound]
'Foo.baz' does not depend on any axioms
'Foo.qux' depends on axioms: [propext]
'Foo.wrapped' depends on axioms: [propext,
  Classical.choice,
  Quot.sound]
";
    assert_eq!(verify_lean_axioms_output(good_out).unwrap(), 4);

    for bad_out in [
        "'Foo.bad' depends on axioms: [propext, sorryAx]",
        "C:\\VmEquiv.lean:1:0: 'Foo.bad' depends on axioms: [Lean.ofReduceBool]",
        "'Foo.bad' depends on axioms: [MyCustomAxiom]",
        "'Foo.wrapped_bad' depends on axioms: [propext,\n  Classical.choice,\n  SneakyContinuationAxiom]",
        "'Foo.unterminated' depends on axioms: [propext,\n  Classical.choice",
    ] {
        assert!(
            verify_lean_axioms_output(bad_out).is_err(),
            "axioms parser should reject: {bad_out}"
        );
    }
}

#[test]
fn gate_a_lean_soundness_proof_check() {
    let _g = box_lock();

    let src = std::fs::read_to_string(LEAN_PROOF_PATH)
        .unwrap_or_else(|e| panic!("failed to read {LEAN_PROOF_PATH}: {e}"));
    let report = scan_lean_source(&src);
    assert!(
        report.forbidden_hits.is_empty(),
        "Gate A scanner found forbidden tokens in {LEAN_PROOF_PATH}: {:?}",
        report.forbidden_hits
    );
    assert!(
        report.print_axioms_count >= 27,
        "Gate A requires >= 27 `#print axioms` directives, found {}",
        report.print_axioms_count
    );

    let require_lean = std::env::var("VM_BOX_REQUIRE_LEAN").ok().as_deref() == Some("1");
    let Some(lean_bin) = find_lean_binary() else {
        if require_lean {
            panic!(
                "Gate A FAILED: VM_BOX_REQUIRE_LEAN=1 but Lean binary not found \
                 (checked LEAN_BIN, PATH, $USERPROFILE/.elan/bin/lean.exe, $HOME/.elan/bin/lean)"
            );
        }
        eprintln!(
            "SKIPPED Gate A lean typecheck: lean binary not found \
             (set VM_BOX_REQUIRE_LEAN=1 to require); pure-Rust scanner PASSED \
             ({} #print axioms directives)",
            report.print_axioms_count
        );
        return;
    };

    let output = Command::new(&lean_bin)
        .arg(LEAN_PROOF_PATH)
        .output()
        .unwrap_or_else(|e| panic!("failed to execute {}: {e}", lean_bin.display()));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "Gate A Lean typecheck failed (status {:?}):\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr}",
        output.status.code()
    );

    let checked = verify_lean_axioms_output(&stdout)
        .unwrap_or_else(|e| panic!("Gate A axiom audit failed: {e}\nstdout:\n{stdout}"));
    assert!(
        checked >= 27,
        "Gate A expected >= 27 verified `#print axioms` lines, got {checked}\nstdout:\n{stdout}"
    );
    assert_eq!(
        checked, report.print_axioms_count,
        "Gate A expected every `#print axioms` directive ({}) to report in stdout ({checked})",
        report.print_axioms_count
    );

    println!(
        "Gate A PASSED: {} verified via {} ({checked} theorems audited, standard axioms only)",
        LEAN_PROOF_PATH,
        lean_bin.display()
    );
}

// ============================================================================
// Gate B: Differential, Preemption & CADR-0065 Heap-Clearing Oracle
// ============================================================================

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }

    fn i64_in(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi - lo + 1) as u64;
        lo + (self.next_u64() % span) as i64
    }
}

#[derive(Debug, PartialEq, Eq)]
enum EvalOutcome {
    Ok(String),
    Err(Error),
}

fn eval_line(env: &Env, src: &str) -> EvalOutcome {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => EvalOutcome::Ok(print(&v)),
        Err(e) => EvalOutcome::Err(e),
    }
}

fn assert_session_parity(label: &str, lines: &[String]) -> (usize, usize) {
    let run_mode = |mode: u8| -> (Vec<EvalOutcome>, usize) {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        let results: Vec<EvalOutcome> = lines.iter().map(|l| eval_line(&env, l)).collect();
        let compiled = vm::census(&env)[0];
        (results, compiled)
    };

    let (tree, tree_compiled) = run_mode(OFF);
    let (vm_res, vm_compiled) = run_mode(ALL);
    assert_eq!(tree_compiled, 0, "{label}: OFF mode should compile 0 VM functions");
    assert!(
        vm_compiled > 0,
        "{label}: ALL mode should compile >= 1 VM function"
    );

    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    for (idx, ((src, off_o), all_o)) in lines.iter().zip(&tree).zip(&vm_res).enumerate() {
        assert_eq!(
            off_o, all_o,
            "{label} step {idx} diverged between OFF (tree) and ALL (VM)\nform: {src}"
        );
        match off_o {
            EvalOutcome::Ok(_) => ok_count += 1,
            EvalOutcome::Err(_) => err_count += 1,
        }
    }
    (ok_count, err_count)
}

fn gen_atom(rng: &mut SplitMix64, vars: &[&str]) -> String {
    match rng.range(10) {
        0..=4 => vars[rng.range(vars.len())].to_string(),
        5..=7 => rng.i64_in(-12, 12).to_string(),
        8 => ["nil", "false", "true", "0", "1", "-1"][rng.range(6)].to_string(),
        _ => [":a", ":b", ":c", "\"hi\""][rng.range(4)].to_string(),
    }
}

fn gen_int_expr(rng: &mut SplitMix64, vars: &[&str], depth: usize) -> String {
    if depth == 0 {
        return match rng.range(3) {
            0..=1 => vars[rng.range(vars.len())].to_string(),
            _ => rng.i64_in(-9, 9).to_string(),
        };
    }
    match rng.range(16) {
        0 => format!("(+ {} {})", gen_int_expr(rng, vars, depth - 1), gen_int_expr(rng, vars, depth - 1)),
        1 => format!("(- {} {})", gen_int_expr(rng, vars, depth - 1), gen_int_expr(rng, vars, depth - 1)),
        2 => format!("(* {} {})", gen_int_expr(rng, vars, depth - 1), rng.i64_in(-5, 5)),
        3 => format!("(inc {})", gen_int_expr(rng, vars, depth - 1)),
        4 => format!("(dec {})", gen_int_expr(rng, vars, depth - 1)),
        5 => format!("(quot {} {})", gen_int_expr(rng, vars, depth - 1), [1, 2, 3, -2, -3][rng.range(5)]),
        6 => format!("(rem {} {})", gen_int_expr(rng, vars, depth - 1), [1, 2, 3, -2, -3][rng.range(5)]),
        7 => format!("(mod {} {})", gen_int_expr(rng, vars, depth - 1), [1, 2, 3, -2, -3][rng.range(5)]),
        8 => format!(
            "(if (< {} {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        9 => format!(
            "(if (<= {} {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        10 => format!(
            "(if (> {} {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        11 => format!(
            "(if (>= {} {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        12 => format!(
            "(if (zero? {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        13 => format!(
            "(if (pos? {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        14 => format!(
            "(if (neg? {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
        _ => format!(
            "(if (= {} {}) {} {})",
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
            gen_int_expr(rng, vars, depth - 1),
        ),
    }
}

/// Generate one bounded-fuel Clojure `(defn ...)` + call pair covering diverse VM opcodes.
fn generate_program(rng: &mut SplitMix64, idx: usize) -> (String, String) {
    let fname = format!("g{idx}");
    let a = rng.i64_in(-15, 15);
    let b = rng.i64_in(-15, 15);
    let c = rng.i64_in(1, 10);

    match idx % 10 {
        // 0: nested let + fast arithmetic + shadowing + last-use clearing
        0 => {
            let e1 = gen_int_expr(rng, &["a", "b", "c"], 2);
            let e2 = gen_int_expr(rng, &["x", "a", "b"], 2);
            let e3 = gen_int_expr(rng, &["y", "x", "c"], 1);
            let def = format!(
                "(defn {fname} [a b c] (let [x {e1} y {e2} x (inc x) z {e3}] [x y z (+ x y)]))",
            );
            (def, format!("({fname} {a} {b} {c})"))
        }
        // 1: bounded loop/recur with multi-arg swaps and cond
        1 => {
            let steps = rng.i64_in(2, 12);
            let def = format!(
                "(defn {fname} [a b n] \
                   (loop [i 0 x a y b acc []] \
                     (cond \
                       (>= i n) [x y acc] \
                       (zero? (rem i 3)) (recur (inc i) y (+ x i) (conj acc x)) \
                       (pos? x) (recur (inc i) (dec x) (+ y 2) (conj acc y)) \
                       :else (recur (inc i) (+ x 3) (dec y) acc))))"
            );
            (def, format!("({fname} {a} {b} {steps})"))
        }
        // 2: case + if-not + when + and/or short-circuiting
        2 => {
            let k = rng.i64_in(0, 5);
            let t1 = gen_atom(rng, &["a", "b"]);
            let t2 = gen_atom(rng, &["a", "b"]);
            let def = format!(
                "(defn {fname} [a b k] \
                   (let [r (case k 0 (and {t1} b) (1 2) (or nil false {t2} a) 3 (when (pos? a) (+ a b)) (if-not (zero? b) (- a b) :zero))] \
                     [r (and a b) (or false nil r)]))",
            );
            (def, format!("({fname} {a} {b} {k})"))
        }
        // 3: nested closures (`Up` captures across 2 levels)
        3 => {
            let e = gen_int_expr(rng, &["a", "b", "c"], 1);
            let def = format!(
                "(defn {fname} [a b c] \
                   (let [k {e} \
                         mk (fn [u] (fn [v] (+ a k u v))) \
                         f1 (mk b) \
                         f2 (mk c)] \
                     [(f1 1) (f2 2) (f1 c) k]))"
            );
            (def, format!("({fname} {a} {b} {c})"))
        }
        // 4: map & sequence destructuring (`:keys`, `:or`, `:as`, `&`)
        4 => {
            let has_y = rng.range(2) == 0;
            let map_arg = if has_y {
                format!("{{:x {a} :y {b}}}")
            } else {
                format!("{{:x {a}}}")
            };
            let def = format!(
                "(defn {fname} [{{:keys [x y] :or {{y (+ x 5)}} :as m}} [p & more]] \
                   [x y (count m) p (vec more)])"
            );
            (def, format!("({fname} {map_arg} [{a} {b} {c}])"))
        }
        // 5: variadics + recur inside variadic arity
        5 => {
            let def = format!(
                "(defn {fname} \
                   ([x] [x]) \
                   ([x & xs] \
                     (loop [acc x s xs] \
                       (if (seq s) (recur (+ acc (first s)) (next s)) [acc (count xs)]))))"
            );
            let call = match rng.range(3) {
                0 => format!("({fname} {a})"),
                1 => format!("({fname} {a} {b})"),
                _ => format!("({fname} {a} {b} {c} {})", rng.i64_in(-5, 5)),
            };
            (def, call)
        }
        // 6: persistent assoc / conj / update on vectors & maps
        6 => {
            let steps = rng.i64_in(2, 8);
            let def = format!(
                "(defn {fname} [a b n] \
                   (loop [i 0 v [a b] m {{:sum 0 :last a}}] \
                     (if (= i n) \
                       [v m] \
                       (recur (inc i) \
                              (assoc (conj v (+ i a)) 0 (+ (nth v 0) 1)) \
                              (assoc (update m :sum + i) :last i)))))"
            );
            (def, format!("({fname} {a} {b} {steps})"))
        }
        // 7: try / catch / ex-info & error fallback parity
        7 => {
            let trigger = rng.range(3);
            let def = format!(
                "(defn {fname} [a b mode] \
                   (try \
                     (case mode \
                       0 (throw (ex-info \"e0\" {{:a a}})) \
                       1 (quot a 0) \
                       (+ a b)) \
                     (catch Exception e [:caught (ex-message e) (ex-data e)])))"
            );
            (def, format!("({fname} {a} {b} {trigger})"))
        }
        // 8: tail `case` inside `loop`/`recur` (`Tree` + `Recur` interaction)
        8 => {
            let steps = rng.i64_in(3, 10);
            let def = format!(
                "(defn {fname} [n seed] \
                   (loop [i n acc seed] \
                     (case i \
                       0 acc \
                       1 (recur 0 (+ acc 10)) \
                       (recur (dec i) (+ acc (* i 2))))))"
            );
            (def, format!("({fname} {steps} {a})"))
        }
        // 9: Fast-op overflow / non-int / error parity (some intentionally error or promote)
        _ => {
            let variant = rng.range(4);
            let def = format!(
                "(defn {fname} [x y] \
                   (let [s (+ x y) p (* x y)] \
                     [s (- x y) p (inc x) (dec y) (zero? x) (pos? y) (neg? x)]))",
            );
            let call = match variant {
                0 => format!("({fname} 9223372036854775807 {c})"),
                1 => format!("({fname} -9223372036854775808 {c})"),
                2 => format!("({fname} 1/3 2/5)"),
                _ => format!("({fname} {a} :bad)"),
            };
            (def, call)
        }
    }
}

fn curated_edge_sessions() -> Vec<(&'static str, Vec<String>)> {
    let s = |xs: &[&str]| xs.iter().map(|x| (*x).to_string()).collect::<Vec<String>>();

    // Build 63-, 64-, and 65-register `last_uses` boundary sessions dynamically.
    let make_wide_let = |n: usize| -> Vec<String> {
        let lets: String = (0..n).map(|i| format!("r{i} (conj [x] {i}) ")).collect();
        let reads: String = (0..n).map(|i| format!("(count (conj r{i} 1)) ")).collect();
        vec![
            format!("(defn wide-{n} [x] (let [{lets}] [{reads} r0 r{}]))", n - 1),
            format!("(wide-{n} 7)"),
            format!("(wide-{n} 9)"),
        ]
    };

    vec![
        ("01_last_uses_63_regs", make_wide_let(63)),
        ("02_last_uses_64_regs", make_wide_let(64)),
        ("03_last_uses_65_regs", make_wide_let(65)),
        ("04_nested_let_shadowing", s(&[
            "(defn f [x] (let [a (+ x 1) b (let [a (* a 2) c (+ a x)] [a c]) a (dec a)] [a b x]))",
            "[(f 0) (f 5) (f -3)]",
        ])),
        ("05_if_ifnot_when_cond", s(&[
            "(defn f [x] [(if x :t :f) (if-not x :nt :nf) (when x (+ x 1)) (when-not x :none) (cond (nil? x) :nil (false? x) :false (zero? x) :zero :else :other)])",
            "[(f nil) (f false) (f 0) (f 4)]",
        ])),
        ("06_and_or_jumpf_jumpt_truthiness", s(&[
            "(defn f [a b c] [(and a b c) (or a b c) (and (or a false) (or b c)) (or (and a b) c)])",
            "[(f nil false 0) (f false 0 :ok) (f \"\" [] nil) (f 1 2 3)]",
        ])),
        ("07_case_multi_and_default_err", s(&[
            "(defn f [x] (case x 1 :one (2 3 :four) :group \"s\" :str [1 2] :vec nil :nil :default))",
            "(mapv f [1 2 3 :four \"s\" [1 2] nil 99])",
            "(defn f-nodflt [x] (case x 1 :one 2 :two))",
            "(f-nodflt 1)",
            "(f-nodflt 9)",
        ])),
        ("08_loop_recur_multi_arg_swap", s(&[
            "(defn rot [n a b c d] (loop [i n x a y b z c w d] (if (zero? i) [x y z w] (recur (dec i) y z w x))))",
            "[(rot 0 1 2 3 4) (rot 1 1 2 3 4) (rot 3 1 2 3 4) (rot 5 [1] [2] [3] [4])]",
        ])),
        ("09_recur_tail_case_and_tree", s(&[
            "(defn f [n acc] (case n 0 acc 2 (recur 0 (conj acc :two)) (recur (dec n) (conj acc n))))",
            "(f 5 [])",
            "(defn g [n acc] (let [k (rem n 3)] (cond (= n 0) acc (= k 0) (recur (dec n) (conj acc :z)) :else (recur (dec n) (conj acc k)))))",
            "(g 7 [])",
        ])),
        ("10_recur_non_tail_and_arity_errors", s(&[
            "(defn bad-nt [n] (+ 1 (recur n)))",
            "(bad-nt 1)",
            "(defn bad-ar [n] (recur n n))",
            "(bad-ar 1)",
            "(defn bad-tree-ar [n] (case n 0 1 (recur n n)))",
            "(bad-tree-ar 2)",
        ])),
        ("11_nested_up_closures_3_levels", s(&[
            "(defn outer [a] (let [b (+ a 10)] (fn [c] (let [d (* b c)] (fn [e] (fn [f] [a b c d e f]))))))",
            "((((outer 2) 3) 4) 5)",
        ])),
        ("12_closure_in_loop_and_self_named_fn", s(&[
            "(defn mk [n] (loop [i 0 fs []] (if (= i n) (mapv (fn [f] (f 10)) fs) (recur (inc i) (conj fs (fn [x] (+ x i)))))))",
            "(mk 5)",
            "(defn fact-fn [n] ((fn go [k acc] (if (<= k 1) acc (go (dec k) (* acc k)))) n 1))",
            "(fact-fn 7)",
        ])),
        ("13_destructuring_keys_or_as", s(&[
            "(defn f [{:keys [a b c] :or {b (+ a 10) c (* b 2)} :as m}] [a b c (count m)])",
            "[(f {:a 3}) (f {:a 3 :b 5}) (f {:a 1 :b 2 :c 9})]",
        ])),
        ("14_destructuring_seq_rest_nested", s(&[
            "(defn f [[a [b & bs] & more :as whole]] [a b (vec bs) (vec more) (count whole)])",
            "[(f [1 [2 3 4] 5 6]) (f [1 [2]]) (f nil)]",
        ])),
        ("15_destructuring_strs_syms_errors", s(&[
            "(defn f [{:strs [a] :syms [b]}] [a b])",
            "(f {\"a\" 10 'b 20})",
            "(defn bad-vec [x] (let [[a b] x] a))",
            "(bad-vec 42)",
            "(defn bad-map [x] (let [{:keys [a]} x] a))",
            "(bad-map 42)",
        ])),
        ("16_variadics_multi_arity_and_rest_recur", s(&[
            "(defn v ([] :zero) ([a] [:one a]) ([a b & more] [:many a b (vec more)]))",
            "[(v) (v 1) (v 1 2) (v 1 2 3 4)]",
            "(defn vsum [acc & xs] (if (seq xs) (recur (+ acc (first xs)) (next xs)) acc))",
            "[(vsum 0) (vsum 10 1 2 3 4)]",
        ])),
        ("17_fast_ops_all_16_normal_ints", s(&[
            "(defn all16 [a b] [(+ a b) (- a b) (* a b) (< a b) (> a b) (<= a b) (>= a b) (= a b) (quot a b) (rem a b) (mod a b) (inc a) (dec b) (zero? a) (pos? a) (neg? b)])",
            "[(all16 7 3) (all16 0 -4) (all16 -7 3) (all16 7 -3) (all16 -7 -3)]",
        ])),
        ("18_fast_ops_i64_max_overflow", s(&[
            "(defn ov-max [x] [(+ x 1) (+ x x) (* x 2) (inc x) (- x -1) (> x 0) (= x 9223372036854775807)])",
            "(ov-max 9223372036854775807)",
        ])),
        ("19_fast_ops_i64_min_overflow", s(&[
            "(defn ov-min [x] [(- x 1) (dec x) (* x -1) (quot x -1) (rem x -1) (mod x -1) (neg? x)])",
            "(ov-min -9223372036854775808)",
        ])),
        ("20_fast_ops_div_rem_mod_by_zero", s(&[
            "(defn qz [x] (quot x 0))",
            "(qz 5)",
            "(defn rz [x] (rem x 0))",
            "(rz 5)",
            "(defn mz [x] (mod x 0))",
            "(mz 5)",
        ])),
        ("21_fast_ops_non_int_fallbacks", s(&[
            "(defn fb [a b] [(+ a b) (- a b) (* a b) (< a b) (> a b) (<= a b) (>= a b) (= a b) (inc a) (dec b) (zero? a) (pos? a) (neg? b)])",
            "[(fb 1/2 3/4) (fb 1.5 -2.5) (fb 100000000000000000000 1)]",
            "(defn fb-err [a] (+ a :kw))",
            "(fb-err 1)",
        ])),
        ("22_persistent_vec_assoc_conj_update", s(&[
            "(defn f [v] (let [v1 (conj v 99) v2 (assoc v1 0 42) v3 (update v2 1 + 10)] [v v1 v2 v3]))",
            "(f [1 2 3])",
        ])),
        ("23_persistent_map_assoc_dissoc_update_in", s(&[
            "(defn f [m] (let [m1 (assoc m :c 3) m2 (dissoc m1 :a) m3 (update-in m2 [:nested :x] (fn [v] (+ (or v 0) 5)))] [m m1 m2 m3]))",
            "(f {:a 1 :b 2 :nested {:x 10}})",
        ])),
        ("24_try_catch_ex_info_nested", s(&[
            "(defn inner [x] (if (neg? x) (throw (ex-info \"neg\" {:x x})) (* x 2)))",
            "(defn outer [x] (try (inner x) (catch Exception e [:err (ex-message e) (:x (ex-data e))])))",
            "[(outer 5) (outer -3)]",
        ])),
        ("25_try_finally_and_rethrow", s(&[
            "(defn f [x] (let [a (atom [])] (try (swap! a conj :try) (when x (throw (ex-info \"boom\" {:k 1}))) :ok (catch Exception e (swap! a conj (ex-message e)) :caught) (finally (swap! a conj :fin))) @a))",
            "[(f false) (f true)]",
        ])),
        ("26_stack_overflow_parity", s(&[
            "(defn blow [n] (if (zero? n) 0 (inc (blow (dec n)))))",
            "(blow 500)",
        ])),
        ("27_epoch_redef_core_between_calls", s(&[
            "(defn f [x] (inc (+ x 2)))",
            "(f 5)",
            "(defn inc [x] (* x 10))",
            "(f 5)",
            "(defn + [a b] (- a b))",
            "(f 5)",
        ])),
        ("28_epoch_mid_call_def_statement", s(&[
            // CADR-0095 rule: mid-call `def` as its own statement before calling the redefined core fn.
            "(defn mid [x] (def dec inc) (dec x))",
            "(mid 10)",
            "(defn even? [x] [:custom x])",
            "(defn helper [] (def odd? even?))",
            "(defn mid2 [x] (helper) (odd? x))",
            "(mid2 7)",
        ])),
        ("29_epoch_special_form_shadow_between_calls", s(&[
            // CADR-0095 rule: special-form shadowing tested between calls.
            "(defn h [x] (when x (+ x 1)))",
            "(h 4)",
            "(defn when [& xs] [:shadowed (vec xs)])",
            "(h 4)",
        ])),
        ("30_epoch_declare_and_namespace_switch", s(&[
            "(declare target)",
            "(defn caller [x] (target x))",
            "(caller 1)",
            "(defn target [x] [:v1 x])",
            "(caller 1)",
            "(defn target [x] [:v2 x])",
            "(caller 1)",
            "(ns box.other)",
            "(defn inc [x] (+ x 100))",
            "(defn g [x] (inc x))",
            "(g 2)",
            "(in-ns 'user)",
            "(box.other/g 2)",
        ])),
        ("31_dynamic_binding_and_with_redefs", s(&[
            "(def ^:dynamic *k* 3)",
            "(defn mulk [x] (* x *k*))",
            "(defn runk [x] [(mulk x) (binding [*k* 7] [(mulk x) (set! *k* 11) (mulk x)]) (mulk x)])",
            "(runk 4)",
            "(defn base [] 10)",
            "(defn caller [] (+ 1 (base)))",
            "[(caller) (with-redefs [base (fn [] 200)] (caller)) (caller)]",
        ])),
        ("32_duplicate_map_key_and_arity_errors", s(&[
            "(defn dup [x y] {x 1 y 2})",
            "(dup :a :b)",
            "(dup :k :k)",
            "(defn two [a b] (+ a b))",
            "(two 1 2)",
            "(two 1)",
            "(two 1 2 3)",
        ])),
    ]
}

/// CADR-0334 lets plain recursion go deeper under the 1500-unit guard, which counts release thumbv8m bytes; a debug
/// host build has far bigger frames, so the oracle runs on a big stack, as the CLI and calc-host do.
#[test]
fn gate_b_differential_oracle() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(gate_b_differential_oracle_body)
        .unwrap()
        .join()
        .unwrap();
}

fn gate_b_differential_oracle_body() {
    let _g = box_lock();

    // 1) >= 200 deterministic SplitMix64-generated programs batched across fresh Env::with_prelude().
    const GENERATED_COUNT: usize = 220;
    const BATCH_SIZE: usize = 20;
    let mut rng = SplitMix64::new(0x504C_4933_3439_0001);

    let mut total_generated = 0usize;
    let mut generated_call_oks = 0usize;
    let mut total_errors_matched = 0usize;

    for batch_idx in 0..(GENERATED_COUNT / BATCH_SIZE) {
        let mut lines = Vec::with_capacity(BATCH_SIZE * 2);
        for k in 0..BATCH_SIZE {
            let idx = batch_idx * BATCH_SIZE + k;
            let (def_form, call_form) = generate_program(&mut rng, idx);
            lines.push(def_form);
            lines.push(call_form);
            total_generated += 1;
        }

        let run_batch = |mode: u8| -> (Vec<EvalOutcome>, usize) {
            MODE.store(mode, Relaxed);
            let env = Env::with_prelude();
            let out: Vec<EvalOutcome> = lines.iter().map(|l| eval_line(&env, l)).collect();
            (out, vm::census(&env)[0])
        };

        let (off_out, off_compiled) = run_batch(OFF);
        let (all_out, all_compiled) = run_batch(ALL);
        assert_eq!(off_compiled, 0);
        assert!(all_compiled >= BATCH_SIZE, "batch {batch_idx}: compiled {all_compiled} < {BATCH_SIZE}");

        for (step, ((src, o1), o2)) in lines.iter().zip(&off_out).zip(&all_out).enumerate() {
            assert_eq!(
                o1, o2,
                "Gate B generated batch {batch_idx} step {step} diverged:\nform: {src}"
            );
            if step % 2 == 0 {
                assert!(
                    matches!(o1, EvalOutcome::Ok(_)),
                    "Gate B generated defn failed to compile/define at batch {batch_idx} step {step}: {o1:?}\nform: {src}"
                );
            } else {
                match o1 {
                    EvalOutcome::Ok(_) => generated_call_oks += 1,
                    EvalOutcome::Err(_) => total_errors_matched += 1,
                }
            }
        }
    }

    assert!(
        generated_call_oks >= 200,
        "Gate B1 requires >= 200 generated program calls returning Ok(_) to exercise VM execution (got {generated_call_oks} Ok, {total_errors_matched} Err)"
    );
    assert!(
        (1..=20).contains(&total_errors_matched),
        "Gate B1 expected 1..=20 error-path call matches in generated suite, got {total_errors_matched}"
    );

    // 2) >= 30 curated edge-case sessions (verifying both positive success paths and error traps).
    let sessions = curated_edge_sessions();
    assert!(sessions.len() >= 30, "expected >= 30 curated sessions, got {}", sessions.len());
    let mut curated_oks = 0usize;
    let mut curated_errs = 0usize;
    for (name, lines) in &sessions {
        let (oks, errs) = assert_session_parity(name, lines);
        // Sessions that test non-trivial language features (ratios/floats/bigints, catch Exception,
        // try/finally + atom, binding + with-redefs) must genuinely succeed rather than matching on Err.
        if matches!(
            *name,
            "24_try_catch_ex_info_nested"
                | "25_try_finally_and_rethrow"
                | "31_dynamic_binding_and_with_redefs"
        ) {
            assert_eq!(
                errs, 0,
                "curated session {name} unexpectedly returned {errs} error(s) instead of exercising VM Ok paths"
            );
        }
        if *name == "21_fast_ops_non_int_fallbacks" {
            assert_eq!(
                oks, 3,
                "curated session {name} must succeed on defn + ratio/float/bigint fallback call (got {oks} Ok, {errs} Err)"
            );
        }
        curated_oks += oks;
        curated_errs += errs;
    }
    assert!(
        curated_oks >= 70 && curated_errs >= 10,
        "curated edge-case sessions must exercise both Ok ({curated_oks}) and Err ({curated_errs}) paths"
    );

    println!(
        "Gate B1 PASSED: {total_generated} seeded generated programs ({generated_call_oks} Ok calls, {total_errors_matched} Err calls) + {} curated sessions ({curated_oks} Ok, {curated_errs} Err) verified OFF == ALL",
        sessions.len()
    );
}

#[test]
fn gate_b_preemption_parity() {
    let _g = box_lock();

    // Test both a tight >= 3000-turn `loop`/`recur` AND a loop calling a VM helper function.
    let workloads = [
        (
            "recur_loop",
            "(defn spin [n] (loop [i 0 acc 0] (if (< i n) (recur (inc i) (+ acc 1)) acc)))",
            "(spin 3500)",
            "3500",
        ),
        (
            "helper_call_loop",
            "(defn bump [x] (+ x 1))",
            "(do (defn spin2 [n] (loop [i 0 acc 0] (if (< i n) (recur (inc i) (bump acc)) acc))) (spin2 3200))",
            "3200",
        ),
    ];

    for (name, setup_src, run_src, expected) in workloads {
        // 1) Cancellation parity on poll k = 1, 4, 10 (k = 10 crosses BUSY_AFTER = 2048 first!).
        for k in [1u32, 4u32, 10u32] {
            for mode in [OFF, ALL] {
                MODE.store(mode, Relaxed);
                let env = Env::with_prelude();
                assert!(matches!(eval_line(&env, setup_src), EvalOutcome::Ok(_)));

                let polls = Rc::new(Cell::new(0u32));
                let busy_hits = Rc::new(Cell::new(0u32));
                let polls_c = Rc::clone(&polls);
                let busy_c = Rc::clone(&busy_hits);

                let cancel: env::CancelHook = Gc::new(move || {
                    let p = polls_c.get() + 1;
                    polls_c.set(p);
                    p >= k
                });
                let busy: env::BusyHook = Gc::new(move || {
                    busy_c.set(busy_c.get() + 1);
                });
                env.set_hooks(cancel, busy);

                let form = read(run_src).unwrap();
                let res = eval(&form, &env);
                env.clear_hooks();

                assert_eq!(
                    res,
                    Err(Error::Eval("cancelled".into())),
                    "{name} mode={mode} k={k}: expected cancelled error"
                );
                assert_eq!(
                    env.last_steps(),
                    k * CANCEL_EVERY,
                    "{name} mode={mode} k={k}: last_steps must equal k * CANCEL_EVERY"
                );
                assert_eq!(polls.get(), k, "{name} mode={mode} k={k}: poll count mismatch");

                let expected_busy = if k * CANCEL_EVERY > BUSY_AFTER { 1 } else { 0 };
                assert_eq!(
                    busy_hits.get(),
                    expected_busy,
                    "{name} mode={mode} k={k}: busy hook count mismatch"
                );
            }
        }

        // 2) Full completion past BUSY_AFTER (2048) fires busy_hook exactly once in both modes.
        for mode in [OFF, ALL] {
            MODE.store(mode, Relaxed);
            let env = Env::with_prelude();
            assert!(matches!(eval_line(&env, setup_src), EvalOutcome::Ok(_)));

            let busy_hits = Rc::new(Cell::new(0u32));
            let busy_c = Rc::clone(&busy_hits);
            let cancel: env::CancelHook = Gc::new(|| false);
            let busy: env::BusyHook = Gc::new(move || {
                busy_c.set(busy_c.get() + 1);
            });
            env.set_hooks(cancel, busy);

            let form = read(run_src).unwrap();
            let val = eval(&form, &env).unwrap_or_else(|e| panic!("{name} mode={mode}: {e}"));
            env.clear_hooks();

            assert_eq!(print(&val), expected);
            assert!(
                env.last_steps() >= 3000,
                "{name} mode={mode}: expected >= 3000 steps, got {}",
                env.last_steps()
            );
            assert_eq!(
                busy_hits.get(),
                1,
                "{name} mode={mode}: busy_hook must fire exactly once past BUSY_AFTER={BUSY_AFTER}"
            );
        }
    }

    println!("Gate B2 PASSED: preemption (k * CANCEL_EVERY) and BUSY_AFTER={BUSY_AFTER} parity verified for OFF and ALL");
}

#[test]
fn gate_b_cadr_0065_locals_clearing_heap_parity() {
    let _g = box_lock();

    const SPIN_UNSHARED: &str = "(defn spin-unshared [v steps] \
        (loop [i 0 acc v] \
          (if (= i steps) \
            (count acc) \
            (recur (inc i) (assoc acc (mod i (count acc)) i)))))";
    const SPIN_ALIASED: &str = "(defn spin-aliased [v steps] \
        (let [keep v] \
          (loop [i 0 acc v] \
            (if (= i steps) \
              (+ (count keep) (count acc)) \
              (recur (inc i) (assoc acc (mod i (count acc)) i))))))";
    const SPIN_CONJ: &str = "(defn spin-conj [n] \
        (loop [i 0 acc []] \
          (if (= i n) \
            (count acc) \
            (recur (inc i) (conj acc i)))))";

    let value_sz = core::mem::size_of::<Value>();
    let n1 = 1024usize;
    let n2 = 2048usize;
    let steps = 64i64;

    let mut conj_peaks = [0usize; 2];

    for (mode_idx, mode) in [OFF, ALL].into_iter().enumerate() {
        MODE.store(mode, Relaxed);
        let mode_name = if mode == OFF { "OFF" } else { "ALL" };

        let (unshared_n1, unshared_n2, aliased_n1, conj_peak) = mem::scoped(|| {
            mem::rearm();
            let env = Env::with_prelude();

            for def_src in [SPIN_UNSHARED, SPIN_ALIASED, SPIN_CONJ] {
                let f = read(def_src).unwrap();
                eval(&f, &env).unwrap();
            }

            let f_unshared = env.var("spin-unshared").unwrap().root.borrow().clone().unwrap();
            let f_aliased = env.var("spin-aliased").unwrap().root.borrow().clone().unwrap();
            let f_conj = env.var("spin-conj").unwrap().root.borrow().clone().unwrap();

            // Warm up once on [0 1] so compilation / pools settle before measurements.
            {
                mem::rearm();
                let v0 = eval(&read("[0 1]").unwrap(), &env).unwrap();
                let r1 = Cx::new(&env).call(&f_unshared, &mut [v0, Value::Int(4)]).unwrap();
                assert_eq!(print(&r1), "2");

                let v1 = eval(&read("[0 1]").unwrap(), &env).unwrap();
                let r2 = Cx::new(&env).call(&f_aliased, &mut [v1, Value::Int(4)]).unwrap();
                assert_eq!(print(&r2), "4");

                let r3 = Cx::new(&env).call(&f_conj, &mut [Value::Int(4)]).unwrap();
                assert_eq!(print(&r3), "4");
            }

            if mode == ALL {
                assert!(
                    vm::census(&env)[0] >= 3,
                    "ALL mode must compile spin-unshared, spin-aliased, spin-conj"
                );
            }

            let measure_vec_call = |func: &Value, n: usize, expected_out: usize| -> usize {
                mem::rearm();
                let v = eval(&read(&format!("(vec (range {n}))")).unwrap(), &env).unwrap();
                let base = mem::in_use();
                mem::reset_peak();
                let res = Cx::new(&env).call(func, &mut [v, Value::Int(steps)]).unwrap();
                let peak_delta = mem::peak().saturating_sub(base);
                mem::uncounted(|| {
                    assert_eq!(print(&res), expected_out.to_string());
                });
                drop(res);
                peak_delta
            };

            let u_n1 = measure_vec_call(&f_unshared, n1, n1);
            let u_n2 = measure_vec_call(&f_unshared, n2, n2);
            let a_n1 = measure_vec_call(&f_aliased, n1, n1 * 2);

            // In-place `conj` loop peak measurement.
            mem::rearm();
            let base = mem::in_use();
            mem::reset_peak();
            let res_conj = Cx::new(&env).call(&f_conj, &mut [Value::Int(n1 as i64)]).unwrap();
            let c_peak = mem::peak().saturating_sub(base);
            mem::uncounted(|| {
                assert_eq!(print(&res_conj), n1.to_string());
            });
            drop(res_conj);

            drop(f_unshared);
            drop(f_aliased);
            drop(f_conj);
            drop(env);
            (u_n1, u_n2, a_n1, c_peak)
        });

        let vec_bytes_n1 = n1 * value_sz;
        assert!(
            unshared_n1 < vec_bytes_n1 / 2,
            "CADR-0065 {mode_name}: unshared_peak_delta({n1})={unshared_n1} must be < {} (N*size_of::<Value>()/2)",
            vec_bytes_n1 / 2
        );
        assert!(
            unshared_n2.abs_diff(unshared_n1) <= 2048,
            "CADR-0065 {mode_name}: unshared_peak_delta(2N)={unshared_n2} vs unshared_peak_delta(N)={unshared_n1} must be O(1) (diff <= 2048)"
        );
        assert!(
            aliased_n1 >= vec_bytes_n1,
            "CADR-0065 {mode_name}: aliased negative control peak_delta({n1})={aliased_n1} must be >= {vec_bytes_n1} (cloned)"
        );

        conj_peaks[mode_idx] = conj_peak;
        println!(
            "Gate B3 [{mode_name}]: unshared({n1})={unshared_n1}B unshared({n2})={unshared_n2}B aliased({n1})={aliased_n1}B conj({n1})={conj_peak}B"
        );
    }

    let (off_conj, all_conj) = (conj_peaks[0], conj_peaks[1]);
    assert!(off_conj > 0 && all_conj > 0);
    assert!(
        all_conj * 4 >= off_conj && all_conj <= off_conj * 2,
        "CADR-0065 conj cross-mode peak ratio out of [0.25, 2.0]: OFF={off_conj}B ALL={all_conj}B"
    );
    assert_eq!(mem::overshoots(), 0, "Gate B3 must have 0 heap-budget overshoots");
}

#[test]
fn gate_b_unboxed_speculative_deopt_and_parity() {
    let _g = box_lock();

    // Helper: 3-way parity (`OFF` vs `ALL, UNBOXED=false` vs `ALL, UNBOXED=true`) on outcome,
    // error text, and `ALL` boxed-vs-unboxed `env.last_steps()`, returning `(entries, deopts, exits)`
    // from the `UNBOXED=true` call.
    let check_3way = |label: &str, setup: &str, call: &str, expect_ok: bool| -> (usize, usize, usize) {
        let run_one = |mode: u8, unboxed: bool| -> (EvalOutcome, u32, (usize, usize, usize)) {
            MODE.store(mode, Relaxed);
            UNBOXED.store(unboxed, Relaxed);
            let env = Env::with_prelude();
            assert!(
                matches!(eval_line(&env, setup), EvalOutcome::Ok(_)),
                "{label}: setup failed in mode={mode} unboxed={unboxed}"
            );
            vm::reset_unboxed_stats();
            let form = read(call).unwrap();
            let out = match eval(&form, &env) {
                Ok(v) => EvalOutcome::Ok(print(&v)),
                Err(e) => EvalOutcome::Err(e),
            };
            let steps = env.last_steps();
            let stats = vm::unboxed_stats();
            (out, steps, stats)
        };

        let (off_out, _, _) = run_one(OFF, false);
        let (boxed_out, boxed_steps, boxed_stats) = run_one(ALL, false);
        let (unboxed_out, unboxed_steps, unboxed_stats) = run_one(ALL, true);

        assert_eq!(
            boxed_stats, (0, 0, 0),
            "{label}: UNBOXED=false must not enter unboxed loop, got {boxed_stats:?}"
        );
        assert_eq!(
            off_out, boxed_out,
            "{label}: OFF vs ALL(UNBOXED=false) diverged"
        );
        assert_eq!(
            boxed_out, unboxed_out,
            "{label}: ALL(UNBOXED=false) vs ALL(UNBOXED=true) diverged"
        );
        assert_eq!(
            boxed_steps, unboxed_steps,
            "{label}: env.last_steps() diverged between UNBOXED=false ({boxed_steps}) and UNBOXED=true ({unboxed_steps})"
        );
        match (&boxed_out, &unboxed_out) {
            (EvalOutcome::Ok(_), EvalOutcome::Ok(_)) => {
                assert!(expect_ok, "{label}: expected Err, got {boxed_out:?}");
            }
            (EvalOutcome::Err(e1), EvalOutcome::Err(e2)) => {
                assert!(!expect_ok, "{label}: expected Ok, got Err({e1})");
                assert_eq!(
                    e1.to_string(),
                    e2.to_string(),
                    "{label}: error text diverged"
                );
            }
            _ => unreachable!(),
        }
        unboxed_stats
    };

    // ------------------------------------------------------------------------
    // 1) Mid-loop i64::MAX / i64::MIN overflow deopt to BigInt (+, -, *, inc, dec, quot MIN -1)
    //    plus 2,000-iteration BigInt tail proving per-call `deopted_mask` prevents re-entry.
    // ------------------------------------------------------------------------
    let overflow_cases = [
        (
            "ov_add_50",
            "(defn ov-add [n] (loop [i 0 acc 9223372036854775782] (if (< i n) (recur (inc i) (+ acc 1)) acc)))",
            "(ov-add 50)",
        ),
        (
            "ov_add_2025_bigint_tail",
            "(defn ov-add [n] (loop [i 0 acc 9223372036854775782] (if (< i n) (recur (inc i) (+ acc 1)) acc)))",
            "(ov-add 2025)",
        ),
        (
            "ov_sub_50",
            "(defn ov-sub [n] (loop [i 0 acc -9223372036854775783] (if (< i n) (recur (inc i) (- acc 1)) acc)))",
            "(ov-sub 50)",
        ),
        (
            "ov_mul_35",
            "(defn ov-mul [n] (loop [i 0 acc 1152921504606846976] (if (< i n) (recur (inc i) (if (< i 25) (inc acc) (* acc 2))) acc)))",
            "(ov-mul 35)",
        ),
        (
            "ov_inc_2025_bigint_tail",
            "(defn ov-inc [n] (loop [i 0 acc 9223372036854775782] (if (< i n) (recur (inc i) (inc acc)) acc)))",
            "(ov-inc 2025)",
        ),
        (
            "ov_dec_50",
            "(defn ov-dec [n] (loop [i 0 acc -9223372036854775783] (if (< i n) (recur (inc i) (dec acc)) acc)))",
            "(ov-dec 50)",
        ),
        (
            "ov_quot_min_neg1_50",
            "(defn ov-quot [n] (loop [i 0 acc -9223372036854775783] (if (< i n) (recur (inc i) (if (< i 25) (dec acc) (quot acc -1))) acc)))",
            "(ov-quot 50)",
        ),
        (
            "ov_quot_min_neg1_2025_bigint_tail",
            "(defn ov-quot [n] (loop [i 0 acc -9223372036854775783] (if (< i n) (recur (inc i) (if (< i 25) (dec acc) (quot acc -1))) acc)))",
            "(ov-quot 2025)",
        ),
    ];
    for (name, setup, call) in overflow_cases {
        let (entries, deopts, _exits) = check_3way(name, setup, call, true);
        assert!(
            entries >= 1 && deopts == 1,
            "{name}: expected entries >= 1 and deopts == 1 (per-call deopted_mask), got entries={entries} deopts={deopts}"
        );
    }

    // ------------------------------------------------------------------------
    // 2) Mid-loop quot/rem/mod division-by-zero error deopt after 50 unboxed iterations
    //    + ClojureApp `live_eval` + `error_text()` line-number parity.
    // ------------------------------------------------------------------------
    let divzero_cases = [
        ("divzero_quot", "quot"),
        ("divzero_rem", "rem"),
        ("divzero_mod", "mod"),
    ];
    for (name, op) in divzero_cases {
        let setup = format!(
            "(defn dz-fn [n] (loop [i 0 acc 0] (if (< i n) (recur (inc i) (+ acc ({op} (+ i 10) (if (= i 50) 0 3)))) acc)))"
        );
        let (entries, deopts, _exits) = check_3way(name, &setup, "(dz-fn 100)", false);
        assert!(
            entries >= 1 && deopts == 1,
            "{name}: expected entries >= 1 and deopts == 1, got entries={entries} deopts={deopts}"
        );

        // Verify ClojureApp `live_eval` + `error_text()` exact line-number parity.
        let run_app_line = |unboxed: bool| -> (String, String, (usize, usize, usize)) {
            MODE.store(ALL, Relaxed);
            UNBOXED.store(unboxed, Relaxed);
            let base_src = "\
(ns my.t
  (:require [plisp.app :refer [defapp]]))

(defn init [cx] [{:n 100} []])
(defn update-fn [m ev cx] [m []])
(defn draw [m s] [])
(defapp app {:id :my/t :name \"T\" :version 1 :input #{:raw}} :init init :update update-fn :view draw)
";
            let expanded_base = expand_source(base_src).unwrap();
            let app_src = Rc::new(AppSource {
                id: AppId::from_static("user/t"),
                name: Cow::Borrowed("T"),
                files: Cow::Owned(vec![Cow::Owned(expanded_base)]),
                app_var: Cow::Borrowed("my.t/app"),
                screen: (128, 64),
                check_manifest: false,
            });
            let mut svc = MemoryServices::default();
            let mut app = ClojureApp::installed(app_src);
            app.on_resume(&mut svc);
            assert!(!app.failed(), "{name} base app failed: {}", app.error_text());

            // Line 10 is the failing `quot`/`rem`/`mod` call inside the unboxed loop.
            let failing_src = format!(
                "(ns my.t\n\
                   (:require [plisp.app :refer [defapp]]))\n\
                 \n\
                 (defn init [cx] [{{:n 100}} []])\n\
                 (defn update-fn [m ev cx] [m []])\n\
                 (defn dz-loop [n]\n\
                   (loop [i 0 acc 0]\n\
                     (if (< i n)\n\
                       (let [d (if (= i 50) 0 3)\n\
                             q ({op} (+ i 10) d)]\n\
                         (recur (inc i) (+ acc q)))\n\
                       acc)))\n\
                 (defn draw [m s]\n\
                   [[:text 0 0 (str (dz-loop (:n m)))]])\n\
                 (defapp app {{:id :my/t :name \"T\" :version 1 :input #{{:raw}}}} :init init :update update-fn :view draw)\n"
            );
            let expanded_fail = expand_source(&failing_src).unwrap();
            vm::reset_unboxed_stats();
            let live_err = app
                .live_eval(&expanded_fail, &mut svc)
                .expect_err("expected live_eval div-by-zero error");
            let stats = vm::unboxed_stats();
            assert!(app.failed(), "{name}: app should be in failed state");
            (live_err, app.error_text().to_string(), stats)
        };

        let (boxed_live_err, boxed_err_txt, boxed_stats) = run_app_line(false);
        let (unboxed_live_err, unboxed_err_txt, unboxed_stats) = run_app_line(true);
        assert_eq!(boxed_stats, (0, 0, 0));
        assert!(
            unboxed_stats.0 >= 1 && unboxed_stats.1 == 1,
            "{name} ClojureApp: expected entries >= 1 and deopts == 1, got {unboxed_stats:?}"
        );
        assert_eq!(boxed_live_err, unboxed_live_err, "{name}: live_eval error mismatch");
        assert_eq!(boxed_err_txt, unboxed_err_txt, "{name}: error_text() mismatch");
        assert!(
            unboxed_err_txt.contains("at dz-loop line 10"),
            "{name}: expected error_text to report 'at dz-loop line 10', got: {unboxed_err_txt}"
        );
    }

    // ------------------------------------------------------------------------
    // 3) Mid-loop dynamic type change: `x` bound to `nil` / `:kw` on iter 10
    //    hitting `(= x nil)` fallback and `(+ x 1)` error.
    // ------------------------------------------------------------------------
    let (e_nil, d_nil, _) = check_3way(
        "dyn_nil_eq_fallback",
        "(defn dyn-nil [n] \
           (loop [i 0 x 1 acc 0] \
             (if (< i n) \
               (let [nx (if (= i 10) nil (inc i))] \
                 (recur (inc i) nx (if (< i 11) (+ acc x) (if (= x nil) (+ acc 100) (+ acc 1))))) \
               acc)))",
        "(dyn-nil 40)",
        true,
    );
    assert!(
        e_nil >= 1 && d_nil == 1,
        "dyn_nil_eq_fallback: expected entries >= 1 and deopts == 1, got entries={e_nil} deopts={d_nil}"
    );

    let (e_nil_err, d_nil_err, _) = check_3way(
        "dyn_nil_add_err",
        "(defn dyn-nil-err [n] \
           (loop [i 0 x 1 acc 0] \
             (if (< i n) \
               (recur (inc i) (if (= i 10) nil (+ x 1)) (+ acc x)) \
               acc)))",
        "(dyn-nil-err 40)",
        false,
    );
    assert!(
        e_nil_err >= 1 && d_nil_err == 1,
        "dyn_nil_add_err: expected entries >= 1 and deopts == 1, got entries={e_nil_err} deopts={d_nil_err}"
    );

    let (e_kw_err, d_kw_err, _) = check_3way(
        "dyn_kw_add_err",
        "(defn dyn-kw [n] \
           (loop [i 0 x 1 acc 0] \
             (if (< i n) \
               (recur (inc i) (if (= i 10) :kw (+ x 1)) (+ acc x)) \
               acc)))",
        "(dyn-kw 40)",
        false,
    );
    assert!(
        e_kw_err >= 1 && d_kw_err == 1,
        "dyn_kw_add_err: expected entries >= 1 and deopts == 1, got entries={e_kw_err} deopts={d_kw_err}"
    );

    let (e_kw_param, d_kw_param, _) = check_3way(
        "dyn_kw_param_add_err",
        "(defn dyn-kw-p [n kw] \
           (loop [i 0 x 1 acc 0] \
             (if (< i n) \
               (recur (inc i) (if (= i 10) kw (+ x 1)) (+ acc x)) \
               acc)))",
        "(dyn-kw-p 40 :kw)",
        false,
    );
    assert!(
        e_kw_param >= 1 && d_kw_param == 1,
        "dyn_kw_param_add_err: expected entries >= 1 and deopts == 1, got entries={e_kw_param} deopts={d_kw_param}"
    );

    // ------------------------------------------------------------------------
    // 4) Preemption (`CANCEL_EVERY`) & `BUSY_AFTER` parity in a 10,000-iter unboxed loop.
    // ------------------------------------------------------------------------
    let spin_setup =
        "(defn spin-10k [n] (loop [i 0 acc 0] (if (< i n) (recur (inc i) (+ acc (rem i 7))) acc)))";
    let spin_call = "(spin-10k 10000)";

    for k in [1u32, 4u32, 10u32] {
        for (mode, unboxed) in [(OFF, false), (ALL, false), (ALL, true)] {
            MODE.store(mode, Relaxed);
            UNBOXED.store(unboxed, Relaxed);
            let env = Env::with_prelude();
            assert!(matches!(eval_line(&env, spin_setup), EvalOutcome::Ok(_)));

            let polls = Rc::new(Cell::new(0u32));
            let busy_hits = Rc::new(Cell::new(0u32));
            let polls_c = Rc::clone(&polls);
            let busy_c = Rc::clone(&busy_hits);

            let cancel: env::CancelHook = Gc::new(move || {
                let p = polls_c.get() + 1;
                polls_c.set(p);
                p >= k
            });
            let busy: env::BusyHook = Gc::new(move || {
                busy_c.set(busy_c.get() + 1);
            });
            env.set_hooks(cancel, busy);

            vm::reset_unboxed_stats();
            let form = read(spin_call).unwrap();
            let res = eval(&form, &env);
            let stats = vm::unboxed_stats();
            env.clear_hooks();

            assert_eq!(
                res,
                Err(Error::Eval("cancelled".into())),
                "spin_10k mode={mode} unboxed={unboxed} k={k}: expected cancelled"
            );
            assert_eq!(
                env.last_steps(),
                k * CANCEL_EVERY,
                "spin_10k mode={mode} unboxed={unboxed} k={k}: last_steps mismatch"
            );
            assert_eq!(polls.get(), k);
            let expected_busy = if k * CANCEL_EVERY > BUSY_AFTER { 1 } else { 0 };
            assert_eq!(busy_hits.get(), expected_busy);
            if mode == ALL && unboxed {
                assert!(
                    stats.0 >= 1 && stats.1 == 0,
                    "spin_10k cancel k={k}: expected entries >= 1, deopts == 0, got {stats:?}"
                );
            }
        }
    }

    // Full 10,000-iteration completion across OFF / ALL(boxed) / ALL(unboxed).
    let mut full_outcomes = Vec::new();
    let mut full_steps = Vec::new();
    for (mode, unboxed) in [(OFF, false), (ALL, false), (ALL, true)] {
        MODE.store(mode, Relaxed);
        UNBOXED.store(unboxed, Relaxed);
        let env = Env::with_prelude();
        assert!(matches!(eval_line(&env, spin_setup), EvalOutcome::Ok(_)));

        let busy_hits = Rc::new(Cell::new(0u32));
        let busy_c = Rc::clone(&busy_hits);
        env.set_hooks(
            Gc::new(|| false),
            Gc::new(move || busy_c.set(busy_c.get() + 1)),
        );

        vm::reset_unboxed_stats();
        let form = read(spin_call).unwrap();
        let val = eval(&form, &env).unwrap();
        let stats = vm::unboxed_stats();
        env.clear_hooks();

        assert_eq!(busy_hits.get(), 1, "spin_10k full: busy_hook must fire once");
        assert!(env.last_steps() >= 10_000);
        if mode == ALL && unboxed {
            assert!(
                stats.0 >= 1 && stats.1 == 0 && stats.2 >= 1,
                "spin_10k full: expected entries >= 1, deopts == 0, exits >= 1, got {stats:?}"
            );
        }
        full_outcomes.push(print(&val));
        full_steps.push(env.last_steps());
    }
    assert_eq!(full_outcomes[0], full_outcomes[1]);
    assert_eq!(full_outcomes[1], full_outcomes[2]);
    assert_eq!(full_steps[1], full_steps[2]);

    // Mid-loop `mem::low()` (`IOP_RECUR` low-memory guard) parity: an eligible scalar loop that
    // clones an inline `Value::BigInt` register (`boxed_move_take`) across iterations must detect
    // `mem::low()` on the exact `IOP_RECUR` iteration that crosses the instance cap (not up to
    // `CANCEL_EVERY - 1` iterations later) and match `UNBOXED=false` `OutOfMemory` + `last_steps()`.
    let run_low_mem_bigint = |unboxed: bool| -> (Result<Value, Error>, u32, (usize, usize, usize)) {
        MODE.store(ALL, Relaxed);
        UNBOXED.store(unboxed, Relaxed);
        let inst = mem::Instance::new(usize::MAX).expect("Instance::new");
        let _entered = inst.enter();
        let env = Env::with_prelude();
        let shift_def = "(defn shift-big [n b] \
            (loop [i 0 a nil c nil d nil e nil] \
              (if (< i n) (recur (inc i) b a c d) e)))";
        assert!(matches!(eval_line(&env, shift_def), EvalOutcome::Ok(_)));
        assert!(matches!(
            eval_line(&env, "(def big-v (reduce * (repeat 200 1000000000)))"),
            EvalOutcome::Ok(_)
        ));
        let warm_form = read("(shift-big 2 big-v)").unwrap();
        let oom_form = read("(shift-big 1000 big-v)").unwrap();
        eval(&warm_form, &env).expect("shift-big warm-up");

        let big_val = env.var("big-v").unwrap().root.borrow().clone().unwrap();
        let before_clone = inst.in_use();
        let probe_clone = big_val.clone();
        let one_clone_bytes = inst.in_use().saturating_sub(before_clone);
        drop(probe_clone);
        drop(big_val);
        assert!(
            one_clone_bytes >= 64,
            "expected multi-limb BigInt clone to allocate >= 64B, got {one_clone_bytes}B"
        );

        // Iteration 0 (boxed) uses ~2 clones (call arg + first `a = b.clone()`), enters
        // `run_unboxed_loop` at `Op::Recur`, and crosses `3.5` clones inside `run_unboxed_loop`
        // on iteration 2 (`steps >= 3`, strictly below `CANCEL_EVERY = 256`).
        inst.set_cap(inst.in_use() + one_clone_bytes * 3 + one_clone_bytes / 2);
        vm::reset_unboxed_stats();
        let res = eval(&oom_form, &env);
        let steps = env.last_steps();
        let stats = vm::unboxed_stats();
        inst.set_cap(usize::MAX);
        (res, steps, stats)
    };
    let (boxed_oom_res, boxed_oom_steps, boxed_oom_stats) = run_low_mem_bigint(false);
    let (unboxed_oom_res, unboxed_oom_steps, unboxed_oom_stats) = run_low_mem_bigint(true);
    assert_eq!(boxed_oom_stats, (0, 0, 0));
    assert_eq!(boxed_oom_res, Err(Error::OutOfMemory));
    assert_eq!(unboxed_oom_res, Err(Error::OutOfMemory));
    assert_eq!(
        boxed_oom_steps, unboxed_oom_steps,
        "mid-loop BigInt-clone OutOfMemory step count diverged between UNBOXED=false ({boxed_oom_steps}) and UNBOXED=true ({unboxed_oom_steps})"
    );
    assert!(
        (3..CANCEL_EVERY).contains(&unboxed_oom_steps),
        "expected mid-loop OutOfMemory strictly inside run_unboxed_loop (3..{CANCEL_EVERY}), got steps={unboxed_oom_steps}"
    );
    assert_eq!(
        unboxed_oom_stats,
        (1, 0, 1),
        "expected mid-loop OutOfMemory to enter unboxed loop once and exit cleanly via Jump(recur_pc), got {unboxed_oom_stats:?}"
    );

    // ------------------------------------------------------------------------
    // 5) CADR-0065 coexistence: outer unshared vector `assoc` + inner pure-int loop/recur.
    // ------------------------------------------------------------------------
    const COEXIST_DEF: &str = "(defn vec-inner-int [v steps] \
        (loop [i 0 acc v] \
          (if (= i steps) \
            (count acc) \
            (let [s (loop [j 0 sum 0] \
                      (if (< j 20) \
                        (recur (inc j) (+ sum (+ j i))) \
                        sum))] \
              (recur (inc i) (assoc acc i s))))))";
    let (e_co_par, d_co_par, x_co_par) =
        check_3way("cadr0065_coexist_parity", COEXIST_DEF, "(vec-inner-int [0 0 0 0] 4)", true);
    assert!(
        e_co_par > 0 && d_co_par == 0 && x_co_par > 0,
        "CADR-0065 coexistence parity call must run inner loop unboxed, got ({e_co_par}, {d_co_par}, {x_co_par})"
    );
    let value_sz = core::mem::size_of::<Value>();
    let n1 = 1024usize;
    let n2 = 2048usize;
    let steps = 64i64;

    MODE.store(ALL, Relaxed);
    UNBOXED.store(true, Relaxed);
    let (coexist_n1, coexist_n2, coexist_stats) = mem::scoped(|| {
        mem::rearm();
        let env = Env::with_prelude();
        eval(&read(COEXIST_DEF).unwrap(), &env).unwrap();
        let func = env.var("vec-inner-int").unwrap().root.borrow().clone().unwrap();

        // Warm-up on small vector.
        {
            mem::rearm();
            let v0 = eval(&read("[0 1 2 3]").unwrap(), &env).unwrap();
            let r0 = Cx::new(&env).call(&func, &mut [v0, Value::Int(4)]).unwrap();
            mem::uncounted(|| assert_eq!(print(&r0), "4"));
        }

        vm::reset_unboxed_stats();
        let measure = |n: usize| -> usize {
            mem::rearm();
            let v = eval(&read(&format!("(vec (range {n}))")).unwrap(), &env).unwrap();
            let base = mem::in_use();
            mem::reset_peak();
            let res = Cx::new(&env).call(&func, &mut [v, Value::Int(steps)]).unwrap();
            let peak_delta = mem::peak().saturating_sub(base);
            mem::uncounted(|| assert_eq!(print(&res), n.to_string()));
            drop(res);
            peak_delta
        };

        let u1 = measure(n1);
        let u2 = measure(n2);
        let stats = vm::unboxed_stats();
        drop(func);
        drop(env);
        (u1, u2, stats)
    });
    assert!(
        coexist_stats.0 > 0 && coexist_stats.1 == 0 && coexist_stats.2 > 0,
        "CADR-0065 coexistence: inner pure-int loop must run unboxed (entries>0, deopts==0, exits>0), got {coexist_stats:?}"
    );
    assert!(
        coexist_n1 < (n1 * value_sz) / 2,
        "CADR-0065 coexistence: unshared_peak({n1})={coexist_n1}B must be < {}B",
        (n1 * value_sz) / 2
    );
    assert!(
        coexist_n2.abs_diff(coexist_n1) <= 2048,
        "CADR-0065 coexistence: unshared_peak(2N)={coexist_n2}B vs unshared_peak(N)={coexist_n1}B must be O(1)"
    );

    // ------------------------------------------------------------------------
    // 6) Non-integer pre-check (`header_int_mask`) & per-call recovery (`deopted_mask`).
    // ------------------------------------------------------------------------
    let (e_flt, d_flt, x_flt) = check_3way(
        "pure_float_precheck",
        "(defn flt-loop [n] (loop [i 0.0 acc 0.0] (if (< i n) (recur (+ i 1.0) (+ acc i)) acc)))",
        "(flt-loop 200.0)",
        true,
    );
    assert_eq!(
        (e_flt, d_flt, x_flt),
        (0, 0, 0),
        "pure float loop must be rejected by header_int_mask with (0, 0, 0)"
    );

    // Mixed int-counter + float-acc loop (5,000 iters) latches deopted_mask (`entries == 1, deopts == 1`),
    // then a subsequent all-integer call on the SAME function runs 100% unboxed (`entries >= 1, deopts == 0, exits >= 1`).
    let poly_setup = "(defn poly-acc [n init] (loop [i 0 acc init] (if (< i n) (recur (inc i) (+ acc i)) acc)))";
    let poly_float_call = "(poly-acc 5000 0.0)";
    let poly_int_call = "(poly-acc 5000 0)";

    let (e_pf, d_pf, _) = check_3way("poly_acc_float", poly_setup, poly_float_call, true);
    assert_eq!(
        (e_pf, d_pf),
        (1, 1),
        "mixed int-counter + float-acc loop must enter once and latch deopted_mask (entries==1, deopts==1)"
    );

    // Same Env & same compiled function: first mixed float call, then all-integer recovery call.
    MODE.store(ALL, Relaxed);
    UNBOXED.store(true, Relaxed);
    let env = Env::with_prelude();
    assert!(matches!(eval_line(&env, poly_setup), EvalOutcome::Ok(_)));

    vm::reset_unboxed_stats();
    let res_f = eval(&read(poly_float_call).unwrap(), &env).unwrap();
    let stats_f = vm::unboxed_stats();
    assert_eq!(
        (stats_f.0, stats_f.1),
        (1, 1),
        "same-env mixed call expected entries==1, deopts==1, got {stats_f:?}"
    );

    vm::reset_unboxed_stats();
    let res_i = eval(&read(poly_int_call).unwrap(), &env).unwrap();
    let stats_i = vm::unboxed_stats();
    assert!(
        stats_i.0 >= 1 && stats_i.1 == 0 && stats_i.2 >= 1,
        "same-env subsequent all-integer call must recover unboxed (entries>=1, deopts==0, exits>=1), got {stats_i:?}"
    );
    assert!(
        !matches!(res_f, Value::Int(_)),
        "poly-acc with float/decimal init must not return Value::Int, got {res_f:?}"
    );
    assert_eq!(print(&res_f), "12497500");
    assert_eq!(res_i, Value::Int(12_497_500));
    assert_eq!(print(&res_i), "12497500");

    println!(
        "Gate B4 PASSED: unboxed speculative deopt & parity verified across overflow/BigInt, div-by-zero + line parity, dynamic type change, 10k preemption, CADR-0065 coexistence ({coexist_n1}B/{coexist_n2}B), and float pre-check + per-call recovery"
    );
}

// ============================================================================
// Gate C: MCU Flash & SRAM Footprint Bounding Box (Pure-Rust ar + ELF32)
// ============================================================================

// A build machine measured Phase 1 baseline on untouched VM (`LTO=false`, `CGU=1`, `DEBUG=0`, `--no-default-features`).
// Note: This `LTO=false` `.rlib` measurement is a fast module-local proxy for `calc_core::vm` flash size
// (reusing `<CARGO_TARGET_TMPDIR>/vm_box_mcu` incrementally across runs); shipped firmware links with `lto = true`.
// `PHASE1_VM_RODATA_EXCL_TABLE_BYTES` sums both direct `calc_core::vm` `.rodata` sections AND all dedicated
// anonymous constant sections (`.rodata..Lanon.*` / `.rodata..L__unnamed_*`: promoted arrays, lookup tables,
// slice literals, panic locations) transitively reachable from `calc_core::vm` via ELF32 relocations.
const BASELINE_RUSTC_RELEASE: &str = "1.99.0";
const BASELINE_RUSTC_COMMIT_HASH: &str = "b940084d7eb6a299eb4bfeb8e34901bc051e7ac4";
const PHASE1_VM_TEXT_BYTES: u64 = 38_086;
const PHASE1_VM_RODATA_EXCL_TABLE_BYTES: u64 = 2_088;
const PHASE1_VM_TOTAL_EXCL_TABLE_BYTES: u64 =
    PHASE1_VM_TEXT_BYTES + PHASE1_VM_RODATA_EXCL_TABLE_BYTES;
/// Combined MCU VM Flash (`vm_total_excl_table + table::CODE + table::RUNS`): `40_174 + 227_856 + 7_560`.
const PHASE1_COMBINED_FLASH_BYTES: u64 = 275_590;
/// Measured directly on `HEAD` `rustc 1.99.0` (`push {r4-r7, lr}` 20 B + `push.w {r8-r11}` 16 B + `sub sp, #188`).
const PHASE1_VM_RUN_STACK_BYTES: u64 = 224;
/// Phase 2 stack-frame cap for `calc_core::vm::run` (within `COST_FN`'s budget below).
const PHASE2_VM_RUN_STACK_CAP_BYTES: u64 = 248;
/// What `COST_FN` (6 units = 384 B) leaves for `vm::run` on `thumbv8m` after `eval::call_value` (16 B) and
/// `eval::call_closure` (120 B), measured on rustc 1.99.0: `384 - 16 - 120 = 248 B`.
const VM_RUN_COST_BUDGET_BYTES: u64 = 248;
/// Phase 3 hosted-nano ceiling slack on VM/compiler `.text` + `.rodata` (`40_174 + 5_376 = 45_550 B`),
/// while `combined_flash <= PHASE1_COMBINED_FLASH_BYTES` (`275_590 B`) remains strictly enforced.
const PHASE3_VM_EXCL_TABLE_SLACK_BYTES: u64 = 5_376;
/// Phase 3 leaf stack-frame cap for `calc_core::vm::run_unboxed_loop` (`eval::BUILTIN_FRAME = 192 B`).
const PHASE3_UNBOXED_LOOP_STACK_CAP_BYTES: u64 = calc_core::eval::BUILTIN_FRAME as u64;
/// Phase 3 non-recursive leaf call-chain cap for `vm::run` + `dispatch_unboxed` + `run_unboxed_loop`
/// + outlined `calc_core::vm` helpers (`COST_OTHER * 64 = 640 B`, inside `MAX_EVAL_DEPTH`'s ~32 KB leaf reserve).
const PHASE3_VM_RUN_PLUS_UNBOXED_LEAF_CAP_BYTES: u64 = (vm::BOX_COSTS[1] as u64) * 64;

const PHASE1_HOOK_NAMES: &[&str] = &[
    "OP_SIZE",
    "OP_ALIGN",
    "PROTO_SIZE",
    "SLOT_SIZE",
    "POOL_SIZE",
    "CODE_LEN",
    "CODE_BYTES",
    "RUNS_LEN",
    "RUNS_BYTES",
    "BOX_COSTS",
    "last_steps",
];

const ELF_MAGIC: &[u8; 4] = b"\x7fELF";
const ELFCLASS32: u8 = 1;
const ELFDATA2LSB: u8 = 1;
const SHT_PROGBITS: u32 = 1;
const SHT_SYMTAB: u32 = 2;
const SHT_RELA: u32 = 4;
const SHT_REL: u32 = 9;
const SHT_SYMTAB_SHNDX: u32 = 18;
const SHF_ALLOC: u32 = 0x2;
const SHF_EXECINSTR: u32 = 0x4;
const SHN_XINDEX: u16 = 0xffff;

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16, String> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| format!("EOF reading u16 at {off}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, String> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| format!("EOF reading u32 at {off}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_cstr(table: &[u8], off: usize) -> String {
    let Some(rest) = table.get(off..) else {
        return String::new();
    };
    let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    String::from_utf8_lossy(&rest[..end]).into_owned()
}

struct ArMember<'a> {
    name: String,
    data: &'a [u8],
}

/// Pure-Rust `ar` archive reader supporting GNU `//` + `/offset` and BSD `#1/n` extended names.
fn parse_ar_archive(data: &[u8]) -> Result<Vec<ArMember<'_>>, String> {
    if data.get(0..8) != Some(b"!<arch>\n") {
        return Err("missing !<arch>\\n header".into());
    }
    let mut pos = 8usize;
    let mut gnu_names: &[u8] = &[];
    let mut members = Vec::new();

    while pos + 60 <= data.len() {
        let hdr = &data[pos..pos + 60];
        if &hdr[58..60] != b"`\n" {
            return Err(format!("invalid ar member trailer at offset {pos}"));
        }
        let raw_name = std::str::from_utf8(&hdr[0..16])
            .map_err(|e| format!("non-UTF8 ar name at {pos}: {e}"))?
            .trim_end_matches(' ');
        let size_str = std::str::from_utf8(&hdr[48..58])
            .map_err(|e| format!("non-UTF8 ar size at {pos}: {e}"))?
            .trim();
        let size: usize = size_str
            .parse()
            .map_err(|e| format!("bad ar size {size_str:?} at {pos}: {e}"))?;

        let body_start = pos + 60;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| "ar member size overflow".to_string())?;
        let body = data
            .get(body_start..body_end)
            .ok_or_else(|| format!("truncated ar member at {pos} (size {size})"))?;
        pos = body_end + (size & 1);

        if raw_name == "/" || raw_name == "/SYM64/" {
            continue;
        }
        if raw_name == "//" {
            gnu_names = body;
            continue;
        }

        let (name, payload) = if let Some(rest) = raw_name.strip_prefix('/') {
            let off: usize = rest
                .parse()
                .map_err(|e| format!("bad GNU ar name offset {raw_name:?}: {e}"))?;
            let slice = gnu_names
                .get(off..)
                .ok_or_else(|| format!("GNU ar name offset {off} out of range"))?;
            let end = slice
                .iter()
                .position(|&b| b == b'/' || b == b'\n' || b == 0)
                .unwrap_or(slice.len());
            (String::from_utf8_lossy(&slice[..end]).into_owned(), body)
        } else if let Some(rest) = raw_name.strip_prefix("#1/") {
            let name_len: usize = rest
                .parse()
                .map_err(|e| format!("bad BSD ar name length {raw_name:?}: {e}"))?;
            let name_bytes = body
                .get(..name_len)
                .ok_or_else(|| format!("truncated BSD ar name len {name_len}"))?;
            let trimmed_end = name_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_bytes.len());
            let name = String::from_utf8_lossy(&name_bytes[..trimmed_end]).into_owned();
            (name, &body[name_len..])
        } else {
            (raw_name.trim_end_matches('/').to_string(), body)
        };

        members.push(ArMember { name, data: payload });
    }

    Ok(members)
}

#[derive(Debug, Default, Clone, Copy)]
struct ElfVmSizes {
    vm_text_bytes: u64,
    vm_rodata_excl_table_bytes: u64,
    code_table_bytes: u64,
    runs_table_bytes: u64,
    vm_section_count: usize,
    vm_anon_rodata_count: usize,
    hook_alloc_bytes: u64,
    xindex_syms_resolved: usize,
}

impl ElfVmSizes {
    fn total_excl_table(&self) -> u64 {
        self.vm_text_bytes + self.vm_rodata_excl_table_bytes
    }

    fn add_assign(&mut self, other: ElfVmSizes) {
        self.vm_text_bytes += other.vm_text_bytes;
        self.vm_rodata_excl_table_bytes += other.vm_rodata_excl_table_bytes;
        self.code_table_bytes += other.code_table_bytes;
        self.runs_table_bytes += other.runs_table_bytes;
        self.vm_section_count += other.vm_section_count;
        self.vm_anon_rodata_count += other.vm_anon_rodata_count;
        self.hook_alloc_bytes += other.hook_alloc_bytes;
        self.xindex_syms_resolved += other.xindex_syms_resolved;
    }
}

#[derive(Debug, Clone, Copy)]
struct Elf32Shdr {
    sh_name: u32,
    sh_type: u32,
    sh_flags: u32,
    sh_offset: u32,
    sh_size: u32,
    sh_link: u32,
    sh_info: u32,
    sh_entsize: u32,
}

fn parse_elf32_shdr(elf: &[u8], off: usize) -> Result<Elf32Shdr, String> {
    Ok(Elf32Shdr {
        sh_name: read_u32_le(elf, off)?,
        sh_type: read_u32_le(elf, off + 4)?,
        sh_flags: read_u32_le(elf, off + 8)?,
        sh_offset: read_u32_le(elf, off + 16)?,
        sh_size: read_u32_le(elf, off + 20)?,
        sh_link: read_u32_le(elf, off + 24)?,
        sh_info: read_u32_le(elf, off + 28)?,
        sh_entsize: read_u32_le(elf, off + 36)?,
    })
}

/// Pure-Rust 32-bit LE ELF32 parser supporting `SHN_XINDEX` (`e_shnum == 0`, `e_shstrndx == 0xffff`,
/// and `SHT_SYMTAB_SHNDX`). Sums `SHF_ALLOC` `SHT_PROGBITS` sections belonging to `calc_core::vm`
/// (`9calc_core2vm` or `calc_core..vm`), separating `5table4CODE` and `5table4RUNS`, AND follows
/// `SHT_REL`/`SHT_RELA` relocations from `calc_core::vm` sections to attribute anonymous promoted
/// constants/lookup tables (`.rodata..Lanon.*` / `.rodata..L__unnamed_*`) to `vm_rodata_excl_table_bytes`.
fn parse_elf32_vm_sizes(elf: &[u8]) -> Result<ElfVmSizes, String> {
    if elf.len() < 52 || elf.get(0..4) != Some(ELF_MAGIC) {
        return Err("not an ELF32 object".into());
    }
    if elf[4] != ELFCLASS32 || elf[5] != ELFDATA2LSB {
        return Err(format!("expected ELF32 LE, got class={} data={}", elf[4], elf[5]));
    }

    let e_shoff = read_u32_le(elf, 32)? as usize;
    let e_shentsize = read_u16_le(elf, 46)? as usize;
    let raw_shnum = read_u16_le(elf, 48)?;
    let raw_shstrndx = read_u16_le(elf, 50)?;

    if e_shoff == 0 || e_shentsize < 40 {
        return Ok(ElfVmSizes::default());
    }

    let sh0 = parse_elf32_shdr(elf, e_shoff)?;
    let shnum = if raw_shnum == 0 {
        sh0.sh_size as usize
    } else {
        raw_shnum as usize
    };
    let shstrndx = if raw_shstrndx == SHN_XINDEX {
        sh0.sh_link as usize
    } else {
        raw_shstrndx as usize
    };

    if shnum == 0 || shstrndx >= shnum {
        return Err(format!("invalid ELF32 shnum={shnum} shstrndx={shstrndx}"));
    }

    let mut shdrs = Vec::with_capacity(shnum);
    for idx in 0..shnum {
        shdrs.push(parse_elf32_shdr(elf, e_shoff + idx * e_shentsize)?);
    }

    let shstr_hdr = shdrs[shstrndx];
    let shstr_start = shstr_hdr.sh_offset as usize;
    let shstr_end = shstr_start
        .checked_add(shstr_hdr.sh_size as usize)
        .ok_or_else(|| "shstrtab overflow".to_string())?;
    let shstrtab = elf
        .get(shstr_start..shstr_end)
        .ok_or_else(|| "truncated shstrtab".to_string())?;

    // Resolve `SHT_SYMTAB` symbol -> section index tables (including `SHT_SYMTAB_SHNDX`).
    let mut xindex_syms_resolved = 0usize;
    let mut shndx_tables: Vec<(usize, &[u8])> = Vec::new();
    for sh in &shdrs {
        if sh.sh_type == SHT_SYMTAB_SHNDX {
            let start = sh.sh_offset as usize;
            let end = start
                .checked_add(sh.sh_size as usize)
                .ok_or_else(|| "SHT_SYMTAB_SHNDX overflow".to_string())?;
            let bytes = elf
                .get(start..end)
                .ok_or_else(|| "truncated SHT_SYMTAB_SHNDX".to_string())?;
            shndx_tables.push((sh.sh_link as usize, bytes));
        }
    }
    let mut symtab_target_secs: Vec<(usize, Vec<usize>)> = Vec::new();
    for (symtab_idx, sh) in shdrs.iter().enumerate() {
        if sh.sh_type == SHT_SYMTAB && sh.sh_entsize >= 16 {
            let xtab = shndx_tables
                .iter()
                .find(|(link, _)| *link == symtab_idx)
                .map(|(_, bytes)| *bytes);
            let sym_count = (sh.sh_size / sh.sh_entsize) as usize;
            let base = sh.sh_offset as usize;
            let entsz = sh.sh_entsize as usize;
            let mut sym_secs = Vec::with_capacity(sym_count);
            for sym_i in 0..sym_count {
                let st_shndx = read_u16_le(elf, base + sym_i * entsz + 14)?;
                if st_shndx == SHN_XINDEX {
                    let tab = xtab.ok_or_else(|| {
                        format!("symbol {sym_i} has SHN_XINDEX without SHT_SYMTAB_SHNDX")
                    })?;
                    let ext_idx = read_u32_le(tab, sym_i * 4)? as usize;
                    if ext_idx >= shnum {
                        return Err(format!(
                            "SHT_SYMTAB_SHNDX entry {sym_i} out of range: {ext_idx} >= {shnum}"
                        ));
                    }
                    xindex_syms_resolved += 1;
                    sym_secs.push(ext_idx);
                } else {
                    sym_secs.push(st_shndx as usize);
                }
            }
            symtab_target_secs.push((symtab_idx, sym_secs));
        }
    }

    let mut out = ElfVmSizes {
        xindex_syms_resolved,
        ..ElfVmSizes::default()
    };

    let mut sname_cache = Vec::with_capacity(shnum);
    let mut vm_non_table_roots = Vec::new();

    for (sec_idx, sh) in shdrs.iter().enumerate() {
        let sname = read_cstr(shstrtab, sh.sh_name as usize);
        let is_alloc_progbits = sh.sh_type == SHT_PROGBITS && (sh.sh_flags & SHF_ALLOC) != 0;
        if is_alloc_progbits {
            if PHASE1_HOOK_NAMES.iter().any(|h| sname.contains(h)) {
                out.hook_alloc_bytes += sh.sh_size as u64;
            }
            if sname.contains("9calc_core2vm") || sname.contains("calc_core..vm") {
                out.vm_section_count += 1;
                let sz = sh.sh_size as u64;
                if sname.contains("5table4CODE") {
                    out.code_table_bytes += sz;
                } else if sname.contains("5table4RUNS") {
                    out.runs_table_bytes += sz;
                } else if (sh.sh_flags & SHF_EXECINSTR) != 0 {
                    out.vm_text_bytes += sz;
                    vm_non_table_roots.push(sec_idx);
                } else {
                    out.vm_rodata_excl_table_bytes += sz;
                    vm_non_table_roots.push(sec_idx);
                }
            }
        }
        sname_cache.push(sname);
    }

    // Build section -> referenced section adjacency from `SHT_REL` / `SHT_RELA` to catch
    // anonymous `.rodata..Lanon.*` / `.rodata..L__unnamed_*` lookup tables and constants.
    if !vm_non_table_roots.is_empty() && !symtab_target_secs.is_empty() {
        let mut rel_edges: Vec<Vec<usize>> = vec![Vec::new(); shnum];
        for sh in &shdrs {
            if sh.sh_type != SHT_REL && sh.sh_type != SHT_RELA {
                continue;
            }
            let src_sec = sh.sh_info as usize;
            if src_sec >= shnum {
                continue;
            }
            let symtab_idx = sh.sh_link as usize;
            let Some((_, sym_secs)) = symtab_target_secs
                .iter()
                .find(|(idx, _)| *idx == symtab_idx)
            else {
                continue;
            };
            let default_entsz = if sh.sh_type == SHT_REL { 8usize } else { 12usize };
            let entsz = if (sh.sh_entsize as usize) >= default_entsz {
                sh.sh_entsize as usize
            } else {
                default_entsz
            };
            let count = (sh.sh_size as usize) / entsz;
            let base = sh.sh_offset as usize;
            for ri in 0..count {
                let r_info = read_u32_le(elf, base + ri * entsz + 4)?;
                let sym_i = (r_info >> 8) as usize;
                if let Some(&target_sec) = sym_secs.get(sym_i) {
                    if target_sec > 0 && target_sec < shnum {
                        rel_edges[src_sec].push(target_sec);
                    }
                }
            }
        }

        let mut visited_anon = vec![false; shnum];
        let mut stack = vm_non_table_roots;
        while let Some(u) = stack.pop() {
            for &v in &rel_edges[u] {
                if visited_anon[v] {
                    continue;
                }
                let sh = &shdrs[v];
                if sh.sh_type != SHT_PROGBITS
                    || (sh.sh_flags & SHF_ALLOC) == 0
                    || (sh.sh_flags & SHF_EXECINSTR) != 0
                {
                    continue;
                }
                let vname = &sname_cache[v];
                if vname.starts_with(".rodata..Lanon.") || vname.starts_with(".rodata..L__unnamed_")
                {
                    visited_anon[v] = true;
                    out.vm_rodata_excl_table_bytes += sh.sh_size as u64;
                    out.vm_anon_rodata_count += 1;
                    stack.push(v);
                }
            }
        }
    }

    Ok(out)
}

fn parse_rustc_version(rustc: &std::ffi::OsStr) -> (String, String) {
    let out = Command::new(rustc)
        .arg("-vV")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .output()
        .expect("failed to execute rustc -vV");
    assert!(out.status.success(), "rustc -vV failed");
    let text = String::from_utf8_lossy(&out.stdout);
    let mut release = String::new();
    let mut commit = String::new();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("release:") {
            release = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("commit-hash:") {
            commit = v.trim().to_string();
        }
    }
    assert!(!release.is_empty() && !commit.is_empty(), "could not parse rustc -vV:\n{text}");
    (release, commit)
}

fn fmt_signed_delta(actual: u64, base: u64) -> String {
    if actual >= base {
        format!("+{}", actual - base)
    } else {
        format!("-{}", base - actual)
    }
}

fn strip_asm_comment(line: &str) -> &str {
    let s = line.trim_end_matches('\r');
    let cut = [s.find('@'), s.find(';'), s.find("//")]
        .into_iter()
        .flatten()
        .min();
    match cut {
        Some(idx) => &s[..idx],
        None => s,
    }
}

/// Match a column-0 global symbol label (`<sym>:`), excluding indented lines, comments, and `.`-prefixed local labels.
fn column0_label(line: &str) -> Option<&str> {
    let raw = line.trim_end_matches('\r');
    if raw.is_empty() || raw.starts_with([' ', '\t', '.', '@', ';', '/']) {
        return None;
    }
    let no_comment = strip_asm_comment(raw).trim_end();
    let sym = no_comment.strip_suffix(':')?;
    if sym.is_empty() || sym.contains([' ', '\t']) {
        return None;
    }
    Some(sym)
}

fn parse_gpr_index(tok: &str) -> Result<u32, String> {
    let r = tok.trim().to_ascii_lowercase();
    match r.as_str() {
        "sb" => Ok(9),
        "sl" => Ok(10),
        "fp" => Ok(11),
        "ip" => Ok(12),
        "sp" => Ok(13),
        "lr" => Ok(14),
        "pc" => Ok(15),
        _ => {
            if let Some(num_str) = r.strip_prefix('r') {
                let n: u32 = num_str
                    .parse()
                    .map_err(|_| format!("unrecognized ARM GPR register {tok:?}"))?;
                if n <= 15 {
                    return Ok(n);
                }
            }
            Err(format!("unrecognized ARM GPR register {tok:?}"))
        }
    }
}

/// Parse a `{r4, r5, r6, r7, lr}` or `{r4-r11, lr}` register list into `(reg_count, saves_lr)`.
fn parse_gpr_list(operands: &str) -> Result<(u64, bool), String> {
    let open = operands
        .find('{')
        .ok_or_else(|| format!("missing '{{' in GPR list: {operands:?}"))?;
    let close = operands[open + 1..]
        .find('}')
        .map(|i| open + 1 + i)
        .ok_or_else(|| format!("missing '}}' in GPR list: {operands:?}"))?;
    let inner = &operands[open + 1..close];

    let mut count = 0u64;
    let mut saves_lr = false;
    for part in inner.split(',') {
        let item = part.trim();
        if item.is_empty() {
            continue;
        }
        if let Some((lo_s, hi_s)) = item.split_once('-') {
            let lo = parse_gpr_index(lo_s)?;
            let hi = parse_gpr_index(hi_s)?;
            if lo > hi {
                return Err(format!("descending GPR range {item:?} in {operands:?}"));
            }
            count += u64::from(hi - lo + 1);
            if lo <= 14 && 14 <= hi {
                saves_lr = true;
            }
        } else {
            let idx = parse_gpr_index(item)?;
            count += 1;
            if idx == 14 {
                saves_lr = true;
            }
        }
    }
    if count == 0 {
        return Err(format!("empty GPR list in {operands:?}"));
    }
    Ok((count, saves_lr))
}

fn parse_vfp_reg(tok: &str) -> Result<(char, u32), String> {
    let t = tok.trim().to_ascii_lowercase();
    let mut chars = t.chars();
    let kind = chars
        .next()
        .ok_or_else(|| format!("empty VFP register token in {tok:?}"))?;
    if !matches!(kind, 's' | 'd' | 'q') {
        return Err(format!("unrecognized VFP register {tok:?}"));
    }
    let idx: u32 = chars
        .as_str()
        .parse()
        .map_err(|_| format!("bad VFP register index in {tok:?}"))?;
    Ok((kind, idx))
}

/// Parse a `vpush` register list (`{d8-d15}`, `{s16, s17}`, `{q4}`) into saved byte count.
fn parse_vfp_list(operands: &str) -> Result<u64, String> {
    let open = operands
        .find('{')
        .ok_or_else(|| format!("missing '{{' in VFP list: {operands:?}"))?;
    let close = operands[open + 1..]
        .find('}')
        .map(|i| open + 1 + i)
        .ok_or_else(|| format!("missing '}}' in VFP list: {operands:?}"))?;
    let inner = &operands[open + 1..close];

    let mut bytes = 0u64;
    for part in inner.split(',') {
        let item = part.trim();
        if item.is_empty() {
            continue;
        }
        let (kind, count) = if let Some((lo_s, hi_s)) = item.split_once('-') {
            let (k1, lo) = parse_vfp_reg(lo_s)?;
            let (k2, hi) = parse_vfp_reg(hi_s)?;
            if k1 != k2 || lo > hi {
                return Err(format!("invalid VFP range {item:?} in {operands:?}"));
            }
            (k1, u64::from(hi - lo + 1))
        } else {
            let (k, _) = parse_vfp_reg(item)?;
            (k, 1u64)
        };
        let width = match kind {
            's' => 4u64,
            'd' => 8u64,
            'q' => 16u64,
            _ => unreachable!(),
        };
        bytes += count * width;
    }
    if bytes == 0 {
        return Err(format!("empty VFP list in {operands:?}"));
    }
    Ok(bytes)
}

fn parse_asm_imm(tok: &str) -> Result<u64, String> {
    let s = tok
        .trim()
        .strip_prefix('#')
        .ok_or_else(|| format!("expected '#' immediate, got {tok:?}"))?;
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).map_err(|e| format!("bad hex immediate {tok:?}: {e}"))
    } else {
        s.parse::<u64>()
            .map_err(|e| format!("bad decimal immediate {tok:?}: {e}"))
    }
}

/// Match `sub sp, #imm` or `sub[.w|w] sp, sp, #imm` and return `imm`.
fn parse_sub_sp_imm(operands: &str) -> Result<Option<u64>, String> {
    let parts: Vec<&str> = operands.split(',').map(str::trim).collect();
    match parts.as_slice() {
        [dst, imm] if dst.eq_ignore_ascii_case("sp") && imm.starts_with('#') => {
            Ok(Some(parse_asm_imm(imm)?))
        }
        [dst, src, imm]
            if dst.eq_ignore_ascii_case("sp")
                && src.eq_ignore_ascii_case("sp")
                && imm.starts_with('#') =>
        {
            Ok(Some(parse_asm_imm(imm)?))
        }
        _ => Ok(None),
    }
}

/// Match pre-indexed prologue register saves `str[.w] rN, [sp, #-imm]!` or `strd[.w] rA, rB, [sp, #-imm]!`.
fn parse_preindexed_sp_push(operands: &str) -> Result<Option<u64>, String> {
    let Some(no_bang) = operands.trim().strip_suffix('!') else {
        return Ok(None);
    };
    let trimmed = no_bang.trim_end();
    let Some(open) = trimmed.find('[') else {
        return Ok(None);
    };
    if !trimmed.ends_with(']') {
        return Ok(None);
    }
    let inside = &trimmed[open + 1..trimmed.len() - 1];
    let parts: Vec<&str> = inside.split(',').map(str::trim).collect();
    let [base, off] = parts.as_slice() else {
        return Ok(None);
    };
    if !base.eq_ignore_ascii_case("sp") {
        return Ok(None);
    }
    let Some(neg_num) = off.strip_prefix("#-") else {
        return Ok(None);
    };
    let bytes = if let Some(hex) = neg_num.strip_prefix("0x").or_else(|| neg_num.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16)
            .map_err(|e| format!("bad hex pre-indexed sp offset {operands:?}: {e}"))?
    } else {
        neg_num
            .parse::<u64>()
            .map_err(|e| format!("bad decimal pre-indexed sp offset {operands:?}: {e}"))?
    };
    if bytes == 0 {
        return Err(format!("zero pre-indexed sp push in {operands:?}"));
    }
    Ok(Some(bytes))
}

/// Match frame-pointer setup `add r7, sp, #imm` (or `r11`/`fp`) emitted between `push` and `push.w`/`sub sp`.
fn is_fp_setup_add(operands: &str) -> bool {
    let parts: Vec<&str> = operands.split(',').map(str::trim).collect();
    matches!(
        parts.as_slice(),
        [dst, src, imm]
            if (dst.eq_ignore_ascii_case("r7")
                || dst.eq_ignore_ascii_case("r11")
                || dst.eq_ignore_ascii_case("fp"))
                && src.eq_ignore_ascii_case("sp")
                && imm.starts_with('#')
    )
}

fn is_fp_setup_mov(operands: &str) -> bool {
    let parts: Vec<&str> = operands.split(',').map(str::trim).collect();
    matches!(
        parts.as_slice(),
        [dst, src]
            if (dst.eq_ignore_ascii_case("r7")
                || dst.eq_ignore_ascii_case("r11")
                || dst.eq_ignore_ascii_case("fp"))
                && src.eq_ignore_ascii_case("sp")
    )
}

/// Sum `thumbv8m` prologue stack bytes (`push` + `push.w` + `vpush` + `sub`/`sub.w`/`subw sp, #imm`)
/// anchored on the prologue push saving `lr` (tolerating shrink-wrapped early checks and frame-pointer setup).
fn parse_thumbv8m_prologue_stack_bytes(
    lines: &[&str],
    fn_line_idx: usize,
    fn_sym: &str,
) -> Result<u64, String> {
    let mut in_prologue = false;
    let mut stack_bytes = 0u64;

    for line in &lines[fn_line_idx + 1..] {
        if column0_label(line).is_some() {
            break;
        }
        let trimmed = strip_asm_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == ".fnend"
            || trimmed.starts_with(".fnend ")
            || trimmed.starts_with(".fnend\t")
            || trimmed.starts_with(".size")
        {
            break;
        }
        if trimmed.ends_with(':') {
            if in_prologue {
                break;
            }
            continue;
        }
        if trimmed.starts_with('.') {
            continue;
        }

        let (mnemonic_raw, operands) = match trimmed.find(|c: char| c.is_ascii_whitespace()) {
            Some(pos) => (&trimmed[..pos], trimmed[pos..].trim()),
            None => (trimmed, ""),
        };
        let mnemonic = mnemonic_raw.to_ascii_lowercase();

        if !in_prologue {
            let is_push = matches!(mnemonic.as_str(), "push" | "push.w")
                || (mnemonic == "stmdb"
                    && operands
                        .split(',')
                        .next()
                        .map(|s| s.trim().eq_ignore_ascii_case("sp!"))
                        .unwrap_or(false));
            if is_push {
                let (regs, saves_lr) = parse_gpr_list(operands)?;
                if saves_lr {
                    stack_bytes += regs * 4;
                    in_prologue = true;
                }
            }
            continue;
        }

        match mnemonic.as_str() {
            "push" | "push.w" => {
                let (regs, _) = parse_gpr_list(operands)?;
                stack_bytes += regs * 4;
            }
            "stmdb"
                if operands
                    .split(',')
                    .next()
                    .map(|s| s.trim().eq_ignore_ascii_case("sp!"))
                    .unwrap_or(false) =>
            {
                let (regs, _) = parse_gpr_list(operands)?;
                stack_bytes += regs * 4;
            }
            "vpush" | "vpush.64" | "vpush.32" => {
                stack_bytes += parse_vfp_list(operands)?;
            }
            "vstmdb"
                if operands
                    .split(',')
                    .next()
                    .map(|s| s.trim().eq_ignore_ascii_case("sp!"))
                    .unwrap_or(false) =>
            {
                stack_bytes += parse_vfp_list(operands)?;
            }
            "sub" | "sub.w" | "subw" => {
                if let Some(imm) = parse_sub_sp_imm(operands)? {
                    stack_bytes += imm;
                } else {
                    break;
                }
            }
            "str" | "str.w" | "strd" | "strd.w" => {
                if let Some(imm) = parse_preindexed_sp_push(operands)? {
                    stack_bytes += imm;
                } else {
                    break;
                }
            }
            "add" | "add.w" | "addw" if is_fp_setup_add(operands) => continue,
            "mov" | "mov.w" if is_fp_setup_mov(operands) => continue,
            _ => break,
        }
    }

    if !in_prologue {
        return Err(format!(
            "could not find prologue push saving lr in {fn_sym}"
        ));
    }

    Ok(stack_bytes)
}

/// Parse `thumbv8m.main-none-eabihf` assembly for `calc_core::vm::run`:
/// 1. Rejects any out-of-line column-0 symbol for `vm::step`, `vm::enter`, or any `vm::run` closure
///    (`NC`/`closure`), guaranteeing `enter()` and `step()` remain 100% inlined into `vm::run`.
/// 2. Locates the unique `calc_core::vm::run` label (excluding `Comp::*`).
/// 3. Sums the prologue stack frame via `parse_thumbv8m_prologue_stack_bytes`.
fn parse_thumbv8m_run_stack_bytes(asm: &str) -> Result<u64, String> {
    let lines: Vec<&str> = asm.lines().collect();
    let mut run_labels: Vec<(usize, &str)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let Some(sym) = column0_label(line) else {
            continue;
        };
        if sym.contains("9calc_core2vm4step") {
            return Err(format!(
                "forbidden out-of-line calc_core::vm::step symbol found: {sym}"
            ));
        }
        if sym.contains("9calc_core2vm5enter") {
            return Err(format!(
                "forbidden out-of-line calc_core::vm::enter symbol found: {sym}"
            ));
        }
        if sym.contains("9calc_core2vm3run")
            && (sym.contains("NC") || sym.contains("closure"))
        {
            return Err(format!(
                "forbidden out-of-line calc_core::vm::run closure symbol found: {sym}"
            ));
        }
        if sym.contains("9calc_core2vm3run") && !sym.contains("4Comp") {
            run_labels.push((idx, sym));
        }
    }

    let (run_line_idx, run_sym) = match run_labels.as_slice() {
        [(idx, sym)] => (*idx, *sym),
        [] => return Err("could not locate global calc_core::vm::run label in assembly".into()),
        many => {
            let names: Vec<&str> = many.iter().map(|(_, s)| *s).collect();
            return Err(format!(
                "expected unique calc_core::vm::run label, found {}: {names:?}",
                many.len()
            ));
        }
    };

    parse_thumbv8m_prologue_stack_bytes(&lines, run_line_idx, run_sym)
}

/// Prologue stack bytes of `calc_core::eval::call_value` and `calc_core::eval::call_closure`, the two
/// frames `COST_FN` charges beside `vm::run` (CADR-0334). Both must exist as out-of-line symbols.
fn parse_thumbv8m_call_path_stack_bytes(asm: &str) -> Result<(u64, u64), String> {
    let lines: Vec<&str> = asm.lines().collect();
    let mut found: [Vec<(usize, &str)>; 2] = [Vec::new(), Vec::new()];
    for (idx, line) in lines.iter().enumerate() {
        let Some(sym) = column0_label(line) else {
            continue;
        };
        if sym.ends_with("9calc_core4eval10call_value") {
            found[0].push((idx, sym));
        } else if sym.ends_with("9calc_core4eval12call_closure") {
            found[1].push((idx, sym));
        }
    }
    let mut out = [0u64; 2];
    for (i, name) in ["call_value", "call_closure"].iter().enumerate() {
        match found[i].as_slice() {
            [(idx, sym)] => out[i] = parse_thumbv8m_prologue_stack_bytes(&lines, *idx, sym)?,
            other => {
                return Err(format!(
                    "expected one out-of-line calc_core::eval::{name} label, found {}",
                    other.len()
                ));
            }
        }
    }
    Ok((out[0], out[1]))
}

/// Parse `thumbv8m.main-none-eabihf` assembly for `calc_core::vm::run_unboxed_loop`,
/// rejecting any outlined closure on it and returning its prologue stack frame in bytes.
fn parse_thumbv8m_unboxed_loop_stack_bytes(asm: &str) -> Result<u64, String> {
    let lines: Vec<&str> = asm.lines().collect();
    let mut loop_labels: Vec<(usize, &str)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let Some(sym) = column0_label(line) else {
            continue;
        };
        if sym.contains("9calc_core2vm16run_unboxed_loop") {
            if sym.contains("NC") || sym.contains("closure") {
                return Err(format!(
                    "forbidden out-of-line calc_core::vm::run_unboxed_loop closure symbol found: {sym}"
                ));
            }
            loop_labels.push((idx, sym));
        }
    }

    let (loop_line_idx, loop_sym) = match loop_labels.as_slice() {
        [(idx, sym)] => (*idx, *sym),
        [] => {
            return Err(
                "could not locate global calc_core::vm::run_unboxed_loop label in assembly".into(),
            );
        }
        many => {
            let names: Vec<&str> = many.iter().map(|(_, s)| *s).collect();
            return Err(format!(
                "expected unique calc_core::vm::run_unboxed_loop label, found {}: {names:?}",
                many.len()
            ));
        }
    };

    parse_thumbv8m_prologue_stack_bytes(&lines, loop_line_idx, loop_sym)
}

/// Parse prologue stack bytes for an outlined helper that may be a frameless `0 B` leaf (`bx lr`
/// without pushing `lr`). If `lr` is not pushed, verifies no instruction in the function body
/// allocates stack space via `push`, `vpush`, `stmdb`, `vstmdb`, `sub* sp`, or pre-indexed `[sp, #-...]!`.
fn parse_thumbv8m_optional_frame_bytes(
    lines: &[&str],
    fn_line_idx: usize,
    fn_sym: &str,
) -> Result<u64, String> {
    if let Ok(bytes) = parse_thumbv8m_prologue_stack_bytes(lines, fn_line_idx, fn_sym) {
        return Ok(bytes);
    }
    for line in &lines[fn_line_idx + 1..] {
        if column0_label(line).is_some() {
            break;
        }
        let trimmed = strip_asm_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == ".fnend"
            || trimmed.starts_with(".fnend ")
            || trimmed.starts_with(".fnend\t")
            || trimmed.starts_with(".size")
        {
            break;
        }
        if trimmed.ends_with(':') || trimmed.starts_with('.') {
            continue;
        }
        let (mnemonic_raw, operands) = match trimmed.find(|c: char| c.is_ascii_whitespace()) {
            Some(pos) => (&trimmed[..pos], trimmed[pos..].trim()),
            None => (trimmed, ""),
        };
        let m = mnemonic_raw.to_ascii_lowercase();
        let touches_sp = matches!(
            m.as_str(),
            "push" | "push.w" | "vpush" | "vpush.32" | "vpush.64"
        ) || ((m == "stmdb" || m == "vstmdb")
            && operands.to_ascii_lowercase().starts_with("sp!"))
            || (matches!(m.as_str(), "sub" | "sub.w" | "subw")
                && parse_sub_sp_imm(operands)?.is_some())
            || (matches!(m.as_str(), "str" | "str.w" | "strd" | "strd.w")
                && parse_preindexed_sp_push(operands)?.is_some());
        if touches_sp {
            return Err(format!(
                "helper {fn_sym} adjusts sp without lr-saving prologue: {trimmed}"
            ));
        }
    }
    Ok(0)
}

/// Audit the entire `calc_core::vm` leaf call chain rooted at `dispatch_unboxed`
/// (`dispatch_unboxed -> run_unboxed_loop -> outlined calc_core::vm helpers`) in `thumbv8m` assembly:
/// 1. Rejects any outlined closure on `dispatch_unboxed` or `run_unboxed_loop`.
/// 2. Walks all direct/conditional `b*`/`bl*` edges to `9calc_core2vm` symbols, rejecting indirect
///    `blx` register calls, cycles, or any recursion back into `calc_core::vm::run`.
/// 3. Confirms `dispatch_unboxed` reaches `run_unboxed_loop` and returns the worst-case cumulative
///    `calc_core::vm` leaf stack chain in bytes (excluding `Value` clone/drop glue shared with boxed `vm::run`).
fn parse_thumbv8m_unboxed_leaf_chain_bytes(asm: &str) -> Result<u64, String> {
    let lines: Vec<&str> = asm.lines().collect();
    let mut vm_funcs: BTreeMap<&str, (usize, Vec<&str>)> = BTreeMap::new();
    let mut dispatch_syms: Vec<&str> = Vec::new();
    let mut loop_syms: Vec<&str> = Vec::new();
    let mut current_vm_sym: Option<&str> = None;

    for (idx, line) in lines.iter().enumerate() {
        if let Some(sym) = column0_label(line) {
            if sym.contains("9calc_core2vm") {
                if sym.contains("9calc_core2vm16dispatch_unboxed") {
                    if sym.contains("NC") || sym.contains("closure") {
                        return Err(format!(
                            "forbidden out-of-line calc_core::vm::dispatch_unboxed closure symbol found: {sym}"
                        ));
                    }
                    dispatch_syms.push(sym);
                }
                if sym.contains("9calc_core2vm16run_unboxed_loop") {
                    if sym.contains("NC") || sym.contains("closure") {
                        return Err(format!(
                            "forbidden out-of-line calc_core::vm::run_unboxed_loop closure symbol found: {sym}"
                        ));
                    }
                    loop_syms.push(sym);
                }
                vm_funcs.insert(sym, (idx, Vec::new()));
                current_vm_sym = Some(sym);
            } else {
                current_vm_sym = None;
            }
            continue;
        }

        let Some(cur) = current_vm_sym else {
            continue;
        };
        let trimmed = strip_asm_comment(line).trim();
        if trimmed.is_empty() || trimmed.ends_with(':') || trimmed.starts_with('.') {
            continue;
        }
        let Some(pos) = trimmed.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let mnemonic = trimmed[..pos].to_ascii_lowercase();
        let operands = trimmed[pos..].trim();
        if mnemonic.starts_with('b') {
            if mnemonic.starts_with("blx") {
                // Record synthetic marker if an indirect call ever appears; checked on reachable nodes below.
                vm_funcs.get_mut(cur).unwrap().1.push("__INDIRECT_BLX__");
            } else if operands.contains("9calc_core2vm") {
                vm_funcs.get_mut(cur).unwrap().1.push(operands);
            }
        }
    }

    let dispatch_sym = match dispatch_syms.as_slice() {
        [s] => *s,
        [] => {
            return Err(
                "could not locate global calc_core::vm::dispatch_unboxed label in assembly".into(),
            );
        }
        many => {
            return Err(format!(
                "expected unique calc_core::vm::dispatch_unboxed label, found {}: {many:?}",
                many.len()
            ));
        }
    };
    let loop_sym = match loop_syms.as_slice() {
        [s] => *s,
        [] => {
            return Err(
                "could not locate global calc_core::vm::run_unboxed_loop label in assembly".into(),
            );
        }
        many => {
            return Err(format!(
                "expected unique calc_core::vm::run_unboxed_loop label, found {}: {many:?}",
                many.len()
            ));
        }
    };

    fn dfs<'a>(
        sym: &'a str,
        lines: &[&str],
        vm_funcs: &BTreeMap<&'a str, (usize, Vec<&'a str>)>,
        active: &mut BTreeSet<&'a str>,
        memo: &mut BTreeMap<&'a str, u64>,
    ) -> Result<u64, String> {
        if sym.contains("9calc_core2vm3run") && !sym.contains("4Comp") {
            return Err(format!(
                "unboxed leaf chain must never call recursive calc_core::vm::run ({sym})"
            ));
        }
        if !active.insert(sym) {
            return Err(format!("cycle detected in unboxed vm leaf call chain at {sym}"));
        }
        if let Some(&cached) = memo.get(sym) {
            active.remove(sym);
            return Ok(cached);
        }
        let Some((line_idx, calls)) = vm_funcs.get(sym) else {
            active.remove(sym);
            return Err(format!("unknown calc_core::vm callee symbol {sym} in leaf chain"));
        };
        let own_frame = if sym.contains("16dispatch_unboxed") || sym.contains("16run_unboxed_loop") {
            parse_thumbv8m_prologue_stack_bytes(lines, *line_idx, sym)?
        } else {
            parse_thumbv8m_optional_frame_bytes(lines, *line_idx, sym)?
        };
        let mut max_callee = 0u64;
        for &callee in calls {
            if callee == "__INDIRECT_BLX__" {
                active.remove(sym);
                return Err(format!(
                    "indirect blx call forbidden inside unboxed leaf chain function {sym}"
                ));
            }
            let sub = dfs(callee, lines, vm_funcs, active, memo)?;
            max_callee = max_callee.max(sub);
        }
        active.remove(sym);
        let total = own_frame + max_callee;
        memo.insert(sym, total);
        Ok(total)
    }

    let mut active = BTreeSet::new();
    let mut memo = BTreeMap::new();
    let chain_bytes = dfs(dispatch_sym, &lines, &vm_funcs, &mut active, &mut memo)?;
    if !memo.contains_key(loop_sym) {
        return Err(format!(
            "dispatch_unboxed ({dispatch_sym}) did not call run_unboxed_loop ({loop_sym})"
        ));
    }
    Ok(chain_bytes)
}

#[test]
fn gate_c_elf_ar_parser_unit_controls() {
    let _g = box_lock();

    // The call-path parser finds both eval frames by their v0 symbol suffix and sums their prologues.
    let asm = "_RNvNtCs1_9calc_core4eval10call_value:\n\tpush\t{r4, lr}\n\tsub\tsp, #8\n\tbx\tlr\n\
               _RNvNtCs1_9calc_core4eval12call_closure:\n\tpush.w\t{r4, r5, r6, lr}\n\tsub\tsp, #16\n\tbx\tlr\n";
    assert_eq!(parse_thumbv8m_call_path_stack_bytes(asm), Ok((16, 32)));
    assert!(parse_thumbv8m_call_path_stack_bytes("_RNvNtCs1_9calc_core4eval10call_value:\n\tbx\tlr\n").is_err());

    // Build a synthetic ELF32 LE object exercising SHN_XINDEX (`e_shnum == 0`,
    // `e_shstrndx == 0xffff`, and `SHT_SYMTAB_SHNDX`).
    let mut shstrtab = Vec::new();
    shstrtab.push(0);
    let off_text = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".text._RNvNt_9calc_core2vm3run\0");
    let off_ro = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rodata._RNvNt_9calc_core2vm4info\0");
    let off_code = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rodata._RNvNtNt_9calc_core2vm5table4CODE\0");
    let off_runs = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rodata._RNvNtNt_9calc_core2vm5table4RUNS\0");
    let off_shstr = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".shstrtab\0");
    let off_symtab = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".symtab\0");
    let off_shndx = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".symtab_shndx\0");
    let off_anon_vm = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rodata..Lanon.vm_lookup.0\0");
    let off_anon_other = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rodata..Lanon.other_mod.1\0");
    let off_rel_text = shstrtab.len() as u32;
    shstrtab.extend_from_slice(b".rel.text._RNvNt_9calc_core2vm3run\0");

    // 2 symbols: sym0 (null), sym1 with st_shndx = SHN_XINDEX pointing to section 8 (.rodata..Lanon.vm_lookup.0).
    let mut symtab = vec![0u8; 32];
    symtab[16 + 14..16 + 16].copy_from_slice(&SHN_XINDEX.to_le_bytes());
    let mut symtab_shndx = Vec::new();
    symtab_shndx.extend_from_slice(&0u32.to_le_bytes());
    symtab_shndx.extend_from_slice(&8u32.to_le_bytes());

    // 1 SHT_REL entry in `.rel.text` (sh_info = section 1, sh_link = section 6) referencing sym1.
    let mut rel_text = Vec::new();
    rel_text.extend_from_slice(&4u32.to_le_bytes()); // r_offset
    rel_text.extend_from_slice(&((1u32 << 8) | 2u32).to_le_bytes()); // r_info: sym=1, type=2

    let mut elf = vec![0u8; 52];
    elf[0..4].copy_from_slice(ELF_MAGIC);
    elf[4] = ELFCLASS32;
    elf[5] = ELFDATA2LSB;
    elf[6] = 1; // EV_CURRENT

    let shstr_file_off = elf.len() as u32;
    elf.extend_from_slice(&shstrtab);
    let symtab_file_off = elf.len() as u32;
    elf.extend_from_slice(&symtab);
    let shndx_file_off = elf.len() as u32;
    elf.extend_from_slice(&symtab_shndx);
    let rel_file_off = elf.len() as u32;
    elf.extend_from_slice(&rel_text);

    let e_shoff = elf.len() as u32;
    let total_sections = 11u32;
    let shstr_idx = 5u32;

    let push_shdr = |buf: &mut Vec<u8>,
                     name: u32,
                     ty: u32,
                     flags: u32,
                     off: u32,
                     size: u32,
                     link: u32,
                     info: u32,
                     entsize: u32| {
        buf.extend_from_slice(&name.to_le_bytes());
        buf.extend_from_slice(&ty.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // sh_addr
        buf.extend_from_slice(&off.to_le_bytes());
        buf.extend_from_slice(&size.to_le_bytes());
        buf.extend_from_slice(&link.to_le_bytes());
        buf.extend_from_slice(&info.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes()); // sh_addralign
        buf.extend_from_slice(&entsize.to_le_bytes());
    };

    // Section 0: carries extended shnum in sh_size and shstrndx in sh_link.
    push_shdr(&mut elf, 0, 0, 0, 0, total_sections, shstr_idx, 0, 0);
    // Section 1: vm .text (120 bytes)
    push_shdr(&mut elf, off_text, SHT_PROGBITS, SHF_ALLOC | SHF_EXECINSTR, 0, 120, 0, 0, 0);
    // Section 2: vm .rodata excl table (32 bytes)
    push_shdr(&mut elf, off_ro, SHT_PROGBITS, SHF_ALLOC, 0, 32, 0, 0, 0);
    // Section 3: table::CODE (600 bytes)
    push_shdr(&mut elf, off_code, SHT_PROGBITS, SHF_ALLOC, 0, 600, 0, 0, 0);
    // Section 4: table::RUNS (48 bytes)
    push_shdr(&mut elf, off_runs, SHT_PROGBITS, SHF_ALLOC, 0, 48, 0, 0, 0);
    // Section 5: .shstrtab
    push_shdr(&mut elf, off_shstr, 3, 0, shstr_file_off, shstrtab.len() as u32, 0, 0, 0);
    // Section 6: .symtab
    push_shdr(&mut elf, off_symtab, SHT_SYMTAB, 0, symtab_file_off, symtab.len() as u32, 5, 0, 16);
    // Section 7: .symtab_shndx linked to section 6
    push_shdr(&mut elf, off_shndx, SHT_SYMTAB_SHNDX, 0, shndx_file_off, symtab_shndx.len() as u32, 6, 0, 4);
    // Section 8: anonymous vm lookup table `.rodata..Lanon.vm_lookup.0` (24 bytes, referenced by section 1 via sym1)
    push_shdr(&mut elf, off_anon_vm, SHT_PROGBITS, SHF_ALLOC, 0, 24, 0, 0, 0);
    // Section 9: unreferenced `.rodata..Lanon.other_mod.1` (99 bytes, must NOT be attributed to vm)
    push_shdr(&mut elf, off_anon_other, SHT_PROGBITS, SHF_ALLOC, 0, 99, 0, 0, 0);
    // Section 10: `.rel.text` relocating section 1 using symtab 6
    push_shdr(&mut elf, off_rel_text, SHT_REL, 0, rel_file_off, rel_text.len() as u32, 6, 1, 8);

    // Header: e_shoff, e_shentsize=40, e_shnum=0 (extended), e_shstrndx=0xffff (extended)
    elf[32..36].copy_from_slice(&e_shoff.to_le_bytes());
    elf[46..48].copy_from_slice(&40u16.to_le_bytes());
    elf[48..50].copy_from_slice(&0u16.to_le_bytes());
    elf[50..52].copy_from_slice(&SHN_XINDEX.to_le_bytes());

    // Wrap into a synthetic `ar` archive with GNU `//` + `/0` AND BSD `#1/n` members.
    let push_ar_member = |ar: &mut Vec<u8>, name: &str, body: &[u8]| {
        let mut hdr = [b' '; 60];
        hdr[..name.len()].copy_from_slice(name.as_bytes());
        let sz = body.len().to_string();
        hdr[48..48 + sz.len()].copy_from_slice(sz.as_bytes());
        hdr[58..60].copy_from_slice(b"`\n");
        ar.extend_from_slice(&hdr);
        ar.extend_from_slice(body);
        if body.len() % 2 == 1 {
            ar.push(b'\n');
        }
    };

    let mut ar = b"!<arch>\n".to_vec();
    push_ar_member(&mut ar, "//", b"very_long_gnu_member_name.o/\n");
    push_ar_member(&mut ar, "/0", &elf);
    let mut bsd_body = b"very_long_bsd_member_name.o\0".to_vec();
    bsd_body.extend_from_slice(&elf);
    push_ar_member(&mut ar, "#1/28", &bsd_body);

    let members = parse_ar_archive(&ar).unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0].name, "very_long_gnu_member_name.o");
    assert_eq!(members[1].name, "very_long_bsd_member_name.o");

    for m in &members {
        let parsed = parse_elf32_vm_sizes(m.data).unwrap();
        assert_eq!(parsed.vm_text_bytes, 120);
        assert_eq!(parsed.vm_rodata_excl_table_bytes, 32 + 24);
        assert_eq!(parsed.vm_anon_rodata_count, 1);
        assert_eq!(parsed.code_table_bytes, 600);
        assert_eq!(parsed.runs_table_bytes, 48);
        assert_eq!(parsed.hook_alloc_bytes, 0);
        assert_eq!(parsed.xindex_syms_resolved, 1);
    }

    // Synthetic thumbv8m assembly parser unit controls for `calc_core::vm::run`.
    // 1) Exact `HEAD` `rustc 1.99.0` prologue pattern with `add r7, sp, #12` between `push` and `push.w` (224 B).
    let asm_head_exact = "\
\t.section\t.text._RNvNtCs2KAnnXanCZt_9calc_core2vm3run,\"ax\",%progbits
\t.type\t_RNvNtCs2KAnnXanCZt_9calc_core2vm3run,%function
_RNvNtCs2KAnnXanCZt_9calc_core2vm3run:
\t.fnstart
\t.save\t{r4, r5, r6, r7, lr}
\tpush\t{r4, r5, r6, r7, lr}
\t.setfp\tr7, sp, #12
\tadd\tr7, sp, #12
\t.save\t{r8, r9, r10, r11}
\tpush.w\t{r8, r9, r10, r11}
\t.pad\t#188
\tsub\tsp, #188
\tmov\tr5, r1
\tadd\tsp, #188
\tpop.w\t{r8, r9, r10, r11}
\tpop\t{r4, r5, r6, r7, pc}
\t.fnend
\t.size\t_RNvNtCs2KAnnXanCZt_9calc_core2vm3run, .Lfunc_end0-_RNvNtCs2KAnnXanCZt_9calc_core2vm3run
";
    assert_eq!(
        parse_thumbv8m_run_stack_bytes(asm_head_exact).unwrap(),
        224
    );

    // 2) Shrink-wrapped early compare + register range + `vpush` + `subw` + ignored `4Comp` sibling.
    let asm_shrink_wrapped = "\
_RNvMs7_NtCs2KAnnXanCZt_9calc_core2vmNtB4_4Comp3run:
\t.fnstart
\tpush\t{r4, lr}
\tsub\tsp, #64
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm3run:
\t.fnstart
\tcmp\tr0, #0
\tit\teq
\tbxeq\tlr
\tpush.w\t{r4-r11, lr}
\tadd\tr7, sp, #12
\tvpush\t{d8-d9}
\tsubw\tsp, sp, #140
\tmov\tr4, r0
\t.fnend
";
    // 9 GPRs (36 B) + 2 D-regs (16 B) + 140 B = 192 B.
    assert_eq!(
        parse_thumbv8m_run_stack_bytes(asm_shrink_wrapped).unwrap(),
        192
    );

    // 3) Negative controls: reject any out-of-line `step`, `enter`, or `run` closure (`NC`/`closure`).
    let asm_outlined_step = format!(
        "{asm_head_exact}\n_RNvNtCs2KAnnXanCZt_9calc_core2vm4step:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_run_stack_bytes(&asm_outlined_step).is_err(),
        "parser must reject out-of-line calc_core::vm::step"
    );

    let asm_outlined_enter = format!(
        "{asm_head_exact}\n_RNvNtCs2KAnnXanCZt_9calc_core2vm5enter:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_run_stack_bytes(&asm_outlined_enter).is_err(),
        "parser must reject out-of-line calc_core::vm::enter"
    );

    let asm_outlined_run_nc = format!(
        "{asm_head_exact}\n_RNvNCNvNtCs2KAnnXanCZt_9calc_core2vm3run0:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_run_stack_bytes(&asm_outlined_run_nc).is_err(),
        "parser must reject out-of-line calc_core::vm::run NC closure"
    );

    let asm_outlined_run_closure = format!(
        "{asm_head_exact}\n_ZN9calc_core2vm3run10closure_0E:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_run_stack_bytes(&asm_outlined_run_closure).is_err(),
        "parser must reject out-of-line calc_core::vm::run closure"
    );

    // 4) Synthetic thumbv8m assembly parser unit controls for `calc_core::vm::run_unboxed_loop`.
    let asm_unboxed_loop = format!(
        "{asm_head_exact}\n\
         _RNvNtCs2KAnnXanCZt_9calc_core2vm16run_unboxed_loop:\n\
         \t.fnstart\n\
         \tpush\t{{r4, r5, r6, r7, lr}}\n\
         \tadd\tr7, sp, #12\n\
         \tpush.w\t{{r8, r9, r10, r11}}\n\
         \tsub\tsp, #144\n\
         \tmov\tr4, r0\n\
         \t.fnend\n"
    );
    // 5 GPRs (20 B) + 4 GPRs (16 B) + 144 B = 180 B; also confirms vm::run stays unaffected (224 B).
    assert_eq!(
        parse_thumbv8m_run_stack_bytes(&asm_unboxed_loop).unwrap(),
        224
    );
    assert_eq!(
        parse_thumbv8m_unboxed_loop_stack_bytes(&asm_unboxed_loop).unwrap(),
        180
    );
    assert!(
        parse_thumbv8m_unboxed_loop_stack_bytes(asm_head_exact).is_err(),
        "parser must fail when calc_core::vm::run_unboxed_loop is absent"
    );
    let asm_unboxed_nc = format!(
        "{asm_unboxed_loop}\n_RNvNCNvNtCs2KAnnXanCZt_9calc_core2vm16run_unboxed_loop0:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_unboxed_loop_stack_bytes(&asm_unboxed_nc).is_err(),
        "parser must reject out-of-line calc_core::vm::run_unboxed_loop NC closure"
    );
    let asm_unboxed_closure = format!(
        "{asm_unboxed_loop}\n_ZN9calc_core2vm16run_unboxed_loop10closure_0E:\n\tpush\t{{r4, lr}}\n\t.fnend\n"
    );
    assert!(
        parse_thumbv8m_unboxed_loop_stack_bytes(&asm_unboxed_closure).is_err(),
        "parser must reject out-of-line calc_core::vm::run_unboxed_loop closure"
    );

    // 5) Synthetic thumbv8m leaf call-chain controls (`dispatch_unboxed -> run_unboxed_loop -> helpers`,
    //    exercising pre-indexed `str r8, [sp, #-4]!`, conditional `blge`, frameless `0 B` leaf, and cycle rejection).
    let asm_leaf_chain = format!(
        "{asm_unboxed_loop}\n\
         _RNvNtCs2KAnnXanCZt_9calc_core2vm16dispatch_unboxed:\n\
         \t.fnstart\n\
         \tpush\t{{r4, r5, r6, r7, lr}}\n\
         \tadd\tr7, sp, #12\n\
         \tpush.w\t{{r8, r9, r11}}\n\
         \tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm16run_unboxed_loop\n\
         \t.fnend\n"
    );
    // dispatch_unboxed (20 + 12 = 32 B) + run_unboxed_loop (180 B) = 212 B.
    assert_eq!(
        parse_thumbv8m_unboxed_leaf_chain_bytes(&asm_leaf_chain).unwrap(),
        212
    );

    let asm_leaf_with_helpers = "\
_RNvNtCs2KAnnXanCZt_9calc_core2vm3run:
\t.fnstart
\tpush\t{r4, r5, r6, r7, lr}
\tsub\tsp, #200
\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm16dispatch_unboxed
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm16dispatch_unboxed:
\t.fnstart
\tpush\t{r4, r5, r6, r7, lr}
\tpush.w\t{r8, r9, r11}
\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm16run_unboxed_loop
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm16run_unboxed_loop:
\t.fnstart
\tpush\t{r4, r5, r6, r7, lr}
\tpush.w\t{r8, r9, r10, r11}
\tsub\tsp, #156
\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm12step_bin_cmp
\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm15boxed_move_take
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm12step_bin_cmp:
\t.fnstart
\tpush\t{r4, r5, r6, r7, lr}
\tpush.w\t{r8, r9, r10, r11}
\tsub\tsp, #36
\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm8fast_cmp
\tblge\t_RNvNtCs2KAnnXanCZt_9calc_core2vm10clear_regs
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm8fast_cmp:
\t.fnstart
\tcmp\tr0, r1
\tbx\tlr
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm10clear_regs:
\t.fnstart
\tpush\t{r4, r5, r6, r7, lr}
\tpush.w\t{r8, r9, r10, r11}
\tsub\tsp, #4
\t.fnend
_RNvNtCs2KAnnXanCZt_9calc_core2vm15boxed_move_take:
\t.fnstart
\tcmp\tr3, r1
\tit\ths
\tbxhs\tlr
.LBB0_1:
\tpush\t{r4, r5, r6, r7, lr}
\tadd\tr7, sp, #12
\tstr\tr8, [sp, #-4]!
\tsub\tsp, #16
\t.fnend
";
    // boxed_move_take = 20 + 4 + 16 = 40 B; step_bin_cmp (72 B) + clear_regs (40 B) = 112 B > 40 B;
    // total = dispatch_unboxed (32 B) + run_unboxed_loop (192 B) + 112 B = 336 B.
    assert_eq!(
        parse_thumbv8m_unboxed_leaf_chain_bytes(asm_leaf_with_helpers).unwrap(),
        336
    );
    assert!(
        parse_thumbv8m_unboxed_leaf_chain_bytes(&asm_unboxed_loop).is_err(),
        "leaf chain parser must fail when dispatch_unboxed is absent"
    );
    let asm_leaf_cycle = format!(
        "{asm_leaf_with_helpers}\n"
    )
    .replace(
        "\tsub\tsp, #4\n\t.fnend",
        "\tsub\tsp, #4\n\tbl\t_RNvNtCs2KAnnXanCZt_9calc_core2vm12step_bin_cmp\n\t.fnend",
    );
    assert!(
        parse_thumbv8m_unboxed_leaf_chain_bytes(&asm_leaf_cycle).is_err(),
        "leaf chain parser must reject cycles in the unboxed vm call graph"
    );
}

/// True for a `calc_core*.s` file name.
fn is_calc_core_asm(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|s| s.starts_with("calc_core") && s.ends_with(".s"))
}

/// Every `calc_core*.s` in `release/deps` and in `release/build/*/*/out/` of one target dir.
fn find_calc_core_asm(release_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![release_dir.join("deps")];
    if let Ok(entries) = std::fs::read_dir(release_dir.join("build")) {
        for pkg in entries.flatten() {
            if let Ok(hashes) = std::fs::read_dir(pkg.path()) {
                dirs.extend(hashes.flatten().map(|h| h.path().join("out")));
            }
        }
    }
    let mut found: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flat_map(|rd| rd.flatten().map(|e| e.path()))
        .filter(|p| p.file_name().is_some_and(is_calc_core_asm))
        .collect();
    found.sort();
    found
}

/// Delete old `calc_core*.s` files under `release/build/*/*/out/` so a leftover is never measured.
fn remove_stale_calc_core_asm(build_dir: &Path) {
    let Ok(pkgs) = std::fs::read_dir(build_dir) else { return };
    for pkg in pkgs.flatten() {
        let Ok(hashes) = std::fs::read_dir(pkg.path()) else { continue };
        for h in hashes.flatten() {
            let Ok(files) = std::fs::read_dir(h.path().join("out")) else { continue };
            for f in files.flatten() {
                let name = f.file_name();
                let s = name.to_string_lossy();
                // Also drop calc-core's own lib, or cargo sees a fresh build and emits no `.s`.
                let is_asm = s.starts_with("calc_core") && s.ends_with(".s");
                let is_own_lib =
                    s.starts_with("libcalc_core") && (s.ends_with(".rlib") || s.ends_with(".rmeta"));
                if is_asm || is_own_lib {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
    }
}

#[test]
fn gate_c_mcu_footprint_bounding_box() {
    let _g = box_lock();

    // 1) Unconditional layout, flash-table, and stack-cost assertions (run on every host).
    assert_eq!(vm::OP_SIZE, 6, "Op must stay 6 bytes (table::CODE sits in Flash)");
    assert_eq!(vm::OP_ALIGN, 2, "Op alignment must stay 2 bytes");
    assert_eq!(vm::PROTO_SIZE, core::mem::size_of::<vm::Proto>());
    assert!(
        vm::PROTO_SIZE <= 64,
        "Proto grew past 64-byte ceiling: {} bytes",
        vm::PROTO_SIZE
    );
    assert_eq!(
        vm::BOX_COSTS,
        [6, 10, 9, 13, 3, 8, 24],
        "VM stack-frame COST_* / MAX_NEST constants changed"
    );
    assert_eq!(vm::CODE_BYTES, 6 * vm::CODE_LEN);
    assert_eq!(
        vm::RUNS_BYTES,
        core::mem::size_of::<(u32, u16)>() * vm::RUNS_LEN
    );
    assert!(vm::CODE_LEN > 0, "table::CODE must be non-empty");
    assert!(
        vm::CODE_BYTES <= 512 * 1024,
        "table::CODE exceeded 512 KiB flash ceiling: {} bytes",
        vm::CODE_BYTES
    );

    println!(
        "Gate C layout: Op={}B(align={}) Proto={}B Slot={}B Pool={}B CODE={}x6={}B RUNS={}x8={}B BOX_COSTS={:?}",
        vm::OP_SIZE,
        vm::OP_ALIGN,
        vm::PROTO_SIZE,
        vm::SLOT_SIZE,
        vm::POOL_SIZE,
        vm::CODE_LEN,
        vm::CODE_BYTES,
        vm::RUNS_LEN,
        vm::RUNS_BYTES,
        vm::BOX_COSTS,
    );

    // 2) Probe rustc sysroot for thumbv8m.main-none-eabihf.
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());

    let sysroot_out = Command::new(&rustc)
        .args(["--print", "sysroot"])
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .output()
        .expect("failed to execute rustc --print sysroot");
    assert!(sysroot_out.status.success(), "rustc --print sysroot failed");
    let sysroot = String::from_utf8_lossy(&sysroot_out.stdout).trim().to_string();
    let target_dir_in_sysroot = Path::new(&sysroot)
        .join("lib")
        .join("rustlib")
        .join("thumbv8m.main-none-eabihf");

    let require_mcu = std::env::var("VM_BOX_REQUIRE_MCU").ok().as_deref() == Some("1");
    if !target_dir_in_sysroot.exists() {
        if require_mcu {
            panic!(
                "Gate C FAILED: VM_BOX_REQUIRE_MCU=1 but thumbv8m.main-none-eabihf target is missing at {}",
                target_dir_in_sysroot.display()
            );
        }
        eprintln!(
            "SKIPPED Gate C MCU cross-build: thumbv8m.main-none-eabihf target not installed in sysroot {} (set VM_BOX_REQUIRE_MCU=1 to require)",
            sysroot
        );
        return;
    }

    // 3) Cross-build calc-core --lib --no-default-features with LTO=false, CGU=1, DEBUG=0.
    let mcu_target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vm_box_mcu");
    let build_out = Command::new(&cargo)
        .args([
            "build",
            "--locked",
            "--manifest-path",
            MANIFEST_PATH,
            "--target-dir",
            mcu_target_dir.to_str().unwrap(),
            "-j",
            "3",
            "--target",
            "thumbv8m.main-none-eabihf",
            "--release",
            "-p",
            "calc-core",
            "--lib",
            "--no-default-features",
        ])
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "0")
        .output()
        .expect("failed to invoke cargo build for thumbv8m.main-none-eabihf");

    assert!(
        build_out.status.success(),
        "Gate C thumbv8m cross-build failed:\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );

    let rlib_path = mcu_target_dir
        .join("thumbv8m.main-none-eabihf")
        .join("release")
        .join("libcalc_core.rlib");
    let rlib_bytes = std::fs::read(&rlib_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", rlib_path.display()));

    let members = parse_ar_archive(&rlib_bytes)
        .unwrap_or_else(|e| panic!("failed to parse ar archive {}: {e}", rlib_path.display()));

    let mut totals = ElfVmSizes::default();
    let mut elf_objects_parsed = 0usize;
    for m in &members {
        if m.data.get(0..4) == Some(ELF_MAGIC) {
            let sizes = parse_elf32_vm_sizes(m.data).unwrap_or_else(|e| {
                panic!("failed to parse ELF32 member {:?} in {}: {e}", m.name, rlib_path.display())
            });
            totals.add_assign(sizes);
            elf_objects_parsed += 1;
        }
    }
    assert!(elf_objects_parsed > 0, "expected >= 1 ELF32 member in libcalc_core.rlib");

    assert_eq!(
        totals.hook_alloc_bytes, 0,
        "Phase 1 box hooks (OP_SIZE..BOX_COSTS, last_steps) must emit 0 SHF_ALLOC bytes on thumbv8m, found {}B",
        totals.hook_alloc_bytes
    );
    assert!(
        (vm::CODE_BYTES as u64) <= totals.code_table_bytes
            && totals.code_table_bytes <= (vm::CODE_BYTES as u64) + 16,
        "ELF table::CODE size {}B must match vm::CODE_BYTES {}B (+0..16B)",
        totals.code_table_bytes,
        vm::CODE_BYTES
    );
    assert!(
        (vm::RUNS_BYTES as u64) <= totals.runs_table_bytes
            && totals.runs_table_bytes <= (vm::RUNS_BYTES as u64) + 16,
        "ELF table::RUNS size {}B must match vm::RUNS_BYTES {}B (+0..16B)",
        totals.runs_table_bytes,
        vm::RUNS_BYTES
    );
    assert!(
        totals.vm_text_bytes > 8192,
        "parsed vm_text_bytes={}B looks suspiciously small (<= 8192B)",
        totals.vm_text_bytes
    );
    assert!(
        totals.vm_rodata_excl_table_bytes > 0,
        "parsed vm_rodata_excl_table_bytes=0B failed to attribute calc_core::vm anonymous .rodata constants"
    );

    // 4) Separate thumbv8m assembly pass (`vm_box_mcu_asm`) to enforce `calc_core::vm::run`
    //    stack-frame cap and verify `enter()` / `step()` / closures are never outlined.
    let asm_target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vm_box_mcu_asm");
    let asm_release_dir = asm_target_dir
        .join("thumbv8m.main-none-eabihf")
        .join("release");
    let asm_deps_dir = asm_release_dir.join("deps");
    // Remove stale `calc_core*.s` AND `calc-core`'s own `.rlib`/`.rmeta` outputs so Cargo always
    // re-emits a fresh `.s` file (while keeping upstream dependency crates cached).
    let _ = std::fs::remove_file(asm_release_dir.join("libcalc_core.rlib"));
    remove_stale_calc_core_asm(&asm_release_dir.join("build"));
    if let Ok(entries) = std::fs::read_dir(&asm_deps_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            let is_stale_asm = s.starts_with("calc_core") && s.ends_with(".s");
            let is_own_lib =
                s.starts_with("libcalc_core") && (s.ends_with(".rlib") || s.ends_with(".rmeta"));
            if is_stale_asm || is_own_lib {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    // A failed delete must not let an old file be measured as this build's output.
    let leftovers = find_calc_core_asm(&asm_release_dir);
    assert!(
        leftovers.is_empty(),
        "Gate C could not remove stale calc_core*.s before the build: {leftovers:?}"
    );

    let asm_out = Command::new(&cargo)
        .args([
            "rustc",
            "--locked",
            "--manifest-path",
            MANIFEST_PATH,
            "--target-dir",
            asm_target_dir.to_str().unwrap(),
            "-j",
            "3",
            "--target",
            "thumbv8m.main-none-eabihf",
            "--release",
            "-p",
            "calc-core",
            "--lib",
            "--no-default-features",
            "--",
            "--emit=asm",
        ])
        .env_remove("RUSTC_WRAPPER")
        .env_remove("CARGO_BUILD_RUSTC_WRAPPER")
        .env("CARGO_PROFILE_RELEASE_LTO", "false")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "0")
        .output()
        .expect("failed to invoke cargo rustc --emit=asm for thumbv8m.main-none-eabihf");

    assert!(
        asm_out.status.success(),
        "Gate C thumbv8m asm pass failed:\n--- stdout ---\n{}\n--- stderr ---\n{}",
        String::from_utf8_lossy(&asm_out.stdout),
        String::from_utf8_lossy(&asm_out.stderr)
    );

    // Older cargo writes `calc_core*.s` in `release/deps`; newer cargo (seen with Rust 1.100.1)
    // writes it under `release/build/calc-core/<hash>/out/`. Both places were cleaned above, so
    // any file found now came from this build. Exactly one must exist.
    let asm_files = find_calc_core_asm(&asm_release_dir);
    assert_eq!(
        asm_files.len(),
        1,
        "Gate C expected exactly 1 calc_core*.s under {} (deps/ or build/calc-core/<hash>/out/), found {:?}",
        asm_release_dir.display(),
        asm_files
    );
    let asm_src = std::fs::read_to_string(&asm_files[0])
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", asm_files[0].display()));
    let run_stack_bytes = parse_thumbv8m_run_stack_bytes(&asm_src).unwrap_or_else(|e| {
        panic!(
            "Gate C thumbv8m vm::run stack/inlining audit failed on {}: {e}",
            asm_files[0].display()
        )
    });
    let unboxed_loop_stack_bytes =
        parse_thumbv8m_unboxed_loop_stack_bytes(&asm_src).unwrap_or_else(|e| {
            panic!(
                "Gate C thumbv8m vm::run_unboxed_loop stack audit failed on {}: {e}",
                asm_files[0].display()
            )
        });
    let unboxed_leaf_chain_bytes =
        parse_thumbv8m_unboxed_leaf_chain_bytes(&asm_src).unwrap_or_else(|e| {
            panic!(
                "Gate C thumbv8m unboxed leaf call-chain stack audit failed on {}: {e}",
                asm_files[0].display()
            )
        });
    let run_plus_unboxed_leaf_bytes = run_stack_bytes + unboxed_leaf_chain_bytes;
    let (call_value_bytes, call_closure_bytes) = parse_thumbv8m_call_path_stack_bytes(&asm_src)
        .unwrap_or_else(|e| panic!("Gate C thumbv8m call-path stack audit failed: {e}"));
    // What one VM-to-closure call level uses, against what `COST_FN` charges for it (CADR-0334).
    let call_level_bytes = run_stack_bytes + call_value_bytes + call_closure_bytes;
    let call_level_charge = (vm::BOX_COSTS[0] as u64) * 64;
    assert!(
        call_level_bytes <= call_level_charge,
        "Gate C COST_FN too small: vm::run {run_stack_bytes}B + call_value {call_value_bytes}B + call_closure \
         {call_closure_bytes}B = {call_level_bytes}B > COST_FN {} units = {call_level_charge}B",
        vm::BOX_COSTS[0]
    );

    let (rustc_release, rustc_commit) = parse_rustc_version(&rustc);
    let exact_toolchain =
        rustc_release == BASELINE_RUSTC_RELEASE && rustc_commit == BASELINE_RUSTC_COMMIT_HASH;
    let strict_toolchain =
        std::env::var("VM_BOX_STRICT_TOOLCHAIN").ok().as_deref() == Some("1");

    let vm_total_excl_table = totals.total_excl_table();
    let combined_flash = vm_total_excl_table + totals.code_table_bytes + totals.runs_table_bytes;
    let vm_excl_table_ceiling = PHASE1_VM_TOTAL_EXCL_TABLE_BYTES + PHASE3_VM_EXCL_TABLE_SLACK_BYTES;

    println!(
        "Gate C MCU proxy (unlinked LTO=false .rlib; shipped firmware links with lto=true):\n  \
         toolchain:      rustc {rustc_release} ({rustc_commit}) [baseline: {BASELINE_RUSTC_RELEASE} ({BASELINE_RUSTC_COMMIT_HASH})]\n  \
         calc_core::vm:  vm_text={}B ({}B vs {}B), vm_rodata_excl_table={}B ({}B vs {}B, {} anon .rodata secs), \
         vm_total_excl_table={}B ({}B vs {}B, cap <= {}B) ({} named vm secs, hook_alloc={}B)\n  \
         flash tables:   table::CODE={}B, table::RUNS={}B\n  \
         combined_flash: {}B ({}B Pareto delta vs Phase 1 {}B)\n  \
         vm::run stack:  {}B ({}B vs Phase 1 {}B; cap <= {}B, COST_FN budget {}B)\n  \
         run_unboxed_loop stack: {}B (cap <= {}B)\n  \
         unboxed_leaf_chain:     {}B (dispatch_unboxed -> run_unboxed_loop -> vm helpers; vm::run + leaf = {}B, cap <= {}B)",
        totals.vm_text_bytes,
        fmt_signed_delta(totals.vm_text_bytes, PHASE1_VM_TEXT_BYTES),
        PHASE1_VM_TEXT_BYTES,
        totals.vm_rodata_excl_table_bytes,
        fmt_signed_delta(totals.vm_rodata_excl_table_bytes, PHASE1_VM_RODATA_EXCL_TABLE_BYTES),
        PHASE1_VM_RODATA_EXCL_TABLE_BYTES,
        totals.vm_anon_rodata_count,
        vm_total_excl_table,
        fmt_signed_delta(vm_total_excl_table, PHASE1_VM_TOTAL_EXCL_TABLE_BYTES),
        PHASE1_VM_TOTAL_EXCL_TABLE_BYTES,
        vm_excl_table_ceiling,
        totals.vm_section_count,
        totals.hook_alloc_bytes,
        totals.code_table_bytes,
        totals.runs_table_bytes,
        combined_flash,
        fmt_signed_delta(combined_flash, PHASE1_COMBINED_FLASH_BYTES),
        PHASE1_COMBINED_FLASH_BYTES,
        run_stack_bytes,
        fmt_signed_delta(run_stack_bytes, PHASE1_VM_RUN_STACK_BYTES),
        PHASE1_VM_RUN_STACK_BYTES,
        PHASE2_VM_RUN_STACK_CAP_BYTES,
        VM_RUN_COST_BUDGET_BYTES,
        unboxed_loop_stack_bytes,
        PHASE3_UNBOXED_LOOP_STACK_CAP_BYTES,
        unboxed_leaf_chain_bytes,
        run_plus_unboxed_leaf_bytes,
        PHASE3_VM_RUN_PLUS_UNBOXED_LEAF_CAP_BYTES,
    );

    assert!(
        PHASE2_VM_RUN_STACK_CAP_BYTES <= VM_RUN_COST_BUDGET_BYTES,
        "Phase 2 stack cap ({PHASE2_VM_RUN_STACK_CAP_BYTES}B) must stay within COST_FN budget ({VM_RUN_COST_BUDGET_BYTES}B)"
    );
    assert!(
        run_stack_bytes >= 128,
        "Gate C sanity failure: parsed vm::run stack frame {run_stack_bytes}B < 128B"
    );
    assert!(
        unboxed_loop_stack_bytes > 0,
        "Gate C sanity failure: parsed vm::run_unboxed_loop stack frame {unboxed_loop_stack_bytes}B == 0"
    );
    assert!(
        unboxed_leaf_chain_bytes > unboxed_loop_stack_bytes,
        "Gate C sanity failure: unboxed_leaf_chain_bytes ({unboxed_leaf_chain_bytes}B) must exceed run_unboxed_loop ({unboxed_loop_stack_bytes}B)"
    );

    if exact_toolchain || strict_toolchain {
        assert!(
            vm_total_excl_table <= vm_excl_table_ceiling,
            "Gate C hosted-nano ceiling exceeded: vm_total_excl_table={vm_total_excl_table}B > {vm_excl_table_ceiling}B \
             (Phase 1 {PHASE1_VM_TOTAL_EXCL_TABLE_BYTES}B + {PHASE3_VM_EXCL_TABLE_SLACK_BYTES}B slack, delta {}B)",
            fmt_signed_delta(vm_total_excl_table, PHASE1_VM_TOTAL_EXCL_TABLE_BYTES)
        );
        assert!(
            combined_flash <= PHASE1_COMBINED_FLASH_BYTES,
            "Gate C Pareto Flash rule violated: combined_flash={combined_flash}B > Phase 1 {PHASE1_COMBINED_FLASH_BYTES}B \
             (net delta {}B; vm_total_excl_table={vm_total_excl_table}B + CODE={}B + RUNS={}B)",
            fmt_signed_delta(combined_flash, PHASE1_COMBINED_FLASH_BYTES),
            totals.code_table_bytes,
            totals.runs_table_bytes
        );
        assert!(
            run_stack_bytes <= PHASE2_VM_RUN_STACK_CAP_BYTES,
            "Gate C stack-frame cap exceeded: vm::run={run_stack_bytes}B > Phase 2 cap {PHASE2_VM_RUN_STACK_CAP_BYTES}B \
             (Phase 1 {PHASE1_VM_RUN_STACK_BYTES}B, COST_FN budget {VM_RUN_COST_BUDGET_BYTES}B)"
        );
        assert!(
            unboxed_loop_stack_bytes <= PHASE3_UNBOXED_LOOP_STACK_CAP_BYTES,
            "Gate C leaf stack-frame cap exceeded: run_unboxed_loop={unboxed_loop_stack_bytes}B > BUILTIN_FRAME {PHASE3_UNBOXED_LOOP_STACK_CAP_BYTES}B"
        );
        assert!(
            run_plus_unboxed_leaf_bytes <= PHASE3_VM_RUN_PLUS_UNBOXED_LEAF_CAP_BYTES,
            "Gate C unboxed leaf call-chain cap exceeded: vm::run ({run_stack_bytes}B) + unboxed_leaf_chain ({unboxed_leaf_chain_bytes}B) = \
             {run_plus_unboxed_leaf_bytes}B > COST_OTHER*64 {PHASE3_VM_RUN_PLUS_UNBOXED_LEAF_CAP_BYTES}B"
        );
    } else {
        let toolchain_drift_slack = (PHASE1_VM_TOTAL_EXCL_TABLE_BYTES / 10).max(2_048);
        let drift_ceiling =
            PHASE1_VM_TOTAL_EXCL_TABLE_BYTES + PHASE3_VM_EXCL_TABLE_SLACK_BYTES + toolchain_drift_slack;
        let drift_combined_ceiling = PHASE1_COMBINED_FLASH_BYTES + toolchain_drift_slack;
        let drift_unboxed_cap = PHASE3_UNBOXED_LOOP_STACK_CAP_BYTES + 64;
        let drift_leaf_chain_cap = PHASE3_VM_RUN_PLUS_UNBOXED_LEAF_CAP_BYTES + 128;
        eprintln!(
            "WARNING Gate C toolchain drift: running rustc {rustc_release} ({rustc_commit}) vs \
             pinned baseline {BASELINE_RUSTC_RELEASE} ({BASELINE_RUSTC_COMMIT_HASH}); enforcing \
             drift ceilings vm_total<={drift_ceiling}B, combined_flash<={drift_combined_ceiling}B, \
             vm::run stack<={VM_RUN_COST_BUDGET_BYTES}B, run_unboxed_loop stack<={drift_unboxed_cap}B, \
             vm::run+leaf<={drift_leaf_chain_cap}B (set VM_BOX_STRICT_TOOLCHAIN=1 for strict check)"
        );
        assert!(
            vm_total_excl_table <= drift_ceiling,
            "Gate C drift regression: vm_total_excl_table={vm_total_excl_table}B > drift ceiling {drift_ceiling}B"
        );
        assert!(
            combined_flash <= drift_combined_ceiling,
            "Gate C drift regression: combined_flash={combined_flash}B > drift ceiling {drift_combined_ceiling}B"
        );
        assert!(
            run_stack_bytes <= VM_RUN_COST_BUDGET_BYTES,
            "Gate C drift stack regression: vm::run={run_stack_bytes}B > COST_FN budget {VM_RUN_COST_BUDGET_BYTES}B"
        );
        assert!(
            unboxed_loop_stack_bytes <= drift_unboxed_cap,
            "Gate C drift stack regression: run_unboxed_loop={unboxed_loop_stack_bytes}B > {drift_unboxed_cap}B"
        );
        assert!(
            run_plus_unboxed_leaf_bytes <= drift_leaf_chain_cap,
            "Gate C drift leaf-chain regression: vm::run+unboxed_leaf_chain={run_plus_unboxed_leaf_bytes}B > {drift_leaf_chain_cap}B"
        );
    }
}

// ============================================================================
// Gate D: Deterministic VM Throughput & Allocation Scorecard
// ============================================================================

struct BenchWorkload {
    name: &'static str,
    setup: &'static str,
    call: &'static str,
    expected: &'static str,
    /// Exact `eval::tick` count (`env.last_steps()`: calls + backward jumps). Phase 2 superinstructions
    /// MUST preserve `eval_ticks` 1:1 for fuel/preemption parity while reducing `median_us` (and/or heap).
    baseline_eval_ticks: u32,
    /// Frozen Phase 1 64-bit `mem::Metered` peak heap delta ceiling (bytes).
    baseline_peak_heap_64: usize,
}

const BENCH_WORKLOADS: &[BenchWorkload] = &[
    BenchWorkload {
        name: "1_fixnum_recur",
        setup: "(defn bench-fixnum [n] \
                  (loop [i 0 acc 0] \
                    (if (< i n) \
                      (recur (inc i) (+ acc (rem (* i 3) 17))) \
                      acc)))",
        call: "(bench-fixnum 1500)",
        expected: "11986",
        baseline_eval_ticks: 1_504,
        baseline_peak_heap_64: 384,
    },
    BenchWorkload {
        name: "2_branch_case",
        setup: "(defn bench-branch [n] \
                  (loop [i 0 acc 0] \
                    (if (< i n) \
                      (let [r (rem i 6) \
                            d (case r \
                                0 (+ acc 3) \
                                1 (- acc 1) \
                                (2 3) (+ acc r) \
                                4 (if (and (pos? i) (or (zero? (rem i 4)) (> i 100))) (+ acc 2) acc) \
                                (cond (> acc 50) (dec acc) :else (+ acc 5)))] \
                        (recur (inc i) d)) \
                      acc)))",
        call: "(bench-branch 600)",
        expected: "808",
        baseline_eval_ticks: 604,
        baseline_peak_heap_64: 416,
    },
    BenchWorkload {
        name: "3_inplace_vec_conj_assoc",
        setup: "(defn bench-vec [n] \
                  (let [v (loop [i 0 acc []] \
                            (if (< i n) \
                              (recur (inc i) (conj acc i)) \
                              acc))] \
                    (loop [j 0 acc v] \
                      (if (< j n) \
                        (recur (inc j) (assoc acc j (+ (nth acc j) 1))) \
                        (reduce + 0 acc)))))",
        call: "(bench-vec 256)",
        expected: "32896",
        baseline_eval_ticks: 1_541,
        baseline_peak_heap_64: 9_368,
    },
    BenchWorkload {
        name: "4_closure_hof_map_reduce",
        setup: "(defn bench-hof [k n] \
                  (let [scale (fn [x] (+ (* x k) 1)) \
                        keep? (fn [x] (zero? (rem x 3))) \
                        comb  (fn [a b] (+ a b))] \
                    (reduce comb 0 (filter keep? (map scale (range n))))))",
        call: "(bench-hof 5 250)",
        expected: "51543",
        baseline_eval_ticks: 1_787,
        baseline_peak_heap_64: 5_520,
    },
    BenchWorkload {
        name: "5_persistent_map_update",
        setup: "(defn bench-map [n] \
                  (loop [i 0 m {:a 0 :b 0 :c 0 :d 0 :e 0 :f 0 :g 0 :h 0}] \
                    (if (< i n) \
                      (let [k (case (rem i 8) 0 :a 1 :b 2 :c 3 :d 4 :e 5 :f 6 :g :h) \
                            v (get m k 0)] \
                        (recur (inc i) (assoc m k (+ v i)))) \
                      (+ (get m :a) (get m :b) (get m :c) (get m :d) \
                         (get m :e) (get m :f) (get m :g) (get m :h)))))",
        call: "(bench-map 320)",
        expected: "51040",
        baseline_eval_ticks: 3_240,
        baseline_peak_heap_64: 1_248,
    },
];

#[test]
fn gate_d_deterministic_vm_scorecard() {
    let _g = box_lock();
    MODE.store(ALL, Relaxed);

    const WARMUP_RUNS: usize = 2;
    const MEASURED_RUNS: usize = 7;

    struct Row {
        name: &'static str,
        compiled_fns: usize,
        steps: u32,
        peak_delta: usize,
        baseline_peak_64: usize,
        net_delta: isize,
        median_us: u64,
    }

    let mut rows = Vec::with_capacity(BENCH_WORKLOADS.len());

    for w in BENCH_WORKLOADS {
        let row = mem::scoped(|| {
            mem::rearm();
            let env = Env::with_prelude();
            let setup_form = read(w.setup).unwrap();
            eval(&setup_form, &env).unwrap();
            let call_form = read(w.call).unwrap();

            // 2 warm-up runs.
            for _ in 0..WARMUP_RUNS {
                mem::rearm();
                let val = eval(&call_form, &env).unwrap();
                mem::uncounted(|| {
                    assert_eq!(print(&val), w.expected, "Gate D warm-up mismatch on {}", w.name);
                });
                drop(val);
            }

            let compiled_fns = vm::census(&env)[0];
            assert!(
                compiled_fns > 0,
                "Gate D workload {} must execute compiled VM functions (census[0] == 0)",
                w.name
            );

            // 7 measured runs with exact determinism checks.
            let mut steps_set = BTreeSet::new();
            let mut peak_set = BTreeSet::new();
            let mut net_set = BTreeSet::new();
            let mut times_us = Vec::with_capacity(MEASURED_RUNS);
            vm::reset_unboxed_stats();

            for _ in 0..MEASURED_RUNS {
                mem::rearm();
                let before = mem::in_use();
                mem::reset_peak();
                let t0 = Instant::now();
                let val = eval(&call_form, &env).unwrap();
                let elapsed_us = t0.elapsed().as_micros() as u64;
                let peak_delta = mem::peak().saturating_sub(before);
                let steps = env.last_steps();
                mem::uncounted(|| {
                    assert_eq!(print(&val), w.expected, "Gate D measured mismatch on {}", w.name);
                });
                drop(val);
                let net_delta = mem::in_use() as isize - before as isize;

                steps_set.insert(steps);
                peak_set.insert(peak_delta);
                net_set.insert(net_delta);
                times_us.push(elapsed_us);
            }

            if w.name == "1_fixnum_recur" {
                let (entries, deopts, exits) = vm::unboxed_stats();
                assert!(
                    entries > 0 && deopts == 0 && exits > 0,
                    "Gate D 1_fixnum_recur must execute unboxed loop cleanly (entries>0, deopts==0, exits>0), got ({entries}, {deopts}, {exits})"
                );
            }

            assert_eq!(
                steps_set.len(),
                1,
                "Gate D {}: non-deterministic env.last_steps() across {MEASURED_RUNS} runs: {:?}",
                w.name,
                steps_set
            );
            assert_eq!(
                peak_set.len(),
                1,
                "Gate D {}: non-deterministic peak heap delta across {MEASURED_RUNS} runs: {:?}",
                w.name,
                peak_set
            );
            assert_eq!(
                net_set.len(),
                1,
                "Gate D {}: non-deterministic net heap delta across {MEASURED_RUNS} runs: {:?}",
                w.name,
                net_set
            );

            let steps = *steps_set.iter().next().unwrap();
            let peak_delta = *peak_set.iter().next().unwrap();
            let net_delta = *net_set.iter().next().unwrap();

            assert_eq!(
                steps, w.baseline_eval_ticks,
                "Gate D {}: eval::tick count changed ({steps} != frozen baseline {}) — breaks fuel/preemption parity",
                w.name, w.baseline_eval_ticks
            );
            assert_eq!(
                net_delta, 0,
                "Gate D {}: warm run retained net heap bytes ({net_delta} != 0)",
                w.name
            );
            if core::mem::size_of::<usize>() == 8 {
                let strict_heap = cfg!(target_os = "windows")
                    || std::env::var("VM_BOX_STRICT_TOOLCHAIN").ok().as_deref() == Some("1");
                let ceiling = if strict_heap {
                    w.baseline_peak_heap_64
                } else {
                    w.baseline_peak_heap_64 + 128
                };
                assert!(
                    peak_delta <= ceiling,
                    "Gate D {}: peak heap delta {peak_delta}B exceeded frozen baseline ceiling {ceiling}B (base={}B)",
                    w.name,
                    w.baseline_peak_heap_64
                );
            }

            times_us.sort_unstable();
            let median_us = times_us[MEASURED_RUNS / 2];

            let row = Row {
                name: w.name,
                compiled_fns,
                steps,
                peak_delta,
                baseline_peak_64: w.baseline_peak_heap_64,
                net_delta,
                median_us,
            };

            drop(call_form);
            drop(setup_form);
            drop(env);
            row
        });

        rows.push(row);
    }

    assert_eq!(mem::overshoots(), 0, "Gate D must have 0 heap-budget overshoots");

    println!("\n=== PLI-349 Phase 1 Gate D: Deterministic VM Scorecard (MODE=ALL, 2 warmup + 7 measured) ===");
    println!("Note: eval_ticks counts eval::tick charges (calls + backward jumps, invariant across Phase 2).");
    println!(
        "{:<26} {:>7} {:>10} {:>12} {:>12} {:>10} {:>22}",
        "workload",
        "vm_fns",
        "eval_ticks",
        "peak_heap_B",
        "base_peak_B",
        "net_heap_B",
        "median_us (advisory)"
    );
    println!("{}", "-".repeat(105));
    for r in &rows {
        println!(
            "{:<26} {:>7} {:>10} {:>12} {:>12} {:>10} {:>22}",
            r.name,
            r.compiled_fns,
            r.steps,
            r.peak_delta,
            r.baseline_peak_64,
            r.net_delta,
            r.median_us
        );
    }
    println!();

    // ------------------------------------------------------------------------
    // Phase 3 Addendum: Interleaved A/B Comparison (`UNBOXED=false` vs `UNBOXED=true`)
    // ------------------------------------------------------------------------
    struct AbCase {
        name: &'static str,
        setup: &'static str,
        call: &'static str,
        iters: u64,
        require_speedup: bool,
    }

    let ab_cases = [
        AbCase {
            name: "bench-fixnum 50000",
            setup: "(defn bench-fixnum [n] \
                      (loop [i 0 acc 0] \
                        (if (< i n) \
                          (recur (inc i) (+ acc (rem (* i 3) 17))) \
                          acc)))",
            call: "(bench-fixnum 50000)",
            iters: 50_000,
            require_speedup: true,
        },
        AbCase {
            name: "bench-float-loop 25000",
            setup: "(defn bench-float-loop [n] \
                      (loop [i 0.0 acc 0.0] \
                        (if (< i n) \
                          (recur (+ i 1.0) (+ acc i)) \
                          acc)))",
            call: "(bench-float-loop 25000)",
            iters: 25_000,
            require_speedup: false,
        },
        AbCase {
            name: "bench-bigint-tail 5000",
            setup: "(defn bench-bigint-tail [n] \
                      (loop [i 0 acc 9223372036854775782] \
                        (if (< i n) \
                          (recur (inc i) (+ acc 1)) \
                          acc)))",
            call: "(bench-bigint-tail 5000)",
            iters: 5_000,
            require_speedup: false,
        },
    ];

    const AB_PAIRS: usize = 15;
    const AB_RETRIES: usize = 8;

    println!("=== PLI-349 Phase 3 Gate D Addendum: Interleaved A/B (UNBOXED=false vs UNBOXED=true, {AB_PAIRS} pairs, lower-quartile time) ===");
    println!(
        "{:<24} {:>12} {:>12} {:>12} {:>12} {:>10}",
        "workload", "boxed_us", "boxed_ns/it", "unboxed_us", "unbox_ns/it", "speedup"
    );
    println!("{}", "-".repeat(86));

    for case in &ab_cases {
        MODE.store(ALL, Relaxed);
        UNBOXED.store(true, Relaxed);
        let env = Env::with_prelude();
        let setup_form = read(case.setup).unwrap();
        eval(&setup_form, &env).unwrap();
        let call_form = read(case.call).unwrap();

        // Warm-up both paths and verify exact value + step parity.
        UNBOXED.store(false, Relaxed);
        let v_boxed = eval(&call_form, &env).unwrap();
        let steps_boxed = env.last_steps();
        UNBOXED.store(true, Relaxed);
        vm::reset_unboxed_stats();
        let v_unboxed = eval(&call_form, &env).unwrap();
        let steps_unboxed = env.last_steps();
        let ab_stats = vm::unboxed_stats();
        assert_eq!(print(&v_boxed), print(&v_unboxed), "Gate D A/B {}: value mismatch", case.name);
        assert_eq!(steps_boxed, steps_unboxed, "Gate D A/B {}: step count mismatch", case.name);
        if case.require_speedup {
            assert!(
                ab_stats.0 > 0 && ab_stats.1 == 0 && ab_stats.2 > 0,
                "Gate D A/B {}: expected unboxed hit (entries>0, deopts==0, exits>0), got {ab_stats:?}",
                case.name
            );
        }

        let measure_ab = || -> (u64, u64) {
            let mut boxed_ns = Vec::with_capacity(AB_PAIRS);
            let mut unboxed_ns = Vec::with_capacity(AB_PAIRS);
            for p in 0..AB_PAIRS {
                if p % 2 == 0 {
                    UNBOXED.store(false, Relaxed);
                    let t0 = Instant::now();
                    let v = eval(&call_form, &env).unwrap();
                    boxed_ns.push(t0.elapsed().as_nanos() as u64);
                    drop(v);

                    UNBOXED.store(true, Relaxed);
                    let t1 = Instant::now();
                    let v = eval(&call_form, &env).unwrap();
                    unboxed_ns.push(t1.elapsed().as_nanos() as u64);
                    drop(v);
                } else {
                    UNBOXED.store(true, Relaxed);
                    let t1 = Instant::now();
                    let v = eval(&call_form, &env).unwrap();
                    unboxed_ns.push(t1.elapsed().as_nanos() as u64);
                    drop(v);

                    UNBOXED.store(false, Relaxed);
                    let t0 = Instant::now();
                    let v = eval(&call_form, &env).unwrap();
                    boxed_ns.push(t0.elapsed().as_nanos() as u64);
                    drop(v);
                }
            }
            boxed_ns.sort_unstable();
            unboxed_ns.sort_unstable();
            (boxed_ns[AB_PAIRS / 4], unboxed_ns[AB_PAIRS / 4])
        };

        let mut med_boxed_ns = 0u64;
        let mut med_unboxed_ns = 0u64;
        let mut passed = false;

        for attempt in 0..AB_RETRIES {
            // A noisy neighbour can slow a whole attempt (seen: 1.6x on a shared host, 2.0x a minute later):
            // wait between attempts so the next one samples a different machine state.
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            let (b_ns, u_ns) = measure_ab();
            med_boxed_ns = b_ns;
            med_unboxed_ns = u_ns;
            if cfg!(debug_assertions) {
                passed = true;
                break;
            }
            if case.require_speedup {
                if (b_ns as f64) / (u_ns.max(1) as f64) >= 2.0 {
                    passed = true;
                    break;
                }
            } else {
                // Non-regression: unboxed <= boxed * 1.15 + 100 us (100_000 ns).
                let limit_ns = b_ns + (b_ns * 15) / 100 + 100_000;
                if u_ns <= limit_ns {
                    passed = true;
                    break;
                }
            }
        }

        let boxed_us = med_boxed_ns as f64 / 1_000.0;
        let unboxed_us = med_unboxed_ns as f64 / 1_000.0;
        let boxed_ns_per_it = med_boxed_ns as f64 / case.iters as f64;
        let unboxed_ns_per_it = med_unboxed_ns as f64 / case.iters as f64;
        let speedup = (med_boxed_ns as f64) / (med_unboxed_ns.max(1) as f64);

        println!(
            "{:<24} {:>12.1} {:>12.1} {:>12.1} {:>12.1} {:>9.2}x",
            case.name, boxed_us, boxed_ns_per_it, unboxed_us, unboxed_ns_per_it, speedup
        );

        #[cfg(not(debug_assertions))]
        if case.require_speedup {
            assert!(
                passed,
                "Gate D A/B {}: release speedup {speedup:.2}x < 2.0x after {AB_RETRIES} attempts (boxed={boxed_us:.1}us, unboxed={unboxed_us:.1}us)",
                case.name
            );
        } else {
            assert!(
                passed,
                "Gate D A/B {}: release non-regression failed after {AB_RETRIES} attempts (boxed={boxed_us:.1}us, unboxed={unboxed_us:.1}us, cap <= 15% + 100us)",
                case.name
            );
        }
        #[cfg(debug_assertions)]
        let _ = passed;
    }
    UNBOXED.store(true, Relaxed);
    println!();
}
