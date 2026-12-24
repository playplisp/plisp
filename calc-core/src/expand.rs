//! The host-side expander for the `plisp.game` macros (CADR-0074; `docs/design/game-macros.md`
//! §2.2, §3). It runs on the host (calc-sim, the workbench through calc-wasm, the `plisp`
//! command, the package build), never on the device: the device's loader refuses a macro form
//! with a message that says where to send the code from (`clojure_app::macro_on_device`).
//!
//! `expand_source(text)` reads every top-level form, rewrites `defsprite`, `defsong` and `on-key`
//! (at any depth) into plain forms, and prints the result back as source the device evaluator
//! reads. The checks and messages are those of game-macros.md §3.4.
use crate::reader::read;
pub use crate::user_macros::Expander;
use crate::value::{Form, Slice};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// The macro names the expander owns. Any of them left in code the device loads is an error.
pub const MACROS: [&str; 3] = ["defsprite", "defsong", "on-key"];

/// The game buttons `on-key` accepts (game-macros.md §5.4), besides raw keys `:k/...`.
pub const BUTTONS: [&str; 9] = [
    "up",
    "down",
    "left",
    "right",
    "a",
    "b",
    "turn-left",
    "turn-right",
    "middle",
];

/// Raw key names (CADR-0066 decision 5; `clojure_app::key_name`).
const RAW_KEYS: [&str; 26] = [
    "k/d0", "k/d1", "k/d2", "k/d3", "k/d4", "k/d5", "k/d6", "k/d7", "k/d8", "k/d9", "k/shift",
    "k/c", "k/del", "k/mr", "k/mplus", "k/sqrt", "k/open", "k/close", "k/mul", "k/div", "k/add",
    "k/sub", "k/dot", "k/spc", "k/ans", "k/eq",
];

/// Sprite limits (game-macros.md §3.1).
const MAX_SIDE: usize = 64;
const MAX_FRAMES: usize = 16;

/// True if `text` names one of the macros, or defines or expands one (a cheap test before a
/// full expansion).
pub fn mentions_macros(text: &str) -> bool {
    MACROS.iter().any(|m| text.contains(m))
        || text.contains("(defmacro")
        || text.contains("(macroexpand")
}

/// `F#3` → `Fs3` outside strings and comments: the reader has no `#` inside a symbol, so a
/// sharp note is spelled with `s` before reading (`note_number` takes both).
fn sharps(text: &str) -> String {
    let cs: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let (mut in_str, mut in_comment, mut esc) = (false, false, false);
    for (i, &c) in cs.iter().enumerate() {
        if in_comment {
            in_comment = c != '\n';
        } else if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
        } else if c == ';' {
            in_comment = true;
        } else if c == '#'
            && i > 0
            && ('A'..='G').contains(&cs[i - 1])
            && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit())
            && (i < 2 || !(cs[i - 2].is_alphanumeric() || "-_*?!".contains(cs[i - 2])))
        {
            out.push('s');
            continue;
        }
        out.push(c);
    }
    out
}

/// Expand every game macro and user macro in `text`; the result is source with none left.
pub fn expand_source(text: &str) -> Result<String, String> {
    expand_source_with(&mut Expander::new(), text)
}

/// `expand_source` for a session that keeps its user macros from one text to the next (a host
/// REPL, CADR-0171 decision 3).
pub fn expand_source_with(ex: &mut Expander, text: &str) -> Result<String, String> {
    let text = sharps(text);
    let all = match read(&format!("(do {text}\n)")) {
        Ok(Form::List(v)) => v,
        Ok(_) => return Err("read error".to_string()),
        Err(e) => return Err(format!("read error: {e:?}")),
    };
    let mut out = String::new();
    // Every list stays on its line, so an error names the line the person wrote.
    let mut line = 1;
    for f in name_frames(all.into_iter().skip(1).collect())? {
        let Some(f) = ex.top(f)? else { continue };
        let f = expand(f)?;
        to_line(&f, &mut out, &mut line);
        print_lines(&f, &mut out, &mut line);
        out.push('\n');
        line += 1;
    }
    Ok(out)
}

/// Go on to the line of the list `f`, if it is further down; true if it was.
fn to_line(f: &Form, out: &mut String, line: &mut u32) -> bool {
    let Form::List(v) = f else { return false };
    let more = v.line().saturating_sub(*line);
    out.extend(core::iter::repeat_n('\n', more as usize));
    *line += more;
    more > 0
}

/// The name and rows of a frame drawn on its own: `(def digit-0 ["XXX" ...])`, within the sprite
/// limits (a program may be hostile: nothing bigger is copied).
fn frame_def(f: &Form) -> Option<(&str, &Form)> {
    match f {
        Form::List(v) if head(f) == Some("def") => match &v[..] {
            [_, Form::Symbol(n), rows @ Form::Vector(r)]
                if (1..=MAX_SIDE).contains(&r.len())
                    && r.iter()
                        .all(|x| matches!(x, Form::Str(t) if t.len() <= 4 * MAX_SIDE)) =>
            {
                Some((n, rows))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Add to each count in `seen` how often its name stands in `f` as a symbol, bare or qualified.
fn count(f: &Form, seen: &mut BTreeMap<String, usize>) {
    match f {
        Form::Symbol(s) => {
            let bare = s.rsplit('/').next().unwrap_or(s);
            if let Some(n) = seen.get_mut(bare) {
                *n += 1;
            }
        }
        Form::List(v) | Form::Vector(v) | Form::Set(v) => v.iter().for_each(|x| count(x, seen)),
        Form::Map(v) => v.iter().for_each(|(k, x)| {
            count(k, seen);
            count(x, seen);
        }),
        _ => {}
    }
}

/// A top-level `defsprite` may name its frames (CADR-0099): `(defsprite digits digit-0 digit-1)`.
/// Put the rows of each `(def digit-0 ["..." ...])` above it in their place, and drop a frame's
/// `def` that nothing else in the file names, so the art costs the device nothing twice.
fn name_frames(mut forms: Vec<Form>) -> Result<Vec<Form>, String> {
    // Each frame's newest `def` so far, by its place in `forms`.
    let mut at: BTreeMap<String, usize> = BTreeMap::new();
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for i in 0..forms.len() {
        if let Some((n, _)) = frame_def(&forms[i]) {
            at.insert(n.to_string(), i);
            continue;
        }
        if head(&forms[i]).and_then(macro_name) != Some("defsprite") {
            continue;
        }
        let (above, rest) = forms.split_at_mut(i);
        let Form::List(v) = &mut rest[0] else {
            continue;
        };
        let name = match v.get(1) {
            Some(Form::Symbol(s)) => s.to_string(),
            _ => continue,
        };
        let frames = v.len() - 2;
        if frames > MAX_FRAMES && v.iter().skip(2).any(|f| matches!(f, Form::Symbol(_))) {
            return Err(too_many(&name, frames));
        }
        for a in v.iter_mut().skip(2) {
            let Form::Symbol(s) = &*a else { continue };
            let s = s.to_string();
            let Some((_, rows)) = at.get(&s).and_then(|k| frame_def(&above[*k])) else {
                return Err(format!(
                    "{name}: {s} is not a frame. Draw it above, up to 64 rows: (def {s} [\"X.X\" \"XXX\"])."
                ));
            };
            *a = rows.clone();
            used.insert(s, 0);
        }
    }
    if used.is_empty() {
        return Ok(forms);
    }
    forms.iter().for_each(|f| count(f, &mut used));
    // 1: only its own `def` names it.
    forms.retain(|f| frame_def(f).is_none_or(|(n, _)| used.get(n) != Some(&1)));
    Ok(forms)
}

fn too_many(name: &str, frames: usize) -> String {
    format!("{name}: {frames} frames, but at most {MAX_FRAMES}.")
}

fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

fn head(f: &Form) -> Option<&str> {
    match f {
        Form::List(v) => match v.first() {
            Some(Form::Symbol(s)) => Some(s.as_str()),
            _ => None,
        },
        _ => None,
    }
}

/// The macro a head names: `defsprite`, or `g/defsprite` and other qualified forms.
fn macro_name(h: &str) -> Option<&'static str> {
    let bare = h.rsplit('/').next().unwrap_or(h);
    MACROS.iter().copied().find(|m| *m == bare)
}

/// Expand one form and everything inside it (an `ns` form is left as it is).
fn expand(f: Form) -> Result<Form, String> {
    if let Some(h) = head(&f)
        && h != "quote"
        && let Some(m) = macro_name(h)
    {
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Form::List(v) = f else { unreachable!() };
        let line = v.line();
        let args: Vec<Form> = v.into_iter().skip(1).collect();
        let expanded = match m {
            "defsprite" => defsprite(args)?,
            "defsong" => defsong(args)?,
            _ => on_key(args)?,
        };
        return expand(match expanded {
            Form::List(v) => Form::List(v.at_line(line)),
            other => other,
        });
    }
    if head(&f) == Some("quote") {
        return Ok(f);
    }
    Ok(match f {
        Form::List(v) => {
            let line = v.line();
            let items: Vec<Form> = v.into_iter().map(expand).collect::<Result<_, _>>()?;
            Form::List(Slice::from(items).at_line(line))
        }
        Form::Vector(v) => Form::Vector(v.into_iter().map(expand).collect::<Result<_, _>>()?),
        Form::Set(v) => Form::Set(v.into_iter().map(expand).collect::<Result<_, _>>()?),
        Form::Map(v) => Form::Map(
            v.into_iter()
                .map(|(k, x)| Ok((expand(k)?, expand(x)?)))
                .collect::<Result<_, String>>()?,
        ),
        other => other,
    })
}

// ---- defsprite ----------------------------------------------------------------------------------

/// `(defsprite name "row" ...)` or `(defsprite name ["row" ...] ["row" ...])`, where a frame may
/// also be the name of one (`name_frames`) →
/// `(def name {:sprite/w w :sprite/h h :sprite/frames n :sprite/bits [...]})`.
fn defsprite(args: Vec<Form>) -> Result<Form, String> {
    let mut it = args.into_iter();
    let name = match it.next() {
        Some(Form::Symbol(s)) => s,
        _ => return Err("defsprite: a name comes first, then the rows.".to_string()),
    };
    let rest: Vec<Form> = it.collect();
    let frames: Vec<Vec<String>> = if rest.iter().all(|f| matches!(f, Form::Str(_))) {
        vec![rest.into_iter().filter_map(str_of).collect()]
    } else if rest.iter().all(|f| matches!(f, Form::Vector(_))) {
        let mut fs = Vec::new();
        for f in rest {
            #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
            let Form::Vector(rows) = f else {
                unreachable!()
            };
            if !rows.iter().all(|r| matches!(r, Form::Str(_))) {
                return Err(format!("{name}: a frame is a vector of row strings."));
            }
            fs.push(rows.into_iter().filter_map(str_of).collect());
        }
        fs
    } else {
        return Err(format!(
            "{name}: give rows as strings, or frames as vectors of strings, not both. Named frames need a top-level defsprite."
        ));
    };
    if frames.is_empty() || frames[0].is_empty() {
        return Err(format!("{name}: a sprite needs at least one row."));
    }
    if frames.len() > MAX_FRAMES {
        return Err(too_many(&name, frames.len()));
    }
    let h = frames[0].len();
    let w = frames[0][0].chars().count();
    if w == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!(
            "{name}: {w} x {h} pixels, but a sprite is 1 to 64 a side."
        ));
    }
    let stride = w.div_ceil(8);
    let mut bits = Vec::new();
    for (fi, rows) in frames.iter().enumerate() {
        let at = |r: usize| {
            if frames.len() > 1 {
                format!("{name}, frame {}, row {}", fi + 1, r + 1)
            } else {
                format!("{name}, row {}", r + 1)
            }
        };
        if rows.len() != h {
            return Err(format!(
                "{name}, frame {}: {} rows, but frame 1 has {h}.",
                fi + 1,
                rows.len()
            ));
        }
        for (r, row) in rows.iter().enumerate() {
            let n = row.chars().count();
            if n != w {
                return Err(format!("{}: {n} pixels, but row 1 has {w}.", at(r)));
            }
            let mut bytes = vec![0u8; stride];
            for (c, ch) in row.chars().enumerate() {
                match ch {
                    'X' | '#' => bytes[c / 8] |= 0x80 >> (c % 8),
                    '.' | ' ' => {}
                    other => {
                        return Err(format!(
                            "{}, column {}: \"{other}\" is not a pixel. Use X for ink and . for blank.",
                            at(r),
                            c + 1
                        ));
                    }
                }
            }
            bits.extend(bytes);
        }
    }
    let kw = |k: &str| Form::Keyword(k.to_string().into());
    let int = |v: usize| Form::Int(v as i64);
    Ok(Form::List(
        vec![
            sym("def"),
            sym(&name),
            Form::Map(
                vec![
                    (kw("sprite/w"), int(w)),
                    (kw("sprite/h"), int(h)),
                    (kw("sprite/frames"), int(frames.len())),
                    (
                        kw("sprite/bits"),
                        Form::Vector(bits.into_iter().map(|b| int(b as usize)).collect()),
                    ),
                ]
                .into(),
            ),
        ]
        .into(),
    ))
}

fn str_of(f: Form) -> Option<String> {
    match f {
        Form::Str(s) => Some(s.into()),
        _ => None,
    }
}

// ---- defsong ------------------------------------------------------------------------------------

/// Song bytes (`docs/CONTRACTS.md` §19.10, the SNG1 format of CADR-0029).
const VOICES: [&str; 4] = ["pulse1", "pulse2", "wave", "noise"];
const ROWS_PER_PATTERN: usize = 64;
const MAX_ORDER: usize = 128;
/// Song memory less the part sound effects use (calc-audio `SFX_BASE`, CONTRACTS §19.10).
const SONG_BYTES: usize = crate::song_text::MAX_SONG;

/// One step of one voice: a note number (1..=72), a rest, or a hold.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    Note(u8),
    Rest,
    Hold,
}

/// `C4`, `F#3`, `Bb2` → the chip's note number (1 = C2 … 72 = B7).
pub(crate) fn note_number(word: &str) -> Option<Result<u8, String>> {
    let mut cs = word.chars();
    let letter = cs.next()?;
    let base: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = cs.collect();
    let (acc, oct) = if let Some(o) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('s')) {
        (1, o)
    } else if let Some(o) = rest.strip_prefix('b') {
        (-1, o)
    } else {
        (0, rest.as_str())
    };
    let octave: i32 = match oct.parse::<i32>() {
        Ok(o) if (0..=8).contains(&o) && oct.len() == 1 => o,
        _ => return None,
    };
    let n = (octave - 2) * 12 + base + acc + 1;
    Some(if (1..=72).contains(&n) {
        Ok(n as u8)
    } else {
        Err(format!(
            "\"{word}\" is outside the chip's range: notes are C2 to B7."
        ))
    })
}

fn steps(name: &str, words: &[Form]) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let Form::Symbol(s) = w else {
            return Err(format!(
                "{name}, step {}: a note is a word like C4, - for a rest, _ to hold.",
                i + 1
            ));
        };
        let step = match s.as_str() {
            "-" => Step::Rest,
            "_" => {
                if !out.iter().any(|s| matches!(s, Step::Note(_))) {
                    return Err(format!(
                        "{name}, step {}: _ holds the note before it, but there is none.",
                        i + 1
                    ));
                }
                Step::Hold
            }
            word => match note_number(word) {
                Some(Ok(n)) => Step::Note(n),
                Some(Err(e)) => return Err(format!("{name}: {e}")),
                None => {
                    return Err(format!(
                        "{name}: \"{word}\" is not a note. Notes are C D E F G A B, then # or b, then 0 to 8."
                    ));
                }
            },
        };
        out.push(step);
    }
    Ok(out)
}

/// `(defsong name :tempo 140 C4 E4 ...)`, `(defsong name {:tempo 120 :step 1/8} :pulse1 [...]
/// :wave [...])` → `(def name {:song/bytes [...] :song/steps n})`.
fn defsong(args: Vec<Form>) -> Result<Form, String> {
    let mut it = args.into_iter().peekable();
    let name = match it.next() {
        Some(Form::Symbol(s)) => s,
        _ => return Err("defsong: a name comes first, then the notes.".to_string()),
    };
    let mut tempo: i64 = 120;
    let mut step = (1i64, 8i64);
    let mut looped = false;
    let mut voice = "pulse1".to_string();
    let mut set_opt = |k: &str, v: Form| -> Result<(), String> {
        match (k, v) {
            ("tempo", Form::Int(t)) if (20..=960).contains(&t) => tempo = t,
            ("step", Form::Ratio(n, d)) => {
                let (n, d) = (
                    i64::try_from(*n).map_err(|_| "step".to_string())?,
                    i64::try_from(*d).map_err(|_| "step".to_string())?,
                );
                step = (n, d)
            }
            ("step", Form::Int(1)) => step = (1, 1),
            ("loop", Form::Bool(b)) => looped = b,
            ("voice", Form::Keyword(v)) if VOICES.contains(&v.as_str()) => voice = v.into(),
            (k, _) => return Err(format!("{name}: bad option :{k}.")),
        }
        Ok(())
    };
    let mut rest: Vec<Form> = Vec::new();
    if let Some(Form::Map(_)) = it.peek() {
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Some(Form::Map(m)) = it.next() else {
            unreachable!()
        };
        for (k, v) in m {
            let Form::Keyword(k) = k else {
                return Err(format!("{name}: option keys are keywords."));
            };
            set_opt(&k, v)?;
        }
    }
    // Keyword options before the notes (`:tempo 140`), until a voice keyword or a note.
    while let Some(Form::Keyword(k)) = it.peek() {
        if VOICES.contains(&k.as_str()) {
            break;
        }
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Some(Form::Keyword(k)) = it.next() else {
            unreachable!()
        };
        let v = it
            .next()
            .ok_or_else(|| format!("{name}: :{k} needs a value."))?;
        set_opt(&k, v)?;
    }
    rest.extend(it);
    // One voice of bare words, or voice keyword + vector pairs.
    let mut voices: Vec<(usize, Vec<Step>)> = Vec::new();
    if rest.iter().all(|f| matches!(f, Form::Symbol(_))) {
        let vi = VOICES.iter().position(|v| *v == voice).unwrap_or(0);
        voices.push((vi, steps(&name, &rest)?));
    } else {
        let mut i = rest.into_iter();
        while let Some(k) = i.next() {
            let (Form::Keyword(k), Some(Form::Vector(words))) = (k, i.next()) else {
                return Err(format!(
                    "{name}: give notes after the options, or a voice and a vector, like :pulse1 [C4 E4]."
                ));
            };
            let vi = VOICES.iter().position(|v| *v == k).ok_or_else(|| {
                format!("{name}: :{k} is not a voice. Voices: :pulse1 :pulse2 :wave :noise.")
            })?;
            voices.push((vi, steps(&name, &words)?));
        }
    }
    if voices.iter().any(|(vi, _)| VOICES[*vi] == "noise") {
        return Err(format!("{name}: the :noise voice is not in defsong yet."));
    }
    let len = voices.iter().map(|(_, s)| s.len()).max().unwrap_or(0);
    if len == 0 {
        return Err(format!("{name}: a song needs at least one step."));
    }
    if looped && voices.iter().any(|(_, s)| s.len() != len) {
        return Err(format!(
            "{name}: with :loop on, every voice needs the same number of steps."
        ));
    }
    // One step = `step` of a whole note; a beat is a quarter note. Ticks are 1/60 s.
    let (sn, sd) = step;
    if sn <= 0 || sd <= 0 {
        return Err(format!("{name}: :step is a positive fraction like 1/8."));
    }
    // In i128, so a huge :step cannot overflow.
    let (num, den) = (14_400 * sn as i128, tempo as i128 * sd as i128);
    let ticks = (num + den / 2) / den;
    if !(1..=32).contains(&ticks) {
        return Err(format!(
            "{name}: one step lasts {ticks} ticks; the chip takes 1 to 32. Change :tempo or :step."
        ));
    }
    // Patterns of equal rows that divide the song exactly, so a loop has no silent tail: the
    // largest row count up to 64 that divides the length, within 128 patterns.
    let rows = (1..=len.min(ROWS_PER_PATTERN))
        .rev()
        .find(|r| len % r == 0 && len / r <= MAX_ORDER)
        .ok_or_else(|| format!("{name}: {len} steps is too long."))?;
    let patterns = len / rows;
    let size = 12 + 16 + patterns + patterns * rows * 16;
    if size > SONG_BYTES {
        return Err(format!(
            "{name}: {len} steps is {size} bytes; the chip holds {SONG_BYTES}. Make it shorter."
        ));
    }
    let mut bytes: Vec<u8> = b"SNG1".to_vec();
    bytes.extend([
        1,
        ticks as u8,
        rows as u8,
        patterns as u8,
        patterns as u8,
        if looped { 0 } else { 0xFF },
        4,
        0,
    ]);
    // Instruments 1..=4, one per voice: nrx1, nrx2 (wave: NR32 level), pan both, no length.
    bytes.extend([
        0x80, 0xF0, 3, 0, 0x80, 0xF0, 3, 0, 0x00, 0x20, 3, 0, 0x00, 0xF0, 3, 0,
    ]);
    bytes.extend((0..patterns).map(|p| p as u8));
    for p in 0..patterns {
        for r in 0..rows {
            let idx = p * rows + r;
            for vi in 0..4 {
                // A voice that ends early stops there (a rest), then holds silence.
                let cell = voices.iter().find(|(v, _)| *v == vi).map(|(_, s)| {
                    s.get(idx).copied().unwrap_or(if idx == s.len() {
                        Step::Rest
                    } else {
                        Step::Hold
                    })
                });
                let (note, inst) = match cell {
                    Some(Step::Note(n)) => (n, vi as u8 + 1),
                    Some(Step::Rest) => (0, 0xFF),
                    Some(Step::Hold) | None => (0, 0),
                };
                bytes.extend([note, inst, 0, 0]);
            }
        }
    }
    let kw = |k: &str| Form::Keyword(k.to_string().into());
    Ok(Form::List(
        vec![
            sym("def"),
            sym(&name),
            Form::Map(
                vec![
                    (
                        kw("song/bytes"),
                        Form::Vector(bytes.into_iter().map(|b| Form::Int(b as i64)).collect()),
                    ),
                    (kw("song/steps"), Form::Int(len as i64)),
                ]
                .into(),
            ),
        ]
        .into(),
    ))
}

// ---- on-key -------------------------------------------------------------------------------------

/// `(on-key k :up a [:left :b] b default)` → `(case k :up a (:left :b) b default)`, each name
/// checked, `nil` as the default when none is given.
fn on_key(args: Vec<Form>) -> Result<Form, String> {
    let mut it = args.into_iter();
    let key = it
        .next()
        .ok_or("on-key: the key comes first, then names and bodies.")?;
    let rest: Vec<Form> = it.collect();
    let check = |f: &Form| -> Result<(), String> {
        match f {
            Form::Keyword(k) if BUTTONS.contains(&k.as_str()) || RAW_KEYS.contains(&k.as_str()) => {
                Ok(())
            }
            Form::Keyword(k) => Err(format!(
                "on-key: :{k} is not a button. Buttons: :up :down :left :right :a :b :turn-left :turn-right, or a key like :k/d7."
            )),
            _ => Err("on-key: a name is a button keyword, or a vector of them.".to_string()),
        }
    };
    let mut out = vec![sym("case"), key];
    let mut pairs = rest.chunks_exact(2);
    for pair in pairs.by_ref() {
        let test = match &pair[0] {
            Form::Vector(names) => {
                for n in names {
                    check(n)?;
                }
                Form::List(names.clone())
            }
            other => {
                check(other)?;
                other.clone()
            }
        };
        out.push(test);
        out.push(pair[1].clone());
    }
    out.push(pairs.remainder().first().cloned().unwrap_or(Form::Nil));
    Ok(Form::List(out.into()))
}

// ---- printing -----------------------------------------------------------------------------------

/// Print a form as source the reader reads back to the same form.
pub fn print_form(f: &Form, out: &mut String) {
    let mut line = u32::MAX;
    print_lines(f, out, &mut line);
}

/// `print_form`, with each list on its line (`to_line`); `line` is the one `out` is at.
fn print_lines(f: &Form, out: &mut String, line: &mut u32) {
    let seq = |out: &mut String, line: &mut u32, open: &str, items: &[Form], close: &str| {
        out.push_str(open);
        for (i, x) in items.iter().enumerate() {
            if !to_line(x, out, line) && i > 0 {
                out.push(' ');
            }
            print_lines(x, out, line);
        }
        out.push_str(close);
    };
    match f {
        Form::Nil => out.push_str("nil"),
        Form::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Form::Int(i) => out.push_str(&i.to_string()),
        Form::Char(c) => {
            let _ = crate::printer::char_text(*c, out);
        }
        Form::BigInt(b) => out.push_str(&b.to_string()),
        Form::Ratio(n, d) => out.push_str(&format!("{n}/{d}")),
        Form::Decimal(u, s) => out.push_str(&format!("{u}E{}", -s)),
        Form::Double(b) => {
            let _ = crate::printer::double_text(out, f64::from_bits(*b));
        }
        Form::Symbol(s) => out.push_str(s),
        Form::Keyword(k) => {
            out.push(':');
            out.push_str(k)
        }
        Form::Str(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\t' => out.push_str("\\t"),
                    // The reader has no `\r` escape: a raw CR reads back as itself.
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Form::List(v) if meta_names(v).is_some() => {
            // `(" dynamic" [name [meta…] …] inner)` is how the reader keeps `^meta` on a def
            // name (CADR-0166, CADR-0167): print `inner` with the `^meta` back before the name.
            #[allow(clippy::unwrap_used, reason = "audited: the case is ruled out just above")]
            let (names, inner) = meta_names(v).unwrap();
            #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
            let Form::List(items) = inner else { unreachable!() };
            out.push('(');
            for (i, x) in items.iter().enumerate() {
                if !to_line(x, out, line) && i > 0 {
                    out.push(' ');
                }
                if i == 1
                    && let Some(metas) = names.chunks(2).find(|p| p[0] == *x).and_then(|p| p.get(1))
                    && let Form::Vector(ms) = metas
                {
                    for m in ms.iter() {
                        out.push('^');
                        print_lines(m, out, line);
                        out.push(' ');
                    }
                }
                print_lines(x, out, line);
            }
            out.push(')');
        }
        Form::List(v) => seq(out, line, "(", v, ")"),
        Form::Vector(v) => seq(out, line, "[", v, "]"),
        Form::Set(v) => seq(out, line, "#{", v, "}"),
        Form::Map(v) => {
            out.push('{');
            for (i, (k, x)) in v.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                to_line(k, out, line);
                print_lines(k, out, line);
                out.push(' ');
                to_line(x, out, line);
                print_lines(x, out, line);
            }
            out.push('}');
        }
    }
}

/// The `[name [meta…] …]` vector and the inner form of the reader's hidden `" dynamic"` form.
fn meta_names(v: &[Form]) -> Option<(&[Form], &Form)> {
    match v {
        [Form::Symbol(h), Form::Vector(names), inner @ Form::List(_)] if &**h == " dynamic" => {
            Some((names, inner))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exp(s: &str) -> String {
        expand_source(s).unwrap_or_else(|e| e)
    }

    #[test]
    fn defsprite_packs_the_heart_of_the_design() {
        // game-macros.md §3.1: the heart is 7 x 5, bytes 0x6C 0xFE 0x7C 0x38 0x10.
        let out =
            exp("(defsprite heart \".XX.XX.\" \"XXXXXXX\" \".XXXXX.\" \"..XXX..\" \"...X...\")");
        assert_eq!(
            out.trim(),
            "(def heart {:sprite/w 7 :sprite/h 5 :sprite/frames 1 :sprite/bits [108 254 124 56 16]})"
        );
        let walker = exp("(defsprite walker [\".X.\" \"XXX\" \"X.X\"] [\".X.\" \"XXX\" \".X.\"])");
        assert!(walker.contains(":sprite/frames 2"), "{walker}");
    }

    #[test]
    fn defsprite_takes_sixteen_frames_and_no_more() {
        let frames = |n: usize| format!("(defsprite s {})", "[\"X\"] ".repeat(n));
        assert!(exp(&frames(16)).contains(":sprite/frames 16"));
        assert_eq!(exp(&frames(17)), "s: 17 frames, but at most 16.");
    }

    #[test]
    fn defsprite_takes_frames_by_name() {
        let src = "(def a [\"X.\" \"XX\"]) (def b [\".X\" \"..\"]) (defsprite s a b a)";
        let lit = "(defsprite s [\"X.\" \"XX\"] [\".X\" \"..\"] [\"X.\" \"XX\"])";
        // The frames' own defs go: nothing else names them.
        assert_eq!(exp(src), exp(lit));
        // A frame that other code names stays, and so does any other def.
        let out = exp("(def a [\"X\"]) (def b [\"X\"]) (def n 3) (defsprite s a b) (count a)");
        assert!(out.contains("(def a [\"X\"])") && out.contains("(def n 3)"), "{out}");
        assert!(!out.contains("(def b"), "{out}");
        // Names and drawn frames mix; the newest def above wins.
        assert!(
            exp("(def a [\"X\"]) (def a [\".\"]) (defsprite s a [\"X\"])")
                .trim()
                .ends_with(":sprite/frames 2 :sprite/bits [0 128]})")
        );
        for bad in ["(defsprite s a)", "(defsprite s a) (def a [\"X\"])", "(def a 3) (defsprite s a)"] {
            assert_eq!(
                exp(bad),
                "s: a is not a frame. Draw it above, up to 64 rows: (def a [\"X.X\" \"XXX\"])."
            );
        }
        // A qualified use keeps the def.
        assert!(exp("(def a [\"X\"]) (defsprite s a) (count app/a)").contains("(def a"));
        // A hostile program is refused before anything is copied.
        let many = "a ".repeat(20_000);
        let rows = "\"X\" ".repeat(5_000);
        assert_eq!(
            exp(&format!("(def a [{rows}]) (defsprite s {many})")),
            "s: 20000 frames, but at most 16."
        );
        assert!(exp(&format!("(def a [{rows}]) (defsprite s a)")).starts_with("s: a is not a frame"));
        let sheets = "(defsprite s a a a a a a a a a a a a a a a a)".repeat(1_400);
        assert!(exp(&format!("(def a [\"X\"]) {sheets}")).contains(":sprite/frames 16"));
        assert!(exp("(when x (defsprite s a))").contains("top-level defsprite"));
        assert_eq!(
            exp("(def a [\"X\" \"X\"]) (def b [\"X\"]) (defsprite s a b)"),
            "s, frame 2: 1 rows, but frame 1 has 2."
        );
    }

    #[test]
    fn the_error_messages_are_the_designs() {
        // game-macros.md §3.4, word for word where the design gives the words.
        assert_eq!(
            exp("(defsprite heart \".XX.XX.\" \"XXXXXXX\" \".XXXX.\")"),
            "heart, row 3: 6 pixels, but row 1 has 7."
        );
        assert_eq!(
            exp("(defsprite heart \".XX.XX.\" \"XXXoXXX\")"),
            "heart, row 2, column 4: \"o\" is not a pixel. Use X for ink and . for blank."
        );
        assert_eq!(
            exp("(defsong theme :tempo 140 C4 H4)"),
            "theme: \"H4\" is not a note. Notes are C D E F G A B, then # or b, then 0 to 8."
        );
        assert_eq!(
            exp("(defsong theme _ C4)"),
            "theme, step 1: _ holds the note before it, but there is none."
        );
        assert_eq!(
            exp("(defn steer [m k] (on-key k :upp m m))"),
            "on-key: :upp is not a button. Buttons: :up :down :left :right :a :b :turn-left :turn-right, or a key like :k/d7."
        );
    }

    #[test]
    fn on_key_becomes_case_with_groups_and_a_nil_default() {
        let out = exp("(defn steer [m k] (on-key k :up (aim m :n) [:left :b] (aim m :w)))");
        assert_eq!(
            out.trim(),
            "(defn steer [m k] (case k :up (aim m :n) (:left :b) (aim m :w) nil))"
        );
        let out = exp("(on-key k :up 1 m)");
        assert_eq!(out.trim(), "(case k :up 1 m)");
        // A quoted form is data: left alone.
        assert_eq!(exp("'(on-key x)").trim(), "(quote (on-key x))");
    }

    #[test]
    fn defsong_makes_sng1_bytes() {
        let out = exp("(defsong yum :tempo 480 C5 G5)");
        // Header: SNG1, version 1, 4 ticks a step (14400/8/480 = 3.75), 2 rows, 1 pattern, order 1,
        // no loop, 4 instruments, no writes.
        assert!(
            out.starts_with("(def yum {:song/bytes [83 78 71 49 1 4 2 1 1 255 4 0 "),
            "{out}"
        );
        assert!(out.contains(":song/steps 2"), "{out}");
        // C5 = (5 - 2) * 12 + 1 = 37 on pulse 1 (instrument 1).
        assert!(out.contains(" 37 1 0 0 "), "{out}");
        assert!(
            exp("(defsong duet {:tempo 120 :step 1/8} :pulse1 [E5 D5] :wave [C3 _])")
                .contains(":song/steps 2")
        );
        assert!(exp("(defsong x C1)").contains("outside the chip's range"));
        // Sharps: F#3 is spelled for the reader (it has no # inside a symbol); F#3 = 19.
        let sharp = exp("(defsong x F#3 Fs3 Gb3)");
        assert!(sharp.contains(" 19 1 0 0 "), "{sharp}");
        assert_eq!(sharp.matches(" 19 1 0 0 ").count(), 3, "{sharp}");
        // A string or comment with "C#4" is left alone.
        assert!(exp("(def s \"C#4\") ; C#4").contains("\"C#4\""));
        // Too long for song memory, and a step so slow it overflows nothing.
        let long = format!("(defsong x {})", "C4 ".repeat(300));
        assert!(exp(&long).contains("the chip holds 3584"), "{}", exp(&long));
        assert!(exp("(defsong x {:step 9223372036854775807/2} C4)").starts_with("x: "));
        // A loop over 64 steps uses equal patterns that divide it: 96 = 2 x 48.
        let loop96 = exp(&format!("(defsong x {{:loop true}} {})", "C4 ".repeat(96)));
        assert!(loop96.contains(" 48 2 2 0 "), "{}", &loop96[..60]);
        assert!(exp("(defsong x {:loop true} :pulse1 [C4 D4] :wave [C3])").contains("same number"));
    }

    #[test]
    fn printing_reads_back_the_same_forms() {
        let src = "(ns a.b (:require [x :as y])) (def m {:k \"a\\\"b\\n\r\" :r 3/4 :d 0.25 :s #{1 2} :v [nil true -7]})";
        let once = expand_source(src).unwrap();
        let twice = expand_source(&once).unwrap();
        assert_eq!(once, twice);
        assert_eq!(read(&format!("(do {once})")), read(&format!("(do {src})")));
    }
}
