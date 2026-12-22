//! Running program text on the evaluator the device runs.
use crate::args::nearest;
use crate::names;
use crate::source::{self, line_col, offset, tokens};
use calc_core::clojure_app::top_level_forms;
use calc_core::value::{Form, Gc, Value};
use calc_core::{Env, Error, expand, mem};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by Ctrl-C; the evaluator polls it.
pub static INTERRUPT: AtomicBool = AtomicBool::new(false);

pub struct Failure {
    pub text: String,
    /// Ctrl-C stopped the evaluator.
    pub interrupted: bool,
}

pub enum End {
    /// The last value.
    Value(Option<Value>),
    /// `(exit n)` or `(System/exit n)` at the top level.
    Exit(i32),
}

pub struct Session {
    pub env: Env,
    loaded: RefCell<HashSet<PathBuf>>,
    /// The files being loaded now, the entry file first.
    loading: RefCell<Vec<PathBuf>>,
    /// `*file*` and `*command-line-args*`, defined in each namespace a program enters.
    vars: Vec<(&'static str, Value)>,
}

impl Session {
    pub fn new(file: &str, args: &[String]) -> Session {
        let env = Env::with_prelude();
        env.compile_user_code();
        env.set_hooks(
            Gc::new(|| INTERRUPT.load(Ordering::Relaxed)),
            Gc::new(|| {}),
        );
        // What the program prints goes to stdout (CADR-0129), outside the device's memory count.
        env.set_out(Some(Gc::new(|t: &str| mem::uncounted(|| crate::out(t)))));
        let list = if args.is_empty() {
            "nil".to_string()
        } else {
            let items: Vec<String> = args.iter().map(|a| quote(a)).collect();
            format!("(quote ({}))", items.join(" "))
        };
        let val = |t: &str| {
            calc_core::read(t)
                .and_then(|f| calc_core::eval(&f, &env))
                .unwrap_or(Value::Nil)
        };
        let vars = vec![
            ("*command-line-args*", val(&list)),
            ("*file*", val(&quote(file))),
        ];
        let s = Session {
            env,
            loaded: RefCell::default(),
            loading: RefCell::new(std::fs::canonicalize(file).into_iter().collect()),
            vars,
        };
        s.define_vars();
        s
    }

    fn define_vars(&self) {
        for (n, v) in &self.vars {
            self.env.intern(n, v.clone());
        }
    }

    /// Run every form of `text`. `file` is the name in messages; `roots` is where `require` looks.
    pub fn run(&self, text: &str, file: &str, roots: &[PathBuf]) -> Result<End, Failure> {
        let expanded;
        let (code, exact) = if expand::mentions_macros(text) {
            expanded = expand::expand_source(text).map_err(|e| Failure {
                text: format!("Error: {e}\n  {file}"),
                interrupted: false,
            })?;
            (expanded.as_str(), expanded == text)
        } else {
            (text, true)
        };
        let mut last = None;
        for part in top_level_forms(code) {
            match self.form(part, roots) {
                Ok(End::Value(v)) => last = v.or(last),
                Ok(end) => return Ok(end),
                Err(FormError::Inner(f)) => return Err(f),
                Err(FormError::Eval(e)) => {
                    let interrupted = INTERRUPT.swap(false, Ordering::Relaxed)
                        || matches!(&e, Error::Eval(m) if m == "cancelled");
                    self.env.repl_error(&e); // `*e`, read only at the REPL
                    return Err(Failure {
                        text: report(&e, part, code, file, exact),
                        interrupted,
                    });
                }
            }
        }
        Ok(End::Value(last))
    }

    fn form(&self, part: &str, roots: &[PathBuf]) -> Result<End, FormError> {
        mem::rearm();
        if source::discarded(part) {
            return Ok(End::Value(None));
        }
        let form = calc_core::read(part)?;
        if let Some(code) = exit_code(&form)
            && ["exit", "quit"].iter().all(|n| self.env.var(n).is_none())
        {
            return Ok(End::Exit(code));
        }
        for ns in source::requires(&form) {
            if !names::native_ns(&ns)
                && let Some(p) = source::find_ns_file(roots, &ns)
            {
                self.load(&p, roots)?;
            }
        }
        let before = self.env.current_ns();
        let v = calc_core::eval(&form, &self.env)?;
        if !Gc::ptr_eq(&before, &self.env.current_ns()) {
            self.define_vars();
        }
        Ok(End::Value(Some(v)))
    }

    fn load(&self, path: &Path, roots: &[PathBuf]) -> Result<(), FormError> {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let shown = path.display().to_string();
        if self.loading.borrow().contains(&key) {
            return Err(FormError::Inner(Failure {
                text: format!(
                    "Error: {shown} is required while it is still loading (two files require each other)."
                ),
                interrupted: false,
            }));
        }
        if !self.loaded.borrow_mut().insert(key.clone()) {
            return Ok(());
        }
        let text = source::read_file(path).map_err(|e| {
            FormError::Inner(Failure {
                text: format!("Error: {e}"),
                interrupted: false,
            })
        })?;
        let ns = self.env.current_ns();
        self.loading.borrow_mut().push(key.clone());
        let r = self.run(&text, &shown, roots);
        self.loading.borrow_mut().pop();
        self.env.set_current_ns(ns);
        if r.is_err() {
            // A REPL can fix the file and require it again.
            self.loaded.borrow_mut().remove(&key);
        }
        r.map(|_| ()).map_err(FormError::Inner)
    }
}

enum FormError {
    Eval(Error),
    /// A failure in a required file: already reported there.
    Inner(Failure),
}

impl From<Error> for FormError {
    fn from(e: Error) -> Self {
        FormError::Eval(e)
    }
}

fn exit_code(f: &Form) -> Option<i32> {
    let Form::List(i) = f else { return None };
    match (i.first(), i.get(1), i.len()) {
        (Some(Form::Symbol(s)), None, 1) if matches!(&**s, "exit" | "quit") => Some(0),
        (Some(Form::Symbol(s)), Some(Form::Int(n)), 2)
            if matches!(&**s, "exit" | "System/exit") =>
        {
            Some((*n & 0xff) as i32)
        }
        _ => None,
    }
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The message for a name that does not resolve.
pub fn unresolved(name: &str) -> String {
    if names::in_clojure(name) {
        let h = names::hint(name)
            .map(|h| format!("\n  {h}"))
            .unwrap_or_default();
        return format!("{name} is not in p'lisp yet.{h}");
    }
    let all = names::supported();
    match nearest(name, all.iter().map(String::as_str)) {
        Some(n) => format!("{name} is not defined. Did you mean {n}?"),
        None => match nearest(name, names::clojure()) {
            Some(n) => {
                format!("{name} is not defined. Did you mean {n}? It is not in p'lisp yet.")
            }
            None => format!("{name} is not defined."),
        },
    }
}

fn report(e: &Error, part: &str, code: &str, file: &str, exact: bool) -> String {
    let mut at = offset(code, part);
    let message = match e {
        Error::Eval(m) if m == "cancelled" => "stopped.".to_string(),
        Error::Eval(m) => match m.strip_prefix("Unable to resolve symbol: ") {
            Some(name) => {
                if let Some(t) = tokens(part).iter().find(|t| t.text == name) {
                    at += t.at;
                } else if let Some(t) = tokens(code).iter().find(|t| t.text == name) {
                    at = t.at;
                }
                unresolved(name)
            }
            None => m.clone(),
        },
        Error::Read(m) if m.starts_with("EOF") => {
            format!("the form that starts here is never closed ({m}).")
        }
        Error::Read(m) => m.clone(),
        Error::OutOfMemory => "out of memory.".into(),
        Error::StackOverflow => "the program went too deep (stack overflow).".into(),
    };
    if !exact {
        return format!("Error: {message}\n  {file}");
    }
    let (line, col) = line_col(code, at);
    let src = code.lines().nth(line - 1).unwrap_or("").replace('\t', " ");
    // A very long line: show the part round the column.
    let from = if col > 100 { col - 60 } else { 1 };
    let src: String = src.chars().skip(from - 1).take(120).collect();
    let pad = " ".repeat(line.to_string().len());
    let caret = " ".repeat(col - from);
    let (first, rest) = message.split_once('\n').unwrap_or((message.as_str(), ""));
    let mut out =
        format!("Error: {first}\n  {file}:{line}:{col}\n   {line} | {src}\n   {pad} | {caret}^");
    if !rest.is_empty() {
        out.push_str(&format!("\n{rest}"));
    }
    out
}
