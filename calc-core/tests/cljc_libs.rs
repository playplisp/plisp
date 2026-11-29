//! Real `.cljc` libraries, loaded as written (coverage doc §6; the maintainer's yes 2026-11-26 10:26 UTC).
//! The files under `tests/cljc/` are third-party code kept as test fixtures only, with their
//! license (`tests/cljc/README.md`). Each file is read and evaluated form by form; then a few
//! calls are checked against the results Clojure gives.
use calc_core::{Env, Form, eval, print, read};

fn load(env: &Env, file: &str) -> Vec<String> {
    let path = format!("{}/../tests/cljc/{file}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("fixture");
    let forms = match read(&format!("(do {text}\n)")).expect("the file reads") {
        Form::List(v) => v.into_vec().into_iter().skip(1).collect::<Vec<_>>(),
        _ => unreachable!(),
    };
    let mut errors = Vec::new();
    for f in &forms {
        if let Err(e) = eval(f, env) {
            let head = format!("{f:?}");
            errors.push(format!("{}: {e:?}", &head[..head.len().min(120)]));
        }
    }
    errors
}

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e:?}"),
    }
}

fn big_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn medley_loads_and_works() {
    big_stack(|| {
        let env = Env::new();
        let errors = load(&env, "medley_core.cljc");
        assert!(errors.is_empty(), "medley: {} forms failed:\n{}", errors.len(), errors.join("\n"));
        check(&env, "medley_checks.tsv");
    });
}

/// Runs each line of a checks file (`form<TAB>expected`) and compares the printed result.
/// `!!` expects an error; `*` takes any value; `GAP` is a host-only function (CADR-0170), not checked.
fn check(env: &Env, file: &str) {
    let path = format!("{}/../tests/cljc/{file}", env!("CARGO_MANIFEST_DIR"));
    let mut bad = Vec::new();
    for line in std::fs::read_to_string(&path).expect("checks").lines() {
        let Some((form, want)) = line.split_once('\t') else { continue };
        let got = run(env, form);
        let ok = match want {
            "!!" => got.starts_with("!!"),
            "GAP" => true,
            "*" => !got.starts_with("!!"),
            _ => got == want,
        };
        if !ok {
            bad.push(format!("{form}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(bad.is_empty(), "{file}: {} checks differ:\n{}", bad.len(), bad.join("\n"));
}
