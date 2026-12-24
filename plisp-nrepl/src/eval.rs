//! The evaluator seam (frozen by LIB1-N0; S-507, S-510).
//!
//! The core never names a p'lisp crate. Each host implements `Evaluator`: `plisp-embed` over a `Plisp` instance,
//! `plisp-cli` over its REPL, the device over its own evaluator (later batches). Every eval runs inside the host's
//! limits (step budget, heap cap; CADR-0231 §4).
use alloc::string::String;
use alloc::vec::Vec;

/// Which output stream text goes to (`out` or `err` replies).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

/// What the evaluator may use during one eval: one object, so the core can give it the transport, the gate and the
/// backlog behind a single borrow.
pub trait EvalHost {
    /// Text the code printed. The core sends each call as an `out` or `err` reply at once.
    fn print(&mut self, stream: Stream, text: &str);

    /// Call from the cancel hook (every 256 steps). True means an `interrupt` for this session arrived: stop the eval
    /// and return `Stop::Interrupted`. It never re-enters the evaluator.
    fn interrupted(&mut self) -> bool;
}

/// How an eval ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Every form ran.
    Done,
    /// A form raised an error: its message (`ex` and `err` replies, status `eval-error`).
    Error(String),
    /// `interrupt` stopped it (status `interrupted`).
    Interrupted,
    /// The step budget stopped it (status `steps`, a p'lisp extension).
    Steps,
    /// The heap cap stopped it (status `no-mem`, a p'lisp extension).
    NoMem,
    /// The request named a namespace (`ns`) that does not exist; nothing ran (status `error` and
    /// `namespace-not-found`, which CIDER, Conjure and vim-fireplace use to load the buffer's `ns` form first).
    NamespaceNotFound,
}

/// The result of one `eval` or `load-file`. Printed output streams during the eval (`EvalHost::print`); the
/// `value` replies are sent when the eval returns, one per finished form, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalOutcome {
    /// The printed value of each top-level form that finished, in order (one `value` reply each).
    pub values: Vec<String>,
    /// The session's current namespace after the eval (the `ns` field).
    pub ns: String,
    pub stop: Stop,
}

/// A file for `load-file`: its name and path as the client sent them (for error messages only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo<'a> {
    pub name: Option<&'a str>,
    pub path: Option<&'a str>,
}

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub candidate: String,
    pub ns: Option<String>,
    /// `function`, `macro`, `var`, `namespace`, `special-form`, `keyword`.
    pub kind: String,
}

/// Why a session could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    /// The host has no room for another session (its heap cap).
    NoMem,
    Other(String),
}

/// What a host gives the nREPL core.
pub trait Evaluator {
    /// One nREPL session's evaluator state: its current namespace, `*1`–`*3`, `*e`. Opaque to the core.
    type Session;

    /// A fresh session (`clone` with no `session`).
    fn open_session(&mut self) -> Result<Self::Session, SessionError>;

    /// A copy of `from` (`clone` with a `session`): the same namespace and bindings.
    fn clone_session(&mut self, from: &Self::Session) -> Result<Self::Session, SessionError>;

    /// The session is closed; free what it holds.
    fn close_session(&mut self, session: Self::Session) {
        let _ = session;
    }

    /// Read and evaluate every form in `code`, in `ns` when given, printing through `host`. `file` is set for
    /// `load-file`.
    fn eval(
        &mut self,
        session: &mut Self::Session,
        code: &str,
        ns: Option<&str>,
        file: Option<&FileInfo<'_>>,
        host: &mut dyn EvalHost,
    ) -> EvalOutcome;

    /// Symbols that start with `prefix`, seen from `ns` (or the session's namespace).
    fn completions(
        &mut self,
        session: &Self::Session,
        prefix: &str,
        ns: Option<&str>,
    ) -> Vec<Completion>;

    /// What is known about `sym`: `name`, `ns`, `doc`, `arglists-str` and so on, as key and value pairs; `None` when
    /// it does not resolve.
    fn lookup(
        &mut self,
        session: &Self::Session,
        sym: &str,
        ns: Option<&str>,
    ) -> Option<Vec<(String, String)>>;

    /// The `versions` map of `describe`: `("plisp", "0.1.0")` and the like.
    fn versions(&self) -> Vec<(String, String)>;
}
