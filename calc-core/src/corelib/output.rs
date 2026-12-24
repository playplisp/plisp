//! Printing (CADR-0129): `print` `println` `pr` `prn` `newline` `flush` and the `-str` forms. The
//! text goes to the innermost `with-out-str`, else to the hook of the `Env` (`Env::set_out`), else
//! nowhere. The caps of the printer apply to a collection, not to a string.
use super::{CoreFn, arity_err, text};
use crate::eval::Cx;
use crate::{Result, Value, mem, printer};
use alloc::string::String;

/// `args` with a space between them. Not `readable`: as `print` writes them, strings bare.
fn line(cx: &mut Cx<'_>, args: &[Value], readable: bool, end: bool) -> Result<String> {
    let mut out = String::new();
    for (i, a) in args.iter().enumerate() {
        cx.step()?;
        if i > 0 {
            mem::reserve_str(&mut out, 1)?;
            out.push(' ');
        }
        match a {
            Value::Str(s) if !readable => {
                mem::reserve_str(&mut out, s.len())?;
                out.push_str(s);
            }
            a => {
                text::realized(cx, a)?;
                let t = printer::print_with(a, !readable, cx.env().print_caps());
                mem::reserve_str(&mut out, t.len())?;
                out.push_str(&t);
            }
        }
    }
    if end {
        mem::reserve_str(&mut out, 1)?;
        out.push('\n');
    }
    Ok(out)
}

macro_rules! row {
    ($name:literal, $readable:literal, $end:literal) => {
        CoreFn {
            name: $name,
            f: |cx, args| {
                let t = line(cx, args, $readable, $end)?;
                cx.env().print(&t)?;
                Ok(Value::Nil)
            },
        }
    };
    (str $name:literal, $readable:literal, $end:literal) => {
        CoreFn {
            name: $name,
            f: |cx, args| {
                let t = line(cx, args, $readable, $end)?;
                mem::check(t.len())?;
                Ok(Value::string(&t))
            },
        }
    };
}

/// The founding run's easter egg: `(thank "you")` gives this line with `{}` replaced by `'you'`.
/// Shared, so the backers card can match it word for word.
#[cfg(not(feature = "unbranded"))]
pub const THANKS: &str = "Thank '{}' for supporting p'lisp's founding run!";
/// The unbranded build (PLI-75) keeps the egg but not the name.
#[cfg(feature = "unbranded")]
pub const THANKS: &str = "Thank '{}' for your support!";

/// `(thank)`: "Thank you for supporting …"; `(thank "Ada")`: "Thank 'Ada' for …";
/// `(thank "Ada" "Bo" "Cy")`: "Thank 'Ada', 'Bo' and 'Cy' for …". Each name shows as `print` shows
/// it. The Calculator shows only a result, not printed text, so the line is the result: a symbol,
/// so that it shows bare, with no quotes. Not in the reference list (`calc-core/tests/clojure_support.rs`).
fn thank(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let (before, after) = THANKS.split_once("'{}'").unwrap_or((THANKS, ""));
    let mut t = String::new();
    mem::reserve_str(&mut t, before.len() + after.len() + 3)?;
    t.push_str(before);
    if args.is_empty() {
        t.push_str("you");
    }
    let n = args.len();
    for (i, a) in args.iter().enumerate() {
        let name = line(cx, core::slice::from_ref(a), false, false)?;
        let sep = match (i, n - i) {
            (0, _) => "",
            (_, 1) => " and ",
            _ => ", ",
        };
        mem::reserve_str(&mut t, sep.len() + name.len() + 2)?;
        t.push_str(sep);
        t.push('\'');
        t.push_str(&name);
        t.push('\'');
    }
    t.push_str(after);
    mem::check(t.len())?;
    Ok(Value::symbol(&t))
}

pub const FNS: &[CoreFn] = &[
    CoreFn { name: "thank", f: thank },
    row!("print", false, false),
    row!("println", false, true),
    row!("pr", true, false),
    row!("prn", true, true),
    row!(str "print-str", false, false),
    row!(str "println-str", false, true),
    row!(str "prn-str", true, true),
    CoreFn {
        name: "newline",
        f: |cx, args| match args {
            [] => cx.env().print("\n").map(|()| Value::Nil),
            _ => Err(arity_err("newline", args.len())),
        },
    },
    // The text goes out as it is printed.
    CoreFn {
        name: "flush",
        f: |_cx, args| match args {
            [] => Ok(Value::Nil),
            _ => Err(arity_err("flush", args.len())),
        },
    },
];
