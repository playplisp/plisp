//! CLC1-T4: the Calculator's Clojure (`apps/calc`) reads and loads as it is written: character
//! literals, hex integers, `:refer-clojure`, `declare`. `plisp.reader/tokens` is Rust's (CLC1-T5).
use calc_core::{Env, Form, eval, print, read};

/// The forms of a whole file: read as one vector.
fn read_all(text: &str) -> Result<Vec<Form>, calc_core::Error> {
    match read(&format!("[{text}
]"))? {
        Form::Vector(v) => Ok(v.to_vec()),
        other => panic!("{other:?}"),
    }
}

/// The app host drops a `def`'s docstring (`clojure_app.rs`, `rewrite`); so does this.
fn no_doc(f: Form) -> Form {
    match &f {
        Form::List(v) if v.len() == 4 && matches!((&v[0], &v[2]), (Form::Symbol(s), Form::Str(_)) if &**s == "def") => {
            Form::List(vec![v[0].clone(), v[1].clone(), v[3].clone()].into())
        }
        _ => f,
    }
}

fn load(env: &Env, text: &str) -> Result<String, String> {
    let mut last = String::new();
    for f in read_all(text).map_err(|e| e.to_string())? {
        last = print(&eval(&no_doc(f.clone()), env).map_err(|e| format!("{e}: {f:?}").chars().take(300).collect::<String>())?);
    }
    Ok(last)
}

#[test]
fn the_calculators_source_loads() {
    let env = Env::new();
    for (name, text) in [
        ("keys", include_str!("../../apps/calc/src/plisp/calc/keys.clj")),
        ("editor", include_str!("../../apps/calc/src/plisp/calc/editor.clj")),
        ("result", include_str!("../../apps/calc/src/plisp/calc/result.clj")),
        ("session", include_str!("../../apps/calc/src/plisp/calc/session.clj")),
        ("clock", include_str!("../../apps/calc/src/plisp/calc/clock.clj")),
        ("save", include_str!("../../apps/calc/src/plisp/calc/save.clj")),
    ] {
        load(&env, text).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    for (src, want) in [
        ("(plisp.calc.editor/digit? \\7)", "true"),
        ("(plisp.calc.editor/num-char? \\E)", "true"),
        ("(plisp.calc.editor/char-at \"(+ 1\" 0)", "\\("),
        ("(plisp.calc.session/utf8-count \"a\u{e9}\u{2248}\")", "6"),
    ] {
        assert_eq!(load(&env, src).as_deref(), Ok(want), "{src}");
    }
    // app.clj needs `plisp.app`: it reads
    assert!(read_all(include_str!("../../apps/calc/src/plisp/calc/app.clj")).is_ok());
}
