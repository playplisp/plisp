//! The std host meter (CONTRACTS §18.3, S-106): calc-core's live heap meets the same 256 KB budget
//! here as on the device, so T-X1 (`(def aN (pow 2 16000))` over and over) ends in
//! `!! out of memory` and the next form still runs. calc-host prints `MEM overshoots=<n>` on
//! stderr at exit when a grant went past the budget (a std meter never returns null); the tests
//! assert that line is absent.
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_calc-host");
const DEFS: usize = 199;

fn run(flag: &str, forms: &[String]) -> (Vec<String>, String) {
    let mut cmd = Command::new(BIN);
    for f in forms {
        cmd.arg(flag).arg(f);
    }
    let o = cmd.output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    (
        out.lines().map(str::to_string).collect(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn defs() -> Vec<String> {
    (1..=DEFS).map(|n| format!("(def a{n} (pow 2 16000))")).collect()
}

#[test]
fn eval_ooms_before_200_defs_and_recovers() {
    let mut forms = defs();
    forms.push("(+ 1 1)".to_string());
    let (lines, err) = run("--eval", &forms);
    assert_eq!(lines.len(), forms.len(), "one line per form");
    let first = lines
        .iter()
        .position(|l| l == "!! out of memory")
        .expect("no `!! out of memory` before N = 200");
    eprintln!("eval: first OOM at N = {}", first + 1);
    assert!(first + 1 < 200);
    assert_eq!(lines.last().unwrap(), "2", "(+ 1 1) runs after the OOM");
    assert!(!err.contains("MEM overshoots"), "overshoots: {err}");
}

#[test]
fn repl_ooms_before_200_defs_and_recovers() {
    use std::io::Write;
    use std::process::Stdio;
    let mut forms = defs();
    forms.push("(+ 1 1)".to_string());
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input: String = forms.iter().map(|f| format!("{f}\n")).collect();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let o = child.wait_with_output().unwrap();
    let lines: Vec<String> = String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(lines.len(), forms.len(), "one line per form");
    let first = lines
        .iter()
        .position(|l| l == "!! out of memory")
        .expect("no `!! out of memory` before N = 200");
    eprintln!("repl: first OOM at N = {}", first + 1);
    assert!(first + 1 < 200);
    assert_eq!(lines.last().unwrap(), "2", "(+ 1 1) runs after the OOM");
    assert!(!err.contains("MEM overshoots"), "overshoots: {err}");
}

#[test]
fn type_ooms_before_200_defs_and_recovers() {
    let mut forms = defs();
    forms.push("(+ 1 1)".to_string());
    let (lines, err) = run("--type", &forms);
    assert_eq!(lines.len(), forms.len(), "one line per form");
    let first = lines
        .iter()
        .position(|l| l.contains("out of memory"))
        .expect("no out of memory before N = 200");
    eprintln!("type: first OOM at N = {} ({})", first + 1, lines[first]);
    assert!(first + 1 < 200);
    assert_eq!(lines.last().unwrap(), "=> 2", "(+ 1 1) runs after the OOM");
    assert!(!err.contains("MEM overshoots"), "overshoots: {err}");
}
