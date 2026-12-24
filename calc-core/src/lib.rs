//! calc-core: the shared no_std language + editor core of the pocket Clojure machine.
//!
//! Contract: docs/CONTRACTS.md. This file is frozen for Phase 1 — lanes own the submodules.
#![no_std]
// Never-crash contract (docs/CONTRACTS.md §18.12, PLI-13): code an app or the REPL can reach never panics.
// A site that cannot fail carries `#[allow(clippy::…, reason = "audited: …")]`. Tests may panic.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

extern crate alloc;

// std exists on every target except bare metal. Only `mem` uses it (the std-host scope, §18.3);
// the rest of the crate stays no_std on every target.
#[cfg(any(test, not(target_os = "none")))]
extern crate std;

pub mod about;
pub mod app;
pub mod calc_view;
pub mod calculator;
pub mod cells;
pub mod clojure_app;
pub mod corelib;
pub mod declared_keys;
pub mod destructure;
pub mod editor;
pub mod env;
pub mod eval;
pub mod eval_service;
pub mod expand;
pub mod forms;
pub(crate) mod hashidx;
pub mod host;
pub mod image;
pub mod install;
pub mod keys;
pub mod link;
pub mod native;
pub mod lazy;
pub mod mem;
pub mod motion;
pub mod needs;
pub mod ns;
pub mod numbers;
pub mod palette16;
pub mod prefs;
pub mod prelude;
pub mod printer;
#[cfg(feature = "profile")]
pub mod prof;
pub mod reader;
pub mod regex;
pub mod seq;
pub mod services;
pub mod shell;
pub mod song_text;
pub mod store;
pub mod syntax_quote;
pub mod tokens;
pub mod transcript;
pub mod user_macros;
pub mod value;
pub mod view;
pub mod views;
pub mod vm;
pub mod wheel;

use alloc::string::String;
use core::fmt;

pub use editor::{Editor, Entry, Hint, Shown, View, ViewMode, keys_for, parse_notation};
pub use env::{Env, Namespace};
pub use eval::{Cx, Flow, eval};
pub use keys::{Action, EncoderEvent, Input, Key};
pub use printer::print;
pub use reader::{read, read_in};
pub use services::{
    Date, DeviceInfo, HostDone, HostError, HostEvent, HostOp, IoError, IoOp, MemoryServices, PinMode, SERVICES_VERSION, SaveError, Services,
    StoreWrite,
};
pub use transcript::{Step, parse_steps};
pub use value::{
    Arity, Closure, Decimal, Form, Frame, Gc, Locals, Name, Ratio, Slice, Text, Value, Var,
};

/// Every failure the language layer can report. Never a panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The text is not exactly one well-formed form (unbalanced parens, bad token, empty, trailing input).
    Read(String),
    /// The form is well-formed but cannot be evaluated (unbound symbol, wrong type, not a function).
    Eval(String),
    /// The heap meter's low flag stopped the form, or a fallible reservation was refused
    /// (docs/CONTRACTS.md §18, S-104). Static: making, cloning, printing it allocates nothing.
    OutOfMemory,
    /// The eval stack-cost budget (`MAX_EVAL_DEPTH`) was exceeded (§11.3, §18, S-104). Static.
    StackOverflow,
}

impl Error {
    /// The kind name used by transcripts (`expect_error`): `"read"`, `"eval"`, `"oom"` or `"stack"`.
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Read(_) => "read",
            Error::Eval(_) => "eval",
            Error::OutOfMemory => "oom",
            Error::StackOverflow => "stack",
        }
    }

    /// The start of the Display text of every error of `kind`, so a harness can check an output
    /// line `!! <text>` against `expect_error` (§18.6): `"read"` → `"read error:"`, `"eval"` →
    /// `"eval error:"`, `"oom"` → `"out of memory"`, `"stack"` → `"stack overflow"`. `None` for an
    /// unknown kind.
    pub fn line_prefix(kind: &str) -> Option<&'static str> {
        match kind {
            "read" => Some("read error:"),
            "eval" => Some("eval error:"),
            "oom" => Some("out of memory"),
            "stack" => Some("stack overflow"),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Read(m) => write!(f, "read error: {m}"),
            Error::Eval(m) => write!(f, "eval error: {m}"),
            Error::OutOfMemory => f.write_str("out of memory"),
            Error::StackOverflow => f.write_str("stack overflow"),
        }
    }
}

pub type Result<T> = core::result::Result<T, Error>;

/// read → eval → print in one call. Convenience used by the editor, host and firmware.
pub fn rep(input: &str, env: &Env) -> Result<String> {
    mem::rearm(); // once per top-level entry, before read (CONTRACTS §18.4)
    let form = read(input)?;
    let value = eval(&form, env)?;
    Ok(print(&value))
}
