//! The Calculator view an app's `:view` gives (CLC1-T3; `docs/CONTRACTS.md` §20.4): the map of `:calc/…`
//! keys, kept as what the unchanged renderer draws.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::editor::{Entry, HISTORY_LIMIT, Hint, Shown, View, ViewMode};
use crate::value::{Gc, Value};

#[derive(Clone, Copy, PartialEq)]
enum What {
    Nothing,
    Result,
    Error,
    Hint,
}

/// The last good view.
pub struct CalcView {
    /// The map it was read from, and the history in it: what is `identical?` is not read again.
    from: Value,
    history_from: Value,
    buffer: String,
    cursor: usize,
    depth: i32,
    match_pos: Option<usize>,
    hint: Option<Hint>,
    shift: bool,
    shown: What,
    view_mode: ViewMode,
    result_scroll: usize,
    history: Gc<Vec<Entry>>,
    history_pos: Option<usize>,
    ans: Option<String>,
    memory_nonzero: Option<bool>,
    approx: bool,
    cue: bool,
    result_text: Option<String>,
}

type R<T> = Result<T, String>;

impl CalcView {
    /// Read `map`, with what `old` already read. `Err` is the app's error; the caller keeps `old`.
    pub fn read(map: &Value, old: Option<&CalcView>) -> R<CalcView> {
        let Value::Map(m) = map else {
            return Err(":view: not a map".to_string());
        };
        let get = |k: &str| -> Option<&Value> {
            m.entries()
                .iter()
                .find(|(x, _)| matches!(x, Value::Keyword(x) if x.strip_prefix("calc/") == Some(k)))
                .map(|(_, v)| v)
        };
        let bad = |k: &str| format!(":calc/{k}");
        let need = |k: &str| get(k).ok_or_else(|| bad(k));
        let truth = |k: &str| match need(k)? {
            Value::Bool(b) => Ok(*b),
            _ => Err(bad(k)),
        };
        let count = |k: &str| match need(k)? {
            Value::Int(n) => usize::try_from(*n).map_err(|_| bad(k)),
            _ => Err(bad(k)),
        };
        let opt_count = |k: &str| match need(k)? {
            Value::Nil => Ok(None),
            _ => count(k).map(Some),
        };
        let opt_text = |k: &str| match need(k)? {
            Value::Nil => Ok(None),
            Value::Str(s) => copy(s).map(Some).ok_or_else(|| "out of memory".to_string()),
            _ => Err(bad(k)),
        };
        let buffer = opt_text("buffer")?.ok_or_else(|| bad("buffer"))?;
        let cursor = match need("cursor")? {
            Value::Int(n) => (*n).clamp(0, buffer.chars().count() as i64) as usize,
            _ => return Err(bad("cursor")),
        };
        let depth = match need("depth")? {
            Value::Int(n) => i32::try_from(*n).map_err(|_| bad("depth"))?,
            _ => return Err(bad("depth")),
        };
        let shown = match need("shown")? {
            Value::Keyword(k) => match &**k {
                "nothing" => What::Nothing,
                "result" => What::Result,
                "error" => What::Error,
                "hint" => What::Hint,
                _ => return Err(bad("shown")),
            },
            _ => return Err(bad("shown")),
        };
        let view_mode = match need("view-mode")? {
            Value::Keyword(k) => match &**k {
                "exact" => ViewMode::Exact,
                "decimal" => ViewMode::Decimal,
                "sci" => ViewMode::Scientific,
                _ => return Err(bad("view-mode")),
            },
            _ => return Err(bad("view-mode")),
        };
        let hint = hint(need("hint")?).ok_or_else(|| bad("hint"))?;
        let match_pos = match get("match") {
            None => None,
            Some(_) => opt_count("match")?,
        };
        let memory_nonzero = match need("memory-nonzero?")? {
            Value::Nil => None,
            Value::Bool(b) => Some(*b),
            _ => return Err(bad("memory-nonzero?")),
        };
        let history_from = need("history")?;
        let history = history(history_from, old).ok_or_else(|| bad("history"))?;
        let history_pos = opt_count("history-pos")?.filter(|p| *p < history.len());
        // What is not there is not shown, as in the Rust editor.
        let there = match shown {
            What::Nothing => true,
            What::Result => history.last().is_some_and(|e| e.output.is_ok()),
            What::Error => history.last().is_some_and(|e| e.output.is_err()),
            What::Hint => hint.is_some(),
        };
        let shown = if there { shown } else { What::Nothing };
        Ok(CalcView {
            from: map.clone(),
            history_from: history_from.clone(),
            buffer,
            cursor,
            depth,
            match_pos,
            hint,
            shift: truth("shift?")?,
            shown,
            view_mode,
            result_scroll: count("result-scroll")?,
            history,
            history_pos,
            ans: opt_text("ans")?,
            memory_nonzero,
            approx: truth("approx?")?,
            cue: truth("cue?")?,
            result_text: opt_text("result-text")?,
        })
    }

    /// True if `map` is the map this was read from.
    pub fn is_from(&self, map: &Value) -> bool {
        same(&self.from, map)
    }

    /// What the renderer draws. `off` is the shell's.
    pub fn view(&self) -> View<'_> {
        let shown = match (self.shown, self.history.last(), self.hint) {
            (What::Result, Some(e), _) => Shown::Result(e),
            (What::Error, Some(e), _) => Shown::Error(e),
            (What::Hint, _, Some(h)) => Shown::Hint(h),
            _ => Shown::Nothing,
        };
        View {
            buffer: &self.buffer,
            cursor: self.cursor,
            depth: self.depth,
            match_pos: self.match_pos,
            hint: self.hint,
            shift: self.shift,
            off: false,
            shown,
            view_mode: self.view_mode,
            result_scroll: self.result_scroll,
            history: &self.history,
            history_pos: self.history_pos,
            ans: self.ans.as_deref(),
            memory_nonzero: self.memory_nonzero,
            approx: self.approx,
            cue: self.cue,
            result_text: self.result_text.as_deref(),
        }
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Map(a), Value::Map(b)) => Gc::ptr_eq(a, b),
        (Value::Vector(a), Value::Vector(b)) => Gc::ptr_eq(a, b),
        _ => false,
    }
}

/// `None`: `mem` refused it.
fn copy(s: &str) -> Option<String> {
    let mut o = String::new();
    crate::mem::reserve_str(&mut o, s.len()).ok()?;
    o.push_str(s);
    Some(o)
}

/// `None`: not a hint.
fn hint(v: &Value) -> Option<Option<Hint>> {
    let items = match v {
        Value::Nil => return Some(None),
        Value::Vector(s) => s.items(),
        _ => return None,
    };
    let Some((Value::Keyword(tag), rest)) = items.split_first() else {
        return None;
    };
    Some(Some(match (&**tag, rest) {
        ("start-with-paren", []) => Hint::StartWithParen,
        ("extra-close", [Value::Int(n)]) => Hint::ExtraClose(usize::try_from(*n).ok()?),
        ("too-long", []) => Hint::TooLong,
        ("fractions-need-whole", []) => Hint::FractionsNeedWhole,
        ("fraction-needs-denominator", []) => Hint::FractionNeedsDenominator,
        _ => return None,
    }))
}

/// The entries of `v`, shared with `old` if it read the same vector.
fn history(v: &Value, old: Option<&CalcView>) -> Option<Gc<Vec<Entry>>> {
    if let Some(o) = old.filter(|o| same(&o.history_from, v)) {
        return Some(o.history.clone());
    }
    let Value::Vector(s) = v else { return None };
    if s.items().len() > HISTORY_LIMIT {
        return None;
    }
    let mut out = Vec::new();
    crate::mem::reserve_exact(&mut out, s.items().len()).ok()?;
    for e in s.items() {
        out.push(entry(e)?);
    }
    Some(Gc::new(out))
}

fn entry(v: &Value) -> Option<Entry> {
    let Value::Map(m) = v else { return None };
    let get = |k: &str| {
        m.entries()
            .iter()
            .find(|(x, _)| matches!(x, Value::Keyword(x) if **x == *k))
            .map(|(_, v)| v)
    };
    let text = |k: &str| match get(k)? {
        Value::Str(s) => copy(s),
        _ => None,
    };
    let flag = |k: &str| match get(k)? {
        Value::Bool(b) => Some(*b),
        _ => None,
    };
    let t = text("text")?;
    Some(Entry {
        input: text("input")?,
        output: if flag("ok?")? { Ok(t) } else { Err(t) },
        approx: flag("approx?")?,
    })
}
