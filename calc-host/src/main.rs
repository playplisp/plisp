//! Owned by lane H. CLI contract: docs/CONTRACTS.md §3 and §11.5.
//!
//! Evaluation always runs on a thread with a 64 MB stack (§11.3 host stacks).
use calc_core::editor::MAX_ENTRY_CHARS;
use calc_core::mem::{self, Metered};
use calc_core::shell::Shell;
use calc_core::wheel::FRAME_MS;
use calc_core::services::PowerState;
use calc_core::{Editor, Env, Hint, Key, MemoryServices, Services, Step, keys_for, parse_steps, rep};
use calc_device::shell_screen_text;
use std::io::{self, BufRead, Write};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::process::ExitCode;
use std::time::Instant;

const STACK: usize = 64 << 20;

/// The std host meter (§18.3): every block carries a header, and only blocks allocated inside a
/// `mem::Scope` count toward calc-core's 256 KB budget (S-106). The host's own buffers do not.
/// The scope is per thread, so each entry point enters it on the 64 MB evaluation thread.
#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// The env for `--eval` and the REPL: the language plus the prelude (`m`, `m+`, `m-`, `mc`).
fn calc_env() -> Env {
    let env = Env::with_prelude();
    env.compile_user_code();
    // What the program prints goes to stdout (CADR-0129).
    env.set_out(Some(Rc::new(|t: &str| {
        mem::uncounted(|| {
            let mut out = io::stdout().lock();
            out.write_all(t.as_bytes()).ok();
            out.flush().ok();
        })
    })));
    env
}

/// `Services` over one file (`--state <file>`): the snapshot is written to `<file>.tmp` and then
/// renamed over `<file>`, so a crash leaves the old or the new snapshot, never a mix (R§9).
struct FileServices {
    path: PathBuf,
    start: Instant,
}

impl FileServices {
    fn new(path: PathBuf) -> Self {
        FileServices {
            path,
            start: Instant::now(),
        }
    }

    /// `<file>.<pid>.tmp`: two processes on one state file never share a temp file.
    fn tmp_path(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(format!(".{}.tmp", std::process::id()));
        PathBuf::from(name)
    }

    fn write_atomic(&self, bytes: &[u8]) -> io::Result<()> {
        let tmp = self.tmp_path();
        let result = (|| {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?; // the bytes are on disk before the rename makes them the state
            std::fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            std::fs::remove_file(&tmp).ok();
        }
        result
    }
}

impl Services for FileServices {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        std::fs::read(&self.path).ok()
    }

    fn save_state(&mut self, bytes: &[u8]) {
        // The file write is storage, not calc-core's heap (§18.3): its paths and buffers do not
        // count against the budget.
        if let Err(e) = mem::uncounted(|| self.write_atomic(bytes)) {
            eprintln!(
                "calc-host: cannot save state to {}: {e}",
                self.path.display()
            );
        }
    }

    fn now_ms(&mut self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
}

/// Take `--state <file>` out of the arguments. It is only a flag: the argument of `--eval`,
/// `--type` or `--keys` is never taken for it, even when it reads `--state`.
fn split_state(args: &[String]) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let mut rest = Vec::new();
    let mut state = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--state" => match it.next() {
                Some(p) if state.is_none() => state = Some(PathBuf::from(p)),
                Some(_) => return Err("--state given twice".into()),
                None => return Err("--state needs a file".into()),
            },
            "--eval" | "--type" | "--keys" => {
                rest.push(a.clone());
                rest.extend(it.next().cloned());
            }
            _ => rest.push(a.clone()),
        }
    }
    Ok((rest, state))
}

/// `--state` only makes sense where an editor runs.
fn check_state_use(mode: &Mode, state: &Option<PathBuf>) -> Result<(), String> {
    match (mode, state) {
        (Mode::Repl | Mode::Eval(_), Some(_)) => {
            Err("--state only works with --type and --keys".into())
        }
        _ => Ok(()),
    }
}

/// The one `Services` of a run (§15.9 rule 9): the Editor and the Shell hold clones, so there is
/// one clock and one store. State goes to the `--state` file when there is one. The clock is real
/// time plus `skew`, which `WAIT` steps advance, so a WAIT transcript runs here too.
struct HostServices {
    file: Option<FileServices>,
    mem: MemoryServices,
    start: Instant,
    /// `--keys` runs on simulated time only (no wall clock), so transcripts are deterministic.
    simulated: bool,
    skew: u64,
}

#[derive(Clone)]
struct Shared(Rc<RefCell<HostServices>>);

impl Shared {
    fn wait(&self, ms: u64) {
        self.0.borrow_mut().skew += ms;
    }
}

impl Services for Shared {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        let mut h = self.0.borrow_mut();
        match h.file.as_mut() {
            Some(f) => f.load_state(),
            None => h.mem.load_state(),
        }
    }
    fn save_state(&mut self, bytes: &[u8]) {
        let mut h = self.0.borrow_mut();
        match h.file.as_mut() {
            Some(f) => f.save_state(bytes),
            None => h.mem.save_state(bytes),
        }
    }
    // Preferences live in memory for the run (no file format for them here), like the sim's.
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.0.borrow_mut().mem.pref_get(key)
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.0.borrow_mut().mem.pref_set(key, value)
    }
    // The power source of a transcript run (`PLUG`, `BATTERY<n>`, ...); `None` until one is used.
    fn power(&mut self) -> Option<PowerState> {
        self.0.borrow().mem.power
    }
    fn now_ms(&mut self) -> u64 {
        let h = self.0.borrow();
        let real = if h.simulated { 0 } else { h.start.elapsed().as_millis() as u64 };
        real + h.skew
    }
}

fn shared_for(state: &Option<PathBuf>) -> Shared {
    shared_with(state, false)
}

/// The `--keys` clock: simulated time only.
fn shared_sim(state: &Option<PathBuf>) -> Shared {
    shared_with(state, true)
}

fn shared_with(state: &Option<PathBuf>, simulated: bool) -> Shared {
    Shared(Rc::new(RefCell::new(HostServices {
        file: state.as_ref().map(|p| FileServices::new(p.clone())),
        mem: MemoryServices::default(),
        start: Instant::now(),
        simulated,
        skew: 0,
    })))
}

fn editor_for(state: &Option<PathBuf>) -> Editor {
    mem::scoped(|| Editor::with_services(Box::new(shared_for(state))))
}

enum Mode {
    Repl,
    Eval(Vec<String>),
    Type(Vec<String>),
    /// Key notation, already parsed (all `--keys` arguments, in order).
    Keys(Vec<Step>),
}

const USAGE: &str = "usage: calc-host [--state FILE] [--eval FORM]... | [--type FORM]... | [--keys NOTATION]...   (no args: REPL; modes cannot be mixed; --state keeps ans, m and history in FILE for --type and --keys)";

fn parse_args(args: &[String]) -> Result<Mode, String> {
    if args.is_empty() {
        return Ok(Mode::Repl);
    }
    let mut evals = Vec::new();
    let mut types = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let target = match flag.as_str() {
            "--eval" => &mut evals,
            "--type" => &mut types,
            "--keys" => &mut keys,
            other => return Err(format!("unknown argument {other:?}")),
        };
        match it.next() {
            Some(form) => target.push(form.clone()),
            None => return Err(format!("{flag} needs a form")),
        }
    }
    match (evals.is_empty(), types.is_empty(), keys.is_empty()) {
        (false, true, true) => Ok(Mode::Eval(evals)),
        (true, false, true) => Ok(Mode::Type(types)),
        (true, true, false) => parse_steps(&keys.join(" ")).map(Mode::Keys),
        _ => Err("--eval, --type and --keys cannot be mixed".into()),
    }
}

/// Feed key notation to one Editor; print line 1 then line 2 of the screen text.
#[cfg(test)]
fn keys_run(steps: &[Step]) -> (Vec<String>, bool) {
    keys_run_with(shared_sim(&None), steps)
}

/// Key notation and wheel gestures go through a `Shell` (Calculator, Preferences, About), so the
/// menu is testable from transcripts. The Editor and the Shell share one `Services`; `WAIT`
/// advances its clock in `FRAME_MS` steps and ticks the shell.
fn keys_run_with(svc: Shared, steps: &[Step]) -> (Vec<String>, bool) {
    // The scope outlives every local below (they drop first, in reverse order), `svc` included.
    let _scope = mem::Scope::enter();
    let svc = svc;
    let mut shell = Shell::standard(Editor::with_services(Box::new(svc.clone())));
    let mut clock = svc.clone();
    for s in steps {
        if let Step::Wait(ms) = s {
            let mut left = *ms;
            while left > 0 {
                let d = left.min(FRAME_MS);
                svc.wait(d);
                shell.tick(&mut clock);
                left -= d;
            }
            continue;
        }
        if s.is_power() {
            // The first power fact is the shell's baseline (no animation): install one and let the
            // shell see it before the step changes it.
            if svc.0.borrow().mem.power.is_none() {
                svc.0.borrow_mut().mem.power = Some(Step::power_baseline());
                shell.tick(&mut clock);
            }
            let cur = svc.0.borrow().mem.power.unwrap_or(Step::power_baseline());
            svc.0.borrow_mut().mem.power = s.power_after(cur);
            continue;
        }
        shell.step(*s, &mut clock);
    }
    let (l1, l2) = shell_screen_text(&shell.view());
    shell.flush(&mut clock); // the one save of a short-lived process
    (vec![l1, l2], true)
}

/// One line per form, one shared Env. Returns (lines, all_ok).
fn eval_all(forms: &[String]) -> (Vec<String>, bool) {
    // Only calc-core's calls are scoped; `lines` and the `!! ` formatting are host data (the `rep`
    // result string itself is calc-core's and is counted until it is dropped).
    let env = mem::scoped(calc_env);
    let mut ok = true;
    let mut lines = Vec::new();
    for f in forms {
        match mem::scoped(|| rep(f, &env)) {
            Ok(v) => lines.push(v),
            Err(e) => {
                ok = false;
                lines.push(format!("!! {e}"));
            }
        }
    }
    mem::scoped(|| drop(env));
    (lines, ok)
}

/// What the editor's buffer holds after typing `f`: whitespace becomes a plain space and other
/// control chars are dropped.
fn normalise(f: &str) -> String {
    f.chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect()
}

/// One Editor; one line per form that produced an entry (blank forms produce none).
#[cfg(test)]
fn type_all(forms: &[String]) -> (Vec<String>, bool) {
    type_all_with(Editor::new(), forms)
}

fn type_all_with(ed: Editor, forms: &[String]) -> (Vec<String>, bool) {
    // The scope outlives the Editor: the rebind makes `ed` a local that drops before `_scope`.
    let _scope = mem::Scope::enter();
    let mut ed = ed;
    let mut ok = true;
    let mut lines = Vec::new();
    for f in forms {
        let mut keys = keys_for(f);
        keys.pop(); // the final `=`
        for k in keys {
            ed.input(k);
        }
        if normalise(f).chars().count() > MAX_ENTRY_CHARS {
            // The editor refuses what does not fit; the device would show "too long".
            ok = false;
            lines.push("?? too long".to_string());
            continue;
        }
        debug_assert_eq!(ed.view().buffer, normalise(f));
        // Behave like the device: `=` closes open forms, or shows a hint instead of evaluating.
        let before = ed.eval_count();
        ed.press(Key::Eq);
        if ed.eval_count() > before {
            if let Some(entry) = ed.view().history.last() {
                if entry.output.is_err() {
                    ok = false;
                }
                lines.push(entry.output_line());
            }
        } else if let Some(h) = ed.view().hint {
            // A blank form makes no entry and no hint; a hint is a failure.
            ok = false;
            lines.push(match h {
                Hint::StartWithParen => "?? start with (".to_string(),
                Hint::ExtraClose(_) => "?? extra )".to_string(),
                Hint::TooLong => "?? too long".to_string(),
                Hint::FractionsNeedWhole => "?? fractions need whole numbers".to_string(),
                Hint::FractionNeedsDenominator => "?? fraction needs a denominator".to_string(),
            });
        }
    }
    if lines.is_empty() {
        eprintln!("calc-host: --type produced no entry (blank form?)");
        ok = false;
    }
    ed.flush(); // the one save of a short-lived process
    (lines, ok)
}

fn print_lines(lines: &[String]) {
    let mut out = io::stdout().lock();
    for l in lines {
        writeln!(out, "{l}").ok();
    }
}

fn repl() -> ExitCode {
    // std creates its stdin BufReader (8 KiB) and stdout LineWriter (1 KiB) when first asked for
    // them and keeps them for the process: take them (and the host-owned line buffer) BEFORE the
    // scope, so they never count against calc-core's budget.
    let stdin = io::stdin();
    let mut out = io::stdout();
    let mut input = stdin.lock();
    let mut raw: Vec<u8> = Vec::with_capacity(4096);
    let _scope = mem::Scope::enter(); // declared before `env`: the Env drops inside it
    let env = calc_env();
    loop {
        raw.clear();
        match input.read_until(b'\n', &mut raw) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                writeln!(out, "!! io error: {e}").ok();
                return ExitCode::FAILURE;
            }
        }
        let line = String::from_utf8_lossy(&raw);
        if line.trim().is_empty() {
            continue;
        }
        match rep(&line, &env) {
            Ok(v) => writeln!(out, "{v}").ok(),
            Err(e) => writeln!(out, "!! {e}").ok(),
        };
        out.flush().ok();
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = split_state(&args).and_then(|(rest, state)| {
        let mode = parse_args(&rest)?;
        check_state_use(&mode, &state)?;
        Ok((mode, state))
    });
    let (mode, state) = match parsed {
        Ok(m) => m,
        Err(e) => {
            eprintln!("calc-host: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let worker = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || match mode {
            Mode::Repl => repl(),
            Mode::Eval(forms) => finish(eval_all(&forms)),
            Mode::Type(forms) => finish(type_all_with(editor_for(&state), &forms)),
            Mode::Keys(inputs) => finish(keys_run_with(shared_sim(&state), &inputs)),
        });
    let result = worker.map(|h| h.join());
    // Test hook: a std meter never refuses, so a grant past the budget is reported here. stdout
    // is untouched (§3); stderr carries one line only when the count is not 0.
    let overshoots = mem::overshoots();
    if overshoots != 0 {
        eprintln!("MEM overshoots={overshoots}");
    }
    match result {
        Ok(Ok(code)) => code,
        Ok(Err(_)) => {
            eprintln!("calc-host: evaluation thread panicked");
            ExitCode::from(101)
        }
        Err(e) => {
            eprintln!("calc-host: cannot start evaluation thread: {e}");
            ExitCode::from(101)
        }
    }
}

fn finish((lines, ok): (Vec<String>, bool)) -> ExitCode {
    print_lines(&lines);
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn args_parse() {
        assert!(matches!(parse_args(&s(&[])), Ok(Mode::Repl)));
        assert!(
            matches!(parse_args(&s(&["--eval", "1", "--eval", "2"])), Ok(Mode::Eval(v)) if v.len() == 2)
        );
        assert!(matches!(
            parse_args(&s(&["--type", "1"])),
            Ok(Mode::Type(_))
        ));
        assert!(parse_args(&s(&["--eval", "1", "--type", "2"])).is_err());
        assert!(parse_args(&s(&["--eval"])).is_err());
        assert!(parse_args(&s(&["--bogus", "1"])).is_err());
        assert!(parse_args(&s(&["1"])).is_err());
    }

    #[test]
    fn wait_advances_the_shared_clock_on_the_host() {
        let Ok(Mode::Keys(open)) = parse_args(&s(&["--keys", "5 LONG WAIT14950"])) else {
            panic!("expected Keys mode");
        };
        assert_eq!(keys_run(&open).0[0], "> Calculator", "14.95 s: still open");
        let Ok(Mode::Keys(back)) = parse_args(&s(&["--keys", "5 LONG WAIT15000"])) else {
            panic!("expected Keys mode");
        };
        assert_eq!(keys_run(&back).0[0], "5", "15 s idle returns");
    }

    #[test]
    fn keys_mode_parses_and_prints_two_lines() {
        let Ok(Mode::Keys(inputs)) = parse_args(&s(&["--keys", "( + 1 SPC 1"])) else {
            panic!("expected Keys mode");
        };
        let (lines, ok) = keys_run(&inputs);
        assert!(ok);
        assert_eq!(lines[0], "(+ 1 1");
        assert!(parse_args(&s(&["--keys", "nonsense"])).is_err());
        assert!(parse_args(&s(&["--keys", "1", "--eval", "1"])).is_err());
    }

    #[test]
    fn multiple_keys_arguments_share_one_editor() {
        let Ok(Mode::Keys(inputs)) = parse_args(&s(&["--keys", "( + 40 SPC 2 =", "--keys", "+ 5"]))
        else {
            panic!("expected Keys mode");
        };
        let (lines, _) = keys_run(&inputs);
        assert_eq!(lines[0], "(+ ans 5");
    }

    #[test]
    fn type_behaves_like_the_device() {
        let (lines, ok) = type_all(&s(&["(+ 1 1", ")", "1 2", "(+ 1 1)"]));
        assert!(!ok);
        assert_eq!(lines, vec!["=> 2", "?? extra )", "?? start with (", "=> 2"]);
    }

    #[test]
    fn type_too_long_form_prints_hint_and_fails() {
        let long = "1".repeat(MAX_ENTRY_CHARS + 1);
        let (lines, ok) = type_all(&[long, "(+ 1 1)".to_string()]);
        assert!(!ok);
        assert_eq!(lines, vec!["?? too long", "=> 2"]);
    }

    #[test]
    fn eval_shares_env_and_continues_after_error() {
        let (lines, ok) = eval_all(&s(&["(+ 1 1)", "(", "(+ 2 3)"]));
        assert!(!ok);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "2");
        assert!(lines[1].starts_with("!! read error:"));
        assert_eq!(lines[2], "5");
    }

    #[test]
    fn type_counts_entries_past_the_history_limit() {
        let forms: Vec<String> = (0..40).map(|_| "(+ 1 1)".to_string()).collect();
        let (lines, ok) = type_all(&forms);
        assert!(ok);
        assert_eq!(lines.len(), 40);
    }

    #[test]
    fn state_flag_is_split_off() {
        let (rest, state) = split_state(&s(&["--type", "1", "--state", "x.bin"])).unwrap();
        assert_eq!(rest, s(&["--type", "1"]));
        assert_eq!(state, Some(PathBuf::from("x.bin")));
        assert!(split_state(&s(&["--state"])).is_err());
        assert!(split_state(&s(&["--state", "a", "--state", "b"])).is_err());
        assert_eq!(split_state(&s(&["--eval", "1"])).unwrap().1, None);
        // `--state` as another flag's argument is that argument, not the flag
        let (rest, state) = split_state(&s(&["--eval", "--state"])).unwrap();
        assert_eq!(rest, s(&["--eval", "--state"]));
        assert_eq!(state, None);
        let (rest, state) = split_state(&s(&["--keys", "--state", "--state", "f"])).unwrap();
        assert_eq!(rest, s(&["--keys", "--state"]));
        assert_eq!(state, Some(PathBuf::from("f")));
    }

    #[test]
    fn state_is_refused_where_no_editor_runs() {
        let f = Some(PathBuf::from("f"));
        assert!(check_state_use(&Mode::Repl, &f).is_err());
        assert!(check_state_use(&Mode::Eval(vec![]), &f).is_err());
        assert!(check_state_use(&Mode::Type(vec![]), &f).is_ok());
        assert!(check_state_use(&Mode::Keys(vec![]), &f).is_ok());
        assert!(check_state_use(&Mode::Repl, &None).is_ok());
    }

    #[test]
    fn state_file_persists_history_and_ans_atomically() {
        let dir = std::env::temp_dir().join(format!("calc-host-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("state.txt");
        let state = Some(file.clone());
        let (lines, ok) = type_all_with(editor_for(&state), &s(&["(+ 40 2)"]));
        assert!(ok && lines == vec!["=> 42"]);
        assert!(file.exists());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("state.txt.") && n.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files renamed away: {leftovers:?}"
        );
        // A second process: ans survives, and so does the history.
        let Ok(Mode::Keys(inputs)) = parse_args(&s(&["--keys", "+ 5"])) else {
            panic!("expected Keys mode");
        };
        let (lines, _) = keys_run_with(shared_sim(&state), &inputs);
        // (After a restart no result is "just shown", so Continue from answer is not armed.)
        assert_eq!(lines[0], "+ 5");
        let ed = editor_for(&state);
        assert_eq!(ed.view().history.len(), 1);
        assert_eq!(ed.view().ans, Some("42"));
        // Garbage in the file starts fresh.
        std::fs::write(&file, b"not a snapshot").unwrap();
        assert_eq!(editor_for(&state).view().history.len(), 0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn type_skips_blank_forms() {
        let (lines, ok) = type_all(&s(&["(+ 1 1)", "  ", "(+ 2 3)"]));
        assert!(ok);
        assert_eq!(lines, vec!["=> 2".to_string(), "=> 5".to_string()]);
        let (lines, ok) = type_all(&s(&["  "]));
        assert!(lines.is_empty() && !ok);
    }
}
