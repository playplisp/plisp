//! The nREPL ops (LIB1-N2 owns this file).
//!
//! `dispatch` answers one authenticated request with reply dicts through `OpHost::emit`. It adds the op's own fields
//! and `status`; the `Server` (LIB1-N4) adds `id` and `session`, signs, stores and sends. Reply shapes follow nREPL:
//! `clone` answers `new-session`; `close` answers status `session-closed`; `eval` streams `out` and `err` while it
//! runs and sends one `value` with `ns` per finished form when it returns.
//!
//! Every op ends with exactly one reply whose `status` holds `done`. Errors put `error` and a reason in that status:
//! `unknown-op`, `unknown-session` (no such session, or another client's: no hijack), `session-limit`
//! (`Config::max_sessions`), `no-mem` (the host could not make a session), `no-code` (an `eval` without `code`, a
//! `load-file` without `file`). An op that needs no stored session (`eval`, `load-file`, `completions`, `lookup`)
//! and names none runs in a fresh session that is closed when it returns, as nREPL does.
use crate::bencode::{Dict, Value};
use crate::eval::{EvalHost, EvalOutcome, Evaluator, FileInfo, SessionError, Stop, Stream};
use crate::session::Sessions;
use alloc::vec;
use alloc::vec::Vec;

/// The ops this core answers, in `describe`'s order.
pub const OPS: &[&str] = &[
    "classpath",
    "clone",
    "close",
    "completions",
    "describe",
    "eval",
    "interrupt",
    "load-file",
    "lookup",
    "ls-sessions",
];

/// The nREPL protocol version `describe` reports when the host gives none.
pub const NREPL_VERSION: &str = "1.0.0";

/// One authenticated request.
pub struct Request<'a> {
    pub op: &'a str,
    pub id: &'a [u8],
    /// The authenticated client id (CADR-0231 §4): sessions are bound to it.
    pub client: &'a str,
    pub session: Option<&'a str>,
    /// The whole message, for op-specific fields (`code`, `ns`, `prefix`, `sym`, `file`, `interrupt-id`).
    pub msg: &'a Dict,
}

/// What `dispatch` may use: one object, so the `Server` can hand over the transport, the gate and the backlog
/// behind a single borrow. During an eval `dispatch` wraps it as the `EvalHost`.
pub trait OpHost {
    /// The `Server`'s one clock, in milliseconds (the same value `handle` got).
    fn now_ms(&self) -> u64;

    /// Send one reply dict (unsigned, without `id` and `session`).
    fn emit(&mut self, reply: Dict);

    /// For a running eval: true when an `interrupt` for this session arrived (S-510).
    fn interrupted(&mut self) -> bool;
}

/// Answer `req`. An `interrupt` that arrives here found no eval running: status `session-idle`.
pub fn dispatch<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) {
    match req.op {
        "clone" => op_clone(sessions, eval, req, host),
        "close" => op_close(sessions, eval, req, host),
        "describe" => op_describe(eval, host),
        "eval" => match text(req.msg, "code") {
            Some(code) => op_eval(sessions, eval, req, host, code, None),
            None => error(host, "no-code"),
        },
        "load-file" => match text(req.msg, "file") {
            Some(code) => {
                let file = FileInfo {
                    name: text(req.msg, "file-name"),
                    path: text(req.msg, "file-path"),
                };
                op_eval(sessions, eval, req, host, code, Some(&file))
            }
            None => error(host, "no-code"),
        },
        "interrupt" => {
            let now = host.now_ms();
            match req.session {
                Some(id) if sessions.get_mut(req.client, id, now).is_some() => {
                    done(host, Dict::new(), &["session-idle"])
                }
                _ => error(host, "unknown-session"),
            }
        }
        // p'lisp has no classpath (`docs/design/plisp-command.md` §3: a namespace is found next to the file that
        // required it). vim-fireplace asks for one on connect and, without the op, evaluates `System/getProperty`,
        // which p'lisp has no Java for. An empty list is the true answer and lets it connect.
        "classpath" => {
            let mut d = Dict::new();
            put(&mut d, "classpath", Value::List(Vec::new()));
            done(host, d, &[]);
        }
        "completions" => op_completions(sessions, eval, req, host),
        "lookup" => op_lookup(sessions, eval, req, host),
        "ls-sessions" => {
            let ids = sessions
                .ids(req.client)
                .into_iter()
                .map(|s| Value::Bytes(s.into_bytes()))
                .collect();
            let mut d = Dict::new();
            put(&mut d, "sessions", Value::List(ids));
            done(host, d, &[]);
        }
        other => {
            let mut d = Dict::new();
            put(&mut d, "op", bytes(other));
            done(host, d, &["error", "unknown-op"]);
        }
    }
}

fn op_clone<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) {
    let now = host.now_ms();
    // A foreign or unknown source is `unknown-session` whatever the cap.
    if let Some(id) = req.session
        && sessions.get_mut(req.client, id, now).is_none()
    {
        return error(host, "unknown-session");
    }
    // Refuse before the host makes any state, so a refused clone costs it nothing and `open` below cannot fail.
    if sessions.is_full() {
        return error(host, "session-limit");
    }
    let made = match req.session {
        Some(id) => match sessions.get_mut(req.client, id, now) {
            Some(from) => eval.clone_session(from),
            None => return error(host, "unknown-session"),
        },
        None => eval.open_session(),
    };
    let state = match made {
        Ok(s) => s,
        Err(e) => return error(host, session_error(&e)),
    };
    match sessions.open(req.client, state, now) {
        Ok(id) => {
            let mut d = Dict::new();
            put(&mut d, "new-session", Value::Bytes(id.into_bytes()));
            done(host, d, &[]);
        }
        Err(_) => error(host, "session-limit"),
    }
}

fn op_close<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) {
    match req.session.and_then(|id| sessions.close(req.client, id)) {
        Some(state) => {
            eval.close_session(state);
            done(host, Dict::new(), &["session-closed"]);
        }
        None => error(host, "unknown-session"),
    }
}

fn op_describe<E: Evaluator>(eval: &mut E, host: &mut dyn OpHost) {
    let mut ops = Dict::new();
    for op in OPS {
        ops.insert(op.as_bytes().to_vec(), Value::Dict(Dict::new()));
    }
    let mut versions = Dict::new();
    for (name, version) in eval.versions() {
        let mut v = Dict::new();
        put(&mut v, "version-string", Value::Bytes(version.into_bytes()));
        versions.insert(name.into_bytes(), Value::Dict(v));
    }
    // Editors check `versions.nrepl` on connect; give the protocol version this core speaks unless the host did.
    versions.entry(b"nrepl".to_vec()).or_insert_with(|| {
        let mut v = Dict::new();
        put(&mut v, "major", Value::Int(1));
        put(&mut v, "minor", Value::Int(0));
        put(&mut v, "incremental", Value::Int(0));
        put(&mut v, "version-string", bytes(NREPL_VERSION));
        Value::Dict(v)
    });
    let mut d = Dict::new();
    put(&mut d, "ops", Value::Dict(ops));
    put(&mut d, "versions", Value::Dict(versions));
    put(&mut d, "aux", Value::Dict(Dict::new()));
    done(host, d, &[]);
}

/// The session an op runs in: a stored one, or a fresh one closed when the op returns.
enum Sess<'s, S> {
    Stored(&'s mut S),
    Temp(S),
}

impl<S> Sess<'_, S> {
    fn get(&mut self) -> &mut S {
        match self {
            Sess::Stored(s) => s,
            Sess::Temp(s) => s,
        }
    }

    fn finish<E: Evaluator<Session = S>>(self, eval: &mut E) {
        if let Sess::Temp(s) = self {
            eval.close_session(s);
        }
    }
}

/// The request's session, or a fresh one; on failure the error reply is already sent.
fn resolve<'s, E: Evaluator>(
    sessions: &'s mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) -> Option<Sess<'s, E::Session>> {
    let now = host.now_ms();
    match req.session {
        Some(id) => match sessions.get_mut(req.client, id, now) {
            Some(s) => Some(Sess::Stored(s)),
            None => {
                error(host, "unknown-session");
                None
            }
        },
        None => match eval.open_session() {
            Ok(s) => Some(Sess::Temp(s)),
            Err(e) => {
                error(host, session_error(&e));
                None
            }
        },
    }
}

/// The `EvalHost` an eval sees: printed text goes out at once, interrupts come from the `OpHost`.
struct Bridge<'h> {
    host: &'h mut dyn OpHost,
}

impl EvalHost for Bridge<'_> {
    fn print(&mut self, stream: Stream, text: &str) {
        let key = match stream {
            Stream::Out => "out",
            Stream::Err => "err",
        };
        let mut d = Dict::new();
        put(&mut d, key, bytes(text));
        self.host.emit(d);
    }

    fn interrupted(&mut self) -> bool {
        self.host.interrupted()
    }
}

fn op_eval<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
    code: &str,
    file: Option<&FileInfo<'_>>,
) {
    let Some(mut sess) = resolve(sessions, eval, req, host) else {
        return;
    };
    let ns = text(req.msg, "ns");
    let outcome = {
        let mut bridge = Bridge { host: &mut *host };
        eval.eval(sess.get(), code, ns, file, &mut bridge)
    };
    sess.finish(eval);
    send_outcome(host, outcome);
}

fn send_outcome(host: &mut dyn OpHost, outcome: EvalOutcome) {
    let EvalOutcome { values, ns, stop } = outcome;
    for v in values {
        let mut d = Dict::new();
        put(&mut d, "value", Value::Bytes(v.into_bytes()));
        put(&mut d, "ns", bytes(&ns));
        host.emit(d);
    }
    match stop {
        Stop::Done => done(host, Dict::new(), &[]),
        Stop::Error(msg) => {
            let mut err = Dict::new();
            let mut line = msg.clone();
            line.push('\n');
            put(&mut err, "err", Value::Bytes(line.into_bytes()));
            host.emit(err);
            let mut ex = Dict::new();
            put(&mut ex, "ex", Value::Bytes(msg.clone().into_bytes()));
            put(&mut ex, "root-ex", Value::Bytes(msg.into_bytes()));
            put(&mut ex, "status", status(&["eval-error"]));
            host.emit(ex);
            done(host, Dict::new(), &[]);
        }
        Stop::Interrupted => end_with(host, "interrupted", None),
        Stop::Steps => end_with(host, "steps", Some("step budget exhausted\n")),
        Stop::NoMem => end_with(host, "no-mem", Some("out of memory\n")),
        Stop::NamespaceNotFound => done(host, Dict::new(), &["error", "namespace-not-found"]),
    }
}

/// An `err` line, if given, then one last reply whose status is `done` and how the eval stopped (as nREPL sends
/// `["done", "interrupted"]`).
fn end_with(host: &mut dyn OpHost, why: &str, err: Option<&str>) {
    if let Some(e) = err {
        let mut d = Dict::new();
        put(&mut d, "err", bytes(e));
        host.emit(d);
    }
    done(host, Dict::new(), &[why]);
}

fn op_completions<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) {
    let Some(mut sess) = resolve(sessions, eval, req, host) else {
        return;
    };
    let prefix = text(req.msg, "prefix").unwrap_or("");
    let found = eval.completions(sess.get(), prefix, text(req.msg, "ns"));
    sess.finish(eval);
    let list = found
        .into_iter()
        .map(|c| {
            let mut d = Dict::new();
            put(&mut d, "candidate", Value::Bytes(c.candidate.into_bytes()));
            if let Some(ns) = c.ns {
                put(&mut d, "ns", Value::Bytes(ns.into_bytes()));
            }
            put(&mut d, "type", Value::Bytes(c.kind.into_bytes()));
            Value::Dict(d)
        })
        .collect();
    let mut d = Dict::new();
    put(&mut d, "completions", Value::List(list));
    done(host, d, &[]);
}

fn op_lookup<E: Evaluator>(
    sessions: &mut Sessions<E::Session>,
    eval: &mut E,
    req: &Request<'_>,
    host: &mut dyn OpHost,
) {
    let Some(sym) = text(req.msg, "sym") else {
        return error(host, "no-sym");
    };
    let Some(mut sess) = resolve(sessions, eval, req, host) else {
        return;
    };
    let found = eval.lookup(sess.get(), sym, text(req.msg, "ns"));
    sess.finish(eval);
    let mut d = Dict::new();
    let extra: &[&str] = match found {
        Some(pairs) => {
            let mut info = Dict::new();
            for (k, v) in pairs {
                info.insert(k.into_bytes(), Value::Bytes(v.into_bytes()));
            }
            put(&mut d, "info", Value::Dict(info));
            &[]
        }
        // No `info` key at all: CIDER takes any dict there, even an empty one, for a symbol it found (proof's
        // `lookup.lookup-unknown`).
        None => &["no-info"],
    };
    done(host, d, extra);
}

// ---- helpers ----

fn session_error(e: &SessionError) -> &'static str {
    match e {
        SessionError::NoMem => "no-mem",
        SessionError::Other(_) => "session-error",
    }
}

/// The field `key` as UTF-8 text.
fn text<'m>(msg: &'m Dict, key: &str) -> Option<&'m str> {
    match msg.get(key.as_bytes())? {
        Value::Bytes(b) => core::str::from_utf8(b).ok(),
        _ => None,
    }
}

fn bytes(s: &str) -> Value {
    Value::Bytes(s.as_bytes().to_vec())
}

fn put(d: &mut Dict, key: &str, v: Value) {
    d.insert(key.as_bytes().to_vec(), v);
}

fn status(items: &[&str]) -> Value {
    Value::List(items.iter().map(|s| bytes(s)).collect())
}

/// The op's last reply: `fields` plus `status` of `extra` and `done`.
fn done(host: &mut dyn OpHost, mut fields: Dict, extra: &[&str]) {
    let mut st: Vec<&str> = vec!["done"];
    st.extend_from_slice(extra);
    put(&mut fields, "status", status(&st));
    host.emit(fields);
}

/// The op's last reply for an error: status `done`, `error` and `why`.
fn error(host: &mut dyn OpHost, why: &str) {
    done(host, Dict::new(), &["error", why]);
}
