//! The `plisp` command: docs/design/plisp-command.md, CADR-0079, CADR-0121.
/// `eprintln!` that does not panic when stderr is closed.
macro_rules! errln {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}
pub(crate) use errln;

mod args;
mod board_cmd;
mod boards;
mod bud_cmd;
mod build_cmd;
mod check;
mod device;
mod mcp;
mod names;
mod nrepl_cmd;
mod repl;
mod run;
mod sim;
mod source;
mod startup;
mod upgrade;

use args::{Cmd, Flags};
use calc_core::mem::{self, Metered};
use run::{End, Session};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

const STACK: usize = 256 << 20;

/// Counts only blocks allocated inside a `mem::Scope`, which `--device-limits` opens. Without it
/// the evaluator has no memory limit (CADR-0121). The simulator opens its own scopes: it is the
/// device.
#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// A REPL is at work: Ctrl-C stops the form. Otherwise it ends the program.
pub(crate) static IN_REPL: AtomicBool = AtomicBool::new(false);

/// What the evaluator thread asks the main thread to do next (a window needs the main thread).
enum Next {
    Exit(i32),
    Sim(PathBuf),
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let (flags, cmd) = match args::parse(&argv) {
        Ok(x) => x,
        Err(e) => {
            crate::errln!("plisp: {e}\nRun plisp --help for the options.");
            return ExitCode::from(2);
        }
    };
    // The message for a panic is below, with no backtrace.
    std::panic::set_hook(Box::new(|_| {}));
    // For benchmarks (docs/perf/stacks/METHOD.md): `PLISP_VM=all` runs every function on the VM, as
    // baked app code runs; `off` keeps all code on the tree evaluator. Unset: the default (CADR-0097, CADR-0334).
    let vm = match std::env::var("PLISP_VM").as_deref() {
        Ok("all") => Some(calc_core::vm::ALL),
        Ok("off") => Some(calc_core::vm::OFF),
        _ => None,
    };
    if let Some(m) = vm {
        calc_core::vm::MODE.store(m, Ordering::Relaxed);
    }
    // Fast-mode prototype (docs/design/fast-mode.md §4): `PLISP_NUMBERS=float` reads `1.5` as a
    // double, as Clojure on the JVM does. For the benchmark in docs/perf/fast-mode/ only.
    if std::env::var("PLISP_NUMBERS").as_deref() == Ok("float") {
        calc_core::reader::FLOAT_LITERALS.store(true, Ordering::Relaxed);
    }
    nrepl_cmd::install_sigterm();
    let _ = ctrlc::set_handler(|| {
        if nrepl_cmd::RUNNING.load(Ordering::Relaxed) {
            nrepl_cmd::on_ctrl_c();
        } else if IN_REPL.load(Ordering::Relaxed) {
            run::INTERRUPT.store(true, Ordering::Relaxed);
        } else {
            std::process::exit(130);
        }
    });
    let code = match cmd {
        Cmd::Help(topic) => match args::help(topic.as_deref()) {
            Ok(t) => {
                out(&t);
                0
            }
            Err(e) => {
                crate::errln!("plisp: {e}\nRun plisp --help for the commands.");
                2
            }
        },
        Cmd::Version => {
            out(&format!("p'lisp {}\n", env!("CARGO_PKG_VERSION")));
            if flags.verbose {
                let sim = if cfg!(feature = "sim") { "yes" } else { "no" };
                out(&format!(
                    "{} {}\nsimulator: {sim}\n",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ));
            }
            0
        }
        Cmd::Build(b) => build_cmd::run(&b),
        Cmd::Check(files) => check_files(&files),
        Cmd::Upgrade { check } => upgrade::run(check),
        Cmd::Device(d) => device::run(&d),
        Cmd::Mcp { worker: false } => mcp::serve(),
        Cmd::Mcp { worker: true } => mcp::worker(),
        Cmd::NreplServer(port) => {
            let quiet = flags.quiet;
            std::thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || nrepl_cmd::serve(port, quiet))
                .ok()
                .and_then(|t| t.join().ok())
                .unwrap_or(1)
        }
        Cmd::Sim(f) => sim::open(f.as_deref().map(Path::new), flags.headless),
        cmd => {
            let headless = flags.headless;
            let next = std::thread::Builder::new()
                .stack_size(STACK)
                .spawn(move || evaluate(&flags, cmd))
                .ok()
                .and_then(|t| t.join().ok());
            match next {
                Some(Next::Exit(n)) => n,
                Some(Next::Sim(p)) => sim::open(Some(&p), headless),
                None => {
                    crate::errln!(
                        "plisp: something went wrong inside p'lisp. Please tell hello@playplisp.com."
                    );
                    1
                }
            }
        }
    };
    ExitCode::from(code as u8)
}

/// Print; a closed pipe (`plisp x | head`) ends quietly.
pub fn out(s: &str) {
    let mut o = std::io::stdout();
    if o.write_all(s.as_bytes()).and_then(|()| o.flush()).is_err() {
        std::process::exit(0);
    }
}

fn evaluate(flags: &Flags, cmd: Cmd) -> Next {
    let _scope = flags.device_limits.then(mem::Scope::enter);
    let stdin_text = || {
        let mut b = Vec::new();
        std::io::stdin()
            .read_to_end(&mut b)
            .map_err(|e| e.to_string())?;
        source::decode(b)
    };
    let (file, args, text) = match cmd {
        Cmd::Default if std::io::stdin().is_terminal() => {
            return start_repl(&Session::new("REPL", &[]), flags);
        }
        Cmd::Default => ("<stdin>".to_string(), vec![], stdin_text()),
        Cmd::Stdin(a) => ("<stdin>".to_string(), a, stdin_text()),
        Cmd::Eval(forms, a) => return eval_forms(flags, &forms, &a),
        Cmd::File(f, a) => {
            match sim::collect(Path::new(&f)) {
                Ok(Some(_)) => return Next::Sim(PathBuf::from(f)),
                Ok(None) => {}
                Err(e) => {
                    crate::errln!("plisp: {e}");
                    return Next::Exit(2);
                }
            }
            let t = source::read_file(Path::new(&f));
            (f, a, t)
        }
        _ => return Next::Exit(1),
    };
    let text = match text {
        Ok(t) => t,
        Err(e) => {
            crate::errln!("plisp: {e}");
            return Next::Exit(2);
        }
    };
    let s = Session::new(&file, &args);
    let roots = source::roots(Path::new(&file), &text);
    // For benchmarks (docs/perf/stacks/METHOD.md §8): with --device-limits, PLISP_HEAP_PEAK=1 prints
    // the counted heap to stderr: live after the prelude, and the peak while the program ran.
    let heap = (flags.device_limits && std::env::var_os("PLISP_HEAP_PEAK").is_some()).then(|| {
        let base = mem::in_use();
        mem::reset_peak();
        base
    });
    let code = match s.run(&text, &file, &roots) {
        Ok(End::Exit(n)) => return Next::Exit(n),
        Ok(End::Value(_)) => 0,
        Err(f) => {
            crate::errln!("{}", f.text);
            if f.interrupted { 130 } else { 1 }
        }
    };
    if let Some(base) = heap {
        crate::errln!(
            "heap: prelude {base} peak {} budget {}",
            mem::peak(),
            mem::HEAP_BUDGET
        );
    }
    finish(&s, flags, code)
}

fn eval_forms(flags: &Flags, forms: &[String], args: &[String]) -> Next {
    let s = Session::new("-e", args);
    let roots = [PathBuf::from(".")];
    for f in forms {
        match s.run(f, "-e", &roots) {
            Ok(End::Exit(n)) => return Next::Exit(n),
            Ok(End::Value(Some(v))) => {
                let t = calc_core::print(&v);
                if t != "nil" {
                    out(&format!("{t}\n"));
                }
            }
            Ok(End::Value(None)) => {}
            Err(e) => {
                crate::errln!("{}", e.text);
                return finish(&s, flags, if e.interrupted { 130 } else { 1 });
            }
        }
    }
    finish(&s, flags, 0)
}

/// After a program: `-i` gives a REPL with its definitions.
fn finish(s: &Session, flags: &Flags, code: i32) -> Next {
    if flags.interactive && std::io::stdin().is_terminal() {
        return start_repl(s, flags);
    }
    Next::Exit(code)
}

fn start_repl(s: &Session, flags: &Flags) -> Next {
    IN_REPL.store(true, Ordering::Relaxed);
    Next::Exit(repl::repl(s, flags.quiet))
}

fn check_files(files: &[String]) -> i32 {
    let mut code = 0;
    for f in files {
        let text = match source::read_file(Path::new(f)) {
            Ok(t) => t,
            Err(e) => {
                crate::errln!("plisp: {e}");
                code = 2;
                continue;
            }
        };
        let found = check::check(&text, Path::new(f));
        for x in &found {
            out(&format!("{f}:{}:{}: {}\n", x.line, x.col, x.message));
        }
        if found.is_empty() {
            out(&format!(
                "{f}: nothing found that p'lisp does not support.\n"
            ));
        } else {
            code = code.max(1);
        }
    }
    code
}
