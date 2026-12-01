//! What an app saves (CLC1-T1; `docs/CONTRACTS.md` §20.1, `docs/design/clojure-apps.md` §3.9,
//! CADR-0118, CADR-0058): its declared keys, the writes of one handler call as one transaction, and
//! the writes a store refused, which the next transaction carries.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::eval::Cx;
use crate::forms::form_to_value;
use crate::services::{
    STORE_APP_MAX, STORE_KEY_MAX, STORE_VALUE_MAX, SaveError, Services, StoreWrite,
};
use crate::value::Value;
use crate::{Error, Result, mem, seq};

/// Nesting levels a saved value may have: the walks below and the reader recurse once a level.
const MAX_DEPTH: usize = 32;

/// One write: the key, and its value or `None` to delete it. The value holds no lazy seq.
#[derive(Clone)]
pub struct Write {
    key: String,
    value: Option<Value>,
}

/// An app's side of the store.
#[derive(Default)]
pub struct Saves {
    /// The keys of `:store` (no colon) and their caps in bytes.
    declared: Vec<(String, usize)>,
    /// The writes of a refused transaction, for the next one.
    carried: Vec<Write>,
    /// `[:store/refused keys reason]`, until the app gets it.
    refused: Option<(Vec<String>, SaveError)>,
    /// The newest refused transaction, retries too, for the shell's notice.
    notice: Option<(Vec<String>, SaveError)>,
    /// The last store effect the host did not do, and why.
    log: String,
}

fn items(v: &Value) -> Option<&[Value]> {
    match v {
        Value::Vector(s) | Value::List(s) => Some(s.items()),
        _ => None,
    }
}

impl Saves {
    /// The manifest's `:store {key cap}`, or why it is refused. No `:store` saves nothing.
    pub fn declare(store: Option<&Value>) -> core::result::Result<Saves, String> {
        let mut out = Saves::default();
        let m = match store {
            None | Some(Value::Nil) => return Ok(out),
            Some(Value::Map(m)) => m,
            Some(_) => return Err(":store: not a map".to_string()),
        };
        let mut sum = 0usize;
        for (k, cap) in m.entries() {
            let Value::Keyword(k) = k else {
                return Err(":store: a key is not a keyword".to_string());
            };
            // A key without a namespace is the host's own (`session`).
            if !k.contains('/') {
                return Err(format!(":store: :{k} needs a namespace"));
            }
            if k.len() > STORE_KEY_MAX {
                return Err(format!(":store: a key is over {STORE_KEY_MAX} bytes"));
            }
            let cap = match cap {
                Value::Int(n) if (1..=STORE_VALUE_MAX as i64).contains(n) => *n as usize,
                _ => return Err(format!(":store: :{k} is 1 to {STORE_VALUE_MAX} bytes")),
            };
            sum += cap;
            out.declared.push((k.to_string(), cap));
        }
        if sum > STORE_APP_MAX {
            return Err(format!(":store: over {STORE_APP_MAX} bytes in all"));
        }
        Ok(out)
    }

    /// The last effect that was an error, or "".
    pub fn log(&self) -> &str {
        &self.log
    }

    /// Put an error of another kind of effect in the log.
    pub fn note(&mut self, what: String) {
        self.log = what;
    }

    /// `(:saved cx)`: the declared keys that have a value. One that does not read is left out, and
    /// stays stored.
    pub fn load(&self, app: &str, svc: &mut dyn Services) -> Value {
        let mut out = Vec::new();
        for (k, _) in &self.declared {
            let Some(bytes) = svc.store_get(app, k) else {
                continue;
            };
            let v = core::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| crate::reader::read(s).ok())
                .and_then(|f| form_to_value(&f).ok());
            if let Some(v) = v {
                out.push((Value::keyword(k), v));
            }
        }
        Value::map(out).unwrap_or(Value::Nil)
    }

    /// The store writes of one call's effects, in order, checked. `None` if one is an error: it is in
    /// the log, and nothing of the call is saved. `Err` is the app's own error, from a lazy seq.
    pub fn writes(&mut self, cx: &mut Cx<'_>, effects: &Value) -> Result<Option<Vec<Write>>> {
        let mut out: Vec<Write> = Vec::new();
        for e in items(effects).unwrap_or(&[]) {
            let Some([Value::Keyword(tag), rest @ ..]) = items(e) else {
                continue;
            };
            let (key, value) = match (&**tag, rest) {
                ("store/put", [Value::Keyword(k), v]) => (k, Some(v)),
                ("store/delete", [Value::Keyword(k)]) => (k, None),
                ("store/put" | "store/delete", _) => {
                    self.log = format!(":{tag}: wrong arguments");
                    return Ok(None);
                }
                _ => continue,
            };
            let Some(cap) = self.declared.iter().find(|d| d.0 == **key).map(|d| d.1) else {
                self.log = format!(":{key} is not in :store");
                return Ok(None);
            };
            let value = match value {
                None => None,
                Some(v) => {
                    let Some(v) = whole(cx, v, 0)? else {
                        self.log = format!(":{key}: not data, or nested too deep");
                        return Ok(None);
                    };
                    let mut n = Count(0);
                    write(&mut n, &v)?;
                    if n.0 > cap {
                        self.log = format!(":{key} is {} bytes, over {cap}", n.0);
                        return Ok(None);
                    }
                    Some(v)
                }
            };
            put(&mut out, Write { key: key.to_string(), value });
        }
        Ok(Some(out))
    }

    /// Commit the carried writes with `new` on top. A refusal carries them all, and the app hears of it
    /// when `tell`. No writes: nothing happens.
    pub fn commit(&mut self, app: &str, new: Vec<Write>, tell: bool, svc: &mut dyn Services) {
        let mut all = core::mem::take(&mut self.carried);
        for w in new {
            put(&mut all, w);
        }
        if all.is_empty() {
            return;
        }
        let mut texts = all.iter().map(|w| {
            let value = match &w.value {
                None => None,
                Some(v) => {
                    let mut s = String::new();
                    write(&mut s, v).map_err(|_| SaveError::NoMemory)?;
                    Some(s.into_bytes())
                }
            };
            Ok(StoreWrite { key: w.key.clone(), value })
        });
        if let Err(why) = svc.store_commit(app, &mut texts) {
            let keys: Vec<String> = all.iter().map(|w| w.key.clone()).collect();
            if tell {
                self.refused = Some((keys.clone(), why));
            }
            self.notice = Some((keys, why));
            self.carried = all;
        }
    }

    /// Try the carried writes alone; the app does not hear of a refusal.
    pub fn retry(&mut self, app: &str, svc: &mut dyn Services) {
        self.commit(app, Vec::new(), false, svc);
    }

    /// The model is gone, and the carried writes with it; the notice stays.
    pub fn end(&mut self) {
        self.carried = Vec::new();
        self.refused = None;
    }

    /// The keys and the reason of the newest refusal, once.
    pub fn take_notice(&mut self) -> Option<(Vec<String>, SaveError)> {
        self.notice.take()
    }

    /// True if an event waits.
    pub fn has_refused(&self) -> bool {
        self.refused.is_some()
    }

    /// The waiting `[:store/refused keys reason]`.
    pub fn take_refused(&mut self) -> Option<Value> {
        let (keys, why) = self.refused.take()?;
        let keys = keys.iter().map(|k| Value::keyword(k)).collect();
        Value::vector(alloc::vec![
            Value::keyword_static("store/refused"),
            Value::vector(keys).ok()?,
            Value::keyword(why.reason()),
        ])
        .ok()
    }
}

/// Add `w`; a key that is there keeps its place and gets the new value.
fn put(all: &mut Vec<Write>, w: Write) {
    match all.iter_mut().find(|x| x.key == w.key) {
        Some(x) => x.value = w.value,
        None => all.push(w),
    }
}

/// `v` with every lazy seq made a list, shared where it has none. `None`: it holds something that is
/// not data (a function, an atom), or it nests too deep.
fn whole(cx: &mut Cx<'_>, v: &Value, depth: usize) -> Result<Option<Value>> {
    if depth >= MAX_DEPTH {
        return Ok(None);
    }
    Ok(Some(match v {
        Value::Fn(_) | Value::Builtin(_) | Value::Var(_) | Value::Atom(_) | Value::Transient(_) => {
            return Ok(None);
        }
        // Its digits would be cut.
        Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_)
            if crate::printer::print(v).ends_with("...") =>
        {
            return Ok(None);
        }
        // A finite double prints `1.5`, which reads back as an exact decimal (CADR-0237): not saved
        // yet, as a function is not. `##Inf` and `##NaN` read back as themselves.
        Value::Double(d) if d.is_finite() => return Ok(None),
        // `(keyword "a b")` and `(symbol "nil")` print text that reads as something else.
        Value::Keyword(k) if !plain(k) && !reads_back(v) => return Ok(None),
        Value::Symbol(_) if !reads_back(v) => return Ok(None),
        Value::List(s) | Value::Vector(s) => match all_whole(cx, s.items().iter(), depth)? {
            None => return Ok(None),
            Some(None) => v.clone(),
            Some(Some(x)) if matches!(v, Value::List(_)) => Value::list(x)?,
            Some(Some(x)) => Value::vector(x)?,
        },
        Value::Set(s) => match all_whole(cx, s.items().iter(), depth)? {
            None => return Ok(None),
            Some(None) => v.clone(),
            Some(Some(x)) => Value::set(x)?,
        },
        Value::Map(m) => {
            let both = m.entries().iter().flat_map(|(k, v)| [k, v]);
            match all_whole(cx, both, depth)? {
                None => return Ok(None),
                Some(None) => v.clone(),
                Some(Some(x)) => {
                    let mut out = Vec::new();
                    mem::reserve_exact(&mut out, x.len() / 2)?;
                    let mut x = x.into_iter();
                    while let (Some(k), Some(v)) = (x.next(), x.next()) {
                        out.push((k, v));
                    }
                    Value::map(out)?
                }
            }
        }
        Value::Lazy(_) => {
            let x = seq::to_vec(cx, v.clone())?;
            match all_whole(cx, x.iter(), depth)? {
                None => return Ok(None),
                Some(None) => Value::list(x)?,
                Some(Some(x)) => Value::list(x)?,
            }
        }
        _ => v.clone(),
    }))
}

/// `whole` of each: `None` if one is not data, `Some(None)` if none changed.
fn all_whole<'v>(
    cx: &mut Cx<'_>,
    vs: impl Iterator<Item = &'v Value> + Clone,
    depth: usize,
) -> Result<Option<Option<Vec<Value>>>> {
    if !vs.clone().any(has_parts) {
        return Ok(Some(None));
    }
    let mut out = Vec::new();
    let mut changed = false;
    for v in vs {
        let Some(w) = whole(cx, v, depth + 1)? else {
            return Ok(None);
        };
        changed |= !same(v, &w);
        mem::reserve(&mut out, 1)?;
        out.push(w);
    }
    Ok(Some(changed.then_some(out)))
}

/// True for a keyword's name that surely reads: letters, digits and `-`, at most one `/` inside.
fn plain(name: &str) -> bool {
    name.split('/').count() <= 2
        && name.split('/').all(|p| {
            p.starts_with(|c: char| c.is_ascii_alphabetic())
                && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// True if the text of a keyword or symbol reads as the same one.
fn reads_back(v: &Value) -> bool {
    use crate::value::Form;
    match (v, crate::reader::read(&crate::printer::print(v))) {
        (Value::Keyword(k), Ok(Form::Keyword(t))) => *t == **k,
        (Value::Symbol(s), Ok(Form::Symbol(t))) => *t == **s,
        _ => false,
    }
}

/// True for a value `whole` must look at.
fn has_parts(v: &Value) -> bool {
    !matches!(
        v,
        Value::Nil
            | Value::Bool(_)
            | Value::Int(_)
            | Value::Str(_)
            | Value::Char(_)
    ) && !matches!(v, Value::Keyword(k) if plain(k))
}

/// True if `whole` gave the same value back.
fn same(a: &Value, b: &Value) -> bool {
    use crate::value::Gc;
    match (a, b) {
        (Value::List(a), Value::List(b)) | (Value::Vector(a), Value::Vector(b)) => Gc::ptr_eq(a, b),
        (Value::Map(a), Value::Map(b)) => Gc::ptr_eq(a, b),
        (Value::Set(a), Value::Set(b)) => Gc::ptr_eq(a, b),
        (Value::Lazy(_), _) => false,
        _ => true,
    }
}

/// Where the text goes: a string, or only its length.
trait Sink {
    fn add(&mut self, s: &str) -> Result<()>;
}

struct Count(usize);

impl Sink for Count {
    fn add(&mut self, s: &str) -> Result<()> {
        self.0 += s.len();
        Ok(())
    }
}

impl Sink for String {
    fn add(&mut self, s: &str) -> Result<()> {
        mem::reserve_str(self, s.len())?;
        self.push_str(s);
        Ok(())
    }
}

/// The readable text of a value `whole` made: as `printer::print`, with no limit on its length.
fn write(out: &mut dyn Sink, v: &Value) -> Result<()> {
    let seq = |out: &mut dyn Sink, open: &str, vs: &[Value], close: &str| -> Result<()> {
        out.add(open)?;
        for (i, v) in vs.iter().enumerate() {
            if i > 0 {
                out.add(" ")?;
            }
            write(out, v)?;
        }
        out.add(close)
    };
    match v {
        Value::List(s) => seq(out, "(", s.items(), ")"),
        Value::Vector(s) => seq(out, "[", s.items(), "]"),
        Value::Set(s) => seq(out, "#{", s.items(), "}"),
        Value::Map(m) => {
            out.add("{")?;
            for (i, (k, v)) in m.entries().iter().enumerate() {
                if i > 0 {
                    out.add(", ")?;
                }
                write(out, k)?;
                out.add(" ")?;
                write(out, v)?;
            }
            out.add("}")
        }
        Value::Str(s) => {
            out.add("\"")?;
            let mut start = 0;
            for (i, c) in s.char_indices() {
                let esc = match c {
                    '"' => "\\\"",
                    '\\' => "\\\\",
                    '\n' => "\\n",
                    '\t' => "\\t",
                    _ => continue,
                };
                out.add(&s[start..i])?;
                out.add(esc)?;
                start = i + c.len_utf8();
            }
            out.add(&s[start..])?;
            out.add("\"")
        }
        Value::Keyword(k) => {
            out.add(":")?;
            out.add(k)
        }
        Value::Symbol(s) => out.add(s),
        // The reader takes no `N`, and a decimal prints as Clojure's integer text when it is whole.
        Value::BigInt(_) => out.add(crate::printer::print(v).trim_end_matches('N')),
        Value::Decimal(_) => {
            let s = crate::printer::print(v);
            out.add(&s)?;
            if s.contains(['.', 'E', 'e']) { Ok(()) } else { out.add(".0") }
        }
        Value::Lazy(_) => Err(Error::Eval("a lazy seq".to_string())),
        _ => out.add(&crate::printer::print(v)),
    }
}
