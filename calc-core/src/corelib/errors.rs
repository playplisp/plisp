//! Exceptions (CADR-0130): `throw` `ex-info` `ex-message` `ex-data` `ex-cause`, the constructors
//! (`Exception.`) and `.getMessage` / `.getCause`. `try` is `forms::effects`.
//!
//! A thrown value travels beside its error: the error is `Error::Eval` with the message, as any
//! other, and the `Env` keeps the value until a `catch` takes it (`throw_value`, `caught`).
use super::{CoreFn, arity_err};
use crate::env::Env;
use crate::eval::Cx;
use crate::seq::type_name;
use crate::value::{Ex, Obj};
use crate::{Error, Gc, Result, Value, mem, printer};
use alloc::format;
use alloc::string::{String, ToString};

/// A class: its name, its package, and the class above it.
pub struct Class {
    pub name: &'static str,
    package: &'static str,
    parent: &'static str,
}

const fn class(name: &'static str, package: &'static str, parent: &'static str) -> Class {
    Class { name, package, parent }
}

const LANG: &str = "java.lang.";
const CLJ: &str = "clojure.lang.";
pub const CLASSES: &[Class] = &[
    class("Throwable", LANG, ""),
    class("Exception", LANG, "Throwable"),
    class("Error", LANG, "Throwable"),
    class("AssertionError", LANG, "Error"),
    class("RuntimeException", LANG, "Exception"),
    class("ExceptionInfo", CLJ, "RuntimeException"),
    class("ArithmeticException", LANG, "RuntimeException"),
    class("ClassCastException", LANG, "RuntimeException"),
    class("IllegalArgumentException", LANG, "RuntimeException"),
    class("NumberFormatException", LANG, "IllegalArgumentException"),
    class("ArityException", CLJ, "IllegalArgumentException"),
    class("IllegalStateException", LANG, "RuntimeException"),
    class("IndexOutOfBoundsException", LANG, "RuntimeException"),
    class("StringIndexOutOfBoundsException", LANG, "IndexOutOfBoundsException"),
    class("NullPointerException", LANG, "RuntimeException"),
    class("UnsupportedOperationException", LANG, "RuntimeException"),
    class("InterruptedException", LANG, "Exception"),
    class("IOException", "java.io.", "Exception"),
    class("FileNotFoundException", "java.io.", "IOException"),
    // Never matched: the stack and memory guards cannot be caught.
    class("StackOverflowError", LANG, "Error"),
    class("OutOfMemoryError", LANG, "Error"),
];

/// The class a `catch` names, with its package or without (`ExceptionInfo` too, which Clojure has
/// only after an import).
pub fn find_class(name: &str) -> Option<&'static Class> {
    CLASSES
        .iter()
        .find(|c| c.name == name || name.strip_prefix(c.package) == Some(c.name))
}

fn is_a(mut name: &'static str, class: &Class) -> bool {
    loop {
        if name == class.name {
            return true;
        }
        match find_class(name) {
            Some(c) if !c.parent.is_empty() => name = c.parent,
            _ => return false,
        }
    }
}

/// What a `catch` clause takes: every exception (`:default`), or a class.
pub fn catches(class: Option<&'static Class>, v: &Value) -> bool {
    match (class, ex(v)) {
        (None, Some(_)) => true,
        (Some(c), Some(e)) => is_a(e.class, c),
        (_, None) => false,
    }
}

fn ex(v: &Value) -> Option<&Ex> {
    match v {
        Value::Obj(o) => match &**o {
            Obj::Ex(e) => Some(e),
            Obj::Regex(_) | Obj::Place(_) | Obj::Chunk(_) | Obj::Inst(_) => None,
        },
        _ => None,
    }
}

pub(crate) fn make(class: &'static str, message: Value, data: Value, cause: Value) -> Result<Value> {
    mem::check(core::mem::size_of::<Obj>() + 16)?;
    Ok(Value::Obj(Gc::new(Obj::Ex(Ex { class, message, data, cause }))))
}

/// The class of an error of the language's own, from its message.
fn class_of(m: &str) -> &'static str {
    let starts = |t: &[&str]| t.iter().any(|t| m.starts_with(t));
    if starts(&["\u{F7} by zero", "integer overflow", "too big"]) {
        "ArithmeticException"
    } else if starts(&["Wrong number of args"]) {
        "ArityException"
    } else if starts(&["java.lang.NullPointerException", "Cannot cast nil", "nil cannot be cast"]) {
        "NullPointerException"
    } else if m.contains("cannot be cast to") || m.ends_with("expects numbers") || m == "not a function" {
        "ClassCastException"
    } else if starts(&["String index out of range"]) {
        "StringIndexOutOfBoundsException"
    } else if m.contains("out of bounds") {
        "IndexOutOfBoundsException"
    } else if starts(&["Can't pop"]) {
        "IllegalStateException"
    } else if starts(&["Unable to resolve", "No such"]) {
        "RuntimeException"
    } else {
        "IllegalArgumentException"
    }
}

/// True for what no `catch` takes and no `finally` runs for: the guards, cancel, and a `recur`
/// in the wrong place (an error of the program's text, which Clojure finds before it runs).
pub fn uncatchable(env: &Env, e: &Error) -> bool {
    match e {
        Error::OutOfMemory | Error::StackOverflow => true,
        // a program may throw the same words
        Error::Eval(m) if env.hooks().thrown.borrow().as_ref().is_some_and(|t| is_it(t, m)) => false,
        Error::Eval(m) => m == "cancelled" || m == crate::eval::RECUR_NOT_TAIL,
        Error::Read(_) => false,
    }
}

/// The exception value of `e`: the one thrown, or a new one for an error of the language's own.
pub fn caught(env: &Env, e: &Error) -> Result<Value> {
    let m = match e {
        Error::Eval(m) => m,
        Error::Read(m) => return message_ex("RuntimeException", m),
        other => return Err(other.clone()),
    };
    if let Some(t) = env.hooks().thrown.borrow().as_ref()
        && is_it(t, m)
    {
        return Ok(t.1.clone());
    }
    match m.as_str() {
        // the calculator's own words, and Clojure's
        "\u{F7} by zero" => message_ex("ArithmeticException", "Divide by zero"),
        "java.lang.NullPointerException" => make("NullPointerException", Value::Nil, Value::Nil, Value::Nil),
        m => message_ex(class_of(m), m),
    }
}

/// True if `m` is the text that was made with the thrown value `t`: the same block of memory, for
/// an error moves on the way but its text does not, and the same words.
fn is_it(t: &(usize, Value), m: &str) -> bool {
    t.0 == m.as_ptr() as usize && text_of(&t.1) == m
}

/// An exception of `class` with no message, made even when `mem` refuses (`*e` after a guard
/// stopped the program: the guard has freed what it used by then).
pub(crate) fn bare(class: &'static str) -> Value {
    Value::Obj(Gc::new(Obj::Ex(Ex { class, message: Value::Nil, data: Value::Nil, cause: Value::Nil })))
}

fn message_ex(class: &'static str, m: &str) -> Result<Value> {
    mem::check(m.len() + 16)?;
    make(class, Value::string(m), Value::Nil, Value::Nil)
}

/// The message of an exception as an error line shows it: its class if it has none.
fn text_of(v: &Value) -> &str {
    match ex(v) {
        Some(Ex { message: Value::Str(m), .. }) if !m.is_empty() => m,
        Some(e) => e.class,
        None => "",
    }
}

/// The error of throwing `v`.
pub fn throw_value(env: &Env, v: Value) -> Error {
    let mut m = String::new();
    if mem::reserve_str(&mut m, text_of(&v).len()).is_err() {
        return Error::OutOfMemory;
    }
    m.push_str(text_of(&v));
    let old = env.hooks().thrown.replace(Some((m.as_ptr() as usize, v)));
    drop(old);
    Error::Eval(m)
}

/// `(str e)`: the class, the message and the data.
pub fn describe(cx: &mut Cx<'_>, e: &Ex) -> Result<String> {
    let package = find_class(e.class).map_or("", |c| c.package);
    let mut s = format!("{package}{}", e.class);
    if let Value::Str(m) = &e.message {
        mem::reserve_str(&mut s, m.len() + 2)?;
        s.push_str(": ");
        s.push_str(m);
    }
    if !matches!(e.data, Value::Nil) {
        crate::seq::realize_for_print(cx, &e.data)?;
        let d = printer::print(&e.data);
        mem::reserve_str(&mut s, d.len() + 1)?;
        s.push(' ');
        s.push_str(&d);
    }
    Ok(s)
}

fn throw(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [v] = args else {
        return Err(arity_err("throw", args.len()));
    };
    if ex(v).is_none() {
        return Err(match v {
            Value::Nil => Error::Eval("java.lang.NullPointerException".to_string()),
            v => cast(v, "java.lang.Throwable"),
        });
    }
    Err(throw_value(cx.env(), core::mem::replace(v, Value::Nil)))
}

fn cast(v: &Value, to: &str) -> Error {
    Error::Eval(format!("{} cannot be cast to {to}", type_name(v)))
}

fn message_arg(v: &Value) -> Result<Value> {
    match v {
        Value::Nil | Value::Str(_) => Ok(v.clone()),
        v => Err(cast(v, "java.lang.String")),
    }
}

fn cause_arg(v: &Value) -> Result<Value> {
    match v {
        Value::Nil => Ok(Value::Nil),
        v if ex(v).is_some() => Ok(v.clone()),
        v => Err(cast(v, "java.lang.Throwable")),
    }
}

fn ex_info(_cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (m, d, c) = match args {
        [m, d] => (m, d, Value::Nil),
        [m, d, c] => (m, d, cause_arg(c)?),
        _ => return Err(arity_err("ex-info", args.len())),
    };
    let d = match d {
        Value::Map(_) => d.clone(),
        Value::Nil => Value::map(Default::default())?,
        d => return Err(cast(d, "clojure.lang.IPersistentMap")),
    };
    make("ExceptionInfo", message_arg(m)?, d, c)
}

fn construct(class: &'static str, args: &[Value]) -> Result<Value> {
    match args {
        [] => make(class, Value::Nil, Value::Nil, Value::Nil),
        [m] => make(class, message_arg(m)?, Value::Nil, Value::Nil),
        [m, c] => make(class, message_arg(m)?, Value::Nil, cause_arg(c)?),
        _ => Err(Error::Eval(format!("No matching ctor found for class {class}"))),
    }
}

/// A row that reads one field of an exception; `nil` for anything else.
macro_rules! field {
    ($name:literal, $f:ident) => {
        CoreFn {
            name: $name,
            f: |_cx, args| match args {
                [v] => Ok(ex(v).map_or(Value::Nil, |e| e.$f.clone())),
                _ => Err(arity_err($name, args.len())),
            },
        }
    };
}

/// The same as a method: an error for anything else.
macro_rules! method {
    ($name:literal, $f:ident) => {
        CoreFn {
            name: $name,
            f: |_cx, args| match args {
                [v] => match ex(v) {
                    Some(e) => Ok(e.$f.clone()),
                    None => Err(no_method(&$name[1..], v)),
                },
                _ => Err(arity_err($name, args.len())),
            },
        }
    };
}

fn no_method(name: &str, v: &Value) -> Error {
    Error::Eval(match v {
        Value::Nil => "java.lang.NullPointerException".to_string(),
        v => format!("No matching method {name} found for class {}", type_name(v)),
    })
}

macro_rules! ctor {
    ($name:literal) => {
        CoreFn {
            name: concat!($name, "."),
            f: |_cx, args| construct($name, args),
        }
    };
}

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "throw", f: throw },
    CoreFn { name: "ex-info", f: ex_info },
    field!("ex-message", message),
    field!("ex-data", data),
    field!("ex-cause", cause),
    method!(".getMessage", message),
    method!(".getCause", cause),
    ctor!("Throwable"),
    ctor!("Exception"),
    ctor!("Error"),
    ctor!("AssertionError"),
    ctor!("RuntimeException"),
    ctor!("ArithmeticException"),
    ctor!("ClassCastException"),
    ctor!("IllegalArgumentException"),
    ctor!("NumberFormatException"),
    ctor!("IllegalStateException"),
    ctor!("IndexOutOfBoundsException"),
    ctor!("NullPointerException"),
    ctor!("UnsupportedOperationException"),
];
