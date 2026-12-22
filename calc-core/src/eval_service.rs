//! The person's evaluator (CLC1-T2; `docs/CONTRACTS.md` §20.2, CADR-0117). The shell owns one, keeps it
//! when an app is evicted, and runs an app's `:eval` requests through it. It owns `ans`, `*1` to `*3` and
//! `m`. Its environment is not the app's: `(def view 1)` typed on the Calculator breaks no app.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use core::fmt::Write as _;

use crate::app::EvalAnswer;
use crate::editor::Defs;
use crate::env::{BusyHook, CancelHook, Env};
use crate::eval::eval;
use crate::reader::read_in;
use crate::value::{Gc, Value};
use crate::{Error, mem};

/// What an evaluation leaves free for the app's next call (CADR-0146): the Calculator's largest call,
/// its first key, made 38 KB at once on a 64-bit host, which is about twice the device's.
const ROOM: usize = if cfg!(target_pointer_width = "64") { 48 * 1024 } else { 28 * 1024 };

pub struct Evaluator {
    env: Env,
    ans: Option<String>,
    /// The person's definitions, for `save`.
    defs: alloc::rc::Rc<core::cell::RefCell<Defs>>,
    /// The cancel hook stopped the evaluation that runs.
    stopped: Gc<Cell<bool>>,
    runs: usize,
}

impl Evaluator {
    /// A fresh session. `cancel` is asked while an evaluation runs (`Services::cancel_requested`), `busy`
    /// is called once if it runs long.
    pub fn new(cancel: CancelHook, busy: BusyHook) -> Evaluator {
        let env = Env::with_prelude();
        env.compile_user_code();
        env.enter_repl();
        let stopped = Gc::new(Cell::new(false));
        let s = stopped.clone();
        env.set_hooks(
            Gc::new(move || {
                let stop = cancel();
                if stop {
                    s.set(true);
                }
                stop
            }),
            busy,
        );
        let defs = alloc::rc::Rc::default();
        env.set_def_sources(Some(Defs::source_hook(&defs)));
        Evaluator {
            env,
            ans: None,
            defs,
            stopped,
            runs: 0,
        }
    }

    /// How many requests have run.
    pub fn runs(&self) -> usize {
        self.runs
    }

    /// The person's environment.
    pub fn env(&self) -> &Env {
        &self.env
    }

    /// The printed `ans`, `None` before the first answer.
    pub fn ans(&self) -> Option<&str> {
        self.ans.as_deref()
    }

    /// `editor::View::memory_nonzero`: whether the number in `m` is not zero.
    pub fn memory_nonzero(&self) -> Option<bool> {
        self.env.var("m").and_then(|v| match &*v.root.borrow() {
            Some(Value::Atom(a)) => is_nonzero(&a.borrow()),
            Some(other) => is_nonzero(other),
            None => None,
        })
    }

    /// Read, evaluate and print `src`, in this call. With `bind` the value becomes `ans` and `*1`, and the
    /// older ones move down.
    pub fn run(&mut self, src: &str, bind: bool, now_ms: u64) -> EvalAnswer {
        mem::rearm_leaving(ROOM); // once per top-level entry, before read (CONTRACTS §18.4)
        self.stopped.set(false);
        self.runs += 1;
        self.env.stir(now_ms);
        let ns = self.env.current_ns().name.clone();
        let outcome = read_in(src, &ns).and_then(|f| eval(&f, &self.env));
        mem::rearm(); // the answer is the host's: its texts may use the room that was left
        match outcome {
            Ok(v) => {
                self.defs.borrow_mut().note(&ns, src);
                let approx = v.is_approx();
                let printed = self.env.print_repl(&v);
                if bind {
                    self.bind(v, &printed);
                }
                EvalAnswer::Done {
                    printed,
                    approx,
                    ans: self.ans.as_deref().and_then(copy),
                    memory_nonzero: self.memory_nonzero(),
                }
            }
            Err(_) if self.stopped.get() => EvalAnswer::Cancelled,
            Err(e) => {
                self.env.repl_error(&e);
                EvalAnswer::Error(error_text(&e))
            }
        }
    }

    /// The session (definitions, namespace, `ans`, `*1` to `*3`, `m`) for the key `session`, at most
    /// `max` bytes (§20.1). `Err` if the heap has no room for it.
    pub fn save_session(&self, max: usize) -> crate::Result<Vec<u8>> {
        self.defs.borrow().encode_session(&self.env, max)
    }

    /// Into a fresh evaluator: a saved session, or a whole snapshot of the Rust Calculator (its history
    /// and line are the app's). `false`, with nothing changed: not a session.
    pub fn restore_session(&mut self, bytes: &[u8]) -> bool {
        let defs = self.defs.clone();
        let restored = defs.borrow_mut().restore_session(bytes, &self.env);
        match restored {
            None => false,
            Some(ans) => {
                self.ans = ans;
                true
            }
        }
    }

    /// As `Editor::bind`: a refused copy of a big integer binds nothing.
    fn bind(&mut self, v: Value, printed: &str) {
        if let Value::BigInt(b) = &v
            && mem::check((b.bits() / 8) as usize + 16).is_err()
        {
            return;
        }
        self.env.repl_result(v.clone());
        self.env.intern("ans", v);
        self.ans = copy(printed);
    }
}

fn copy(s: &str) -> Option<String> {
    let mut o = String::new();
    mem::reserve_str(&mut o, s.len()).ok()?;
    o.push_str(s);
    Some(o)
}

/// The text of an error. If `mem` refuses it, the message is empty.
fn error_text(e: &Error) -> String {
    struct Len(usize);
    impl core::fmt::Write for Len {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            self.0 += s.len();
            Ok(())
        }
    }
    let mut n = Len(0);
    let _ = write!(n, "{e}");
    let mut s = String::new();
    if mem::reserve_str(&mut s, n.0).is_ok() {
        let _ = write!(s, "{e}");
    }
    s
}

fn is_nonzero(v: &Value) -> Option<bool> {
    use num_traits::Zero;
    match v {
        Value::Int(i) => Some(*i != 0),
        Value::BigInt(b) => Some(!b.is_zero()),
        Value::Ratio(_) => Some(true), // normalized: never zero
        Value::Double(d) => Some(*d != 0.0),
        Value::Decimal(d) => Some(!d.unscaled.is_zero()),
        _ => None,
    }
}

/// For `(:eval cx)` and `:vars`: `{:ans s-or-nil :m-nonzero? b-or-nil}`.
pub fn vars_value(ans: Option<&str>, memory_nonzero: Option<bool>) -> Value {
    Value::map(alloc::vec![
        (
            Value::keyword_static("ans"),
            ans.map_or(Value::Nil, Value::string)
        ),
        (
            Value::keyword_static("m-nonzero?"),
            memory_nonzero.map_or(Value::Nil, Value::Bool)
        ),
    ])
    .unwrap_or(Value::Nil)
}

/// The event an answer is, and the app's new `:vars`, if it has them.
/// With too little memory for the texts the event is an error, and the binding stays.
pub fn answer_event(id: i64, answer: EvalAnswer) -> (Value, Option<Value>) {
    let size = match &answer {
        EvalAnswer::Done { printed, ans, .. } => {
            printed.len() + ans.as_ref().map_or(0, |a| a.len())
        }
        EvalAnswer::Error(s) => s.len(),
        EvalAnswer::Cancelled => 0,
    };
    let answer = match mem::check(size + 256) {
        Ok(()) => answer,
        Err(e) => EvalAnswer::Error(error_text(&e)),
    };
    let kv = |k: &str, v: Value| (Value::keyword(k), v);
    let (tag, arg, vars) = match answer {
        EvalAnswer::Done {
            printed,
            approx,
            ans,
            memory_nonzero,
        } => {
            let vars = vars_value(ans.as_deref(), memory_nonzero);
            let m = Value::map(alloc::vec![
                kv("printed", Value::string(&printed)),
                kv("approx?", Value::Bool(approx)),
                kv("vars", vars.clone()),
            ]);
            ("done", m.ok(), Some(vars))
        }
        EvalAnswer::Error(s) => {
            let m = Value::map(alloc::vec![kv("message", Value::string(&s))]);
            ("error", m.ok(), None)
        }
        EvalAnswer::Cancelled => ("cancelled", None, None),
    };
    let mut e = alloc::vec![Value::keyword(&format!("eval/{tag}")), Value::Int(id)];
    e.extend(arg);
    (Value::vector(e).unwrap_or(Value::Nil), vars)
}
