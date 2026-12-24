//! The printer (`pr-str`). Owned by lane R (bullet 2). Contract: docs/CONTRACTS.md §11.2 and, for
//! strings, keywords, symbols, maps, sets and lazy seqs, §17.2 (CLJ1-T3).
use crate::value::{LazyState, Obj};
use crate::{Value, mem};
use alloc::string::String;
use core::fmt::Write;

/// Containers nested deeper than this print as `#`, like Clojure's `*print-level*`. Bounds the
/// printer's stack use however deep a runtime value is.
pub const MAX_PRINT_DEPTH: usize = 64;

/// Output longer than this many chars is cut: the first `MAX_PRINT_CHARS - 3` chars, then `...`
/// (total exactly `MAX_PRINT_CHARS`). Output of exactly `MAX_PRINT_CHARS` chars is printed whole.
/// The walk stops as soon as the output passes the cap, so printing is O(cap) even for a shared
/// DAG whose full text would be astronomically long. The cap counts UTF-8 bytes: all text is
/// ASCII except the contents of strings, keywords and symbols (§17.1), and a cut always falls on
/// a char boundary, so a non-ASCII string may end a few bytes earlier.
pub const MAX_PRINT_CHARS: usize = 1024;

/// The largest char boundary of `s` at or below `n`.
fn floor_boundary(s: &str, n: usize) -> usize {
    let mut i = n.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// `String::truncate` that never panics: cuts at the char boundary at or below `n`.
fn truncate_at(s: &mut String, n: usize) {
    let i = floor_boundary(s, n);
    s.truncate(i);
}

/// At-hops followed between two items before the printer gives up: the one cap every reader of
/// a lazy seq uses (`value::MAX_HOPS`, CLJ1-CF1 part 4).
use crate::value::MAX_HOPS;

/// A `String` that stops accepting text once it holds more than `MAX_PRINT_CHARS` bytes, or once
/// `mem` refuses it room (`oom`): the text so far is then ended with `...` like an over-cap one.
/// Every growth goes through `mem::reserve_str` (CONTRACTS §18.4, §18.5).
struct Out {
    s: String,
    oom: bool,
    /// A write was clipped inside a multi-byte char below the cap: the text ends with `...`.
    cut: bool,
    /// The walk met an unrealised lazy cell and wrote `...` (§17.2): write nothing more.
    stop: bool,
    /// Strings and characters as they are (`print`), not as the reader reads them (`pr`).
    bare: bool,
    /// Items shown per collection before `...` (`*print-length*`); `usize::MAX` for all.
    length: usize,
    /// Bytes of text before the output is cut: `MAX_PRINT_CHARS`, or no cap for `print_code`.
    cap: usize,
    /// `*print-namespace-maps*` (`Caps::ns_maps`).
    ns_maps: bool,
}

/// `*print-length*` and `*print-level*` (CADR-0166 Decision 6), read by the print rows from the
/// `Env` (`Env::print_caps`). `None` is no cap: the printer keeps its own (DIVERGENCES 25).
#[derive(Clone, Copy, Default)]
pub struct Caps {
    pub length: Option<usize>,
    pub level: Option<usize>,
    /// `*print-namespace-maps*`: a map whose keys all share one namespace prints as `#:ns{…}`.
    pub ns_maps: bool,
}

impl Out {
    fn over(&self) -> bool {
        self.oom || self.cut || self.stop || self.s.len() > self.cap
    }
    /// Room for `n` more bytes, or stop accepting text.
    fn room(&mut self, n: usize) -> bool {
        if self.oom {
            return false;
        }
        if mem::reserve_str(&mut self.s, n).is_err() {
            self.oom = true;
            return false;
        }
        true
    }
    fn push(&mut self, c: char) {
        if !self.over() && self.room(c.len_utf8()) {
            self.s.push(c);
        }
    }
    /// A BigInt's `Display` makes a temporary (infallible inside num-bigint): ask `mem` first
    /// (`display_temp`), and stop if it refuses. Nothing is asked once the output is over.
    fn digits_fit(&mut self, bits: u64) -> bool {
        if self.over() {
            return false;
        }
        if mem::check(display_temp(bits)).is_err() {
            self.oom = true;
            return false;
        }
        true
    }
}

/// Bytes of the temporaries `Display` of a `bits`-bit integer makes (num-bigint's divide and
/// conquer: the digit buffer, the string, several quotient copies and its power cache). Fitted
/// to the measured peak (MS9, 64-bit host): 4001 bits 5.9 KB, 8001 bits 10.8 KB, 16283 bits
/// 27.5 KB, 16384 bits 27.5 KB; `7/4` bytes per bit + 1 KB covers them all. The earlier
/// estimate (two bytes per digit + the limbs, 11.9 KB at the cap) let a print run ~15 KB past
/// the ceiling. One estimate shared by the printer and the snapshot encoder.
pub(crate) fn display_temp(bits: u64) -> usize {
    (bits.saturating_mul(7) / 4) as usize + 1024
}

impl Write for Out {
    fn write_str(&mut self, t: &str) -> core::fmt::Result {
        // After `...` (stop), a cut, a refusal or the cap, nothing more is written.
        if self.over() {
            return Ok(());
        }
        // Clip to the room left (cap + 1 bytes in all), so no over-cap copy is ever made. A clip
        // inside a multi-byte char moves down to its start; then mark the output over, so that
        // no shorter text after it fills the gap.
        let room = self.cap.saturating_add(1).saturating_sub(self.s.len());
        let end = floor_boundary(t, room);
        let clipped = end < t.len();
        let t = &t[..end];
        if self.room(t.len()) {
            self.s.push_str(t);
        }
        if clipped {
            self.cut = true;
        }
        Ok(())
    }
}

/// The `...` of a collection cut by `*print-length*`, after the separator `sep` (none before
/// the first item).
#[cold]
#[inline(never)]
fn more(out: &mut Out, sep: &str) {
    let _ = out.write_str(sep);
    let _ = out.write_str("...");
}

fn seq(out: &mut Out, open: char, items: &[Value], close: char, depth: usize) {
    if depth >= MAX_PRINT_DEPTH {
        out.push('#');
        return;
    }
    out.push(open);
    for (i, v) in items.iter().enumerate() {
        if out.over() {
            return;
        }
        if i >= out.length {
            more(out, if i > 0 { " " } else { "" });
            break;
        }
        if i > 0 {
            out.push(' ');
        }
        write_value(out, v, depth + 1);
    }
    out.push(close);
}

/// The namespace every key of a map shares, as `*print-namespace-maps*` lifts it: each key a
/// keyword or a symbol with a namespace, all the same one. `None` for an empty map.
fn common_ns(entries: &[(Value, Value)]) -> Option<&str> {
    let mut ns = None;
    for (k, _) in entries {
        let (Value::Keyword(t) | Value::Symbol(t)) = k else {
            return None;
        };
        let (Some(q), _) = crate::value::split_ns(t) else {
            return None;
        };
        match ns {
            None => ns = Some(q),
            Some(n) if n == q => {}
            Some(_) => return None,
        }
    }
    ns
}

/// `#:ns{:a 1, b 2}`: a map whose keys share the namespace `ns` (`common_ns`), with it lifted.
#[cold]
#[inline(never)]
fn ns_map(out: &mut Out, entries: &[(Value, Value)], depth: usize) {
    let Some(ns) = common_ns(entries) else { return };
    let _ = out.write_str("#:");
    let _ = out.write_str(ns);
    out.push('{');
    for (i, (k, v)) in entries.iter().enumerate() {
        if out.over() {
            return;
        }
        if i >= out.length {
            more(out, if i > 0 { ", " } else { "" });
            break;
        }
        if i > 0 {
            let _ = out.write_str(", ");
        }
        if let Value::Keyword(t) | Value::Symbol(t) = k {
            if matches!(k, Value::Keyword(_)) {
                out.push(':');
            }
            let _ = out.write_str(crate::value::split_ns(t).1);
        }
        out.push(' ');
        write_value(out, v, depth + 1);
    }
    out.push('}');
}

/// A character as its literal: `\a`, `\newline`.
pub(crate) fn char_text(c: char, out: &mut impl Write) -> core::fmt::Result {
    out.write_char('\\')?;
    match u32::from(c) {
        8 => out.write_str("backspace"),
        9 => out.write_str("tab"),
        10 => out.write_str("newline"),
        12 => out.write_str("formfeed"),
        13 => out.write_str("return"),
        32 => out.write_str("space"),
        _ => out.write_char(c),
    }
}

fn write_value(out: &mut Out, value: &Value, depth: usize) {
    // Writing to `Out` cannot fail.
    let _ = match value {
        Value::Nil => out.write_str("nil"),
        Value::Bool(b) => write!(out, "{b}"),
        Value::Int(n) => write!(out, "{n}"),
        Value::Double(d) => double_text(out, *d),
        Value::BigInt(b) => {
            if out.digits_fit(b.bits()) {
                write!(out, "{b}N")
            } else {
                Ok(())
            }
        }
        Value::Builtin(name) => write!(out, "#function[{name}]"),
        Value::Fn(c) => write!(out, "#function[{}]", c.label.as_deref().unwrap_or("fn")),
        Value::Var(v) => write!(out, "#'{}/{}", v.ns, v.name),
        Value::List(s) => {
            seq(out, '(', s.items(), ')', depth);
            Ok(())
        }
        Value::Vector(s) => {
            seq(out, '[', s.items(), ']', depth);
            Ok(())
        }
        Value::Ratio(r) => {
            if out.digits_fit(r.num.bits().max(r.den.bits())) {
                write!(out, "{}/{}", r.num, r.den)
            } else {
                Ok(())
            }
        }
        // Approximate decimals print the same digits; the "≈" is a screen glyph, not text.
        Value::Decimal(d) => {
            if out.digits_fit(d.unscaled.bits()) {
                decimal_text(out, &d.unscaled, d.scale);
            }
            Ok(())
        }
        // An atom counts as a container level, so a self-containing atom stops at the depth cap.
        Value::Atom(a) | Value::Transient(a) => {
            if depth >= MAX_PRINT_DEPTH {
                out.push('#');
                Ok(())
            } else {
                let _ = out.write_str(match value {
                    Value::Atom(_) => "#atom[",
                    _ => "#transient[",
                });
                match a.try_borrow() {
                    Ok(v) => write_value(out, &v, depth + 1),
                    Err(_) => out.push('#'),
                }
                out.write_str("]")
            }
        }
        Value::Char(c) if out.bare => {
            out.push(*c);
            Ok(())
        }
        Value::Char(c) => char_text(*c, out),
        Value::Str(s) if out.bare => out.write_str(s),
        Value::Str(s) => {
            string_text(out, s);
            Ok(())
        }
        Value::Keyword(k) => {
            out.push(':');
            out.write_str(k)
        }
        Value::Symbol(s) => out.write_str(s),
        Value::Map(m)
            if out.ns_maps
                && depth < MAX_PRINT_DEPTH
                && m.tag().is_none()
                && common_ns(m.entries()).is_some() =>
        {
            ns_map(out, m.entries(), depth);
            Ok(())
        }
        Value::Map(m) => {
            if depth >= MAX_PRINT_DEPTH {
                out.push('#');
                return;
            }
            // A record prints `#user.R{:a 1}` (CADR-0172).
            if let Some(t) = m.tag() {
                out.push('#');
                let _ = out.write_str(&t.name);
            }
            out.push('{');
            for (i, (k, v)) in m.entries().iter().enumerate() {
                if out.over() {
                    return;
                }
                if i >= out.length {
                    more(out, if i > 0 { ", " } else { "" });
                    break;
                }
                if i > 0 {
                    let _ = out.write_str(", ");
                }
                write_value(out, k, depth + 1);
                out.push(' ');
                write_value(out, v, depth + 1);
            }
            out.push('}');
            Ok(())
        }
        Value::Set(s) => {
            if depth >= MAX_PRINT_DEPTH {
                out.push('#');
                return;
            }
            let _ = out.write_str("#");
            seq(out, '{', s.items(), '}', depth);
            Ok(())
        }
        Value::Lazy(_) => {
            lazy_seq(out, value, depth);
            Ok(())
        }
        Value::Obj(_) if depth >= MAX_PRINT_DEPTH => out.write_str("#"),
        Value::Obj(o) => {
            match &**o {
                Obj::Regex(r) => regex_text(out, r.source()),
                Obj::Ex(e) => exception(out, e, depth),
                // Never a program's value (it is only an `At` cell's `coll`, CADR-0175).
                Obj::Chunk(_) => {
                    let _ = out.write_str("#chunk");
                }
                // Clojure prints `#object[user.T 0x1f "user.T@1f"]`; p'lisp has no addresses.
                Obj::Inst(i) => {
                    let _ = out.write_str("#object[");
                    let _ = out.write_str(&i.tag.name);
                    let _ = out.write_str("]");
                }
                // As an atom prints (`#atom[1]`): `#volatile[1]`, `#delay[1]`, and a delay not
                // yet forced as `#delay[pending]` (Clojure prints `#object[clojure.lang.Delay …]`).
                Obj::Place(p) => {
                    let pending = p.kind.get() != crate::value::PlaceKind::Volatile
                        && p.kind.get() != crate::value::PlaceKind::Done;
                    let _ = out.write_str(if p.kind.get() == crate::value::PlaceKind::Volatile {
                        "#volatile["
                    } else {
                        "#delay["
                    });
                    if pending {
                        let _ = out.write_str("pending");
                    } else {
                        match p.slot.try_borrow() {
                            Ok(v) => write_value(out, &v, depth + 1),
                            Err(_) => out.push('#'),
                        }
                    }
                    let _ = out.write_str("]");
                }
            }
            Ok(())
        }
    };
}

/// A pattern as its literal: a quote that has no backslash gets one.
fn regex_text(out: &mut Out, source: &str) {
    let _ = out.write_str("#\"");
    let mut escaped = false;
    for c in source.chars() {
        if c == '"' && !escaped {
            out.push('\\');
        }
        out.push(c);
        escaped = c == '\\' && !escaped;
    }
    out.push('"');
}

/// `#error {:cause "boom", :data {:a 1}}` (DIVERGENCES row 117).
fn exception(out: &mut Out, e: &crate::value::Ex, depth: usize) {
    let _ = out.write_str("#error {:cause ");
    let bare = core::mem::replace(&mut out.bare, false);
    write_value(out, &e.message, depth + 1);
    if !matches!(e.data, Value::Nil) {
        let _ = out.write_str(", :data ");
        write_value(out, &e.data, depth + 1);
    }
    out.bare = bare;
    out.push('}');
}

/// A string as `pr-str` prints it: in quotes, with `"`, `\`, newline and tab escaped (§17.2);
/// every other char as it is.
fn string_text(out: &mut Out, s: &str) {
    out.push('"');
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let esc = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\n' => "\\n",
            '\t' => "\\t",
            _ => continue,
        };
        if out.over() {
            return;
        }
        let _ = out.write_str(&s[start..i]);
        let _ = out.write_str(esc);
        start = i + c.len_utf8();
    }
    let _ = out.write_str(&s[start..]);
    out.push('"');
}

/// One item of a printer walk: a value, a map entry (printed `[k v]`), or one char of a string
/// (printed as a one-char string, §17.1).
enum Item {
    Val(Value),
    Entry(Value, Value),
    Char(char),
}

/// A lazy seq, cons cell or cursor, printed as a list. Walks realised cells only, never
/// realises: an unrealised (or running) cell writes `...` and stops the print (§17.2). Iterative,
/// so a long chain costs no stack; the char cap bounds the work.
fn lazy_seq(out: &mut Out, value: &Value, depth: usize) {
    if depth >= MAX_PRINT_DEPTH {
        out.push('#');
        return;
    }
    out.push('(');
    let mut coll = value.clone();
    let mut at = 0usize;
    // Items written so far.
    let mut shown = 0usize;
    loop {
        if out.over() {
            return;
        }
        let step = step(&mut coll, &mut at);
        let item = match step {
            Some(Some(item)) => item,
            Some(None) => break,
            None => {
                if shown > 0 {
                    out.push(' ');
                }
                let _ = out.write_str("...");
                out.stop = true;
                return;
            }
        };
        if shown > 0 {
            out.push(' ');
        }
        if shown >= out.length {
            let _ = out.write_str("...");
            break;
        }
        shown += 1;
        match item {
            Item::Val(v) => write_value(out, &v, depth + 1),
            Item::Entry(k, v) => {
                if depth + 1 >= MAX_PRINT_DEPTH {
                    out.push('#');
                } else {
                    out.push('[');
                    write_value(out, &k, depth + 2);
                    out.push(' ');
                    write_value(out, &v, depth + 2);
                    out.push(']');
                }
            }
            Item::Char(c) if out.bare => out.push(c),
            Item::Char(c) => {
                let _ = char_text(c, out);
            }
        }
    }
    out.push(')');
}

/// The next item of the seq `coll` from `at`, moving the cursor on: `Some(Some(item))`, the end
/// `Some(None)`, or `None` for an unrealised or running cell (and anything not seqable, or a
/// cursor chain longer than `MAX_HOPS`).
fn step(coll: &mut Value, at: &mut usize) -> Option<Option<Item>> {
    for _ in 0..MAX_HOPS {
        let cur = coll.clone();
        match &cur {
            Value::Nil => return Some(None),
            Value::List(s) | Value::Vector(s) => {
                let v = s.items().get(*at).cloned();
                *at += 1;
                return Some(v.map(Item::Val));
            }
            Value::Set(s) => {
                let v = s.items().get(*at).cloned();
                *at += 1;
                return Some(v.map(Item::Val));
            }
            Value::Map(m) => {
                let e = m.entries().get(*at).cloned();
                *at += 1;
                return Some(e.map(|(k, v)| Item::Entry(k, v)));
            }
            Value::Str(t) => {
                let c = t.get(*at..)?.chars().next();
                if let Some(c) = c {
                    *at += c.len_utf8();
                }
                return Some(c.map(Item::Char));
            }
            Value::Lazy(l) => {
                if *at != 0 {
                    return None;
                }
                let st = l.cell.try_borrow().ok()?;
                match &*st {
                    LazyState::Empty => return Some(None),
                    LazyState::Pending { .. } | LazyState::Running => return None,
                    LazyState::Cons { first, rest } => {
                        let item = first.clone();
                        let rest = rest.clone();
                        drop(st);
                        *coll = rest;
                        *at = 0;
                        return Some(Some(Item::Val(item)));
                    }
                    LazyState::At { coll: c, at: a } => {
                        let (c, a) = (c.clone(), *a);
                        drop(st);
                        *coll = c;
                        *at = a;
                    }
                }
            }
            // A chunk's items, then its rest (CADR-0175).
            Value::Obj(_) if cur.as_chunk().is_some() => {
                #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
                let c = cur.as_chunk().expect("checked");
                if let Some(v) = c.items.get(*at) {
                    *at += 1;
                    return Some(Some(Item::Val(v.clone())));
                }
                *coll = c.rest.clone();
                *at = 0;
            }
            _ => return None,
        }
    }
    None
}

/// A double as Clojure (Java's `Double.toString`) prints it: `1.0`, `0.1`, `-0.0`, `1234567.0`,
/// `1.0E7`, `1.0E-4`, `##Inf`, `##-Inf`, `##NaN` (CADR-0237 §6). Plain notation for
/// 10^-3 <= |d| < 10^7, else one digit before the point and an `E` exponent; the digits are the
/// shortest that read back to the same double.
pub fn double_text<W: core::fmt::Write>(w: &mut W, d: f64) -> core::fmt::Result {
    if d.is_nan() {
        return w.write_str("##NaN");
    }
    if d.is_infinite() {
        return w.write_str(if d > 0.0 { "##Inf" } else { "##-Inf" });
    }
    let a = if d < 0.0 { -d } else { d };
    if d == 0.0 || (1e-3..1e7).contains(&a) {
        let mut s = alloc::string::String::new();
        let _ = write!(s, "{d}");
        if d == 0.0 && d.is_sign_negative() && !s.starts_with('-') {
            s.insert(0, '-');
        }
        w.write_str(&s)?;
        return if s.contains('.') { Ok(()) } else { w.write_str(".0") };
    }
    let mut s = alloc::string::String::new();
    let _ = write!(s, "{d:e}");
    let (mant, exp) = s.split_once('e').unwrap_or((s.as_str(), "0"));
    w.write_str(mant)?;
    if !mant.contains('.') {
        w.write_str(".0")?;
    }
    w.write_str("E")?;
    w.write_str(exp)
}

/// Plain notation of `unscaled × 10^-scale`: no exponent, no trailing zeros (already normalized).
/// Written straight into `out` (no second `String`); stops as soon as `out` is full or refused.
fn decimal_text(out: &mut Out, unscaled: &num_bigint::BigInt, scale: i64) {
    use alloc::string::ToString;
    let s = unscaled.to_string();
    let (sign, digits) = match s.strip_prefix('-') {
        Some(d) => ("-", d),
        None => ("", s.as_str()),
    };
    let _ = out.write_str(sign);
    if scale <= 0 {
        let _ = out.write_str(digits);
        if digits != "0" {
            for _ in 0..scale.unsigned_abs() {
                if out.over() {
                    break;
                }
                out.push('0');
            }
        }
    } else {
        let sc = scale as usize;
        if digits.len() > sc {
            let (int, frac) = digits.split_at(digits.len() - sc);
            let _ = out.write_str(int);
            out.push('.');
            let _ = out.write_str(frac);
        } else {
            let _ = out.write_str("0.");
            for _ in 0..sc - digits.len() {
                if out.over() {
                    break;
                }
                out.push('0');
            }
            let _ = out.write_str(digits);
        }
    }
}

/// Print a value the way Clojure's `pr-str` does: `2`, `9223372036854775808N`, `()`, `(1 2)`,
/// `[1 2]`, `nil`, `true`, `#'user/x`. Functions print `#function[…]` (a recorded divergence).
/// Nesting deeper than [`MAX_PRINT_DEPTH`] prints `#`; text longer than [`MAX_PRINT_CHARS`] is cut
/// with a trailing `...` (at most `MAX_PRINT_CHARS` bytes; with non-ASCII text a few bytes fewer,
/// because the cut falls on a char boundary). Never panics.
pub fn print(value: &Value) -> String {
    print_as(value, false)
}

/// `print`, with strings and characters as they are, at any depth: what Clojure's `print` writes.
pub fn print_bare(value: &Value) -> String {
    print_as(value, true)
}

/// `print` with no length cap, for code the host expander reads back (CADR-0171): `None` if
/// the text could not be written whole (out of memory, an unrealised lazy cell, or deeper than
/// [`MAX_PRINT_DEPTH`]).
pub fn print_code(value: &Value) -> Option<String> {
    print_code_within(value, usize::MAX)
}

/// [`print_code`] that gives up (`None`) once the text would pass `cap` bytes, so a host that wants a value whole
/// (`plisp-wasm`, CADR-0314) cannot be made to print a shared structure until memory runs out.
pub fn print_code_within(value: &Value, cap: usize) -> Option<String> {
    let mut out = Out {
        s: String::new(),
        oom: false,
        cut: false,
        stop: false,
        bare: false,
        length: usize::MAX,
        cap,
        ns_maps: false,
    };
    write_value(&mut out, value, 0);
    let whole = !(out.oom || out.cut || out.stop) && out.s.len() <= cap;
    whole.then_some(out.s)
}

fn print_as(value: &Value, bare: bool) -> String {
    print_with(value, bare, Caps::default())
}

/// `print` (or `print_bare`) under `*print-length*` and `*print-level*`.
pub(crate) fn print_with(value: &Value, bare: bool, caps: Caps) -> String {
    let mut out = Out {
        s: String::new(),
        oom: false,
        cut: false,
        stop: false,
        bare,
        length: caps.length.unwrap_or(usize::MAX),
        cap: MAX_PRINT_CHARS,
        ns_maps: caps.ns_maps,
    };
    // `*print-level*` L: the walk starts L levels below the depth cap, so the one check
    // `depth >= MAX_PRINT_DEPTH` serves both and no frame grows.
    let start = MAX_PRINT_DEPTH - caps.level.map_or(MAX_PRINT_DEPTH, |l| l.min(MAX_PRINT_DEPTH));
    write_value(&mut out, value, start);
    let (oom, cut) = (out.oom, out.cut);
    let s = out.s;
    if oom {
        return end_with_dots(s);
    }
    // `stop` already wrote its `...` (and stays under the cap unless the cap was hit too).
    if s.len() > MAX_PRINT_CHARS || cut {
        return finish(end_with_dots(s));
    }
    finish(s)
}

/// The text so far, cut to `MAX_PRINT_CHARS - 3` bytes (on a char boundary), then `...`. Uses the
/// room already held; asks `mem` for three bytes only if there is none (a cut inside a multi-byte
/// char can leave the buffer full), and gives the empty string if `mem` refuses.
fn end_with_dots(mut s: String) -> String {
    if s.len() > MAX_PRINT_CHARS - 3 {
        truncate_at(&mut s, MAX_PRINT_CHARS - 3);
    }
    if s.capacity() - s.len() < 3 {
        if s.capacity() >= 3 {
            let keep = s.capacity() - 3;
            truncate_at(&mut s, keep);
        } else if mem::reserve_str(&mut s, 3).is_err() {
            return String::new();
        }
    }
    s.push_str("...");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::{Gc, LazySeq};
    use alloc::vec;
    use alloc::vec::Vec;
    use core::cell::RefCell;

    fn kw(s: &str) -> Value {
        Value::keyword(s)
    }
    fn st(s: &str) -> Value {
        Value::string(s)
    }

    #[test]
    fn print_code_within_is_whole_or_nothing() {
        let long = "a".repeat(2000);
        // Past the REPL cap, print_code still gives it whole (plisp-wasm, CADR-0314).
        assert_eq!(print_code_within(&st(&long), 4096).map(|t| t.len()), Some(2002));
        assert_eq!(print_code_within(&st(&long), 2002).map(|t| t.len()), Some(2002));
        // Over its own cap: nothing, never a cut text.
        assert_eq!(print_code_within(&st(&long), 2001), None);
        assert_eq!(print_code(&st(&long)).map(|t| t.len()), Some(2002));
    }

    #[test]
    fn printer_strings_escape_four_chars() {
        assert_eq!(print(&st("a\"b\\c\nd\te")), r#""a\"b\\c\nd\te""#);
        assert_eq!(print(&st("")), r#""""#);
        assert_eq!(print(&st("1.5")), r#""1.5""#);
        assert_eq!(print(&st("\r é→")), "\"\r é→\"");
    }

    #[test]
    fn printer_keywords_and_symbols() {
        assert_eq!(print(&kw("a")), ":a");
        assert_eq!(print(&kw("ns/a")), ":ns/a");
        assert_eq!(print(&Value::symbol_static("a/b")), "a/b");
        assert_eq!(print(&Value::symbol_static("+'")), "+'");
    }

    #[test]
    fn printer_maps_and_sets_in_insertion_order() {
        let m = Value::map(vec![(kw("b"), Value::Int(2)), (kw("a"), st("x"))]).unwrap();
        assert_eq!(print(&m), r#"{:b 2, :a "x"}"#);
        assert_eq!(print(&Value::map(vec![]).unwrap()), "{}");
        let s = Value::set(vec![Value::Int(2), Value::Int(1)]).unwrap();
        assert_eq!(print(&s), "#{2 1}");
        assert_eq!(print(&Value::set(vec![]).unwrap()), "#{}");
        let nested = Value::map(vec![(
            kw("v"),
            Value::vector(vec![s, Value::map(vec![]).unwrap()]).unwrap(),
        )])
        .unwrap();
        assert_eq!(print(&nested), "{:v [#{2 1} {}]}");
    }

    #[test]
    fn printer_lazy_seqs_print_as_lists() {
        let l = Value::cons(
            Value::Int(1),
            Value::cons(Value::Int(2), Value::Nil).unwrap(),
        )
        .unwrap();
        assert_eq!(print(&l), "(1 2)");
        // Cons onto a vector, a cursor into a vector, onto a map and a string.
        let v = Value::vector(vec![Value::Int(2), Value::Int(3)]).unwrap();
        assert_eq!(
            print(&Value::cons(Value::Int(1), v.clone()).unwrap()),
            "(1 2 3)"
        );
        assert_eq!(print(&Value::seq_at(v, 1)), "(3)");
        let m = Value::map(vec![(kw("a"), Value::Int(1))]).unwrap();
        assert_eq!(print(&Value::seq_at(m, 0)), "([:a 1])");
        assert_eq!(print(&Value::seq_at(st("aé"), 0)), r"(\a \é)");
        assert_eq!(print(&Value::seq_at(st("aé"), 1)), r"(\é)");
        // Empty: a realised Empty cell, a cursor at the end.
        let empty = Value::Lazy(Gc::new(LazySeq {
            cell: RefCell::new(LazyState::Empty),
        }));
        assert_eq!(print(&empty), "()");
        assert_eq!(print(&Value::seq_at(st("ab"), 2)), "()");
    }

    #[test]
    fn printer_never_realises() {
        let pending = Value::lazy(Value::Builtin("range"), vec![]);
        assert_eq!(print(&pending), "(...");
        let l = Value::cons(Value::Int(1), pending.clone()).unwrap();
        assert_eq!(print(&l), "(1 ...");
        // Inside a vector the print stops there too.
        let v = Value::vector(vec![l, Value::Int(9)]).unwrap();
        assert_eq!(print(&v), "[(1 ...");
        let Value::Lazy(c) = &pending else {
            unreachable!()
        };
        assert!(matches!(&*c.cell.borrow(), LazyState::Pending { .. }));
        // Nothing is written after the `...` (T3 review, MAJOR 1): not a map value, not an
        // atom's `]`, not the value of a map entry walked as a seq.
        let m = Value::map(vec![(pending.clone(), kw("x"))]).unwrap();
        assert_eq!(print(&m), "{(...");
        let m1 = Value::map(vec![(pending.clone(), Value::Int(1))]).unwrap();
        assert_eq!(print(&m1), "{(...");
        assert_eq!(print(&Value::atom(pending.clone())), "#atom[(...");
        assert_eq!(print(&Value::seq_at(m1, 0)), "([(...");
    }

    /// A cut inside a multi-byte char can leave the buffer full: the `...` must not grow it
    /// outside `mem` (T3 review, MAJOR 2), and the result stays well formed.
    #[test]
    fn printer_cut_at_a_full_buffer_ends_with_dots() {
        for n in 1015..1026 {
            let mut text: String = core::iter::repeat_n('x', n).collect();
            text.push('→');
            let s = print(&st(&text));
            let whole = alloc::format!("\"{text}\"");
            if whole.len() <= MAX_PRINT_CHARS {
                assert_eq!(s, whole, "{n}");
                continue;
            }
            assert!(s.len() <= MAX_PRINT_CHARS, "{n}: {}", s.len());
            assert!(s.ends_with("..."), "{n}: {s:?}");
            assert!(s.starts_with("\"xxx"), "{n}");
        }
        // n = 1022: `"` then 1022 `x` fill the buffer to exactly 1023 bytes and `→` is clipped.
        // The closing `...` must fit in the room held (the text gives up 1 more byte), not grow
        // the buffer outside `mem` (before the fix: 1024 bytes, through an unmetered realloc).
        let mut text: String = core::iter::repeat_n('x', 1022).collect();
        text.push('→');
        let s = print(&st(&text));
        assert_eq!(s.len(), 1023, "{s:?}");
        assert!(s.ends_with("x..."));
    }

    #[test]
    fn printer_long_lazy_chain_is_capped_without_recursion() {
        let mut v = Value::Nil;
        for i in 0..100_000 {
            v = Value::cons(Value::Int(i), v).unwrap();
        }
        let s = print(&v);
        assert_eq!(s.len(), MAX_PRINT_CHARS);
        assert!(s.starts_with("(99999 99998 "));
        assert!(s.ends_with("..."));
    }

    #[test]
    fn printer_depth_cap_counts_maps_sets_and_lazy_seqs() {
        let mut v = Value::Int(1);
        for i in 0..100 {
            v = match i % 3 {
                0 => Value::map(vec![(kw("k"), v)]).unwrap(),
                1 => Value::set(vec![v]).unwrap(),
                _ => Value::cons(v, Value::Nil).unwrap(),
            };
        }
        let s = print(&v);
        assert!(s.contains('#'));
        assert!(!s.contains(":k 1"));
    }

    #[test]
    fn printer_cuts_non_ascii_text_on_a_char_boundary() {
        // Every offset of a 3-byte char against the cap: never a panic, always valid UTF-8 that
        // ends with `...` and stays within the cap.
        for pad in 0..4 {
            let mut text = String::new();
            for _ in 0..pad {
                text.push('x');
            }
            for _ in 0..MAX_PRINT_CHARS {
                text.push('→');
            }
            let s = print(&st(&text));
            assert!(s.len() <= MAX_PRINT_CHARS, "{pad}: {}", s.len());
            assert!(s.ends_with("..."), "{pad}");
            assert!(s.starts_with('"'));
        }
        // Keywords and symbols too, and a short one is whole.
        let long: String = core::iter::repeat_n('é', 700).collect();
        let s = print(&kw(&long));
        assert!(s.len() <= MAX_PRINT_CHARS && s.ends_with("..."));
        assert_eq!(print(&kw("é")), ":é");
        // Under the cap: whole.
        let items: Vec<Value> = (0..10).map(|_| st("→")).collect();
        assert_eq!(
            print(&Value::vector(items).unwrap()),
            r#"["→" "→" "→" "→" "→" "→" "→" "→" "→" "→"]"#
        );
    }
}

/// Give back an exactly-sized `String` (the entry lives in the history, and doubling left up to
/// half of its capacity unused). The copy is made through `mem`; if it is refused the roomy
/// `String` is kept, so this never fails and never calls `shrink_to_fit`, whose `realloc` aborts
/// on a refusal.
fn finish(s: String) -> String {
    if s.capacity() - s.len() < 16 {
        return s;
    }
    let mut exact = String::new();
    if mem::reserve_str(&mut exact, s.len()).is_err() {
        return s;
    }
    exact.push_str(&s);
    exact
}
