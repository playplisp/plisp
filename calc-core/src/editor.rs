//! Owned by lane B. Shapes are contract (docs/CONTRACTS.md §12.2, §12.3). Behaviour: R§3, R§5,
//! R§8, R§9. The editor interprets `keys::Action`s; it never re-encodes what a key means.
use crate::keys::{ALL_KEYS, Action, EncoderEvent, Input, Key, keycap, primary, shifted};
use crate::services::{MemoryServices, Services};
use crate::value::Gc;
use crate::{Env, Value, eval, mem, print, read};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;
use num_bigint::BigInt;

/// Oldest history entries are dropped beyond this many.
pub const HISTORY_LIMIT: usize = 50;

/// Oldest entries are also dropped while the history's text (input + output string lengths, in
/// bytes) exceeds this. The newest entry is always kept.
pub const HISTORY_BYTES: usize = 8192;

/// The entry buffer holds at most this many chars; input that would exceed it is ignored.
pub const MAX_ENTRY_CHARS: usize = 1024;

/// Width of the result line (128x32 screen, 6-px cells). Overflow detection uses it.
pub const RESULT_COLS: usize = 21;

/// `s` copied into a `String` reserved through `mem`; `None` if refused.
fn try_string(s: &str) -> Option<String> {
    let mut o = String::new();
    mem::reserve_str(&mut o, s.len()).ok()?;
    o.push_str(s);
    Some(o)
}

/// The history text of an error (`Display`, as the entry's `output` has always held), built into
/// one reserved buffer. If `mem` refuses even that, the entry gets an empty message: it is still
/// recorded and shown as an error.
fn error_text(e: &crate::Error) -> String {
    use core::fmt::Write as _;
    let mut c = Count(0);
    let _ = write!(c, "{e}");
    let mut f = Fixed(String::new());
    if mem::reserve_str(&mut f.0, c.0).is_err() {
        return String::new();
    }
    let _ = write!(f, "{e}");
    f.0
}

fn history_bytes(h: &[Entry]) -> usize {
    h.iter()
        .map(|e| {
            e.input.len()
                + match &e.output {
                    Ok(s) | Err(s) => s.len(),
                }
        })
        .sum()
}

/// One evaluated line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub input: String,
    /// `Ok(printed value)` or `Err(error message as Display'd by crate::Error)`.
    pub output: Result<String, String>,
    /// The result is approximate (`≈`): `Value::is_approx` of the evaluated value.
    pub approx: bool,
}

impl Entry {
    /// The line the host and firmware print: `=> 2` or `!! read error: ...`.
    pub fn output_line(&self) -> String {
        match &self.output {
            Ok(v) => format!("=> {v}"),
            Err(e) => format!("!! {e}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Exact,
    Decimal,
    Scientific,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    StartWithParen,
    /// Char index of the stray `)`.
    ExtraClose(usize),
    /// The entry hit `MAX_ENTRY_CHARS`: a key was refused, or `=` could not close the forms.
    /// Cleared by the next accepted edit.
    TooLong,
    /// `÷` after a decimal number: "fractions need whole numbers" (§14.5).
    FractionsNeedWhole,
    /// A dangling `/` : "fraction needs a denominator" (§14.5).
    FractionNeedsDenominator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown<'a> {
    Nothing,
    Result(&'a Entry),
    Error(&'a Entry),
    Hint(Hint),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View<'a> {
    pub buffer: &'a str,
    /// Char index, `0..=len`.
    pub cursor: usize,
    /// Open forms at the end of the buffer (negative = extra `)`).
    pub depth: i32,
    /// Char index of the paren matching the one at/just before the cursor.
    pub match_pos: Option<usize>,
    pub hint: Option<Hint>,
    pub shift: bool,
    pub off: bool,
    pub shown: Shown<'a>,
    pub view_mode: ViewMode,
    pub result_scroll: usize,
    /// Oldest first, at most `HISTORY_LIMIT`.
    pub history: &'a [Entry],
    pub history_pos: Option<usize>,
    /// Printed `ans`, `None` before the first result. Also `None` after a refused copy of the
    /// printed text (CONTRACTS §18.4), while the env still holds the value.
    pub ans: Option<&'a str>,
    /// `None` until `m` exists in the core.
    pub memory_nonzero: Option<bool>,
    pub approx: bool,
    /// An ignored key's cue is showing (§14.5): true from the ignored key until `CUE_MS` later
    /// (`Editor::tick`) or the next input.
    pub cue: bool,
    /// Line 2 for the shown entry or the browsed history entry, formatted by
    /// `views::line2` for `view_mode` (§14.9). Cached by the editor (recomputed only when the
    /// shown entry, `history_pos` or `view_mode` changes). `None` when no result is shown or the
    /// entry is an error; the screen then falls back to the error text / hint.
    pub result_text: Option<&'a str>,
}

impl Hint {
    /// The hint's text on line 2.
    pub fn text(self) -> &'static str {
        match self {
            Hint::StartWithParen => "start with (",
            Hint::ExtraClose(_) => "extra )",
            Hint::TooLong => "too long",
            Hint::FractionsNeedWhole => "fractions need whole numbers",
            Hint::FractionNeedsDenominator => "fraction needs a denominator",
        }
    }
}

impl Default for View<'_> {
    /// An empty, switched-on view: nothing typed, nothing shown, no history.
    fn default() -> Self {
        View {
            buffer: "",
            cursor: 0,
            depth: 0,
            match_pos: None,
            hint: None,
            shift: false,
            off: false,
            shown: Shown::Nothing,
            view_mode: ViewMode::Exact,
            result_scroll: 0,
            history: &[],
            history_pos: None,
            ans: None,
            memory_nonzero: None,
            approx: false,
            cue: false,
            result_text: None,
        }
    }
}

/// What line 2 shows, without the entry reference (the entry is always `history.last()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sh {
    Nothing,
    Result,
    Error,
    Hint(Hint),
}

/// Paren analysis of a buffer. Parens only; `[` `]` are ordinary chars here. Allocates nothing
/// (MS9: the old per-char `pair` vector was an unchecked allocation of up to ~32 KB on a 64-bit
/// host, 16 KB on the device, made on every `=` and every `view()` of a long entry).
struct Scan {
    /// The char count of the buffer.
    len: usize,
    first_extra: Option<usize>,
    depth: i32,
    /// The buffer ends inside a `;` comment.
    in_comment: bool,
}

/// What one char is, lexically (CONTRACTS §17.2): a string is `"` to the next unescaped `"`
/// (`\` escapes the next char), a comment is `;` to the end of the line. One byte of state, no
/// allocation: bracket counting and form counting both run on it.
#[derive(Default)]
struct Lex {
    in_str: bool,
    esc: bool,
    in_comment: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// An ordinary char outside strings and comments.
    Code,
    /// The opening `"` of a string.
    StrOpen,
    /// Inside a string (body or closing quote), or inside a comment after its `;`.
    Skip,
    /// The `;` that starts a comment.
    CommentStart,
}

impl Lex {
    fn step(&mut self, c: char) -> Tok {
        if self.in_str {
            if self.esc {
                self.esc = false;
            } else if c == '\\' {
                self.esc = true;
            } else if c == '"' {
                self.in_str = false;
            }
            return Tok::Skip;
        }
        if self.in_comment {
            if c == '\n' {
                self.in_comment = false;
                return Tok::Code;
            }
            return Tok::Skip;
        }
        match c {
            '"' => {
                self.in_str = true;
                Tok::StrOpen
            }
            ';' => {
                self.in_comment = true;
                Tok::CommentStart
            }
            _ => Tok::Code,
        }
    }
}

fn scan(s: &str) -> Scan {
    let mut open = 0i32;
    let mut first_extra = None;
    let mut extra = 0i32;
    let mut len = 0;
    let mut lex = Lex::default();
    for (i, c) in s.chars().enumerate() {
        len = i + 1;
        if lex.step(c) != Tok::Code {
            continue;
        }
        match c {
            '(' => open += 1,
            ')' if open > 0 => open -= 1,
            ')' => {
                extra += 1;
                first_extra.get_or_insert(i);
            }
            _ => {}
        }
    }
    let depth = if extra > 0 { -extra } else { open };
    Scan {
        len,
        first_extra,
        depth,
        in_comment: lex.in_comment,
    }
}

/// The char index of the paren that matches the paren at char index `i`, if it is a matched
/// paren: the same pairing as a left-to-right stack (an unmatched `)` or `(` has none).
fn paren_match(s: &str, i: usize) -> Option<usize> {
    // Strings and comments cannot be walked backwards, so both directions run forward.
    let c_i = s.chars().nth(i)?;
    if c_i != '(' && c_i != ')' {
        return None;
    }
    let mut lex = Lex::default();
    let mut open = 0i32;
    let mut d = 0i32;
    for (j, c) in s.chars().enumerate() {
        let code = lex.step(c) == Tok::Code;
        if j < i {
            if code {
                match c {
                    '(' => open += 1,
                    ')' if open > 0 => open -= 1,
                    _ => {}
                }
            }
            continue;
        }
        if !code {
            if j == i {
                // The char at `i` sits in a string or a comment: it is no paren.
                return None;
            }
            continue;
        }
        if c_i == '(' {
            match c {
                '(' => d += 1,
                ')' => {
                    d -= 1;
                    if d == 0 {
                        return Some(j);
                    }
                }
                _ => {}
            }
            continue;
        }
        break;
    }
    if c_i == '(' {
        return None;
    }
    // `)` at `i`: matched only if a `(` is open before it (`open` is its depth). Its partner is
    // the last `(` before `i` that brought the depth up to `open`.
    if open == 0 {
        return None;
    }
    let mut lex = Lex::default();
    let mut depth = 0i32;
    let mut cand = None;
    for (j, c) in s.chars().enumerate().take(i) {
        if lex.step(c) != Tok::Code {
            continue;
        }
        match c {
            '(' => {
                depth += 1;
                if depth == open {
                    cand = Some(j);
                }
            }
            ')' if depth > 0 => depth -= 1,
            _ => {}
        }
    }
    cand
}

/// How many top-level forms the text holds (`(a)b` is 2, `1 2` is 2, `[1 2]` is 1). `{ }` and
/// `#{` delimit one form, `'` belongs to the form after it, a string is one token and a `;`
/// comment is nothing (CONTRACTS §17.2).
fn form_count(s: &str) -> usize {
    let mut depth = 0i32;
    let mut n = 0;
    let mut in_tok = false;
    // A `'` at depth 0 has counted its form; the next form to start is the same form.
    let mut glued = false;
    // The token so far is a lone `#` (already counted), so a `{` right after it opens a set.
    let mut hash = false;
    let mut lex = Lex::default();
    for c in s.chars() {
        let tok = lex.step(c);
        if tok == Tok::Skip {
            continue;
        }
        let was_hash = core::mem::take(&mut hash);
        // A form starts at depth 0.
        let mut start = |depth: i32, glued: &mut bool| {
            if depth == 0 {
                if *glued {
                    *glued = false;
                } else {
                    n += 1;
                }
            }
        };
        if tok == Tok::CommentStart {
            in_tok = false;
            continue;
        }
        if tok == Tok::StrOpen {
            if !in_tok {
                start(depth, &mut glued);
            }
            in_tok = false;
            continue;
        }
        match c {
            '(' | '[' | '{' => {
                if !(c == '{' && was_hash && in_tok) {
                    start(depth, &mut glued);
                }
                depth += 1;
                in_tok = false;
            }
            ')' | ']' | '}' => {
                depth = (depth - 1).max(0);
                in_tok = false;
            }
            c if c.is_whitespace() || c == ',' => in_tok = false,
            '\'' | '@' if !in_tok => {
                if depth == 0 && !glued {
                    n += 1;
                    glued = true;
                }
            }
            _ => {
                if !in_tok {
                    start(depth, &mut glued);
                    hash = c == '#';
                }
                in_tok = true;
            }
        }
    }
    n
}

/// Default idle time before auto-off (§14.5), in ms; a Preference (`prefs::auto_off_from_pref`).
pub const AUTO_OFF_MS: u64 = 120_000;

/// The state is saved once it has not changed for this long (flash wear), in ms; also on OFF and
/// auto-off, and on `Editor::flush`.
pub const SAVE_IDLE_MS: u64 = 2000;

/// Bytes `save` leaves beyond three snapshot-sized blocks for the services' own framing (length
/// prefix, up to 594 B of preferences, the journal header) and allocator rounding.
const SAVE_ENVELOPE_SLACK: usize = 1024;

/// How long C must stay down to turn the device off (rev 6), in ms.
pub const HOLD_OFF_MS: u64 = 2000;

/// How long the ignored-key cue shows (§14.5), in ms.
pub const CUE_MS: u64 = 300;
/// How long line 2 of `(+ 2 2)` reads `Fish`, and then how long between letters going.
pub const FISH_MS: u64 = 1_000;
pub const FISH_LETTER_MS: u64 = 120;
const FISH: &str = "Fish";

/// State of a C press that arrived as `Input::KeyDown(Key::C)` (see `Editor::c_hold`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CHold {
    /// C is down since this `now_ms` and has done nothing yet: a release before `HOLD_OFF_MS`
    /// acts as a C press, `tick` after it turns the device off.
    Pending(u64),
    /// The press has been used up (it turned the device off, woke it, was part of a chord, or
    /// acted at once): its release does nothing.
    Spent,
}

/// A hint wider than the line scrolls one column per this many ms (`Editor::tick`).
pub const HINT_SCROLL_MS: u64 = 300;

/// A scrolling hint rests this long at its end before it wraps to the start.
pub const HINT_END_PAUSE_MS: u64 = 1200;

/// Where a number's literal stands at some point in the buffer (fraction / exponent entry rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Num {
    /// Not inside a number literal.
    None,
    /// Whole digits (`12`, `-12`).
    Int,
    /// Digits and a `.` (`1.`).
    Dot0,
    /// Digits `.` digits (`1.5`).
    Dec,
    /// A `/` just typed (`3/`): a denominator is owed.
    Den0,
    /// A whole fraction (`3/4`).
    Den,
    /// `E` just typed.
    E0,
    /// `E-` just typed.
    ESign,
    /// An exponent with digits (`1E3`, `6.02E-23`).
    Exp,
}

pub struct Editor {
    /// Shared so that the env's cancel/busy hooks can reach it (`install_hooks`).
    services: Rc<RefCell<Box<dyn Services>>>,
    auto_off_ms: u64,
    /// `now_ms` at the last input (auto-off).
    last_input_ms: u64,
    /// The ignored-key cue shows until this `now_ms`.
    cue_until: Option<u64>,
    /// Cached `View::result_text` and the state it was computed for: (history index of the shown
    /// entry, view mode, evaluations run, history length).
    text_cache: Option<String>,
    text_key: (Option<usize>, ViewMode, usize, usize),
    /// `now_ms` of the last auto-scroll step of a long hint (None = not scrolling yet).
    hint_scroll_at: Option<u64>,
    /// The Fish on line 2 (`step_fish`): when it began, and how many letters are left.
    fish: Option<(u64, usize)>,
    /// `tick` has run: this editor has a clock.
    ticked: bool,
    /// Persisted state changed at this `now_ms` and has not been saved yet.
    dirty_since: Option<u64>,
    /// The "first key since" state the current key took (restored if the key is ignored).
    begun: (bool, bool, Option<usize>),
    buffer: String,
    /// Char index, `0..=len`.
    cursor: usize,
    history: Vec<Entry>,
    env: Env,
    shown: Sh,
    shift: bool,
    off: bool,
    view_mode: ViewMode,
    result_scroll: usize,
    history_pos: Option<usize>,
    ans: Option<String>,
    /// Continue from answer is armed: last action was a successful result, no key since.
    continue_ok: bool,
    /// The buffer is exactly a Continue-from-answer insertion `(op ans `.
    just_continued: bool,
    /// Buffer and cursor before the last DEL, C or AC.
    undo: Option<(String, usize)>,
    /// The C key is down (device path `KeyDown`/`KeyUp`).
    c_hold: Option<CHold>,
    /// History index of the entry the last REPLAY recalled (valid until another key).
    replay_pos: Option<usize>,
    /// What line 2 showed just before Continue from answer inserted `(op ans `.
    pre_continue_shown: Sh,
    /// The user's definitions as entered (`Source` bodies only), oldest first, within `DEFS_BYTES`.
    defs: Rc<RefCell<Defs>>,
    /// The half-typed line in the last snapshot (`line_mark`).
    saved_line: u64,
    /// How many evaluations have run (for hosts that must know whether `=` made an entry).
    evals: usize,
    /// Input was refused at `MAX_ENTRY_CHARS` and the buffer has not been edited since: the entry
    /// is not what the user typed, so `=` / M+ / M− refuse to evaluate it (keep "too long").
    refused: bool,
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

impl core::fmt::Debug for Editor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Editor")
            .field("buffer", &self.buffer)
            .field("cursor", &self.cursor)
            .field("history", &self.history)
            .field("shown", &self.shown)
            .finish_non_exhaustive()
    }
}

impl Editor {
    pub fn new() -> Self {
        Self::with_services(Box::new(MemoryServices::default()))
    }

    /// The calculator's env: the language plus the prelude (`m`, `m+`, `m-`, `mc`).
    fn new_env() -> Env {
        let env = Env::with_prelude();
        env.enter_repl();
        env
    }

    /// An editor that owns `services` (§13): loads the saved snapshot, if any, and saves a new one
    /// once the state has been idle for `SAVE_IDLE_MS` (`tick`), on OFF / auto-off, and on `flush`.
    /// An unreadable snapshot starts fresh.
    pub fn with_services(mut services: Box<dyn Services>) -> Self {
        let snapshot = services.load_state().and_then(|b| restore_all(&b));
        let now = services.now_ms();
        let mut ed = Editor {
            services: Rc::new(RefCell::new(services)),
            auto_off_ms: AUTO_OFF_MS,
            last_input_ms: now,
            cue_until: None,
            text_cache: None,
            text_key: (None, ViewMode::Exact, 0, 0),
            hint_scroll_at: None,
            fish: None,
            ticked: false,
            dirty_since: None,
            begun: (false, false, None),
            buffer: String::new(),
            cursor: 0,
            history: Vec::new(),
            env: Self::new_env(),
            shown: Sh::Nothing,
            shift: false,
            off: false,
            view_mode: ViewMode::Exact,
            result_scroll: 0,
            history_pos: None,
            ans: None,
            continue_ok: false,
            just_continued: false,
            undo: None,
            c_hold: None,
            replay_pos: None,
            pre_continue_shown: Sh::Nothing,
            defs: Rc::default(),
            saved_line: 0,
            evals: 0,
            refused: false,
        };
        ed.install_hooks();
        if let Some((s, session)) = snapshot {
            ed.apply(s);
            ed.apply_session(session);
        }
        ed.saved_line = ed.line_mark();
        ed.sync_text();
        ed
    }

    /// Where what a program prints goes (`println`, `doc`, `pst` …): `None` drops it (the default:
    /// the device's screen shows only the result). A REPL host such as the workbench sets one.
    pub fn set_out(&self, out: Option<crate::env::OutHook>) {
        self.env.set_out(out);
    }

    /// Wire the services' `cancel_requested` / `busy` into the env's eval hooks (R§12).
    fn install_hooks(&self) {
        let (a, b) = (self.services.clone(), self.services.clone());
        self.env.set_hooks(
            Gc::new(move || a.borrow_mut().cancel_requested()),
            Gc::new(move || b.borrow_mut().busy()),
        );
        self.env.set_def_sources(Some(Defs::source_hook(&self.defs)));
    }

    fn now(&self) -> u64 {
        self.services.borrow_mut().now_ms()
    }

    /// Called by the device loop every few ms: ends the cue after `CUE_MS` and turns the device off
    /// after `auto_off_ms` without input (the same state as a C hold; any input wakes it). A C held
    /// down (`KeyDown`) for `HOLD_OFF_MS` turns the device off here, once.
    pub fn tick(&mut self) {
        self.ticked = true;
        let now = self.now();
        if self.cue_until.is_some_and(|t| now >= t) {
            self.cue_until = None;
        }
        if let Some(CHold::Pending(t0)) = self.c_hold
            && !self.off
            && now.saturating_sub(t0) >= HOLD_OFF_MS
        {
            self.c_hold = Some(CHold::Spent);
            self.hint_scroll_at = None;
            self.action(Action::Off);
            self.sync_text();
        }
        if !self.off
            && self.auto_off_ms > 0
            && now.saturating_sub(self.last_input_ms) >= self.auto_off_ms
        {
            self.off = true;
            self.shift = false;
            self.fish = None;
            self.flush();
        }
        if self
            .dirty_since
            .is_some_and(|t| now.saturating_sub(t) >= SAVE_IDLE_MS)
        {
            self.flush();
        }
        self.step_fish(now);
        self.scroll_long_hint(now);
    }

    /// 2 + 2 is Fish (CADR-0111): after exactly `(+ 2 2)`, line 2 reads `Fish` for `FISH_MS`, then
    /// loses a letter every `FISH_LETTER_MS`, and then shows the real 4. Only line 2: the value, `ans`
    /// and the history are 4 throughout. Any input ends it at once. Only an editor that is ticked
    /// shows it: one with no clock (a single evaluation in wasm) could never take it away.
    fn step_fish(&mut self, now: u64) {
        let Some((t0, _)) = self.fish else { return };
        let gone = match now.saturating_sub(t0).checked_sub(FISH_MS) {
            None => 0,
            Some(t) => 1 + (t / FISH_LETTER_MS) as usize,
        };
        self.fish = FISH.len().checked_sub(gone).map(|left| (t0, left));
    }

    /// Show the real result now (the Calculator is leaving the screen).
    pub fn end_fish(&mut self) {
        self.fish = None;
    }

    /// True while line 2 changes with the clock, so a host must keep drawing.
    pub fn animating(&self) -> bool {
        !self.off && self.fish.is_some()
    }

    /// A hint wider than the line scrolls by itself: one column per `HINT_SCROLL_MS`, a pause at
    /// the end, then back to the start.
    fn scroll_long_hint(&mut self, now: u64) {
        let Sh::Hint(h) = self.shown else {
            self.hint_scroll_at = None;
            return;
        };
        let n = h.text().chars().count();
        if self.off || n <= RESULT_COLS {
            self.hint_scroll_at = None;
            return;
        }
        let max = n - RESULT_COLS;
        let last = *self.hint_scroll_at.get_or_insert(now);
        let wait = if self.result_scroll >= max {
            HINT_END_PAUSE_MS
        } else {
            HINT_SCROLL_MS
        };
        if now.saturating_sub(last) >= wait {
            self.result_scroll = if self.result_scroll >= max {
                0
            } else {
                self.result_scroll + 1
            };
            self.hint_scroll_at = Some(now);
        }
    }

    /// The history index of the entry line 2 shows: the browsed one, else the shown result/error.
    fn shown_index(&self) -> Option<usize> {
        match (self.history_pos, self.shown) {
            (Some(p), _) if p < self.history.len() => Some(p),
            (None, Sh::Result) => self.history.len().checked_sub(1),
            _ => None,
        }
    }

    /// Recompute the cached result text when (shown entry, view mode, evaluations, history length)
    /// changed since the last call; otherwise do nothing.
    fn sync_text(&mut self) {
        let key = (
            self.shown_index(),
            self.view_mode,
            self.evals,
            self.history.len(),
        );
        if key == self.text_key {
            return;
        }
        self.text_key = key;
        self.text_cache = key.0.and_then(|i| match &self.history[i].output {
            // `line2` builds a `String` of about the printed length (views.rs is not on the
            // helpers): ask `mem` for it first; if refused, show no formatted text (the screen
            // falls back) and recompute on the next call.
            Ok(p) if mem::check(p.len().saturating_mul(2).saturating_add(32)).is_err() => {
                self.text_key = (None, self.view_mode, usize::MAX, usize::MAX);
                None
            }
            Ok(p) => Some(crate::views::line2(p, self.view_mode)),
            Err(_) => None,
        });
    }

    /// The printed value of the shown/browsed entry (before view formatting).
    fn shown_printed(&self) -> Option<&str> {
        self.shown_index()
            .and_then(|i| self.history[i].output.as_ref().ok())
            .map(String::as_str)
    }

    /// Save the snapshot now if anything changed since the last save (flash wear: the editor
    /// itself only saves when idle, on OFF and on auto-off).
    pub fn flush(&mut self) {
        // Typing alone does not start the idle save; leaving the Calculator or OFF keeps the line.
        if self.dirty_since.is_some() || self.line_mark() != self.saved_line {
            if self.save() {
                self.dirty_since = None;
                self.saved_line = self.line_mark();
            } else {
                // Skipped for want of memory: stay dirty and try again after `SAVE_IDLE_MS`.
                self.dirty_since = Some(self.now());
            }
        }
    }

    /// Set the idle time before auto-off, in ms. 0 turns auto-off off.
    pub fn set_auto_off_ms(&mut self, ms: u64) {
        self.auto_off_ms = ms;
    }

    /// The idle time before auto-off, in ms (0 = never).
    pub fn auto_off_ms(&self) -> u64 {
        self.auto_off_ms
    }

    /// A fingerprint of the half-typed line and its cursor (FNV-1a).
    fn line_mark(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64 ^ self.cursor as u64;
        for b in self.buffer.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// Rebuild the definitions and the half-typed line.
    fn apply_session(&mut self, s: Session) {
        let defs = self.defs.clone();
        defs.borrow_mut().restore(s.defs, &self.env);
        let n = s.line.chars().count();
        if n <= MAX_ENTRY_CHARS {
            self.buffer = s.line;
            self.cursor = s.cursor.min(n);
        }
    }

    /// Load restored state into a fresh editor.
    fn apply(&mut self, mut s: Snapshot) {
        self.ans = restore_values(&mut s, &self.env);
        self.history = s.history;
        self.trim_history();
    }

    /// Save the snapshot (CONTRACTS §18.4, T-X3). Runs from the idle `tick`, outside any entry.
    /// It borrows the values and the history (no clone of either), plans the size, compares it
    /// with `mem::headroom()`, then encodes into one buffer reserved through `mem`. Returns
    /// `false`, having saved nothing, if the room is short or a reservation is refused; the
    /// caller keeps the state dirty. It never panics.
    ///
    /// The answers and the history come before the definitions: short of memory they are saved
    /// without them, and if their remembered entries are what is in the way, those are let go (the
    /// definitions stay in force until the power is cut).
    fn save(&mut self) -> bool {
        if self.try_save() {
            return true;
        }
        if self.defs.borrow().0.is_empty() {
            return false;
        }
        *self.defs.borrow_mut() = Defs::default();
        self.try_save()
    }

    fn try_save(&self) -> bool {
        let defs = self.defs.borrow();
        let bytes = with_person(
            &self.env,
            &defs,
            &self.history,
            (&self.buffer, self.cursor),
            |mut parts| {
                let fits = |p: &Plan| {
                    mem::headroom()
                        >= p.total
                            .saturating_mul(3)
                            .saturating_add(SAVE_ENVELOPE_SLACK)
                };
                let mut plan = parts.plan();
                // Short of memory: the answers and the history are saved without the definitions.
                if !parts.defs.is_empty() && !plan.as_ref().is_ok_and(fits) {
                    parts.defs = &[];
                    plan = parts.plan();
                }
                let Ok(plan) = plan else {
                    return None;
                };
                // Three blocks of about `plan.total` are live at once on a device: (1) our buffer,
                // (2) the Services envelope copy (`MemoryServices::save_state` `to_vec`; the firmware's
                // `store::encode`, 2 + len + prefs) and (3) the journal record (`vec![0xFF; record_len]`,
                // len + header). Blocks 2 and 3 are not ours to reserve, so leave room for them here, or
                // they could pass `HEAP_BUDGET` on bare metal and abort. The rule is target-independent
                // on purpose: every target saves under the same condition.
                if !fits(&plan) {
                    return None;
                }
                parts.write(&plan).ok()
            },
        );
        let Some(bytes) = bytes else {
            return false;
        };
        self.services.borrow_mut().save_state(&bytes);
        true
    }

    fn trim_history(&mut self) {
        let n = self.history.len();
        if n > HISTORY_LIMIT {
            self.history.drain(..n - HISTORY_LIMIT);
        }
        // Byte cap: drop the oldest while over budget, but always keep the newest entry.
        while self.history.len() > 1 && history_bytes(&self.history) > HISTORY_BYTES {
            self.history.remove(0);
        }
    }

    /// Ignore the key: show the cue (and, with `hint`, the hint on line 2). The entry is untouched
    /// and the key does not count as "a key since the result" (Continue, REPLAY, DEL state stay).
    fn ignore(&mut self, hint: Option<Hint>) {
        (self.continue_ok, self.just_continued, self.replay_pos) = self.begun;
        if let Some(h) = hint {
            self.shown = Sh::Hint(h);
            self.result_scroll = 0;
        }
        self.cue_until = Some(self.now().saturating_add(CUE_MS));
    }

    /// A fraction slash with no denominator digit after it, anywhere in the buffer.
    fn has_dangling_slash(&self) -> bool {
        let chars: Vec<char> = self.buffer.chars().collect();
        chars.iter().enumerate().any(|(i, c)| {
            *c == '/'
                && !chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())
                && self.num_before(i + 1) == Num::Den0
        })
    }

    /// Where the number literal ending at char index `idx` stands.
    fn num_before(&self, idx: usize) -> Num {
        let chars: Vec<char> = self.buffer.chars().take(idx).collect();
        let mut start = chars.len();
        while start > 0 && matches!(chars[start - 1], '0'..='9' | '.' | '/' | 'E' | '-') {
            start -= 1;
        }
        if start == chars.len()
            || (start > 0 && !matches!(chars[start - 1], ' ' | '(' | ')' | '[' | ']'))
        {
            return Num::None;
        }
        let mut it = chars[start..].iter().copied().peekable();
        if it.peek() == Some(&'-') {
            it.next();
        }
        let mut st = Num::None;
        for c in it {
            st = match (st, c) {
                (Num::None, '0'..='9') => Num::Int,
                (Num::Int, '0'..='9') => Num::Int,
                (Num::Int, '.') => Num::Dot0,
                (Num::Int, '/') => Num::Den0,
                (Num::Int | Num::Dec, 'E') => Num::E0,
                (Num::Dot0 | Num::Dec, '0'..='9') => Num::Dec,
                (Num::Den0 | Num::Den, '0'..='9') => Num::Den,
                (Num::E0, '-') => Num::ESign,
                (Num::E0 | Num::ESign | Num::Exp, '0'..='9') => Num::Exp,
                _ => return Num::None,
            };
        }
        st
    }

    /// `Editor::input(Input::Key(k))`.
    pub fn press(&mut self, key: Key) {
        self.input(Input::Key(key));
    }

    /// Number of evaluations run so far (successes and errors). Grows by one per entry made.
    pub fn eval_count(&self) -> usize {
        self.evals
    }

    /// Feed one input. The SHIFT latch is consumed only by a key press, never by `Text` or an
    /// encoder event.
    pub fn input(&mut self, input: Input) {
        self.hint_scroll_at = None;
        let before = self.shown;
        self.input_inner(input);
        // A different hint (or a hint replacing a result) starts from the left edge.
        if self.shown != before && matches!(self.shown, Sh::Hint(_)) {
            self.result_scroll = 0;
        }
        self.sync_text();
    }

    fn input_inner(&mut self, input: Input) {
        // A C release is not an input for waking, auto-off or the cue: it only resolves a press.
        if let Input::KeyUp(k) = input {
            if k == Key::C {
                // A short C press acts now, at release; a hold or a chord already used it up.
                let was = self.c_hold.take();
                if matches!(was, Some(CHold::Pending(_))) && !self.off {
                    self.input_inner(Input::Key(Key::C));
                }
            }
            return;
        }
        if input == Input::KeyDown(Key::C) && matches!(self.c_hold, Some(CHold::Pending(_))) {
            return; // a repeat of the press already seen
        }
        self.last_input_ms = self.now();
        self.cue_until = None;
        self.fish = None;
        // C is still down and another input arrives (a chord): the C acts first, as a short press.
        if let Some(CHold::Pending(_)) = self.c_hold {
            self.c_hold = Some(CHold::Spent);
            if !self.off {
                self.input_inner(Input::Key(Key::C));
            }
        }
        if self.off {
            // While off, any input only wakes the device. A C that wakes it is used up.
            self.off = false;
            self.shift = false;
            if input == Input::KeyDown(Key::C) || input == Input::Hold(Key::C) {
                self.c_hold = Some(CHold::Spent);
            }
            return;
        }
        match input {
            Input::KeyUp(_) => {}
            Input::KeyDown(Key::C) => {
                if self.shift {
                    // SHIFT+C is AC: nothing to hold for, act at once.
                    self.c_hold = Some(CHold::Spent);
                    self.input_inner(Input::Key(Key::C));
                } else {
                    self.c_hold = Some(CHold::Pending(self.last_input_ms));
                }
            }
            Input::KeyDown(k) => self.input_inner(Input::Key(k)),
            // SHIFT latched: SHIFT+C is AC on every path (the device acts at key-down).
            Input::Hold(Key::C) if self.shift => self.input_inner(Input::Key(Key::C)),
            Input::Hold(Key::C) => self.action(Action::Off),
            Input::Hold(k) => self.input_inner(Input::Key(k)),
            Input::Text(c) => {
                self.begin();
                if !c.is_control() {
                    self.edited();
                    self.insert(&c.to_string());
                }
            }
            Input::Key(Key::Shift) => self.shift = !self.shift,
            Input::Key(k) => {
                let action = if self.shift {
                    shifted(k).unwrap_or_else(|| primary(k))
                } else {
                    primary(k)
                };
                self.shift = false;
                self.action(action);
            }
            Input::Encoder(e) => self.encoder(e, true),
        }
    }

    /// A7: a wheel click is the old encoder press (cursor to start/end, history recall), except
    /// that it no longer cycles the result view (that is `cycle_view`, the double click).
    pub fn wheel_click(&mut self) {
        self.wheel_step(false);
    }

    /// A7: the double click: next result view (exact, decimal, scientific); same as SHIFT+`=`.
    pub fn cycle_view(&mut self) {
        self.wheel_step(true);
    }

    fn wheel_step(&mut self, cycle: bool) {
        self.hint_scroll_at = None;
        self.last_input_ms = self.now();
        self.cue_until = None;
        self.fish = None;
        if cycle {
            let (cont, _, _) = self.begin();
            // Display-side only: it does not disturb Continue from answer.
            self.continue_ok = cont;
            self.step_view_mode();
        } else {
            self.encoder(EncoderEvent::Press, false);
        }
        self.sync_text();
    }

    /// The shell saw input that never reached the editor (another app, the menu): restart the
    /// auto-off clock (§15.9 rule 1).
    pub fn note_activity(&mut self) {
        self.last_input_ms = self.now();
    }

    /// The time of the last input; at first, of the editor's making.
    pub fn last_input_ms(&self) -> u64 {
        self.last_input_ms
    }

    /// The device is off (hold C, or auto-off).
    pub fn is_off(&self) -> bool {
        self.off
    }

    /// Turn off as hold C does (§15.9 rule 1: the shell calls it for a hold outside the Calculator).
    pub fn power_off(&mut self) {
        if !self.off {
            self.action(Action::Off);
            self.sync_text();
        }
    }

    /// The menu opened while C was down: that press is used up, so it neither turns the device off
    /// at `HOLD_OFF_MS` nor acts as a short C when it is released.
    pub fn cancel_c_hold(&mut self) {
        if matches!(self.c_hold, Some(CHold::Pending(_))) {
            self.c_hold = Some(CHold::Spent);
        }
    }

    /// Wake from off without acting on anything: the shell consumes the waking input.
    pub fn wake(&mut self) {
        self.last_input_ms = self.now();
        self.cue_until = None;
        self.fish = None;
        self.off = false;
        self.shift = false;
    }

    /// Take the "first key since" state. Returns (continue armed, just continued, replay index).
    fn begin(&mut self) -> (bool, bool, Option<usize>) {
        (
            core::mem::take(&mut self.continue_ok),
            core::mem::take(&mut self.just_continued),
            self.replay_pos.take(),
        )
    }

    /// The buffer changed or was replaced: line 2 and history browsing reset.
    fn edited(&mut self) {
        self.refused = false;
        self.shown = Sh::Nothing;
        self.history_pos = None;
        self.result_scroll = 0;
    }

    fn len(&self) -> usize {
        self.buffer.chars().count()
    }

    fn byte(&self, char_idx: usize) -> usize {
        self.buffer
            .char_indices()
            .nth(char_idx)
            .map_or(self.buffer.len(), |(b, _)| b)
    }

    /// Insert at the cursor. Text that would push the buffer past `MAX_ENTRY_CHARS` is ignored.
    fn insert(&mut self, text: &str) {
        if self.len() + text.chars().count() > MAX_ENTRY_CHARS {
            self.shown = Sh::Hint(Hint::TooLong);
            self.refused = true;
            return;
        }
        let at = self.byte(self.cursor);
        self.buffer.insert_str(at, text);
        self.cursor += text.chars().count();
    }

    /// The run of digits and dots around the cursor already holds a `.`.
    fn in_number_with_dot(&self) -> bool {
        let chars: Vec<char> = self.buffer.chars().collect();
        let part = |c: &&char| c.is_ascii_digit() || **c == '.';
        let before = chars[..self.cursor].iter().rev().take_while(part);
        let after = chars[self.cursor..].iter().take_while(part);
        before.chain(after).any(|c| *c == '.')
    }

    fn set_buffer(&mut self, text: String) {
        self.buffer = text;
        self.cursor = self.len();
    }

    fn action(&mut self, a: Action) {
        let (cont, jc, replay) = self.begin();
        self.begun = (cont, jc, replay);
        match a {
            Action::Insert(s) => {
                let st = self.num_before(self.cursor);
                if st == Num::Den0 && !s.chars().all(|c| c.is_ascii_digit()) {
                    return self.ignore(Some(Hint::FractionNeedsDenominator));
                }
                // A second `.` in one number (also after `E`, or in a fraction) is ignored.
                let no_dot = matches!(
                    st,
                    Num::Dot0 | Num::Dec | Num::Den | Num::E0 | Num::ESign | Num::Exp
                );
                if (s == "." && (no_dot || self.in_number_with_dot()))
                    || (s == "-" && st == Num::ESign)
                {
                    return self.ignore(None);
                }
                self.edited();
                self.insert(s);
            }
            Action::Operator(op) => {
                let shown_before = self.shown;
                let st = self.num_before(self.cursor);
                if st == Num::Den0 {
                    return self.ignore(Some(Hint::FractionNeedsDenominator));
                }
                if cont && self.buffer.is_empty() {
                    self.edited();
                    self.insert(&format!("({op} ans "));
                    self.just_continued = self.buffer.starts_with('(');
                    self.pre_continue_shown = shown_before;
                } else if op == "/" && st != Num::None {
                    match st {
                        // A whole number: `3` then `÷` types the ratio literal `3/`.
                        Num::Int => {
                            self.edited();
                            self.insert("/");
                        }
                        // An already complete fraction (`3/4`): nothing sensible follows.
                        Num::Den => self.ignore(None),
                        // A decimal or exponent number.
                        _ => self.ignore(Some(Hint::FractionsNeedWhole)),
                    }
                } else {
                    self.edited();
                    self.insert(&format!("{op} "));
                }
            }
            Action::Space => {
                if self.num_before(self.cursor) == Num::Den0 {
                    return self.ignore(Some(Hint::FractionNeedsDenominator));
                }
                self.edited();
                let prev = self
                    .cursor
                    .checked_sub(1)
                    .and_then(|i| self.buffer.chars().nth(i));
                if !matches!(prev, None | Some(' ') | Some('(')) {
                    self.insert(" ");
                }
            }
            Action::Exponent => match self.num_before(self.cursor) {
                Num::Den0 => self.ignore(Some(Hint::FractionNeedsDenominator)),
                Num::Int | Num::Dec => {
                    self.edited();
                    self.insert("E");
                }
                _ => self.ignore(None),
            },
            Action::Delete => self.delete(jc),
            Action::Remove => self.remove_token(jc),
            Action::Eval => self.eval_key(cont),
            Action::Clear => self.clear_entry(),
            Action::ShiftLatch => self.shift = !self.shift,
            Action::MemAdd => self.mem("m+", cont),
            Action::MemSub => self.mem("m-", cont),
            Action::MemClear => self.mem_clear(),
            Action::Off => {
                // Waking restores the exact previous state, Continue from answer included.
                self.continue_ok = cont;
                self.just_continued = jc;
                self.replay_pos = replay;
                self.off = true;
                self.shift = false;
                self.flush();
            }
            Action::Undo => {
                if let Some((b, c)) = self.undo.take() {
                    self.buffer = b;
                    self.cursor = c;
                    self.edited();
                }
            }
            Action::Replay => self.replay(replay),
            Action::CycleView => {
                // Display-side only: it does not disturb Continue from answer.
                self.continue_ok = cont;
                self.step_view_mode();
            }
            // The shell's (`Shell::input`).
            Action::Mute => self.continue_ok = cont,
        }
    }

    /// Next view mode. With a result shown, views that format identically to the current one are
    /// skipped (one SHIFT+= on `1204400000000000000000000` shows `1.2044E24`).
    fn step_view_mode(&mut self) {
        let next = |m: ViewMode| match m {
            ViewMode::Exact => ViewMode::Decimal,
            ViewMode::Decimal => ViewMode::Scientific,
            ViewMode::Scientific => ViewMode::Exact,
        };
        let mut mode = next(self.view_mode);
        if let Some(p) = self.shown_printed() {
            // All three views look the same: the mode does not change.
            let cur = crate::views::line2(p, self.view_mode);
            let mut m = mode;
            let mut found = false;
            for _ in 0..2 {
                if crate::views::line2(p, m) != cur {
                    mode = m;
                    found = true;
                    break;
                }
                m = next(m);
            }
            if !found {
                mode = self.view_mode;
            }
        }
        self.view_mode = mode;
        self.result_scroll = 0;
    }

    fn delete(&mut self, just_continued: bool) {
        if just_continued {
            // Back out of a whole `(op ans ` in one step.
            self.undo = Some((self.buffer.clone(), self.cursor));
            self.buffer.clear();
            self.cursor = 0;
            self.edited();
            // Exact previous state: the result is shown again and Continue is armed again.
            self.shown = self.pre_continue_shown;
            self.continue_ok = true;
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.undo = Some((self.buffer.clone(), self.cursor));
        let at = self.byte(self.cursor - 1);
        self.buffer.remove(at);
        self.cursor -= 1;
        self.edited();
    }

    /// AC: empty the entry (saved for UNDO), the hint and the shown result. `ans`, `m` and the
    /// history are untouched.
    fn clear_entry(&mut self) {
        if !self.buffer.is_empty() {
            self.undo = Some((self.buffer.clone(), self.cursor));
        }
        self.buffer.clear();
        self.cursor = 0;
        self.edited();
    }

    /// C (rev 6): remove the token at the cursor, or the one just before it.
    ///
    /// A token is a maximal run of chars that are not a space or a parenthesis (`12`, `3/4`,
    /// `1E3`, `ans`, `sqrt`, `@m`, `+`). The cursor is "on" the char after it (`cursor`), so:
    /// that char starts or lies inside a token -> that token; the cursor is on a space or a
    /// parenthesis or at the end -> the nearest token before it, looking back over spaces only
    /// (ANY parenthesis in the way, or the start, means nothing is removable: ignored with the
    /// cue; so on the `)` of `(+ 1 2)` C removes `2`, but at the end of it, or on the space after
    /// the inner `)` of `(* (+ 1 2) 3)`, it is ignored).
    /// With an empty entry C acts as AC if there is a result, hint, error or armed Continue to
    /// clear, else it is ignored with the cue. One space after the token goes with it (an
    /// operator takes its trailing space). With none, the space before the token stays: the
    /// result is `(+ 1 )` with the cursor after the space, as after SPC, so the next token typed
    /// never joins another. A parenthesis is never removed. The cursor ends where the token began.
    /// Right after a Continue-from-answer insertion `(op ans ` it backs out the whole insertion
    /// like DEL. The old buffer is saved for UNDO.
    fn remove_token(&mut self, just_continued: bool) {
        if just_continued {
            return self.delete(true);
        }
        if self.buffer.is_empty() {
            // Nothing to remove. With a result, hint or error on screen, or Continue from answer
            // armed, C then does what AC does (clears them, disarms Continue: "after C or AC");
            // with nothing at all it is an ignored key.
            if self.shown == Sh::Nothing && !self.begun.0 {
                return self.ignore(None);
            }
            return self.clear_entry();
        }
        let chars: Vec<char> = self.buffer.chars().collect();
        let is_tok = |c: char| c != ' ' && c != '(' && c != ')';
        let at = |i: usize| chars.get(i).copied();
        let mut probe = self.cursor;
        if !at(probe).is_some_and(is_tok) {
            // On a space, a parenthesis or at the end: the token just before, looking back over
            // spaces only. ANY parenthesis (or the start) in the way ends the search: C never
            // reaches into a closed form.
            while probe > 0 && chars[probe - 1] == ' ' {
                probe -= 1;
            }
            if probe == 0 || !is_tok(chars[probe - 1]) {
                return self.ignore(None);
            }
            probe -= 1;
        }
        let mut s = probe;
        while s > 0 && is_tok(chars[s - 1]) {
            s -= 1;
        }
        let mut e = probe + 1;
        while e < chars.len() && is_tok(chars[e]) {
            e += 1;
        }
        if at(e) == Some(' ') {
            e += 1;
        }
        self.undo = Some((self.buffer.clone(), self.cursor));
        let (bs, be) = (self.byte(s), self.byte(e));
        self.buffer.replace_range(bs..be, "");
        self.cursor = s;
        self.edited();
    }

    fn replay(&mut self, prev: Option<usize>) {
        let n = self.history.len();
        if n == 0 {
            return;
        }
        let idx = match prev {
            Some(i) => i.saturating_sub(1),
            None => n - 1,
        };
        let input = self.history[idx].input.clone();
        if !self.buffer.is_empty() {
            self.undo = Some((self.buffer.clone(), self.cursor));
        }
        self.set_buffer(input);
        self.replay_pos = Some(idx);
        self.edited();
    }

    /// Append `)` x depth (only when depth > 0), then flag a stray `)` or several forms.
    /// Returns true when the entry may be evaluated; otherwise `shown` holds the hint.
    fn close_and_check(&mut self) -> bool {
        let sc = scan(&self.buffer);
        if sc.depth > 0 {
            // An entry that ends inside a `;` comment needs a newline first, or the `)` would
            // land in the comment.
            let nl = usize::from(sc.in_comment);
            if self.len() + nl + sc.depth as usize > MAX_ENTRY_CHARS {
                // cannot close within the cap: `=` is ignored
                self.shown = Sh::Hint(Hint::TooLong);
                return false;
            }
            if sc.in_comment {
                self.buffer.push('\n');
            }
            for _ in 0..sc.depth {
                self.buffer.push(')');
            }
            self.cursor = self.len();
        }
        if let Some(p) = scan(&self.buffer).first_extra {
            self.shown = Sh::Hint(Hint::ExtraClose(p));
            return false;
        }
        if form_count(&self.buffer) > 1 {
            self.shown = Sh::Hint(Hint::StartWithParen);
            return false;
        }
        true
    }

    /// `=`. On an empty entry right after a result (`cont`, armed like Continue from answer) it
    /// repeats the previous entry with the current env (R§3.3); otherwise an empty entry does nothing.
    fn eval_key(&mut self, cont: bool) {
        if self.buffer.is_empty() && cont {
            if let Some(last) = self.history.last() {
                // After M+ / M− the repeat is the inner entry (never `m` again).
                let input = match last.input.as_str() {
                    s if (s.starts_with("(m+ ") || s.starts_with("(m- ")) && s.ends_with(')') => {
                        s[4..s.len() - 1].to_string()
                    }
                    s => s.to_string(),
                };
                self.edited();
                // The entry is kept on an error (R§9); a success clears it.
                self.set_buffer(input.clone());
                self.run(input, true, true);
            }
            return;
        }
        if self.buffer.trim().is_empty() {
            return;
        }
        if self.refused {
            // The entry was cut off at the cap: never evaluate a truncated entry.
            self.shown = Sh::Hint(Hint::TooLong);
            return;
        }
        if self.has_dangling_slash() {
            return self.ignore(Some(Hint::FractionNeedsDenominator));
        }
        self.edited();
        if self.close_and_check() {
            let input = self.buffer.clone();
            self.run(input, true, true);
        }
    }

    /// M+ / M-: close forms, wrap `(m+ <entry>)`, evaluate like `=`. Empty entry right after a
    /// result uses `ans`; otherwise an empty entry does nothing.
    fn mem(&mut self, name: &str, cont: bool) {
        let entry = if self.buffer.trim().is_empty() {
            if cont && self.buffer.is_empty() {
                String::from("ans")
            } else {
                return;
            }
        } else {
            if self.refused {
                // Never wrap a truncated entry (see `eval_key`).
                self.shown = Sh::Hint(Hint::TooLong);
                return;
            }
            if self.has_dangling_slash() {
                return self.ignore(Some(Hint::FractionNeedsDenominator));
            }
            self.edited();
            if !self.close_and_check() {
                return;
            }
            self.buffer.trim().to_string()
        };
        self.edited();
        // After an error the buffer is already `(m+ …)` / `(m- …)`: do not wrap again, but the
        // pressed key picks the head (M+ -> m+, M- -> m-).
        let input = if entry.starts_with("(m+ ") || entry.starts_with("(m- ") {
            format!("({name} {}", &entry[4..])
        } else {
            format!("({name} {entry})")
        };
        if input.chars().count() > MAX_ENTRY_CHARS {
            self.shown = Sh::Hint(Hint::TooLong);
            return;
        }
        self.set_buffer(input.clone());
        self.run(input, true, true);
    }

    /// SHIFT+MR: evaluate `(mc)` as its own history entry. The entry in the buffer, if any, is
    /// left untouched, and an error leaves no `(mc)` behind.
    fn mem_clear(&mut self) {
        self.edited();
        self.run(String::from("(mc)"), false, false);
    }

    /// Read, evaluate and print `input`; push the entry; bind `ans`/`*1..*3` on success and, when
    /// `own_buffer`, clear the buffer. An error keeps the buffer (R§9) and leaves `ans` alone.
    /// `bind` is false for MC: it changes neither `ans`/`*1..*3` nor Continue from answer. A
    /// success is always shown, over whatever entry the buffer holds.
    fn run(&mut self, input: String, own_buffer: bool, bind: bool) {
        self.evals += 1;
        self.result_scroll = 0;
        self.history_pos = None;
        crate::mem::rearm(); // once per top-level entry, before read (CONTRACTS §18.4)
        self.env.stir(self.now());
        let outcome = {
            let ns = self.env.current_ns().name.clone();
            let o = read(&input).and_then(|f| eval(&f, &self.env));
            if o.is_ok() {
                self.defs.borrow_mut().note(&ns, &input);
            }
            o
        };
        let mut approx = false;
        let output = match outcome {
            Ok(v) => {
                approx = v.is_approx();
                let printed = self.env.print_repl(&v);
                if bind {
                    // Continue from answer only if `ans` really holds this result.
                    self.continue_ok = self.bind(v, &printed);
                }
                self.shown = Sh::Result;
                if self.ticked && input == "(+ 2 2)" {
                    self.fish = Some((self.now(), FISH.len()));
                }
                if own_buffer {
                    self.buffer.clear();
                    self.cursor = 0;
                }
                Ok(printed)
            }
            Err(e) => {
                self.shown = Sh::Error;
                self.env.repl_error(&e);
                Err(error_text(&e))
            }
        };
        self.record(Entry {
            input,
            output,
            approx,
        });
        // Only the first change since the last save starts the clock, so steady use still saves
        // at least every `SAVE_IDLE_MS`.
        if self.dirty_since.is_none() {
            self.dirty_since = Some(self.now());
        }
    }

    /// Bind `v` to `*1` and `ans`. `false` if refused: nothing was bound.
    fn bind(&mut self, v: Value, printed: &str) -> bool {
        // `*1` and `ans` each hold a copy of `v`; only a BigInt's copy allocates (its limbs).
        // Ask `mem` first. If refused, bind nothing: the result stays in the history, and `*1..*3`
        // and `ans` keep their old values.
        if let Value::BigInt(b) = &v {
            if mem::check((b.bits() / 8) as usize + 16).is_err() {
                return false;
            }
        }
        // Move the old values down (no copy): *2 -> *3, then *1 -> *2.
        self.env.repl_result(v.clone());
        self.env.intern("ans", v);
        // A refused copy leaves `ans` unshown (`None`); the env still holds the value.
        self.ans = try_string(printed);
        true
    }

    /// Push `entry` onto the history within `HISTORY_LIMIT` / `HISTORY_BYTES`, through `mem`: if
    /// the room for one more slot is refused, the oldest entry goes first (its slot is reused, so
    /// the push allocates nothing). With nothing left to drop the entry is not recorded; the
    /// editor goes on (CONTRACTS §18.4: a refusal never panics).
    fn record(&mut self, entry: Entry) {
        if mem::reserve(&mut self.history, 1).is_err() {
            if self.history.is_empty() {
                return;
            }
            // `run` cleared `history_pos` and `replay_pos` before this, so no index goes stale.
            self.history.remove(0);
        }
        self.history.push(entry);
        self.trim_history();
    }

    fn result_len(&self) -> Option<usize> {
        match (self.shown, &self.text_cache) {
            (Sh::Result, Some(t)) => Some(t.chars().count()),
            _ => None,
        }
    }

    /// `press_cycles`: a press on a long shown result cycles the view (legacy `Input::Encoder`);
    /// a wheel `Click` does not (A7) and falls through to history recall.
    fn encoder(&mut self, e: EncoderEvent, press_cycles: bool) {
        let (cont, _, _) = self.begin();
        if !self.buffer.is_empty() {
            let len = self.len();
            self.cursor = match e {
                EncoderEvent::Cw => (self.cursor + 1).min(len),
                EncoderEvent::Ccw => self.cursor.saturating_sub(1),
                EncoderEvent::Press if self.cursor == len => 0,
                EncoderEvent::Press => len,
            };
            return;
        }
        if let (Some(n), None) = (self.result_len(), self.history_pos) {
            if n > RESULT_COLS && (press_cycles || e != EncoderEvent::Press) {
                // Scrolling or cycling a shown result does not disturb Continue from answer.
                self.continue_ok = cont;
                match e {
                    EncoderEvent::Cw => {
                        self.result_scroll = (self.result_scroll + 1).min(n - RESULT_COLS)
                    }
                    EncoderEvent::Ccw => self.result_scroll = self.result_scroll.saturating_sub(1),
                    EncoderEvent::Press => self.step_view_mode(),
                }
                return;
            }
        }
        let n = self.history.len();
        if n == 0 {
            return;
        }
        let base = if self.shown == Sh::Result { n - 1 } else { n };
        match e {
            EncoderEvent::Ccw => {
                let cur = self.history_pos.unwrap_or(base);
                if cur > 0 {
                    self.history_pos = Some(cur - 1);
                }
            }
            EncoderEvent::Cw => {
                if let Some(p) = self.history_pos {
                    self.history_pos = if p + 1 >= base { None } else { Some(p + 1) };
                }
            }
            EncoderEvent::Press => {
                let pick = self.history_pos.or(if self.shown == Sh::Result {
                    Some(n - 1)
                } else {
                    None
                });
                if let Some(p) = pick {
                    let input = self.history[p].input.clone();
                    self.set_buffer(input);
                    self.edited();
                }
            }
        }
    }

    pub fn view(&self) -> View<'_> {
        let sc = scan(&self.buffer);
        let len = sc.len;
        let match_pos = [Some(self.cursor), self.cursor.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter(|i| *i < len)
            .find_map(|i| paren_match(&self.buffer, i));
        let hint = match self.shown {
            Sh::Hint(h) => Some(h),
            _ => sc.first_extra.map(Hint::ExtraClose),
        };
        let shown = match (self.shown, self.history.last()) {
            (Sh::Result, Some(e)) => Shown::Result(e),
            (Sh::Error, Some(e)) => Shown::Error(e),
            (Sh::Hint(h), _) => Shown::Hint(h),
            _ => Shown::Nothing,
        };
        // §14.4: `Some(!(zero? @m))` when `m` holds a number (in an atom; a plain `(def m 5)` is
        // accepted too), else `None`.
        let memory_nonzero = self.env.var("m").and_then(|v| match &*v.root.borrow() {
            Some(Value::Atom(a)) => is_nonzero_number(&a.borrow()),
            Some(other) => is_nonzero_number(other),
            None => None,
        });
        let fish = self.fish.map(|(_, left)| &FISH[..left]);
        let approx = match (self.history_pos, self.shown) {
            (Some(p), _) => self.history.get(p).is_some_and(|e| e.approx),
            (None, Sh::Result) => self.history.last().is_some_and(|e| e.approx),
            _ => false,
        };
        View {
            buffer: &self.buffer,
            cursor: self.cursor,
            depth: sc.depth,
            match_pos,
            hint,
            shift: self.shift,
            off: self.off,
            shown,
            view_mode: self.view_mode,
            result_scroll: self.result_scroll,
            history: &self.history,
            history_pos: self.history_pos,
            ans: self.ans.as_deref(),
            memory_nonzero,
            approx,
            cue: self.cue_until.is_some(),
            result_text: fish.or(self.text_cache.as_deref()),
        }
    }
}

/// `Some(true)` for a number that is not zero, `Some(false)` for zero, `None` for a non-number.
fn is_nonzero_number(v: &Value) -> Option<bool> {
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

/// The state that survives power-off (§13): `ans`, `*1..*3`, `m` and the history.
///
/// Text format, one record per `\n`-terminated line:
///
/// ```text
/// calc-snapshot 1
/// ans <value>            (also *1 *2 *3 and m; each optional, at most once)
/// h<TAB>ok|err<TAB>0|1<TAB><input><TAB><output>      (oldest first; 1 = approx)
/// end
/// ```
///
/// Values are space-separated tokens that do not depend on the reader or printer: `nil`, `t`, `f`,
/// `i:<i64>`, `b:<bigint>`, `r:<num>:<den>`, `d:<unscaled>:<scale>:<0|1 approx>`, and `( … )` /
/// `[ … ]` around nested values. A value that cannot be written (a function, var or atom) is left
/// out. In history fields `\\`, `\t`, `\n` and `\r` are escaped. Anything that does not parse
/// exactly (unknown version, bad line, no `end`) restores nothing: `restore` returns `None`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub ans: Option<Value>,
    pub stars: [Option<Value>; 3],
    pub m: Option<Value>,
    pub history: Vec<Entry>,
}

/// One of the user's definitions: what rebuilds it after the power was cut (CADR-0112 decision 4).
#[derive(Debug, Clone, PartialEq)]
pub struct Def {
    /// The namespace it was entered in.
    pub ns: String,
    /// The name it defines; empty for a form that defines none (`ns`, `require`).
    pub name: String,
    pub body: DefBody,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DefBody {
    /// The entry, to be evaluated again.
    Source(String),
    /// The value, for a `def` of plain data: what it is now, not what its entry would give again.
    Value(Value),
}

/// The person's definitions, in the order they were entered: the Rust Calculator and the evaluator of
/// the Clojure one (`eval_service`) keep them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Defs(Vec<Def>);

impl Defs {
    /// What `clojure.repl/source` asks (`Env::set_def_sources`): the entry that defined `ns/name`.
    /// Nothing while the definitions are being rebuilt (they are borrowed then).
    pub fn source_hook(defs: &Rc<RefCell<Defs>>) -> crate::env::DefSourceHook {
        let defs = Rc::downgrade(defs);
        Gc::new(move |ns: &str, name: &str| {
            let defs = defs.upgrade()?;
            let defs = defs.try_borrow().ok()?;
            defs.0.iter().rev().find_map(|d| match &d.body {
                DefBody::Source(src) if d.ns == ns && d.name == name => try_string(src),
                _ => None,
            })
        })
    }

    /// Remember a successful top-level entry if it defines something. `ns` is the namespace it was entered
    /// in. A refused copy forgets it; nothing else changes.
    pub fn note(&mut self, ns: &str, input: &str) {
        let Some(name) = def_name(input) else { return };
        let same = |d: &Def| match &d.body {
            DefBody::Source(_) if !name.is_empty() => d.ns == ns && d.name == name,
            DefBody::Source(src) => d.ns == ns && src == input,
            DefBody::Value(_) => false,
        };
        // A name keeps its place, so what was built on it is still rebuilt after it; a form with no
        // name goes to the end (the last `ns` is where the user is).
        let old = self.0.iter().position(same);
        let at = old.filter(|_| !name.is_empty());
        if let (Some(i), None) = (old, at) {
            self.0.remove(i);
        }
        let (Some(ns), Some(name), Some(src)) =
            (try_string(ns), try_string(name), try_string(input))
        else {
            return;
        };
        let def = Def {
            ns,
            name,
            body: DefBody::Source(src),
        };
        match at {
            Some(i) => self.0[i] = def,
            None if mem::reserve(&mut self.0, 1).is_ok() => self.0.push(def),
            None => return,
        }
        let bytes = |ds: &[Def]| -> usize { ds.iter().map(|d| d.source().len()).sum() };
        while self.0.len() > 1 && bytes(&self.0) > DEFS_BYTES {
            self.0.remove(0);
        }
    }

    /// Remember a restored value. Its entry is gone, so a `def` of the printed value stands for it.
    fn note_value(&mut self, ns: &str, name: &str) {
        let (Some(ns), Some(name), Some(src)) = (
            try_string(ns),
            try_string(name),
            try_string(&format!("(def {name} nil)")),
        ) else {
            return;
        };
        if mem::reserve(&mut self.0, 1).is_err() {
            return;
        }
        self.0.push(Def {
            ns,
            name,
            body: DefBody::Source(src),
        });
    }

    /// Rebuild `defs` in `env`, whose hooks are the same after. A definition that fails, or does not fit
    /// in the steps or the memory, is left out; the device still starts.
    fn restore(&mut self, defs: Vec<Def>, env: &Env) {
        let home = env.current_ns();
        // Where the user goes on: the namespace that the last `ns` / `in-ns` entry made current.
        let mut last = home.clone();
        let hooks = env.take_hooks();
        // Polls used by the entry that runs, and by all of them.
        let used = Rc::new(core::cell::Cell::new((0u32, 0u32)));
        let u = used.clone();
        env.set_hooks(
            Gc::new(move || {
                let (one, all) = u.get();
                u.set((one + 1, all + 1));
                one >= DEF_POLLS || all >= RESTORE_POLLS
            }),
            Gc::new(|| {}),
        );
        for d in defs {
            let entries = env.entries();
            mem::rearm();
            if d.ns != crate::env::USER {
                if mem::check(512).is_err() {
                    continue;
                }
                env.set_current_ns(env.create_ns(&d.ns));
            } else {
                env.set_current_ns(home.clone());
            }
            match d.body {
                DefBody::Value(v) => {
                    if mem::check(d.name.len() + 512).is_ok() {
                        env.intern(&d.name, v);
                        self.note_value(&d.ns, &d.name);
                    }
                }
                DefBody::Source(src) => {
                    used.set((0, used.get().1));
                    let ran = used.get().1 < RESTORE_POLLS
                        && read(&src).and_then(|f| eval(&f, env)).is_ok();
                    // Also one that did not run: it is kept for the next start, not lost.
                    self.note(&d.ns, &src);
                    if ran && env.entries() != entries {
                        last = env.current_ns();
                    }
                }
            }
        }
        env.set_current_ns(last);
        mem::rearm();
        env.clear_hooks();
        if let (Some(cancel), Some(busy)) = hooks {
            env.set_hooks(cancel, busy);
        }
    }

    /// The person's session as bytes of at most `max` (a snapshot with no history and no line, §13): the
    /// key `session` (CONTRACTS §20.1). Over `max` `*3`, `*2`, `*1` go, then the oldest definitions.
    /// `Err(OutOfMemory)` if the heap has no room for it; nothing changes.
    pub fn encode_session(&self, env: &Env, max: usize) -> Result<Vec<u8>, crate::Error> {
        with_person(env, self, &[], ("", 0), |mut parts| {
            parts.max = max.min(SNAPSHOT_MAX);
            let plan = parts.plan()?;
            if plan.total > parts.max {
                return Err(crate::Error::OutOfMemory); // `ans` and `m` alone are over it
            }
            parts.write(&plan)
        })
    }

    /// Into a fresh `Defs`: put a saved session (`encode_session`, or a whole snapshot of the Rust Calculator: its history
    /// and line are ignored) into a fresh `env`. Gives the printed `ans`. `None`, with nothing
    /// changed: not a session.
    pub fn restore_session(&mut self, bytes: &[u8], env: &Env) -> Option<Option<String>> {
        let (mut snap, session) = restore_all(bytes)?;
        let ans = restore_values(&mut snap, env);
        self.restore(session.defs, env);
        Some(ans)
    }
}

/// `ans`, `*1` to `*3` and `m` into `env`; the printed `ans`.
fn restore_values(s: &mut Snapshot, env: &Env) -> Option<String> {
    if let Some(v) = &s.ans {
        env.intern("ans", v.clone());
    }
    for (i, v) in s.stars.iter().enumerate() {
        if let Some(v) = v {
            *env.star(i).root.borrow_mut() = Some(v.clone());
        }
    }
    // `m` = the prelude, then `(reset! m <v>)`; done directly on the atom.
    if let Some(v) = s.m.take()
        && let Some(Value::Atom(a)) = env.var("m").and_then(|var| var.root.borrow().clone())
    {
        *a.borrow_mut() = v;
    }
    s.ans.as_ref().map(print)
}

/// The values and the definitions of a session, borrowed for `f`, with this history and line.
fn with_person<R>(
    env: &Env,
    defs: &Defs,
    history: &[Entry],
    (line, cursor): (&str, usize),
    f: impl FnOnce(SnapParts<'_>) -> R,
) -> R {
    // `*1` to `*3` are `clojure.core` vars (`Env::star`); nil there is nothing to save.
    let vars = [0, 1, 2, 3, 4].map(|i| match i {
        1..=3 => Some(env.star(i - 1).clone()),
        _ => env.var(SNAP_NAMES[i]),
    });
    let roots: [Option<core::cell::Ref<'_, Option<Value>>>; 5] =
        core::array::from_fn(|i| vars[i].as_ref().map(|v| v.root.borrow()));
    let val = |i: usize| roots[i].as_deref().and_then(Option::as_ref);
    // `m` is an atom: its contents are the value.
    let m_cell = match val(4) {
        Some(Value::Atom(a)) => Some(a.borrow()),
        _ => None,
    };
    f(SnapParts {
        ans: val(0),
        // A nil `*n` (never set, or a nil result) restores as nil: nothing to save.
        stars: [val(1), val(2), val(3)].map(|v| v.filter(|x| !matches!(x, Value::Nil))),
        m: m_cell.as_deref(),
        history,
        defs: &defs.0,
        env: Some(env),
        line,
        cursor,
        max: SNAPSHOT_MAX,
    })
}

/// The part of a session that the snapshot's first version did not keep.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    /// In the order they were entered.
    pub defs: Vec<Def>,
    /// The half-typed line and its cursor (a char index).
    pub line: String,
    pub cursor: usize,
}

/// The entries of the definitions together may hold this many bytes; the oldest go first. A whole
/// manual's worth is 2.4 KB.
pub const DEFS_BYTES: usize = 8 * 1024;
/// A `def` whose data is longer than this is kept as its entry.
const DEF_VALUE_MAX: usize = 1024;
/// One definition of a restore may take this many cancel polls (`CANCEL_EVERY` steps each), and all of
/// them together `RESTORE_POLLS`.
const DEF_POLLS: u32 = 200;
const RESTORE_POLLS: u32 = 2000;

const SNAPSHOT_HEADER: &str = "calc-snapshot 1";
/// The header of a snapshot that has a `Session`; a snapshot without one is version 1, byte for byte.
const SNAPSHOT_HEADER_2: &str = "calc-snapshot 2";
/// The encoder never writes more than this many bytes, and `restore` refuses more.
pub const SNAPSHOT_MAX: usize = 32 * 1024;
/// One value's encoding may not exceed this (a ratio of two `MAX_BIGINT_BITS` integers is ~10 KB),
/// so `ans` and `m` always fit; a bigger value (a long vector) is omitted.
const SNAPSHOT_VALUE_MAX: usize = 12 * 1024;
/// Longest digit string accepted for one integer (`MAX_BIGINT_BITS` bits is about 4933 digits).
const SNAPSHOT_MAX_DIGITS: usize = 5000;

/// Where the encoder writes: a byte counter (the planning pass) or the one buffer that was
/// reserved up front. Neither grows by itself, so the encoder never allocates behind `mem`'s back.
trait Sink: core::fmt::Write {
    fn size(&self) -> usize;
}

/// Counts the bytes it is given.
struct Count(usize);

impl core::fmt::Write for Count {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0 = self.0.saturating_add(s.len());
        Ok(())
    }
}

impl Sink for Count {
    fn size(&self) -> usize {
        self.0
    }
}

/// Fills a `String` whose capacity was reserved through `mem`; a write past that capacity is an
/// error, never a reallocation.
struct Fixed(String);

impl core::fmt::Write for Fixed {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if s.len() > self.0.capacity() - self.0.len() {
            return Err(core::fmt::Error);
        }
        self.0.push_str(s);
        Ok(())
    }
}

impl Sink for Fixed {
    fn size(&self) -> usize {
        self.0.len()
    }
}

fn sink_err(r: core::fmt::Result) -> Result<(), crate::Error> {
    r.map_err(|_| crate::Error::OutOfMemory)
}

/// Append `v`: `Ok(false)` when it cannot be written or the text passes `limit` (the walk stops
/// at once, so a shared structure that unfolds exponentially costs only `limit` bytes of work);
/// `Err(OutOfMemory)` if `mem` refuses the temporary a BigInt's `Display` makes (a few bytes per
/// digit, infallible inside num-bigint, so asked for first).
fn enc_value<W: Sink>(v: &Value, out: &mut W, limit: usize) -> Result<bool, crate::Error> {
    if out.size() > limit {
        return Ok(false);
    }
    let temp = |b: &BigInt| mem::check(crate::printer::display_temp(b.bits()));
    match v {
        Value::Builtin(name) => sink_err(write!(out, "fn:{name}"))?,
        Value::Nil => sink_err(out.write_str("nil"))?,
        Value::Bool(true) => sink_err(out.write_char('t'))?,
        Value::Bool(false) => sink_err(out.write_char('f'))?,
        Value::Int(i) => sink_err(write!(out, "i:{i}"))?,
        Value::Double(d) => sink_err(write!(out, "x:{:x}", d.to_bits()))?,
        Value::BigInt(b) => {
            temp(b)?;
            sink_err(write!(out, "b:{b}"))?
        }
        Value::Ratio(r) => {
            temp(&r.num)?;
            temp(&r.den)?;
            sink_err(write!(out, "r:{}:{}", r.num, r.den))?
        }
        Value::Decimal(d) => {
            temp(&d.unscaled)?;
            sink_err(write!(
                out,
                "d:{}:{}:{}",
                d.unscaled,
                d.scale,
                u8::from(d.approx)
            ))?
        }
        Value::List(s) | Value::Vector(s) => {
            let (open, close) = if matches!(v, Value::List(_)) {
                ('(', ')')
            } else {
                ('[', ']')
            };
            sink_err(out.write_char(open))?;
            for item in s.items() {
                sink_err(out.write_char(' '))?;
                if !enc_value(item, out, limit)? {
                    return Ok(false);
                }
            }
            sink_err(out.write_char(' '))?;
            sink_err(out.write_char(close))?;
        }
        Value::Fn(_) | Value::Var(_) | Value::Atom(_) | Value::Transient(_) | Value::Obj(_) => return Ok(false),
        // Not persisted yet (S-015): a later batch adds their encoding.
        Value::Str(_)
        | Value::Char(_)
        | Value::Keyword(_)
        | Value::Symbol(_)
        | Value::Map(_)
        | Value::Set(_)
        | Value::Lazy(_) => return Ok(false),
    }
    Ok(out.size() <= limit)
}

fn big(s: &str) -> Option<BigInt> {
    if s.len() > SNAPSHOT_MAX_DIGITS
        || !s
            .strip_prefix('-')
            .unwrap_or(s)
            .bytes()
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let n: BigInt = s.parse().ok()?;
    (n.bits() <= crate::numbers::MAX_BIGINT_BITS).then_some(n)
}

fn dec_value(tok: &str, it: &mut core::str::Split<'_, char>, depth: usize) -> Option<Value> {
    if depth > crate::value::MAX_VALUE_DEPTH {
        return None;
    }
    if tok == "(" || tok == "[" {
        let close = if tok == "(" { ")" } else { "]" };
        let mut items = Vec::new();
        loop {
            let t = it.next()?;
            if t == close {
                break;
            }
            items.push(dec_value(t, it, depth + 1)?);
        }
        return if tok == "(" {
            Value::list(items).ok()
        } else {
            Value::vector(items).ok()
        };
    }
    let mut parts = tok.split(':');
    let v = match (parts.next()?, parts.next(), parts.next(), parts.next()) {
        ("fn", Some(n), None, None) => Value::Builtin(crate::numbers::builtin(n)?),
        ("nil", None, None, None) => Value::Nil,
        ("t", None, None, None) => Value::Bool(true),
        ("f", None, None, None) => Value::Bool(false),
        ("i", Some(n), None, None) => Value::Int(n.parse().ok()?),
        ("x", Some(n), None, None) => Value::Double(f64::from_bits(u64::from_str_radix(n, 16).ok()?)),
        ("b", Some(n), None, None) => Value::BigInt(big(n)?),
        ("r", Some(n), Some(d), None) => Value::ratio(big(n)?, big(d)?).ok()?,
        ("d", Some(u), Some(s), Some(a)) => {
            let approx = match a {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            Value::decimal(big(u)?, s.parse().ok()?, approx).ok()?
        }
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(v)
}

/// `None` if the text is not exactly one value.
fn dec_one(text: &str) -> Option<Value> {
    let mut it = text.split(' ');
    let v = dec_value(it.next()?, &mut it, 0)?;
    it.next().is_none().then_some(v)
}

fn escape<W: Sink>(s: &str, out: &mut W) -> Result<(), crate::Error> {
    for c in s.chars() {
        sink_err(match c {
            '\\' => out.write_str("\\\\"),
            '\t' => out.write_str("\\t"),
            '\n' => out.write_str("\\n"),
            '\r' => out.write_str("\\r"),
            c => out.write_char(c),
        })?;
    }
    Ok(())
}

/// Bytes `escape` writes for `s`.
fn escaped_len(s: &str) -> usize {
    s.chars()
        .map(|c| match c {
            '\\' | '\t' | '\n' | '\r' => 2,
            c => c.len_utf8(),
        })
        .sum()
}

/// Bytes of one history record (`h<TAB>kind<TAB>approx<TAB>input<TAB>output<LF>`).
fn hist_len(e: &Entry) -> usize {
    let (kind, text) = match &e.output {
        Ok(s) => (2, s),
        Err(s) => (3, s),
    };
    2 + kind + 3 + escaped_len(&e.input) + 1 + escaped_len(text) + 1
}

fn write_hist<W: Sink>(e: &Entry, out: &mut W) -> Result<(), crate::Error> {
    let (kind, text) = match &e.output {
        Ok(s) => ("ok", s),
        Err(s) => ("err", s),
    };
    sink_err(write!(out, "h\t{kind}\t{}\t", u8::from(e.approx)))?;
    escape(&e.input, out)?;
    sink_err(out.write_char('\t'))?;
    escape(text, out)?;
    sink_err(out.write_char('\n'))
}

/// What a snapshot holds, borrowed: the editor saves without cloning its values or its history.
struct SnapParts<'a> {
    ans: Option<&'a Value>,
    stars: [Option<&'a Value>; 3],
    m: Option<&'a Value>,
    history: &'a [Entry],
    defs: &'a [Def],
    /// Where a definition's value is now; `None` writes the bodies as they are.
    env: Option<&'a Env>,
    line: &'a str,
    cursor: usize,
    /// The most bytes: `SNAPSHOT_MAX` for a snapshot.
    max: usize,
}

/// The result of the planning pass: which lines are written and how many bytes in all.
struct Plan {
    /// Bytes of each of `ans *1 *2 *3 m`'s lines (with the newline); `None` = not written.
    lens: [Option<usize>; 5],
    /// `*1` is written as `*1 =ans`.
    star1_ref: bool,
    /// The definitions before this index are dropped.
    first_def: usize,
    /// A `Session` is written: version 2.
    session: bool,
    /// The history entries before this index are dropped.
    first: usize,
    /// The exact size of the snapshot, `<= SNAPSHOT_MAX` unless `ans`, `m` and the newest history
    /// entry alone pass it.
    total: usize,
}

const SNAP_NAMES: [&str; 5] = ["ans", "*1", "*2", "*3", "m"];

impl SnapParts<'_> {
    fn values(&self) -> [Option<&Value>; 5] {
        [
            self.ans,
            self.stars[0],
            self.stars[1],
            self.stars[2],
            self.m,
        ]
    }

    /// Pass 1: count the bytes (no allocation beyond a BigInt's `Display` temporary, asked of
    /// `mem` first) and decide what is dropped to fit `SNAPSHOT_MAX`.
    fn plan(&self) -> Result<Plan, crate::Error> {
        let mut lens: [Option<usize>; 5] = [None; 5];
        for (i, v) in self.values().into_iter().enumerate() {
            let Some(v) = v else { continue };
            let prefix = SNAP_NAMES[i].len() + 1;
            let mut c = Count(prefix);
            if enc_value(v, &mut c, prefix + SNAPSHOT_VALUE_MAX)? {
                lens[i] = Some(c.0 + 1);
            }
        }
        // `*1` is `ans` after every result: write a reference instead of the value again.
        let mut star1_ref = lens[0].is_some() && self.stars[0] == self.ans;
        if star1_ref {
            lens[1] = Some("*1 =ans\n".len());
        }
        let session = !self.defs.is_empty() || !self.line.is_empty();
        let mut total = SNAPSHOT_HEADER.len() + 1 + "end\n".len();
        if !self.line.is_empty() {
            let mut c = Count(0);
            self.write_line(&mut c)?;
            total += c.0;
        }
        for d in self.defs {
            let mut c = Count(0);
            self.write_def(d, &mut c)?;
            total += c.0;
        }
        total += lens.iter().flatten().sum::<usize>();
        total += self.history.iter().map(hist_len).sum::<usize>();
        // `*3`, `*2`, `*1` go first, then the oldest definitions, then the oldest history entries.
        for slot in [3, 2, 1] {
            if total > self.max {
                if let Some(l) = lens[slot].take() {
                    total -= l;
                }
            }
        }
        star1_ref &= lens[1].is_some();
        let mut first_def = 0;
        while total > self.max && first_def < self.defs.len() {
            let mut c = Count(0);
            self.write_def(&self.defs[first_def], &mut c)?;
            total -= c.0;
            first_def += 1;
        }
        let mut first = 0;
        while total > self.max && first < self.history.len() {
            total -= hist_len(&self.history[first]);
            first += 1;
        }
        Ok(Plan {
            lens,
            star1_ref,
            first_def,
            session,
            first,
            total,
        })
    }

    fn write_line<W: Sink>(&self, out: &mut W) -> Result<(), crate::Error> {
        sink_err(write!(out, "l\t{}\t", self.cursor))?;
        escape(self.line, out)?;
        sink_err(out.write_char('\n'))
    }

    /// `v` (the value, if it is plain data of `DEF_VALUE_MAX` at most) or `d` (the entry).
    fn write_def<W: Sink>(&self, d: &Def, out: &mut W) -> Result<(), crate::Error> {
        let var = self
            .env
            .filter(|_| d.is_plain_def())
            .and_then(|e| e.find_ns(&d.ns))
            .and_then(|ns| ns.vars.borrow().get(d.name.as_str()).cloned());
        let root = var.as_ref().map(|v| v.root.borrow());
        let value = match &d.body {
            DefBody::Value(v) => Some(v),
            DefBody::Source(_) => root.as_deref().and_then(Option::as_ref),
        };
        // The memory atom, `ans` and `*1` to `*3` have their own lines; an entry must not undo them.
        let own = d.ns == crate::env::USER
            && (SNAP_NAMES[..4].contains(&&*d.name)
                || d.name == "m" && matches!(value, Some(Value::Atom(_))));
        if own {
            return Ok(());
        }
        if let Some(v) = value {
            if enc_value(v, &mut Count(0), DEF_VALUE_MAX)? {
                sink_err(write!(out, "v\t{}\t{}\t", d.ns, d.name))?;
                let limit = out.size() + DEF_VALUE_MAX;
                if !enc_value(v, out, limit)? {
                    return Err(crate::Error::OutOfMemory);
                }
                return sink_err(out.write_char('\n'));
            }
            // Strings, keywords, maps and sets: the value as an entry that gives it again.
            if let Some(text) = data_text(v) {
                sink_err(write!(out, "d\t{}\t(def {} (quote ", d.ns, d.name))?;
                escape(&text, out)?;
                return sink_err(out.write_str("))\n"));
            }
        }
        sink_err(write!(out, "d\t{}\t", d.ns))?;
        escape(d.source(), out)?;
        sink_err(out.write_char('\n'))
    }

    /// Pass 2: one buffer of exactly `plan.total` bytes, reserved through `mem`, filled in place.
    fn write(&self, plan: &Plan) -> Result<Vec<u8>, crate::Error> {
        use core::fmt::Write as _;
        let mut out = Fixed(String::new());
        mem::reserve_str(&mut out.0, plan.total)?;
        sink_err(out.write_str(if plan.session {
            SNAPSHOT_HEADER_2
        } else {
            SNAPSHOT_HEADER
        }))?;
        sink_err(out.write_char('\n'))?;
        for (i, v) in self.values().into_iter().enumerate() {
            if plan.lens[i].is_none() {
                continue;
            }
            if i == 1 && plan.star1_ref {
                sink_err(out.write_str("*1 =ans\n"))?;
                continue;
            }
            let Some(v) = v else { continue };
            sink_err(write!(out, "{} ", SNAP_NAMES[i]))?;
            let limit = out.size() + SNAPSHOT_VALUE_MAX;
            if !enc_value(v, &mut out, limit)? {
                return Err(crate::Error::OutOfMemory);
            }
            sink_err(out.write_char('\n'))?;
        }
        for e in &self.history[plan.first..] {
            write_hist(e, &mut out)?;
        }
        for d in &self.defs[plan.first_def..] {
            self.write_def(d, &mut out)?;
        }
        if !self.line.is_empty() {
            self.write_line(&mut out)?;
        }
        sink_err(out.write_str("end\n"))?;
        if out.size() != plan.total {
            return Err(crate::Error::OutOfMemory);
        }
        Ok(out.0.into_bytes())
    }
}

/// The first word of an entry: `def` of `(def x 1)`.
fn def_head(src: &str) -> Option<&str> {
    let rest = src.trim_start().strip_prefix('(')?.trim_start();
    Some(
        rest.split(|c: char| c.is_whitespace() || "()[]{}\"".contains(c))
            .next()?,
    )
}

/// What a top-level entry defines: `Some(name)`, `Some("")` for a form that changes the namespace but
/// defines no name, `None` for anything else. An entry that defines inside another form (`(do (def ...))`)
/// is not seen.
fn def_name(src: &str) -> Option<&str> {
    let head = def_head(src)?;
    match head {
        "ns" | "in-ns" | "require" => return Some(""),
        "def" | "defn" | "defn-" | "defonce" | "declare" => {}
        _ => return None,
    }
    let at = src.find(head)? + head.len();
    let word = src[at..].split_whitespace().find(|w| !w.starts_with('^'))?;
    let name = word
        .split(|c: char| "()[]{}\"".contains(c))
        .next()
        .unwrap_or("");
    // A name this does not find (metadata maps, comments): kept as an entry with no name.
    let plain = !src[at..].contains('{') || !src[at..].trim_start().starts_with('^');
    Some(if plain && !name.starts_with([';', '#', '\'', '`']) {
        name
    } else {
        ""
    })
}

/// Plain data of at most about `left` bytes as text that reads back (with `quote`). `None` for a value
/// that is, or holds, a function, a place, a lazy seq or an approximate number, and for a long one.
fn data_text(v: &Value) -> Option<String> {
    fn fits(v: &Value, left: &mut usize, depth: usize) -> bool {
        let mut take = |n: usize| {
            let ok = n <= *left;
            *left = left.saturating_sub(n);
            ok
        };
        if depth > 16 {
            return false;
        }
        match v {
            Value::Nil | Value::Bool(_) => take(6),
            Value::Char(_) => take(12),
            Value::Int(_) => take(21),
            Value::BigInt(b) => take(b.bits() as usize / 3 + 4),
            Value::Ratio(r) => take((r.num.bits() + r.den.bits()) as usize / 3 + 4),
            Value::Decimal(d) => !d.approx && take(d.unscaled.bits() as usize / 3 + 24),
            Value::Str(s) => take(2 * s.len() + 3),
            Value::Keyword(s) | Value::Symbol(s) => take(s.len() + 2),
            Value::List(s) | Value::Vector(s) => {
                take(3) && s.items().iter().all(|x| fits(x, left, depth + 1))
            }
            Value::Set(s) => take(4) && s.items().iter().all(|x| fits(x, left, depth + 1)),
            Value::Map(m) => {
                take(3)
                    && m.entries()
                        .iter()
                        .all(|(k, x)| fits(k, left, depth + 1) && fits(x, left, depth + 1))
            }
            _ => false,
        }
    }
    let mut left = DEF_VALUE_MAX;
    if !fits(v, &mut left, 0) || mem::check(4 * DEF_VALUE_MAX).is_err() {
        return None;
    }
    let text = print(v);
    read(&text).is_ok().then_some(text)
}

fn unescape(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match it.next()? {
            '\\' => '\\',
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            _ => return None,
        });
    }
    Some(out)
}

impl Snapshot {
    /// The snapshot as bytes (format above), at most `SNAPSHOT_MAX` of them. A value that cannot be
    /// written or is too big is omitted (the others are still written). If the rest is still over
    /// the budget, the oldest history entries go first, then `*3`, `*2`, `*1`; `ans` and `m` stay.
    ///
    /// Never pass this to `save_state`: a refusal gives an empty Vec. Use `try_encode`.
    #[doc(hidden)]
    pub fn encode(&self) -> Vec<u8> {
        self.try_encode().unwrap_or_default()
    }

    /// `encode` through `mem`: one buffer of the snapshot's exact size, reserved first; no clone
    /// and no `String` per line. `Err(OutOfMemory)` if the reservation is refused.
    pub fn try_encode(&self) -> Result<Vec<u8>, crate::Error> {
        let parts = SnapParts {
            ans: self.ans.as_ref(),
            stars: [
                self.stars[0].as_ref(),
                self.stars[1].as_ref(),
                self.stars[2].as_ref(),
            ],
            m: self.m.as_ref(),
            history: &self.history,
            defs: &[],
            env: None,
            line: "",
            cursor: 0,
            max: SNAPSHOT_MAX,
        };
        let plan = parts.plan()?;
        parts.write(&plan)
    }

    /// Parse bytes written by `encode`. Anything else (unknown version, garbage, truncation,
    /// duplicates) is `None`, never a panic and never a partial result.
    pub fn restore(bytes: &[u8]) -> Option<Snapshot> {
        restore_all(bytes).map(|(s, _)| s)
    }
}

impl Session {
    /// The `Session` of a snapshot, empty for a version 1.
    pub fn restore(bytes: &[u8]) -> Option<Session> {
        restore_all(bytes).map(|(_, s)| s)
    }
}

impl Def {
    /// The entry that made it; empty for a value.
    pub fn source(&self) -> &str {
        match &self.body {
            DefBody::Source(s) => s,
            DefBody::Value(_) => "",
        }
    }

    /// `(def name ...)`: its value may stand for it.
    fn is_plain_def(&self) -> bool {
        match &self.body {
            DefBody::Value(_) => true,
            DefBody::Source(s) => !self.name.is_empty() && def_head(s) == Some("def"),
        }
    }
}

fn restore_all(bytes: &[u8]) -> Option<(Snapshot, Session)> {
    if bytes.len() > SNAPSHOT_MAX {
        return None;
    }
    let text = core::str::from_utf8(bytes).ok()?;
    let mut lines = text.split('\n');
    let v2 = match lines.next()? {
        SNAPSHOT_HEADER => false,
        SNAPSHOT_HEADER_2 => true,
        _ => return None,
    };
    let mut session = Session::default();
    let mut seen_line = false;
    let mut snap = Snapshot::default();
    let mut seen = [false; 5];
    let mut star1_is_ans = false;
    loop {
        let line = lines.next()?;
        if line == "end" {
            break;
        }
        if let Some(rest) = line.strip_prefix("h\t") {
            let f: Vec<&str> = rest.split('\t').collect();
            let [kind, approx, input, output] = f[..] else {
                return None;
            };
            let approx = match approx {
                "0" => false,
                "1" => true,
                _ => return None,
            };
            let output = match kind {
                "ok" => Ok(unescape(output)?),
                "err" => Err(unescape(output)?),
                _ => return None,
            };
            snap.history.push(Entry {
                input: unescape(input)?,
                output,
                approx,
            });
            continue;
        }
        if v2 && let Some(rest) = line.strip_prefix("l\t") {
            if core::mem::replace(&mut seen_line, true) {
                return None;
            }
            let (cursor, text) = rest.split_once('\t')?;
            session.cursor = cursor.parse().ok()?;
            session.line = unescape(text)?;
            continue;
        }
        if v2 && let Some(rest) = line.strip_prefix("d\t") {
            let (ns, text) = rest.split_once('\t')?;
            let src = unescape(text)?;
            session.defs.push(Def {
                ns: String::from(ns),
                name: String::from(def_name(&src)?),
                body: DefBody::Source(src),
            });
            continue;
        }
        if v2 && let Some(rest) = line.strip_prefix("v\t") {
            let f: Vec<&str> = rest.split('\t').collect();
            let [ns, name, value] = f[..] else {
                return None;
            };
            session.defs.push(Def {
                ns: String::from(ns),
                name: String::from(name),
                body: DefBody::Value(dec_one(value)?),
            });
            continue;
        }
        let (name, value) = line.split_once(' ')?;
        let slot = ["ans", "*1", "*2", "*3", "m"]
            .iter()
            .position(|n| *n == name)?;
        if core::mem::replace(&mut seen[slot], true) {
            return None;
        }
        if slot == 1 && value == "=ans" {
            star1_is_ans = true;
            continue;
        }
        let v = Some(dec_one(value)?);
        match slot {
            0 => snap.ans = v,
            1..=3 => snap.stars[slot - 1] = v,
            _ => snap.m = v,
        }
    }
    // `end` is the last line (then only the final newline's empty tail).
    if lines.next() != Some("") || lines.next().is_some() {
        return None;
    }
    if star1_is_ans {
        snap.stars[0] = Some(snap.ans.clone()?); // a reference needs its `ans` line
    }
    Some((snap, session))
}

/// A char that can continue a symbol or number (word-boundary test for key shortcuts).
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || "+-*?!<>=_.'/@%".contains(c)
}

/// The inputs that type `form` with the fewest keypad keys, then `=`.
///
/// Pressing the result leaves `buffer == form` just before the final `=`, with every whitespace
/// char turned into a space and every other control char removed (the editor ignores those).
/// Preconditions: the editor is on (not off: the first input would only wake it) and SHIFT is not
/// latched (a latched SHIFT would swallow the leading SHIFT); the entry may hold anything else,
/// the leading AC (SHIFT C) clears it.
/// The form must also fit `MAX_ENTRY_CHARS`. A whole-token `+ - * /` followed by one space becomes its
/// operator key (which brings that space), `sqrt `/`sq `/`pow `/`% `/`ans`/`@m` their keys, `-`
/// before a digit SHIFT+`−`, digits `.` `(` `)` their keys, a space SPC where SPC would insert
/// one; everything else is `Text`. It starts with `SHIFT C` (AC), so the form types exactly
/// whatever the editor held before (a kept error entry, an armed Continue from answer); the one
/// thing AC cannot undo is a latched SHIFT, so call it with SHIFT idle.
pub fn keys_for(form: &str) -> Vec<Input> {
    let chars: Vec<char> = form
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let k = Input::Key;
    // AC (SHIFT then C) first: an error keeps its buffer (R§9) and Continue from answer may be
    // armed, so the form must start from a clean editor to type exactly.
    let mut out = vec![k(Key::Shift), k(Key::C)];
    let mut i = 0;
    while i < chars.len() {
        let rest = &chars[i..];
        let prev = i.checked_sub(1).map(|j| chars[j]);
        let word_start = matches!(prev, None | Some(' ') | Some('(') | Some(')'));
        let starts = |p: &str| p.chars().enumerate().all(|(n, c)| rest.get(n) == Some(&c));
        let bare = |n: usize| rest.get(n).is_none_or(|c| !is_word(*c));
        let c = chars[i];
        if word_start {
            let words: [(&str, &[Key], bool); 6] = [
                ("sqrt ", &[Key::Sqrt], false),
                ("sq ", &[Key::Shift, Key::Sqrt], false),
                ("pow ", &[Key::Shift, Key::Mul], false),
                ("% ", &[Key::Shift, Key::Div], false),
                ("ans", &[Key::Ans], true),
                ("@m", &[Key::Mr], true),
            ];
            if let Some((p, keys, _)) = words
                .iter()
                .find(|(p, _, need_bare)| starts(p) && (!need_bare || bare(p.chars().count())))
            {
                out.extend(keys.iter().map(|key| k(*key)));
                i += p.chars().count();
                continue;
            }
            if rest.get(1) == Some(&' ') {
                let op = match c {
                    '+' => Some(Key::Add),
                    '-' => Some(Key::Sub),
                    '*' => Some(Key::Mul),
                    '/' => Some(Key::Div),
                    _ => None,
                };
                if let Some(op) = op {
                    out.push(k(op));
                    i += 2;
                    continue;
                }
            }
            if c == '-' && rest.get(1).is_some_and(|d| d.is_ascii_digit()) {
                out.push(k(Key::Shift));
                out.push(k(Key::Sub));
                i += 1;
                continue;
            }
        }
        out.push(match c {
            '0'..='9' => k(Key::Digit(c as u8 - b'0')),
            // After a `/` the keys that are not digits are refused (fraction needs a
            // denominator), so those chars are typed as text.
            _ if prev == Some('/') => Input::Text(c),
            // The Dot key is ignored in a number that already has a `.`, an `E` or a `/`, so
            // type the point as text unless only digits (and a sign) come before it.
            '.' if chars[..i]
                .iter()
                .rev()
                .take_while(|c| matches!(**c, '0'..='9' | '.' | '/' | 'E' | '-'))
                .any(|c| !c.is_ascii_digit() && *c != '-') =>
            {
                Input::Text('.')
            }
            '.' => k(Key::Dot),
            '(' => k(Key::Open),
            ')' => k(Key::Close),
            ' ' if i > 0 && !matches!(prev, Some(' ') | Some('(')) => k(Key::Spc),
            _ => Input::Text(c),
        });
        i += 1;
    }
    out.push(k(Key::Eq));
    out
}

/// A single-key token: a keycap legend or an ASCII alias.
fn key_token(t: &str) -> Option<Key> {
    if let Some(k) = ALL_KEYS.iter().copied().find(|k| keycap(*k) == t) {
        return Some(k);
    }
    match t {
        "-" => Some(Key::Sub),
        "*" => Some(Key::Mul),
        "/" => Some(Key::Div),
        _ => None,
    }
}

/// The most encoder events one `CW3`-style token may repeat.
const MAX_ENCODER_REPEAT: usize = 10_000;

/// `CW`, `CCW`, `PRESS`, optionally followed by a repeat count (`CW3`).
fn encoder_token(t: &str, out: &mut Vec<Input>) -> bool {
    for (name, ev) in [
        ("CCW", EncoderEvent::Ccw),
        ("CW", EncoderEvent::Cw),
        ("PRESS", EncoderEvent::Press),
    ] {
        if let Some(rest) = t.strip_prefix(name) {
            let n = if rest.is_empty() {
                1
            } else if rest.chars().all(|c| c.is_ascii_digit()) {
                match rest.parse::<usize>() {
                    // A repeat count is a few hundred at most; `CW99999999999` must not ask for 10^11 inputs.
                    Ok(n) if n <= MAX_ENCODER_REPEAT => n,
                    _ => return false,
                }
            } else {
                return false;
            };
            out.extend((0..n).map(|_| Input::Encoder(ev)));
            return true;
        }
    }
    false
}

/// The spec's "keys pressed" notation (§12.2), space-separated.
pub fn parse_notation(s: &str) -> Result<Vec<Input>, String> {
    let mut out = Vec::new();
    for tok in s.split_whitespace() {
        if tok == "AC" {
            // Rev 6: AC is SHIFT+C. Kept as a one-token alias; `SHIFT C` means the same.
            out.push(Input::Key(Key::Shift));
            out.push(Input::Key(Key::C));
        } else if tok == "HOLD-C" {
            // A completed long press of C: OFF (rev 6).
            out.push(Input::Hold(Key::C));
        } else if let Some(k) = key_token(tok) {
            out.push(Input::Key(k));
        } else if encoder_token(tok, &mut out) {
        } else if let Some(rest) = tok.strip_prefix("SHIFT") {
            // SHIFT glued to a keycap: `SHIFT−`, `SHIFT×`.
            match key_token(rest) {
                Some(k) => {
                    out.push(Input::Key(Key::Shift));
                    out.push(Input::Key(k));
                }
                None => return Err(format!("unknown key notation {tok:?}")),
            }
        } else if tok.chars().all(|c| c.is_ascii_digit() || c == '.') {
            // Digit runs: `2.49` -> `2 . 4 9`.
            for c in tok.chars() {
                out.push(Input::Key(match c.to_digit(10) {
                    Some(d) => Key::Digit(d as u8),
                    None => Key::Dot,
                }));
            }
        } else {
            return Err(format!("unknown key notation {tok:?}"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod paren_tests {
    use super::{paren_match, scan};
    use alloc::string::String;
    use alloc::vec::Vec;

    /// The old pairing: a left-to-right stack; an unmatched paren has no partner. Parens inside
    /// a string (`\` escapes) or a `;` comment (to the newline) do not count. Also returns which
    /// chars are real parens.
    fn reference(s: &str) -> (Vec<Option<usize>>, Vec<bool>) {
        let mut stack = Vec::new();
        let n = s.chars().count();
        let mut pair = alloc::vec![None; n];
        let mut code = alloc::vec![false; n];
        let (mut in_str, mut esc, mut in_com) = (false, false, false);
        for (i, c) in s.chars().enumerate() {
            if in_str {
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    in_str = false;
                }
                continue;
            }
            if in_com {
                if c == '\n' {
                    in_com = false;
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                ';' => in_com = true,
                '(' => {
                    code[i] = true;
                    stack.push(i)
                }
                ')' => {
                    code[i] = true;
                    if let Some(o) = stack.pop() {
                        pair[o] = Some(i);
                        pair[i] = Some(o);
                    }
                }
                _ => {}
            }
        }
        (pair, code)
    }

    /// `paren_match` and `scan` (MS9, allocation-free) against the stack pairing, over every
    /// string of `(`, `)`, `"`, `;`, `\`, newline up to length 7, at every index (and one past
    /// the end).
    #[test]
    fn paren_match_equals_the_stack_pairing_exhaustively() {
        let alphabet = ['(', ')', '"', ';', '\\', '\n'];
        for len in 0..=7u32 {
            for code in 0..6usize.pow(len) {
                let mut s = String::new();
                let mut c = code;
                for _ in 0..len {
                    s.push(alphabet[c % 6]);
                    c /= 6;
                }
                let (want, is_code) = reference(&s);
                for i in 0..=len as usize {
                    assert_eq!(
                        paren_match(&s, i),
                        want.get(i).copied().flatten(),
                        "{s:?} at {i}"
                    );
                }
                let sc = scan(&s);
                assert_eq!(sc.len, len as usize, "{s:?}");
                let opens = s
                    .chars()
                    .enumerate()
                    .filter(|&(i, c)| is_code[i] && c == '(')
                    .count() as i32;
                let matched = want.iter().filter(|p| p.is_some()).count() as i32 / 2;
                let extra = s
                    .chars()
                    .enumerate()
                    .filter(|&(i, c)| is_code[i] && c == ')')
                    .count() as i32
                    - matched;
                let depth = if extra > 0 { -extra } else { opens - matched };
                assert_eq!(sc.depth, depth, "{s:?}");
                let first_extra = s
                    .chars()
                    .enumerate()
                    .position(|(i, c)| is_code[i] && c == ')' && want[i].is_none());
                assert_eq!(sc.first_extra, first_extra, "{s:?}");
            }
        }
    }

    #[test]
    fn brackets_in_strings_and_comments_do_not_count() {
        assert_eq!(scan("(str \"(\")").depth, 0);
        assert_eq!(scan("(str \"\\\"(\")").depth, 0);
        assert_eq!(scan("(str \"\\\\\" \")\")").depth, 0);
        assert_eq!(scan("(+ 1 2) ; )").depth, 0);
        assert_eq!(scan("(+ 1 2) ; )").first_extra, None);
        assert_eq!(scan("; (\n(+ 1 2)").depth, 0);
        assert_eq!(scan("(str \"(").depth, 1);
        let sc = scan("(+ 1 2 ; note");
        assert_eq!((sc.depth, sc.in_comment), (1, true));
        assert!(!scan("(+ 1 2 ; note\n").in_comment);
        assert!(!scan("(str \";\"").in_comment);
        assert_eq!(paren_match("(a \"(\")", 0), Some(6));
        assert_eq!(paren_match("(a \"(\")", 6), Some(0));
        assert_eq!(paren_match("(a \"(\")", 4), None);
        assert_eq!(paren_match("(a) ; )", 6), None);
    }

    #[test]
    fn form_count_reads_maps_sets_quote_strings_comments() {
        use super::form_count;
        assert_eq!(form_count("{:a 1 :b \"x\"}"), 1);
        assert_eq!(form_count("{:x 1.50}"), 1);
        assert_eq!(form_count("#{1 2}"), 1);
        assert_eq!(form_count("#{1}"), 1);
        assert_eq!(form_count("'(+ 1 2)"), 1);
        assert_eq!(form_count("'a/b"), 1);
        assert_eq!(form_count("''a"), 1);
        assert_eq!(form_count("@(atom 5)"), 1);
        assert_eq!(form_count("@x"), 1);
        assert_eq!(form_count("@'x"), 1);
        assert_eq!(form_count("'@x"), 1);
        assert_eq!(form_count("@a b"), 2);
        assert_eq!(form_count("[:a \"b\" 'c]"), 1);
        assert_eq!(form_count("(+ 1 2) ; three"), 1);
        assert_eq!(form_count("(+ 1 2) ; ) ("), 1);
        assert_eq!(form_count("\"a (b\""), 1);
        assert_eq!(form_count("\"a\\\" b\""), 1);
        assert_eq!(form_count("; only a comment"), 0);
        assert_eq!(form_count("{:a 1} {:b 2}"), 2);
        assert_eq!(form_count("(a)b"), 2);
        assert_eq!(form_count("1 2"), 2);
        assert_eq!(form_count("(+ 1 2) ; c\n(+ 3 4)"), 2);
    }
}
