//! The REPL (docs/design/plisp-command.md §4).
use crate::names;
use crate::run::{End, INTERRUPT, Session};
use crate::source::complete;
use calc_core::value::Value;
use rustyline::completion::Completer;
use rustyline::error::ReadlineError;
use rustyline::history::FileHistory;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{Context, Editor, Helper, Highlighter, Hinter};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

#[derive(Helper, Highlighter, Hinter)]
struct Plisp {
    names: Vec<String>,
}

impl Validator for Plisp {
    fn validate(&self, ctx: &mut ValidationContext) -> rustyline::Result<ValidationResult> {
        Ok(if complete(ctx.input()) {
            ValidationResult::Valid(None)
        } else {
            ValidationResult::Incomplete
        })
    }
}

impl Completer for Plisp {
    type Candidate = String;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        let start = line[..pos]
            .rfind(|c: char| c.is_ascii_whitespace() || "()[]{}'@\"".contains(c))
            .map_or(0, |i| i + 1);
        let word = &line[start..pos];
        if word.is_empty() {
            return Ok((start, vec![]));
        }
        let found = self.names.iter().filter(|n| n.starts_with(word));
        Ok((start, found.cloned().collect()))
    }
}

fn history_file() -> Option<PathBuf> {
    let var = |n: &str| {
        std::env::var_os(n)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        var("APPDATA")?
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))?
    }
    .join("plisp");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("history"))
}

const HELP: &str = "\
Type a form and press Enter. A form that is not finished goes on to the next line.
Tab completes a name. Ctrl-C stops a running form.
*1 *2 *3 are the last values. :quit, exit or Ctrl-D leaves.";

/// Returns the exit code.
pub fn repl(s: &Session, quiet: bool) -> i32 {
    if !quiet {
        crate::errln!(
            "p'lisp {}  (:help for help, Ctrl-D to leave)",
            env!("CARGO_PKG_VERSION")
        );
    }
    let mut ed: Editor<Plisp, FileHistory> = match Editor::new() {
        Ok(e) => e,
        Err(e) => {
            crate::errln!("plisp: can't start the REPL: {e}");
            return 1;
        }
    };
    ed.set_helper(Some(Plisp {
        names: names::supported(),
    }));
    let file = history_file();
    if let Some(f) = &file {
        let _ = ed.load_history(f);
    }
    let roots = [PathBuf::from(".")];
    let code = loop {
        let prompt = format!("{}=> ", s.env.current_ns().name);
        let line = match ed.readline(&prompt) {
            Ok(l) => l,
            Err(ReadlineError::Interrupted) => {
                crate::errln!("(Ctrl-D or :quit leaves)");
                continue;
            }
            Err(ReadlineError::Eof) => break 0,
            Err(e) => {
                crate::errln!("plisp: {e}");
                break 1;
            }
        };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let _ = ed.add_history_entry(line.as_str());
        match t {
            ":quit" | ":exit" | "exit" | "quit" | "exit()" | "quit()" => break 0,
            ":help" | "help" | "(help)" => {
                println!("{HELP}");
                continue;
            }
            _ => {}
        }
        INTERRUPT.store(false, Ordering::Relaxed);
        match s.run(&line, "REPL", &roots) {
            Ok(End::Exit(n)) => break n,
            Ok(End::Value(Some(v))) => {
                println!("{}", calc_core::print(&v));
                remember(s, v);
            }
            Ok(End::Value(None)) => {}
            Err(f) => crate::errln!("{}", f.text),
        }
    };
    if let Some(f) = &file {
        let _ = ed.save_history(f);
    }
    code
}

fn remember(s: &Session, v: Value) {
    for (to, from) in [("*3", "*2"), ("*2", "*1")] {
        let old = s.env.var(from).and_then(|x| x.root.borrow().clone());
        if let Some(x) = old {
            s.env.intern(to, x);
        }
    }
    s.env.intern("*1", v);
}
