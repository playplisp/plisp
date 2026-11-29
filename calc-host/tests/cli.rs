use std::io::Write;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_calc-host");

fn run(args: &[&str]) -> (String, String, i32) {
    let o = Command::new(BIN).args(args).output().unwrap();
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap(),
    )
}

#[test]
fn eval_ok() {
    let (out, _, code) = run(&["--eval", "(+ 1 1)"]);
    assert_eq!(out, "2\n");
    assert_eq!(code, 0);
}

#[test]
fn eval_error() {
    let (out, _, code) = run(&["--eval", "(+ 1 1"]);
    assert!(out.starts_with("!! read error:"), "{out}");
    assert_eq!(code, 1);
}

#[test]
fn type_ok() {
    let (out, _, code) = run(&["--type", "(+ 1 1)"]);
    assert_eq!(out, "=> 2\n");
    assert_eq!(code, 0);
}

#[test]
fn type_error() {
    let (out, _, code) = run(&["--type", "(foo)"]);
    assert!(out.starts_with("!! eval error:"), "{out}");
    assert_eq!(code, 1);
}

#[test]
fn type_closes_open_forms_and_prints_hints() {
    let (out, _, code) = run(&["--type", "(+ 1 1"]);
    assert_eq!((out.as_str(), code), ("=> 2\n", 0));
    let (out, _, code) = run(&["--type", ")"]);
    assert_eq!((out.as_str(), code), ("?? extra )\n", 1));
    let (out, _, code) = run(&["--type", "1 2"]);
    assert_eq!((out.as_str(), code), ("?? start with (\n", 1));
}

#[test]
fn repl_stdin() {
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"(+ 1 1)\n\n   \n(+ 1 1\n(+ 1 1)\n")
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let out = String::from_utf8_lossy(&o.stdout);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "{out}");
    assert_eq!(lines[0], "2");
    assert!(lines[1].starts_with("!! read error:"));
    assert_eq!(lines[2], "2");
}

#[test]
fn repl_survives_non_utf8_line() {
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\xff\n(+ 1 1)\n")
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0));
    let out = String::from_utf8_lossy(&o.stdout);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert!(lines[0].starts_with("!! "));
    assert_eq!(lines[1], "2");
}

#[test]
fn type_tab_like_space() {
    let (out, _, code) = run(&["--type", "(+\t1\n1)"]);
    assert_eq!(out, "=> 2\n");
    assert_eq!(code, 0);
}

#[test]
fn bad_args_usage() {
    for args in [&["--bogus"][..], &["--eval"], &["--eval", "a", "b"], &["x"]] {
        let (out, err, code) = run(args);
        assert_eq!(code, 2, "{args:?}");
        assert!(out.is_empty());
        assert!(err.contains("usage"), "{err}");
    }
}
