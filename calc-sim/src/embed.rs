//! The embed API, v1: message types and parsing (`docs/design/sim-embed-api.md`, CL-1, IP-7).
//!
//! **EMB1-T0, the contracts task.** This file freezes the shapes that the lanes build on:
//! - [`Val`]: what a `postMessage` payload becomes. The wasm side (EMB1-T2) maps a `JsValue` to it;
//!   host tests build it with [`Val::parse_json`]. No serde: no new crate, no `Cargo.lock` change.
//! - [`parse`]: host → sim messages ([`HostMsg`]), with the design's §3 rules.
//! - [`SimMsg`] and [`Event`]: sim → host messages (§4, §5), as [`Val`]s.
//! - [`origin_allowed`]: the allow-list (§6).
//! - `CalcSimApp::embed_apply` / `embed_poll` / `embed_attach` / `embed_take_ready`: the entry
//!   points, **stubs until EMB1-T1**.
//!
//! Every change to a message, field meaning or error code here bumps [`EMBED_API`] or
//! [`EMBED_MINOR`] (§7; `cl-web-contract.md` §3).
use crate::CalcSimApp;
use crate::app::PcInput;
use crate::panel::PANELS;
use crate::app::WheelHints;
use calc_core::view::TextSize;
use calc_core::wheel::Side;
use calc_core::mem;
use calc_core::wheel::{DEBOUNCE_MS, DOUBLE_CLICK_MS, LONG_PRESS_MS};
use calc_core::{EncoderEvent, Key};
use calc_device::KEYMAP;
use std::collections::VecDeque;

/// The API version (`docs/design/sim-embed-api.md` §7): `v` (major) and `minor`.
pub const EMBED_API: u32 = 1;
/// 1: EMB1-T0b, WS-CL-1. 2: EMB1-T2's contract lines. 3: EMB1-T4, `open` and `ready.apps`
/// (WS-CL-2), and EMB1-T2b's keyboard focus and array rules (design §7 "History"). 4: GRW1-T2,
/// the site theme (`?theme=`, the `theme` message, `ready.theme`, `unknown-theme`;
/// `docs/design/web-growth-1.md` §1). 5: GRW1 embed look (WEB-STUDIO, the maintainer 2026-11-22):
/// `ready.face`, the face's width and height, so a host sizes its frame to the device.
/// 8: `lesson` with `steps` and `clear` (the home page's attract mode, the maintainer 2026-11-24).
/// 9: `sound` (the embed starts muted), `?sound=1`, `ready.sound`.
/// 14: `config frames` and `frame`; live input: `key`, `wheel press` and `wheel live`.
/// 13: `open` and `install` take `instant` and `autoplay`; a repeated `sound` on starts the audio.
/// 10: `config textSize`, `ready.textSizes`, `ready.textSize` (CADR-0103).
/// 15: `side` on `wheel`, `open`, `install` and a lesson's `wheel` step; two wheels on the face (CADR-0106).
/// 11: `autoplay` (CADR-0105). 12: `config wheelHints`, `ready.wheelHints`, the event
/// `wheel-learned`.
/// 16: a lesson step `chord`, two keys at the same time.
pub const EMBED_MINOR: u32 = 22;
/// `sensors`: the largest acceleration (m/s², 100 g) and rotation (°/s) a host may send.
pub const SENSOR_MAX_ACCEL: f64 = 1000.0;
pub const SENSOR_MAX_GYRO: f64 = 4000.0;
/// A `theme` id, in code points (design §3).
pub const MAX_THEME_CHARS: usize = 32;
/// `press` / `lesson` gap when the host gives none, in ms.
pub const DEFAULT_GAP_MS: u32 = 120;
/// Limits that keep one message from tying the sim up.
pub const MAX_KEYS: usize = 512;
pub const MAX_GAP_MS: u32 = 10_000;
pub const MAX_HOLD_MS: u32 = 60_000;
pub const MAX_TURN: i32 = 64;
pub const MAX_LESSON_CHARS: usize = 64;
/// `lesson.steps` (from minor 8): steps, the characters of one `type`, and of one `show` (a line).
pub const MAX_STEPS: usize = 128;
pub const MAX_TYPE_CHARS: usize = 128;
pub const MAX_SHOW_CHARS: usize = 21;
pub const MAX_HASH_CHARS: usize = 128;
/// An `open` app id (`system/calculator`, …), in characters.
pub const MAX_APP_CHARS: usize = 64;
/// `install` limits (from minor 6): files, bytes in all, the menu name, the app var, and the
/// longest `install-failed` message.
pub const MAX_INSTALL_FILES: usize = 16;
pub const MAX_INSTALL_BYTES: usize = 32 * 1024;
pub const MAX_INSTALL_NAME_CHARS: usize = 21;
pub const MAX_MAIN_CHARS: usize = 128;
pub const MAX_INSTALL_ERROR_BYTES: usize = 1024;
/// Namespaces `install` may not use: the shell's own, and the built-in cartridges'.
pub const RESERVED_INSTALL_NS: [&str; 2] = ["system", "plisp"];
/// Mapping limits for any incoming value (design §3 "From `JsValue` to `Val`").
pub const MAX_VAL_DEPTH: usize = 8;
pub const MAX_VAL_NODES: usize = 1024;
pub const MAX_VAL_STRING_BYTES: usize = 4096;

// ---------------------------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------------------------

/// A JSON-shaped value. Maps keep insertion order (a `Vec`), so output is stable for tests.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<Val>),
    Map(Vec<(String, Val)>),
}

impl Val {
    /// The value under `key` in a map; `None` for a missing key or a non-map. A key that appears
    /// twice gives its last value, as in JavaScript.
    pub fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Map(m) => m.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_list(&self) -> Option<&[Val]> {
        match self {
            Val::List(l) => Some(l),
            _ => None,
        }
    }

    /// A map from `(key, value)` pairs.
    pub fn map(pairs: Vec<(&str, Val)>) -> Val {
        Val::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    pub fn str(s: &str) -> Val {
        Val::Str(s.to_string())
    }

    /// True when the value is inside the mapping limits (design §3 "From `JsValue` to `Val`"):
    /// depth at most [`MAX_VAL_DEPTH`], at most [`MAX_VAL_NODES`] values, every string and key at
    /// most [`MAX_VAL_STRING_BYTES`] bytes. The wasm mapper (EMB1-T2) enforces the same limits
    /// while it walks a `JsValue`, which is what stops a cyclic object.
    pub fn within_limits(&self) -> bool {
        fn walk(v: &Val, depth: usize, nodes: &mut usize) -> bool {
            *nodes += 1;
            if depth > MAX_VAL_DEPTH || *nodes > MAX_VAL_NODES {
                return false;
            }
            match v {
                Val::Str(s) => s.len() <= MAX_VAL_STRING_BYTES,
                Val::List(l) => l.iter().all(|x| walk(x, depth + 1, nodes)),
                Val::Map(m) => m
                    .iter()
                    .all(|(k, x)| k.len() <= MAX_VAL_STRING_BYTES && walk(x, depth + 1, nodes)),
                _ => true,
            }
        }
        walk(self, 1, &mut 0)
    }

    /// Parse a JSON text. For host tests and the conformance file only; the browser path never
    /// parses text (it maps `JsValue`s). Lenient on number forms (`01`, `1.`, `-.5` are read):
    /// it is not a validator.
    pub fn parse_json(text: &str) -> Result<Val, String> {
        let mut p = Json {
            s: text.as_bytes(),
            i: 0,
        };
        let v = p.value(0)?;
        p.ws();
        if p.i != p.s.len() {
            return Err(format!("trailing text at byte {}", p.i));
        }
        Ok(v)
    }
}

struct Json<'a> {
    s: &'a [u8],
    i: usize,
}

impl Json<'_> {
    const MAX_DEPTH: usize = 64;

    fn ws(&mut self) {
        while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn eat(&mut self, lit: &str) -> bool {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }
    fn value(&mut self, depth: usize) -> Result<Val, String> {
        if depth > Self::MAX_DEPTH {
            return Err("nested too deep".into());
        }
        self.ws();
        let Some(&c) = self.s.get(self.i) else {
            return Err("unexpected end".into());
        };
        match c {
            b'{' => {
                self.i += 1;
                let mut m = Vec::new();
                self.ws();
                if self.eat("}") {
                    return Ok(Val::Map(m));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    if !self.eat(":") {
                        return Err(format!("expected ':' at byte {}", self.i));
                    }
                    let v = self.value(depth + 1)?;
                    m.push((k, v));
                    self.ws();
                    if self.eat("}") {
                        return Ok(Val::Map(m));
                    }
                    if !self.eat(",") {
                        return Err(format!("expected ',' or '}}' at byte {}", self.i));
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut l = Vec::new();
                self.ws();
                if self.eat("]") {
                    return Ok(Val::List(l));
                }
                loop {
                    l.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat("]") {
                        return Ok(Val::List(l));
                    }
                    if !self.eat(",") {
                        return Err(format!("expected ',' or ']' at byte {}", self.i));
                    }
                }
            }
            b'"' => Ok(Val::Str(self.string()?)),
            b't' if self.eat("true") => Ok(Val::Bool(true)),
            b'f' if self.eat("false") => Ok(Val::Bool(false)),
            b'n' if self.eat("null") => Ok(Val::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(format!("unexpected byte at {}", self.i)),
        }
    }
    fn number(&mut self) -> Result<Val, String> {
        let start = self.i;
        while self.i < self.s.len()
            && matches!(
                self.s[self.i],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            self.i += 1;
        }
        let t = core::str::from_utf8(&self.s[start..self.i]).map_err(|e| e.to_string())?;
        t.parse::<f64>()
            .map(Val::Num)
            .map_err(|_| format!("bad number {t:?}"))
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self
            .s
            .get(self.i..self.i + 4)
            .filter(|b| b.iter().all(u8::is_ascii_hexdigit))
            .and_then(|b| core::str::from_utf8(b).ok())
            .and_then(|t| u32::from_str_radix(t, 16).ok())
            .ok_or("bad \\u escape")?;
        self.i += 4;
        Ok(h)
    }
    fn string(&mut self) -> Result<String, String> {
        if !self.eat("\"") {
            return Err(format!("expected a string at byte {}", self.i));
        }
        let mut out = String::new();
        loop {
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i] != b'"' && self.s[self.i] != b'\\' {
                if self.s[self.i] < 0x20 {
                    return Err("control character in string".into());
                }
                self.i += 1;
            }
            out.push_str(core::str::from_utf8(&self.s[start..self.i]).map_err(|e| e.to_string())?);
            match self.s.get(self.i) {
                None => return Err("unterminated string".into()),
                Some(b'"') => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(_) => {
                    self.i += 1; // the backslash
                    let Some(&e) = self.s.get(self.i) else {
                        return Err("unterminated escape".into());
                    };
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xD800..0xDC00).contains(&hi) {
                                if !self.eat("\\u") {
                                    return Err("lone surrogate".into());
                                }
                                let lo = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&lo) {
                                    return Err("bad surrogate pair".into());
                                }
                                0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                            } else {
                                hi
                            };
                            out.push(char::from_u32(cp).ok_or("bad code point")?);
                        }
                        _ => return Err("bad escape".into()),
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------------

/// The stable key id: the `Key` variant name, `Digit<d>` for digits. The same rule as the `id`
/// field of `web/public/keymap.json` (`calc-device/examples/keymap_json.rs`, `key_id`; CADR-0031).
pub fn key_id(k: Key) -> String {
    match k {
        Key::Digit(d) => format!("Digit{d}"),
        other => format!("{other:?}"),
    }
}

/// Every key on the keypad, in `KEYMAP` order (function row first).
pub fn all_keys() -> Vec<Key> {
    KEYMAP.iter().flatten().flatten().copied().collect()
}

/// The key with this id, if the keypad has one.
pub fn key_by_id(id: &str) -> Option<Key> {
    all_keys().into_iter().find(|k| key_id(*k) == id)
}

// ---------------------------------------------------------------------------------------------
// Origins (§6)
// ---------------------------------------------------------------------------------------------

/// Allowed **parents**. Not plisplab.com or its subdomains: CADR-0020 makes that domain the
/// sandbox for other people's code, so a page there that frames the embed is user code. The
/// embed itself is served from `https://embed.plisplab.com` (CADR-0052), never a parent.
const ALLOWED: [&str; 2] = ["https://playplisp.com", "https://www.playplisp.com"];

/// True when a message from `origin` (the browser's `MessageEvent.origin`, no path, no trailing
/// slash) may come from the sim's parent: playplisp.com (with or without `www.`), and `http://localhost` / `http://127.0.0.1` on any
/// port for development and tests, a site PR preview ([`preview_origin`]), and the room's test Worker ([`ROOM_PREVIEW_ORIGIN`]).
pub fn origin_allowed(origin: &str) -> bool {
    if ALLOWED.contains(&origin) || preview_origin(origin) || origin == ROOM_PREVIEW_ORIGIN {
        return true;
    }
    ["http://localhost", "http://127.0.0.1"].iter().any(|base| {
        origin.strip_prefix(base).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix(':').is_some_and(|p| {
                    !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit())
                })
        })
    })
}

/// The two-player room's own test Worker (workflow room-preview, PR 1409 and 1413). One exact
/// address, so its `/together` page can talk to the embed. Cloudflare makes no preview alias for a Worker with a
/// Durable Object, so it cannot use the `pr-<N>` form below (docs/plans/contract-requests/WS-FW-room-embed-origin.md).
pub const ROOM_PREVIEW_ORIGIN: &str = "https://playplisp-room-preview.preview.invalid";

/// A PR preview of the site (web.yml uploads one per PR): exactly
/// `https://pr-<digits>-playplisp-preview.preview.invalid`, so a preview's page can
/// talk to the embed as playplisp.com does (the Slipstream lane, 2026-11-22: every preview showed
/// the old page device).
pub fn preview_origin(origin: &str) -> bool {
    origin
        .strip_prefix("https://pr-")
        .and_then(|r| r.strip_suffix("-playplisp-preview.preview.invalid"))
        .is_some_and(|n| !n.is_empty() && n.len() <= 6 && n.bytes().all(|b| b.is_ascii_digit()))
}

// ---------------------------------------------------------------------------------------------
// Host → sim (§3)
// ---------------------------------------------------------------------------------------------

/// One host message, parsed.
#[derive(Debug, Clone, PartialEq)]
pub enum HostMsg {
    Hello {
        want: u32,
    },
    Config {
        panel: Option<String>,
        persist: Option<bool>,
        keypad: Option<bool>,
        /// The Calculator's text size, live and not stored (from minor 10; CADR-0103).
        text_size: Option<TextSize>,
        /// The wheel's arrows (from minor 12).
        wheel_hints: Option<WheelHints>,
        /// Send the screen's pixels (`frame`) when they change (from minor 14).
        frames: Option<bool>,
    },
    /// A person's key on the host's page goes down or up (from minor 14).
    Key {
        key: Key,
        down: bool,
    },
    /// A person's press of the wheel on the host's page (from minor 14).
    WheelPress {
        down: bool,
        side: Side,
    },
    /// A person's turn of the wheel on the host's page (from minor 14).
    WheelTurn {
        turn: i32,
        side: Side,
    },
    /// Switch the site theme (from minor 4; `docs/design/web-growth-1.md` §1).
    Theme {
        theme: String,
    },
    /// Turn the sound on or off (from minor 9). The embed starts muted.
    Sound {
        on: bool,
        /// The Key sounds preference to set: 0 Off, 1 Click, 2 Tone.
        keys: Option<u32>,
    },
    /// Join a link as side `a` (the host) or `b`, or leave it (from minor 20; CADR-0182). The host page carries
    /// the frames between two embeds: `link-out` from one is `link-in` to the other.
    Link {
        on: bool,
        role: calc_core::link::Role,
    },
    /// One frame from the other side, as its `link-out` gave it (from minor 20).
    LinkIn {
        frame: calc_core::link::Frame,
    },
    /// Start or end the demo of the app in front (from minor 11; CADR-0105).
    Autoplay {
        on: bool,
    },
    Press {
        keys: Vec<Key>,
        gap_ms: u32,
    },
    Hold {
        key: Key,
        ms: u32,
    },
    Wheel {
        turn: i32,
        click: bool,
        long: bool,
        /// From minor 15 (CADR-0106); the right wheel when the message names none.
        side: Side,
    },
    Lesson {
        lesson: String,
        steps: Vec<Step>,
        gap_ms: u32,
        /// From minor 8: it starts on an empty line, and whatever stops it (a person's input, `stop`,
        /// another lesson) first clears what it had half typed.
        clear: bool,
    },
    /// Bring an app to the front through the menu, as a person would (a script; WS-CL-2).
    Open {
        app: String,
        /// No menu and no animation (from minor 13).
        instant: bool,
        /// With `instant`: start its demo before its first picture (from minor 13).
        autoplay: bool,
        /// The wheel that opens the menu on the way (from minor 15): its layout.
        side: Side,
    },
    /// Stop the running script (§3 "Scripts and overlap").
    Stop,
    Reset,
    /// From `minor: 22` (PART1-T0, `docs/design/sim-parts.md` §7.3): the host page's motion, for the
    /// simulated parts. Acceleration in m/s² with gravity, rotation in degrees a second, board axes
    /// (X right, Y up the screen, Z out of it). A stream: never acked, even with an `id` (TB-21-F1).
    Sensors {
        accel: [f64; 3],
        gyro: Option<[f64; 3]>,
    },
    /// Reserved for CL-1b: v1 answers `error unsupported` (§7).
    Load {
        hash: String,
    },
    /// Install (or replace) a Clojure app from source (from minor 6; §3 `install`).
    Install {
        app: String,
        name: String,
        /// One string per file, each already joined from its parts.
        files: Vec<String>,
        /// From minor 21 (CADR-0199): each file's package path, in `files` order; empty for the
        /// plain list of texts. The app host loads them in the order their `ns` forms require (CADR-0199).
        paths: Vec<String>,
        /// From minor 21: the package's `.edn` data files (`native.edn`, the Rust parts it depends on),
        /// path and text, carried with the app and not evaluated.
        data: Vec<(String, String)>,
        main: String,
        open: bool,
        /// From minor 7: the app is the only one in the menu (the baked apps and other installed
        /// apps leave it) and it opens at once, for a page about one app (CADR-0089).
        solo: bool,
        /// As `open`'s.
        instant: bool,
        autoplay: bool,
        side: Side,
    },
}

/// One step of a `lesson` (from minor 8, design §3 `lesson`).
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Keys(Vec<Key>),
    /// Two keys at the same time.
    Chord(Vec<Key>),
    Wait(u32),
    /// Detents, positive toward the top.
    Wheel(i32, Side),
    /// Characters at the cursor: what the keypad cannot type (letters, brackets).
    Type(String),
    /// The Calculator's result reads `text` for `ms`, then is deleted letter by letter.
    Show {
        text: String,
        ms: u32,
    },
}

enum StepError {
    Key(Refusal),
    Bad(String),
}

/// `lesson.steps`: at most [`MAX_STEPS`] objects of one step each, [`MAX_KEYS`] inputs in all.
fn steps(
    v: &Val,
    key: &dyn Fn(&Val) -> Result<Key, Refusal>,
) -> Result<Vec<Step>, StepError> {
    let bad = |m: &str| StepError::Bad(m.to_string());
    let list = v
        .as_list()
        .filter(|l| (1..=MAX_STEPS).contains(&l.len()))
        .ok_or_else(|| StepError::Bad(format!("a list of 1..={MAX_STEPS}")))?;
    let whole = |x: &Val, lo: f64, hi: f64| {
        x.as_f64()
            .filter(|n| n.fract() == 0.0 && (lo..=hi).contains(n))
            .ok_or_else(|| StepError::Bad(format!("a whole number {lo}..={hi}")))
    };
    let ascii = |x: &Val, max: usize| {
        x.as_str()
            .filter(|s| (1..=max).contains(&s.len()) && s.bytes().all(|b| (b' '..=b'~').contains(&b)))
            .map(str::to_string)
            .ok_or_else(|| StepError::Bad(format!("1..={max} printable ASCII characters")))
    };
    let mut inputs = 0;
    let mut out = Vec::new();
    for s in list {
        let named: Vec<&str> = ["keys", "chord", "wait", "wheel", "type", "show"]
            .into_iter()
            .filter(|k| s.get(k).is_some())
            .collect();
        let [name] = named[..] else {
            return Err(bad("a step is one of keys, chord, wait, wheel, type, show"));
        };
        let x = s.get(name).unwrap_or(&Val::Null);
        out.push(match name {
            "keys" => {
                let l = x.as_list().ok_or_else(|| bad("keys: a list"))?;
                inputs += l.len();
                if inputs > MAX_KEYS {
                    return Err(StepError::Bad(format!("at most {MAX_KEYS} inputs")));
                }
                Step::Keys(l.iter().map(key).collect::<Result<_, _>>().map_err(StepError::Key)?)
            }
            "chord" => {
                let l = x.as_list().filter(|l| l.len() == 2);
                let l = l.ok_or_else(|| bad("chord: two keys"))?;
                inputs += 2;
                Step::Chord(l.iter().map(key).collect::<Result<_, _>>().map_err(StepError::Key)?)
            }
            "wait" => Step::Wait(whole(x, 0.0, MAX_HOLD_MS as f64)? as u32),
            "wheel" => {
                inputs += 1;
                let n = whole(x, -MAX_TURN as f64, MAX_TURN as f64)? as i32;
                Step::Wheel(n, side_of(s).ok_or_else(|| bad("side: left or right"))?)
            }
            "type" => {
                let text = ascii(x, MAX_TYPE_CHARS)?;
                inputs += text.len();
                Step::Type(text)
            }
            _ => Step::Show {
                text: ascii(x, MAX_SHOW_CHARS)?,
                ms: whole(
                    s.get("ms").ok_or_else(|| bad("show: no ms"))?,
                    0.0,
                    MAX_HOLD_MS as f64,
                )? as u32,
            },
        });
        if inputs > MAX_KEYS {
            return Err(StepError::Bad(format!("at most {MAX_KEYS} inputs")));
        }
    }
    Ok(out)
}

/// `side` of a message or a step: the right wheel when there is none, `None` when it is neither.
fn side_of(v: &Val) -> Option<Side> {
    match v.get("side").map(Val::as_str) {
        None | Some(Some("right")) => Some(Side::Right),
        Some(Some("left")) => Some(Side::Left),
        Some(_) => None,
    }
}

/// The inputs of a lesson at their device times, from `t0`: `gap` ms between two inputs. A `show`
/// starts with the input before it (so the real result never shows first); every other step starts
/// `gap` after it.
fn plan_steps(steps: Vec<Step>, t0: u64, gap: u64) -> (VecDeque<(u64, Act)>, Vec<String>) {
    let mut acts = VecDeque::new();
    let mut shows = Vec::new();
    let mut next = t0; // when the next input is due
    let mut last = t0; // when the last one was
    for s in steps {
        let mut input = |act: Act, next: &mut u64| {
            acts.push_back((*next, act));
            last = *next;
            *next += gap;
        };
        match s {
            Step::Keys(keys) => keys.into_iter().for_each(|k| input(Act::Tap(k), &mut next)),
            Step::Chord(keys) => {
                // Both at one time: two key tones sound together.
                for k in keys {
                    acts.push_back((next, Act::Tap(k)));
                }
                last = next;
                next += gap;
            }
            Step::Type(text) => text.chars().for_each(|c| input(Act::Type(c), &mut next)),
            Step::Wheel(n, side) => input(Act::Turn(n, side), &mut next),
            Step::Wait(ms) => {
                next += ms as u64;
                acts.push_back((next, Act::Settle)); // a wait at the end counts too
                last = next;
            }
            Step::Show { text, ms } => {
                let which = shows.len();
                let len = text.chars().count();
                let mut at = last;
                acts.push_back((at, Act::Show { which, len }));
                at += ms as u64;
                for left in (0..len).rev() {
                    acts.push_back((at, Act::Show { which, len: left }));
                    at += gap;
                }
                acts.push_back((at, Act::ShowEnd));
                shows.push(text);
                last = at;
                next = at + gap;
            }
        }
    }
    (acts, shows)
}

/// A parsed message and its optional `id` (echoed in `ack` / `error`).
#[derive(Debug, Clone, PartialEq)]
pub struct Envelope {
    pub id: Option<f64>,
    pub msg: HostMsg,
}

/// The error codes of §4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    BadMessage,
    UnknownKey,
    UnknownPanel,
    /// `open` names an app this build does not have (WS-CL-2).
    UnknownApp,
    Unsupported,
    Busy,
    /// The script this `id` started was stopped before it finished (§3).
    Stopped,
    /// An `open` played its inputs, but the app is not in front at the end (the device did not
    /// follow the plan: the menu closed itself on idle, say). Sent instead of the `ack`.
    OpenFailed,
    /// `theme` names a theme the site does not have (from minor 4).
    UnknownTheme,
    /// `install` source that does not load (from minor 6). The message carries the person's
    /// code: it goes to the host only, never into a funnel event or a log (§3 `install`).
    InstallFailed,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadMessage => "bad-message",
            ErrorCode::UnknownKey => "unknown-key",
            ErrorCode::UnknownPanel => "unknown-panel",
            ErrorCode::UnknownApp => "unknown-app",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Busy => "busy",
            ErrorCode::OpenFailed => "open-failed",
            ErrorCode::Stopped => "stopped",
            ErrorCode::UnknownTheme => "unknown-theme",
            ErrorCode::InstallFailed => "install-failed",
        }
    }
}

/// A message the sim refuses: reply with `SimMsg::Error`.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub id: Option<f64>,
    pub code: ErrorCode,
    pub message: String,
}

/// The wasm listener's choice after the mapping (design §3 "From `JsValue` to `Val`"), for a
/// message that already passed step 1a (`plisp: "embed"`, so it set `hostOrigin` and must get a
/// reply). `mapped` is the mapping's result (`Err`: the reason it stopped, steps 2 and 3);
/// `top_id` is the valid top-level `id`, read before the mapping. Every refusal echoes it.
/// `parse` giving `Ok(None)` here means the data is not a plain object (an **array** with a
/// `plisp` property): `bad-message`, not silence (EMB1-T2b).
pub fn classify_mapped(
    mapped: Result<Val, String>,
    top_id: Option<f64>,
) -> Result<Envelope, Refusal> {
    let bad = |message: String| Refusal {
        id: top_id,
        code: ErrorCode::BadMessage,
        message,
    };
    match mapped {
        Ok(v) => match parse(&v) {
            Ok(Some(env)) => Ok(env),
            Ok(None) => Err(bad("the message must be an object".into())),
            Err(r) => Err(r),
        },
        Err(message) => Err(bad(message)),
    }
}

/// An `install-failed` message, cut to `MAX_INSTALL_ERROR_BYTES` on a character boundary: the
/// reply is one string a host may hold to the 4 096-byte limit (§3 step 3).
fn cap_error(mut e: String) -> String {
    if e.len() > MAX_INSTALL_ERROR_BYTES {
        let mut cut = MAX_INSTALL_ERROR_BYTES;
        while !e.is_char_boundary(cut) {
            cut -= 1;
        }
        e.truncate(cut);
    }
    e
}

/// A package path (CADR-0199 decision 1, CADR-0089): relative, at most 255 bytes (littlefs), `/`
/// between parts, each part a name (no `.` or `..`, nothing empty), ending `.clj` or `.cljc`, or
/// `.edn` for the package's data files (`native.edn`, the Rust parts an app depends on, the maintainer
/// 2026-11-27). An `.edn` file is carried with the package and never evaluated as source.
fn package_path_ok(path: &str) -> Result<(), &'static str> {
    if path.is_empty() || path.len() > 255 {
        return Err("a path is 1..=255 bytes");
    }
    if ![".clj", ".cljc", ".edn"].iter().any(|e| path.ends_with(e)) {
        return Err("a path ends .clj, .cljc or .edn");
    }
    let part_ok = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    if !path.split('/').all(part_ok) {
        return Err("a relative path of names, / between them");
    }
    Ok(())
}

/// An installed app's id: `namespace/name`, each part of `a-z 0-9 . - _`, and not in a reserved
/// namespace (a remix never replaces a built-in).
pub fn install_id_ok(id: &str) -> Result<(), &'static str> {
    let Some((ns, name)) = id.split_once('/') else {
        return Err("namespace/name");
    };
    let part = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
    };
    if !part(ns) || !part(name) {
        return Err("namespace/name, each of a-z 0-9 . - _");
    }
    if RESERVED_INSTALL_NS.contains(&ns) {
        return Err("system/ and plisp/ are reserved");
    }
    Ok(())
}

/// Parse one host message. `Ok(None)`: not an embed message (no `plisp: "embed"`), ignore it
/// silently. `Err`: an embed message the sim refuses.
pub fn parse(v: &Val) -> Result<Option<Envelope>, Refusal> {
    if v.get("plisp").and_then(Val::as_str) != Some("embed") {
        return Ok(None);
    }
    // `id` must be a finite number (§3); anything else is refused, with no id to echo. Read it
    // first (one top-level field, no walk), so an over-limit refusal can still echo it.
    let id = match v.get("id") {
        None => None,
        Some(x) => match x.as_f64() {
            Some(n) if n.is_finite() => Some(n),
            _ => {
                return Err(Refusal {
                    id: None,
                    code: ErrorCode::BadMessage,
                    message: "id: a finite number".into(),
                });
            }
        },
    };
    let bad = |code: ErrorCode, message: String| Refusal { id, code, message };
    if !v.within_limits() {
        return Err(bad(
            ErrorCode::BadMessage,
            format!(
                "over the limits: depth {MAX_VAL_DEPTH}, {MAX_VAL_NODES} values, \
                 {MAX_VAL_STRING_BYTES} bytes a string"
            ),
        ));
    }
    // A string field with a length limit, in characters.
    let text = |field: &str, max: usize| -> Result<String, Refusal> {
        match v.get(field).and_then(Val::as_str) {
            Some(s) if !s.is_empty() && s.chars().count() <= max => Ok(s.to_string()),
            _ => Err(bad(
                ErrorCode::BadMessage,
                format!("{field}: a string of 1..={max} characters"),
            )),
        }
    };
    if v.get("v").and_then(Val::as_f64) != Some(EMBED_API as f64) {
        return Err(bad(
            ErrorCode::BadMessage,
            format!("this sim speaks v{EMBED_API}"),
        ));
    }
    let Some(ty) = v.get("type").and_then(Val::as_str) else {
        return Err(bad(ErrorCode::BadMessage, "no type".into()));
    };
    let uint = |field: &str, max: u32| -> Result<Option<u32>, Refusal> {
        match v.get(field) {
            None => Ok(None),
            Some(x) => match x.as_f64() {
                Some(n) if n.fract() == 0.0 && (0.0..=max as f64).contains(&n) => {
                    Ok(Some(n as u32))
                }
                _ => Err(bad(ErrorCode::BadMessage, format!("{field}: 0..={max}"))),
            },
        }
    };
    let opt_bool = |field: &str| -> Result<Option<bool>, Refusal> {
        match v.get(field) {
            None => Ok(None),
            Some(x) => x
                .as_bool()
                .map(Some)
                .ok_or_else(|| bad(ErrorCode::BadMessage, format!("{field}: a bool"))),
        }
    };
    let side = || -> Result<Side, Refusal> {
        side_of(v).ok_or_else(|| bad(ErrorCode::BadMessage, "side: left or right".into()))
    };
    let key = |x: &Val| -> Result<Key, Refusal> {
        let name = x
            .as_str()
            .ok_or_else(|| bad(ErrorCode::BadMessage, "a key id is a string".into()))?;
        key_by_id(name).ok_or_else(|| bad(ErrorCode::UnknownKey, format!("no key {name:?}")))
    };
    let keys = || -> Result<Vec<Key>, Refusal> {
        let list = v
            .get("keys")
            .and_then(Val::as_list)
            .ok_or_else(|| bad(ErrorCode::BadMessage, "keys: a list".into()))?;
        if list.len() > MAX_KEYS {
            return Err(bad(
                ErrorCode::BadMessage,
                format!("keys: at most {MAX_KEYS}"),
            ));
        }
        list.iter().map(key).collect()
    };
    let msg = match ty {
        "hello" => HostMsg::Hello {
            want: uint("want", u32::MAX)?.unwrap_or(EMBED_API),
        },
        "config" => HostMsg::Config {
            panel: match v.get("panel") {
                None => None,
                Some(p) => Some(
                    p.as_str()
                        .ok_or_else(|| bad(ErrorCode::BadMessage, "panel: a string".into()))?
                        .to_string(),
                ),
            },
            // v1 has no storage (design §2): `persist: true` is refused here, so no lane can
            // forget the rule. `persist: false` is accepted.
            persist: match opt_bool("persist")? {
                Some(true) => {
                    return Err(bad(
                        ErrorCode::Unsupported,
                        "persist: no storage in v1 (design Q5)".into(),
                    ));
                }
                other => other,
            },
            keypad: opt_bool("keypad")?,
            frames: opt_bool("frames")?,
            text_size: match v.get("textSize") {
                None => None,
                Some(s) => Some(s.as_str().and_then(text_size_by_id).ok_or_else(|| {
                    bad(ErrorCode::BadMessage, "textSize: a size from ready.textSizes".into())
                })?),
            },
            wheel_hints: match v.get("wheelHints") {
                None => None,
                Some(s) => Some(s.as_str().and_then(WheelHints::by_id).ok_or_else(|| {
                    bad(ErrorCode::BadMessage, "wheelHints: show, hide or auto".into())
                })?),
            },
        },
        "sensors" => {
            let m = v
                .get("motion")
                .ok_or_else(|| bad(ErrorCode::BadMessage, "sensors: motion missing".into()))?;
            let num = |k: &str, max: f64, unit: &str| match m.get(k).and_then(Val::as_f64) {
                Some(x) if x.is_finite() && x.abs() <= max => Ok(x),
                _ => Err(bad(ErrorCode::BadMessage, format!("motion.{k}: a number in {unit}, at most {max}"))),
            };
            let accel = [num("ax", SENSOR_MAX_ACCEL, "m/s²")?, num("ay", SENSOR_MAX_ACCEL, "m/s²")?, num("az", SENSOR_MAX_ACCEL, "m/s²")?];
            let gyro = match (m.get("gx"), m.get("gy"), m.get("gz")) {
                (None, None, None) => None,
                _ => Some([num("gx", SENSOR_MAX_GYRO, "°/s")?, num("gy", SENSOR_MAX_GYRO, "°/s")?, num("gz", SENSOR_MAX_GYRO, "°/s")?]),
            };
            HostMsg::Sensors { accel, gyro }
        }
        "theme" => HostMsg::Theme {
            theme: text("theme", MAX_THEME_CHARS)?,
        },
        "sound" => HostMsg::Sound {
            on: opt_bool("on")?.ok_or_else(|| bad(ErrorCode::BadMessage, "on: missing".into()))?,
            keys: match v.get("keys").map(Val::as_str) {
                None => None,
                Some(Some("off")) => Some(crate::audio::KEY_SOUND_OFF),
                Some(Some("click")) => Some(crate::audio::KEY_SOUND_CLICK),
                Some(Some("tone")) => Some(crate::audio::KEY_SOUND_TONE),
                Some(_) => return Err(bad(ErrorCode::BadMessage, "keys: off, click or tone".into())),
            },
        },
        "link" => HostMsg::Link {
            on: opt_bool("on")?.ok_or_else(|| bad(ErrorCode::BadMessage, "on: missing".into()))?,
            role: match v.get("role").and_then(Val::as_str) {
                None | Some("a") => calc_core::link::Role::A,
                Some("b") => calc_core::link::Role::B,
                Some(_) => return Err(bad(ErrorCode::BadMessage, "role: a or b".into())),
            },
        },
        "link-in" => HostMsg::LinkIn {
            frame: if let Some(app) = v.get("open").and_then(Val::as_str) {
                calc_core::link::Frame::Open(app.chars().take(64).collect())
            } else if opt_bool("close")? == Some(true) {
                calc_core::link::Frame::Close
            } else {
                match v.get("data").and_then(Val::as_str) {
                    Some(d) if !d.is_empty() && d.len() <= 512 => calc_core::link::Frame::Data(d.as_bytes().to_vec()),
                    _ => return Err(bad(ErrorCode::BadMessage, "link-in: open, close or data (1..=512 bytes)".into())),
                }
            },
        },
        "autoplay" => HostMsg::Autoplay {
            on: opt_bool("on")?.ok_or_else(|| bad(ErrorCode::BadMessage, "on: missing".into()))?,
        },
        "press" => HostMsg::Press {
            keys: keys()?,
            gap_ms: uint("gap_ms", MAX_GAP_MS)?.unwrap_or(DEFAULT_GAP_MS),
        },
        "hold" => HostMsg::Hold {
            key: key(v
                .get("key")
                .ok_or_else(|| bad(ErrorCode::BadMessage, "no key".into()))?)?,
            ms: uint("ms", MAX_HOLD_MS)?
                .ok_or_else(|| bad(ErrorCode::BadMessage, "no ms".into()))?,
        },
        "key" => HostMsg::Key {
            key: key(v.get("key").unwrap_or(&Val::Null))?,
            down: opt_bool("down")?
                .ok_or_else(|| bad(ErrorCode::BadMessage, "down: missing".into()))?,
        },
        "wheel" if v.get("press").is_some() => {
            if ["turn", "click", "long", "live"].iter().any(|f| v.get(f).is_some()) {
                return Err(bad(ErrorCode::BadMessage, "press: alone".into()));
            }
            HostMsg::WheelPress {
                down: opt_bool("press")?.unwrap_or(false),
                side: side()?,
            }
        }
        "wheel" => {
            let turn = match v.get("turn") {
                None => 0,
                Some(x) => match x.as_f64() {
                    Some(n) if n.fract() == 0.0 && n.abs() <= MAX_TURN as f64 => n as i32,
                    _ => {
                        return Err(bad(
                            ErrorCode::BadMessage,
                            format!("turn: -{MAX_TURN}..={MAX_TURN}"),
                        ));
                    }
                },
            };
            let click = opt_bool("click")?.unwrap_or(false);
            let long = opt_bool("long")?.unwrap_or(false);
            if opt_bool("live")?.unwrap_or(false) {
                if click || long {
                    return Err(bad(ErrorCode::BadMessage, "live: a turn only".into()));
                }
                HostMsg::WheelTurn { turn, side: side()? }
            } else {
                HostMsg::Wheel {
                    turn,
                    click,
                    long,
                    side: side()?,
                }
            }
        }
        "lesson" => HostMsg::Lesson {
            lesson: text("lesson", MAX_LESSON_CHARS)?,
            steps: match v.get("steps") {
                None => vec![Step::Keys(keys()?)],
                Some(_) if v.get("keys").is_some() => {
                    return Err(bad(ErrorCode::BadMessage, "keys or steps, not both".into()));
                }
                Some(s) => steps(s, &key).map_err(|e| match e {
                    StepError::Key(r) => r,
                    StepError::Bad(m) => bad(ErrorCode::BadMessage, format!("steps: {m}")),
                })?,
            },
            gap_ms: uint("gap_ms", MAX_GAP_MS)?.unwrap_or(DEFAULT_GAP_MS),
            clear: opt_bool("clear")?.unwrap_or(false),
        },
        "open" => HostMsg::Open {
            app: text("app", MAX_APP_CHARS)?,
            instant: opt_bool("instant")?.unwrap_or(false),
            autoplay: opt_bool("autoplay")?.unwrap_or(false),
            side: side()?,
        },
        "stop" => HostMsg::Stop,
        "reset" => HostMsg::Reset,
        "load" => HostMsg::Load {
            hash: text("hash", MAX_HASH_CHARS)?,
        },
        "install" => {
            let app = text("app", MAX_APP_CHARS)?;
            if let Err(why) = install_id_ok(&app) {
                return Err(bad(ErrorCode::BadMessage, format!("app: {why}")));
            }
            let list = v
                .get("files")
                .and_then(Val::as_list)
                .filter(|l| (1..=MAX_INSTALL_FILES).contains(&l.len()))
                .ok_or_else(|| {
                    bad(
                        ErrorCode::BadMessage,
                        format!("files: a list of 1..={MAX_INSTALL_FILES}"),
                    )
                })?;
            let mut files = Vec::with_capacity(list.len());
            let mut paths: Vec<String> = Vec::new();
            let mut data: Vec<(String, String)> = Vec::new();
            let mut total = 0usize;
            // From minor 21 (CADR-0199) each file is `{path, text}`; the plain list of texts stays
            // for one minor. The two shapes do not mix.
            let with_paths = matches!(list.first(), Some(Val::Map(_)));
            for f in list {
                let f = match (with_paths, f) {
                    (true, Val::Map(_)) => {
                        let path = match f.get("path") {
                            Some(Val::Str(p)) => p.clone(),
                            _ => {
                                return Err(bad(
                                    ErrorCode::BadMessage,
                                    "files: each {path, text} has a path".into(),
                                ));
                            }
                        };
                        if let Err(why) = package_path_ok(&path) {
                            return Err(bad(ErrorCode::BadMessage, format!("files: {path}: {why}")));
                        }
                        if paths.contains(&path) || data.iter().any(|(p, _)| *p == path) {
                            return Err(bad(ErrorCode::BadMessage, format!("files: {path} twice")));
                        }
                        paths.push(path);
                        match f.get("text") {
                            Some(t @ (Val::Str(_) | Val::List(_))) => t,
                            _ => {
                                return Err(bad(
                                    ErrorCode::BadMessage,
                                    "files: each {path, text} has a text".into(),
                                ));
                            }
                        }
                    }
                    (false, Val::Map(_)) | (true, _) => {
                        return Err(bad(
                            ErrorCode::BadMessage,
                            "files: all {path, text} or all texts, not both".into(),
                        ));
                    }
                    (false, f) => f,
                };
                // A file is one string, or a list of strings joined in order (each string is at
                // most `MAX_VAL_STRING_BYTES`, so a long file comes in parts).
                let text = match f {
                    Val::Str(s) => s.clone(),
                    Val::List(parts) => {
                        let mut out = String::new();
                        for p in parts {
                            match p {
                                Val::Str(s) => out.push_str(s),
                                _ => {
                                    return Err(bad(
                                        ErrorCode::BadMessage,
                                        "files: a part is a string".into(),
                                    ));
                                }
                            }
                        }
                        out
                    }
                    _ => {
                        return Err(bad(
                            ErrorCode::BadMessage,
                            "files: each is a string or a list of strings".into(),
                        ));
                    }
                };
                total += text.len();
                // A package's data file (`native.edn`) travels with it and is not source.
                if paths.last().is_some_and(|p| p.ends_with(".edn")) {
                    let path = paths.pop().expect("its path");
                    data.push((path, text));
                } else {
                    files.push(text);
                }
            }
            if files.is_empty() {
                return Err(bad(ErrorCode::BadMessage, "files: at least one source file".into()));
            }
            if total == 0 || total > MAX_INSTALL_BYTES {
                return Err(bad(
                    ErrorCode::BadMessage,
                    format!("files: 1..={MAX_INSTALL_BYTES} bytes in all"),
                ));
            }
            let main = text("main", MAX_MAIN_CHARS)?;
            if !main
                .split_once('/')
                .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty())
            {
                return Err(bad(
                    ErrorCode::BadMessage,
                    "main: the app var, ns/name".into(),
                ));
            }
            // One line of the menu: printable ASCII, which the device font draws.
            let name = text("name", MAX_INSTALL_NAME_CHARS)?;
            if !name.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
                return Err(bad(
                    ErrorCode::BadMessage,
                    "name: printable ASCII, one line".into(),
                ));
            }
            HostMsg::Install {
                app,
                name,
                files,
                paths,
                data,
                main,
                open: opt_bool("open")?.unwrap_or(false),
                solo: opt_bool("solo")?.unwrap_or(false),
                instant: opt_bool("instant")?.unwrap_or(false),
                autoplay: opt_bool("autoplay")?.unwrap_or(false),
                side: side()?,
            }
        }
        other => return Err(bad(ErrorCode::BadMessage, format!("no type {other:?}"))),
    };
    Ok(Some(Envelope { id, msg }))
}

// ---------------------------------------------------------------------------------------------
// Sim → host (§4, §5)
// ---------------------------------------------------------------------------------------------

/// Where an input came from (§5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    User,
    Script,
}

/// A funnel event (§5). No personal data: no text, no values.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    FirstKey { source: Source },
    Eval { ok: bool },
    LessonStart { lesson: String },
    LessonDone { lesson: String, stopped: bool },
    UserAfterLesson { lesson: String },
    /// A demo begins (CADR-0105).
    AutoplayStart,
    /// It ends; `stopped`: not by the host's `autoplay {on: false}`.
    AutoplayDone { stopped: bool },
    Menu,
    Off,
    /// The person has learned the wheel: its arrows fade (`wheelHints: auto`, from minor 12).
    WheelLearned,
    /// The sound was turned on or off on the device (SHIFT 0, Preferences; from minor 17).
    Sound { on: bool },
    /// A frame for the other side of the link (from minor 20; CADR-0182): the host gives it to the other embed as
    /// `link-in`, in order. Data is the app's own value: never logged (§5).
    LinkOut(calc_core::link::Frame),
    /// The app in front stopped with APP ERROR (from minor 19): the lines under that title, as the screen
    /// shows them (what went wrong, and where: `migrate line 13`). For the host only: they name the
    /// person's code, so a host never logs them (§5).
    AppError { app: String, what: String, at: String },
}

/// The lines under APP ERROR when the app in front shows that screen (`clojure_app.rs` `fail`): what
/// went wrong and where, as drawn; `None` for any other screen.
fn app_error_lines(view: &calc_core::view::ShellView<'_>) -> Option<(String, String)> {
    use calc_core::view::{AppView, DrawCmd, ShellView};
    let ShellView::App { view: AppView::Draw(cmds), .. } = view else { return None };
    let mut texts = cmds.iter().filter_map(|c| match c {
        DrawCmd::Text { text, .. } => Some(text.as_str()),
        _ => None,
    });
    if texts.next()? != "APP ERROR" {
        return None;
    }
    Some((texts.next().unwrap_or("").to_string(), texts.next().unwrap_or("").to_string()))
}

/// The sizes' names in messages, in the order of [`TextSize::ALL`].
fn text_size_id(size: TextSize) -> &'static str {
    match size {
        TextSize::Default => "default",
        TextSize::Large => "large",
        TextSize::Small => "small",
        TextSize::Mixed => "mixed",
    }
}

fn text_size_by_id(id: &str) -> Option<TextSize> {
    TextSize::ALL.into_iter().find(|s| text_size_id(*s) == id)
}

/// The sizes a panel offers: a display under 64 rows ignores the size (CADR-0103 decision 3).
fn panel_text_sizes(panel: &crate::panel::PanelProfile) -> &'static [TextSize] {
    const ALL: [TextSize; 4] = TextSize::ALL;
    if panel.res.1 < 64 { &ALL[..1] } else { &ALL }
}

/// A picture as `frame.bits`: rows of `(w + 7) / 8` bytes, MSB first, in base64.
fn frame_bits(fb: &crate::fb::FrameBuffer) -> String {
    const CODE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (w, h) = fb.size_px();
    let bytes: Vec<u8> = (0..h)
        .flat_map(|y| (0..w.div_ceil(8)).map(move |b| (b, y)))
        .map(|(b, y)| (0..8).fold(0, |v, i| (v << 1) | u8::from(fb.lit(b * 8 + i, y))))
        .collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(CODE[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The app in front (from minor 18, CADR-0114): its id and the keys it says it uses.
#[derive(Debug, Clone, PartialEq)]
pub struct AppInfo {
    id: String,
    keys: Option<calc_core::declared_keys::DeclaredKeys>,
}

impl AppInfo {
    /// `id`; with a list, `keys` (a row: its key ids, `wheel`, `click`, its text) and `tap`.
    fn fields(&self) -> Vec<(&'static str, Val)> {
        let mut out = vec![("id", Val::str(&self.id))];
        let Some(d) = &self.keys else { return out };
        let row = |r: &calc_core::declared_keys::KeyRow| {
            let ids = r.keys.iter().map(|k| Val::str(&key_id(*k))).collect();
            let mut f = vec![("keys", Val::List(ids))];
            if r.wheel {
                f.push(("wheel", Val::Bool(true)));
            }
            if r.click {
                f.push(("click", Val::Bool(true)));
            }
            f.push(("text", Val::str(&r.text)));
            Val::map(f)
        };
        out.push(("keys", Val::List(d.rows.iter().map(row).collect())));
        if let Some(k) = d.tap {
            out.push(("tap", Val::str(&key_id(k))));
        }
        out
    }
}

/// One sim → host message.
#[derive(Debug, Clone, PartialEq)]
pub enum SimMsg {
    /// `api` and `minor` are the constants; the screen fields are the screen now (§4).
    Ready {
        build: String,
        panel: String,
        res: (u32, u32),
        keys: Vec<String>,
        /// The app ids `open` accepts, in menu order (the shell's own ids; WS-CL-2).
        apps: Vec<String>,
        line1: String,
        line2: String,
        off: bool,
        /// The site theme now (from minor 4).
        theme: String,
        /// Whether the sound is on (from minor 9).
        sound: bool,
        /// The face's width and height in points (from minor 5): its aspect is the frame a host
        /// gives the embed so the device fills it with no empty field (design §2 "Size").
        face: (f32, f32),
        /// The Calculator text sizes this panel offers, and the one in use (from minor 10).
        text_sizes: Vec<TextSize>,
        text_size: TextSize,
        /// A demo plays now (from minor 11; a host detects `autoplay` by this field).
        autoplay: bool,
        /// The wheel's arrows (from minor 12).
        wheel_hints: WheelHints,
        /// Whether `frame`s are sent (from minor 14; a host detects them by this field).
        frames: bool,
        /// The app in front (from minor 18; a host detects `app` by this field).
        app: AppInfo,
    },
    /// Another app is in front (from minor 18).
    App(AppInfo),
    Ack {
        id: f64,
    },
    Error {
        id: Option<f64>,
        code: ErrorCode,
        message: String,
    },
    Screen {
        line1: String,
        line2: String,
        off: bool,
    },
    /// The screen's pixels (from minor 14): base64 of the rows, `(w + 7) / 8` bytes each, MSB
    /// first, a set bit is a dark pixel.
    Frame {
        w: u32,
        h: u32,
        bits: String,
    },
    Event(Event),
}

impl From<Refusal> for SimMsg {
    fn from(r: Refusal) -> Self {
        SimMsg::Error {
            id: r.id,
            code: r.code,
            message: r.message,
        }
    }
}

fn envelope(ty: &str, mut fields: Vec<(&str, Val)>) -> Val {
    let mut all = vec![
        ("plisp", Val::str("embed")),
        ("v", Val::Num(EMBED_API as f64)),
        ("type", Val::str(ty)),
    ];
    all.append(&mut fields);
    Val::map(all)
}

impl SimMsg {
    /// The message as it is posted to the host.
    pub fn to_val(&self) -> Val {
        match self {
            SimMsg::Ready {
                build,
                panel,
                res,
                keys,
                apps,
                line1,
                line2,
                off,
                theme,
                sound,
                face,
                text_sizes,
                text_size,
                autoplay,
                wheel_hints,
                frames,
                app,
            } => envelope(
                "ready",
                vec![
                    ("api", Val::Num(EMBED_API as f64)),
                    ("minor", Val::Num(EMBED_MINOR as f64)),
                    ("build", Val::str(build)),
                    ("panel", Val::str(panel)),
                    (
                        "res",
                        Val::List(vec![Val::Num(res.0 as f64), Val::Num(res.1 as f64)]),
                    ),
                    (
                        "keys",
                        Val::List(keys.iter().map(|k| Val::str(k)).collect()),
                    ),
                    (
                        "apps",
                        Val::List(apps.iter().map(|a| Val::str(a)).collect()),
                    ),
                    ("line1", Val::str(line1)),
                    ("line2", Val::str(line2)),
                    ("off", Val::Bool(*off)),
                    ("theme", Val::str(theme)),
                    ("sound", Val::Bool(*sound)),
                    (
                        "face",
                        Val::List(vec![
                            Val::Num(f64::from(face.0.round())),
                            Val::Num(f64::from(face.1.round())),
                        ]),
                    ),
                    (
                        "textSizes",
                        Val::List(
                            text_sizes
                                .iter()
                                .map(|s| Val::str(text_size_id(*s)))
                                .collect(),
                        ),
                    ),
                    ("textSize", Val::str(text_size_id(*text_size))),
                    ("autoplay", Val::Bool(*autoplay)),
                    ("wheelHints", Val::str(wheel_hints.id())),
                    ("app", Val::map(app.fields())),
                    ("frames", Val::Bool(*frames)),
                ],
            ),
            SimMsg::Frame { w, h, bits } => envelope(
                "frame",
                vec![
                    ("w", Val::Num(f64::from(*w))),
                    ("h", Val::Num(f64::from(*h))),
                    ("bits", Val::str(bits)),
                ],
            ),
            SimMsg::App(app) => envelope("app", app.fields()),
            SimMsg::Ack { id } => envelope("ack", vec![("id", Val::Num(*id))]),
            SimMsg::Error { id, code, message } => {
                let mut f = vec![
                    ("code", Val::str(code.as_str())),
                    ("message", Val::str(message)),
                ];
                if let Some(id) = id {
                    f.insert(0, ("id", Val::Num(*id)));
                }
                envelope("error", f)
            }
            SimMsg::Screen { line1, line2, off } => envelope(
                "screen",
                vec![
                    ("line1", Val::str(line1)),
                    ("line2", Val::str(line2)),
                    ("off", Val::Bool(*off)),
                ],
            ),
            SimMsg::Event(e) => {
                let (name, mut f): (&str, Vec<(&str, Val)>) = match e {
                    Event::FirstKey { source } => (
                        "first-key",
                        vec![(
                            "source",
                            Val::str(match source {
                                Source::User => "user",
                                Source::Script => "script",
                            }),
                        )],
                    ),
                    Event::Eval { ok } => ("eval", vec![("ok", Val::Bool(*ok))]),
                    Event::LessonStart { lesson } => {
                        ("lesson-start", vec![("lesson", Val::str(lesson))])
                    }
                    Event::LessonDone { lesson, stopped } => (
                        "lesson-done",
                        vec![
                            ("lesson", Val::str(lesson)),
                            ("stopped", Val::Bool(*stopped)),
                        ],
                    ),
                    Event::UserAfterLesson { lesson } => {
                        ("user-after-lesson", vec![("lesson", Val::str(lesson))])
                    }
                    Event::AutoplayStart => ("autoplay-start", vec![]),
                    Event::AutoplayDone { stopped } => {
                        ("autoplay-done", vec![("stopped", Val::Bool(*stopped))])
                    }
                    Event::Menu => ("menu", vec![]),
                    Event::Off => ("off", vec![]),
                    Event::WheelLearned => ("wheel-learned", vec![]),
                    Event::Sound { on } => ("sound", vec![("on", Val::Bool(*on))]),
                    Event::LinkOut(f) => (
                        "link-out",
                        match f {
                            calc_core::link::Frame::Open(app) => vec![("open", Val::str(app))],
                            calc_core::link::Frame::Close => vec![("close", Val::Bool(true))],
                            calc_core::link::Frame::Data(d) => vec![("data", Val::str(&String::from_utf8_lossy(d)))],
                        },
                    ),
                    Event::AppError { app, what, at } => ("app-error", vec![("app", Val::str(app)), ("what", Val::str(what)), ("at", Val::str(at))]),
                };
                f.insert(0, ("name", Val::str(name)));
                envelope("event", f)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Entry points (stubs until EMB1-T1)
// ---------------------------------------------------------------------------------------------

impl CalcSimApp {
    /// Accept one parsed host message at real time `now` (seconds). Returns **only** the
    /// immediate replies: a refusal (`error` with `busy`, `unknown-panel`, `unknown-app`,
    /// `unsupported`) and the `ready` for `hello`. Everything else (events, `screen`, every `ack`,
    /// `error stopped`, `error open-failed`) comes
    /// from [`Self::embed_poll`], so the order rule of §4 holds. A script only starts here; its
    /// inputs are applied by `embed_poll`. Keys go through `SimDevice` (CONTRACTS §7.5).
    /// **EMB1-T1.**
    pub fn embed_apply(&mut self, env: Envelope, now: f64) -> Vec<SimMsg> {
        let _ = now;
        // No caller can apply a message to an embed that drops its replies (design §4).
        self.embed_attach();
        // What already happened (a person's `=`, say) is recorded before this message acts.
        self.embed_observe();
        let Envelope { id, msg } = env;
        self.embed.seq += 1;
        let seq = self.embed.seq;
        let refuse = |code: ErrorCode, message: &str| {
            vec![SimMsg::Error {
                id,
                code,
                message: message.to_string(),
            }]
        };
        match msg {
            HostMsg::Hello { .. } => {
                self.embed_ack(seq, id);
                vec![self.embed_take_ready()]
            }
            HostMsg::Config {
                panel,
                persist,
                keypad,
                text_size,
                wheel_hints,
                frames,
            } => {
                if persist == Some(true) {
                    return refuse(ErrorCode::Unsupported, "persist: no storage in v1");
                }
                // Every refusal first: a refused `config` changes nothing.
                let mut on = *self.panel();
                if let Some(pid) = panel {
                    match PANELS.iter().find(|p| p.id == pid) {
                        // As `set_panel` will draw it (its logical screen with `?screen=panel`).
                        Some(p) if self.logical_screen() => on = p.at_logical(),
                        Some(p) => on = *p,
                        None => {
                            return refuse(ErrorCode::UnknownPanel, &format!("no panel {pid:?}"));
                        }
                    }
                }
                if text_size.is_some_and(|s| !panel_text_sizes(&on).contains(&s)) {
                    return refuse(
                        ErrorCode::BadMessage,
                        "textSize: a size from ready.textSizes",
                    );
                }
                self.set_panel(on);
                // `keypad` is the page's concern (design §2): kept for the wasm glue to read.
                if keypad.is_some() {
                    self.embed.keypad = keypad;
                }
                if let Some(size) = text_size {
                    self.set_embed_text_size(size);
                }
                if let Some(hints) = wheel_hints {
                    self.set_wheel_hints(hints);
                }
                if let Some(on) = frames {
                    self.embed.frames = on;
                    self.embed.last_frame = None; // the picture now is the first one
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Sensors { accel, gyro } => {
                // No ack (a stream). Each plugged part converts and clips to its own range.
                let f = |v: [f64; 3]| v.map(|x| x as f32);
                self.dev.services().part_input(&calc_device::sim_parts::PartInput::Motion {
                    accel: f(accel),
                    gyro: gyro.map(f),
                });
                Vec::new()
            }
            HostMsg::Theme { theme } => {
                // Applied at once, as `config`; a running script goes on (web-growth-1.md §1).
                match crate::theme::by_id(&theme) {
                    Some(t) => self.set_theme(t),
                    None => {
                        return refuse(ErrorCode::UnknownTheme, &format!("no theme {theme:?}"));
                    }
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Sound { on, keys } => {
                if let Some(k) = keys {
                    self.set_key_sound(k);
                }
                // Applied at once, as `theme`; a running script goes on; `reset` keeps it.
                self.set_sound(on);
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Link { on, role } => {
                let link = on.then(|| calc_core::link::Link::new(role));
                mem::scoped(|| self.dev.set_link(link.clone()));
                self.embed.link = link;
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::LinkIn { frame } => {
                if let Some(l) = &self.embed.link {
                    mem::scoped(|| l.put_incoming(frame));
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Autoplay { on: false } => {
                self.embed_end_demo(false);
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Autoplay { on: true } => {
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                if self.c_held() || self.wheel_held() || self.embed_person_holds() {
                    return refuse(ErrorCode::Busy, "a key or the wheel switch is held");
                }
                if !self.embed.demo {
                    if !mem::scoped(|| self.dev.set_demo(true)) {
                        return refuse(ErrorCode::Unsupported, "no app with a demo is in front");
                    }
                    self.embed.demo = true;
                    self.embed.demo_ending = None;
                    self.embed.events.push(Event::AutoplayStart);
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Press { keys, gap_ms } => {
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                let t0 = self.embed_now_ms();
                let steps = keys
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (t0 + i as u64 * gap_ms as u64, Act::Tap(*k)))
                    .collect();
                self.embed_start(id, seq, None, steps);
                Vec::new()
            }
            HostMsg::Hold { key, ms } => {
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                // The key matrix has one held key and the wheel switch one state: taking either
                // would break the person's hold (design §3 `hold`).
                if self.c_held() || self.wheel_held() || self.embed_person_holds() {
                    return refuse(ErrorCode::Busy, "a key or the wheel switch is held");
                }
                let t0 = self.embed_now_ms();
                let steps = VecDeque::from([(t0, Act::Down(key)), (t0 + ms as u64, Act::Up)]);
                self.embed_start(id, seq, None, steps);
                Vec::new()
            }
            HostMsg::Key { key, down } => {
                if down && self.embed.live_key.is_some_and(|(k, _)| k == key) {
                    // Down already (a browser's key repeat): nothing.
                } else if down {
                    if self.embed.script.is_none() && (self.embed_person_holds_key() || self.c_held())
                    {
                        return refuse(ErrorCode::Busy, "a key is held in the frame");
                    }
                    // One key at a time, as the matrix: a newer live key lets go of the older one.
                    self.embed_live_up();
                    self.embed_person_input();
                    if key == Key::Eq {
                        self.embed.eq_pressed = true;
                    }
                    self.embed.live_key = Some((key, self.embed_now_ms() + MAX_HOLD_MS as u64));
                    mem::scoped(|| self.dev.key_down(key));
                } else if self.embed.live_key.is_some_and(|(k, _)| k == key) {
                    self.embed_live_up();
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::WheelPress { down, side } => {
                if down && self.embed.live_wheel[side.index()].is_none() {
                    if self.wheel_held_on(side) && self.embed.script.is_none() {
                        return refuse(ErrorCode::Busy, "the wheel switch is held in the frame");
                    }
                    self.embed_person_input();
                    self.embed.live_wheel[side.index()] = Some(self.embed_now_ms() + MAX_HOLD_MS as u64);
                    self.deliver_input(PcInput::WheelDown, side, now);
                } else if !down {
                    self.embed_live_wheel_up(side, now);
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::WheelTurn { turn, side } => {
                let ev = if turn > 0 {
                    EncoderEvent::Cw
                } else {
                    EncoderEvent::Ccw
                };
                if turn != 0 {
                    self.embed_person_input();
                }
                for _ in 0..turn.unsigned_abs() {
                    self.deliver_input(PcInput::Encoder(ev), side, now);
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Wheel {
                turn,
                click,
                long,
                side,
            } => {
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                let t0 = self.embed_now_ms();
                let mut steps = VecDeque::new();
                if turn != 0 {
                    steps.push_back((t0, Act::Turn(turn, side)));
                }
                // The turn first, then the click or the long press (a long press wins if both).
                // The `ack` waits until the gesture has reached the shell (design §4 "Order").
                if long {
                    let up = t0 + LONG_PRESS_MS + 50;
                    steps.push_back((t0, Act::WheelDown(side)));
                    steps.push_back((up, Act::WheelUp(side)));
                    steps.push_back((up + LONG_SETTLE_MS, Act::Settle));
                } else if click {
                    let up = t0 + CLICK_HOLD_MS;
                    steps.push_back((t0, Act::WheelDown(side)));
                    steps.push_back((up, Act::WheelUp(side)));
                    steps.push_back((up + CLICK_SETTLE_MS, Act::Settle));
                }
                self.embed_start(id, seq, None, steps);
                Vec::new()
            }
            HostMsg::Lesson {
                lesson,
                steps,
                gap_ms,
                clear,
            } => {
                // A new lesson stops the running script first (design §3 "Scripts and overlap").
                self.embed_end_demo(true);
                if let Some(old) = self.embed.script.take() {
                    self.embed_stop(old, false);
                }
                if clear {
                    self.embed_clear_line(true); // whatever was typed before, by anyone
                }
                let (steps, shows) = plan_steps(steps, self.embed_now_ms(), gap_ms as u64);
                self.embed.last_lesson = None;
                self.embed.events.push(Event::LessonStart {
                    lesson: lesson.clone(),
                });
                self.embed_start(id, seq, Some(lesson), steps);
                if let Some(sc) = self.embed.script.as_mut() {
                    sc.shows = shows;
                    sc.clear = clear;
                }
                Vec::new()
            }
            HostMsg::Open {
                app,
                instant,
                autoplay,
                side,
            } => {
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                // The script drives the wheel switch, which a person may be holding.
                if self.c_held() || self.wheel_held() || self.embed_person_holds() {
                    return refuse(ErrorCode::Busy, "a key or the wheel switch is held");
                }
                let Some(steps) = self.embed_open_plan(&app, side) else {
                    return refuse(ErrorCode::UnknownApp, &format!("no app {app:?}"));
                };
                self.embed_start(id, seq, None, steps);
                if let Some(sc) = self.embed.script.as_mut() {
                    sc.open = Some(app);
                }
                if instant {
                    self.embed_show_app(autoplay, side);
                }
                Vec::new()
            }
            HostMsg::Stop => {
                self.embed_end_demo(true);
                self.embed_live_up();
                for side in Side::ALL {
                    self.embed_live_wheel_up(side, now);
                }
                if let Some(old) = self.embed.script.take() {
                    self.embed_stop(old, true);
                }
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Reset => {
                self.embed_end_demo(true);
                if let Some(old) = self.embed.script.take() {
                    self.embed_stop(old, false);
                }
                self.embed_reset();
                self.embed_ack(seq, id);
                Vec::new()
            }
            HostMsg::Load { .. } => refuse(ErrorCode::Unsupported, "load: reserved for CL-1b"),
            HostMsg::Install {
                app,
                name,
                files,
                paths: _,
                data: _,
                main,
                open,
                solo,
                instant,
                autoplay,
                side,
            } => {
                // It changes the menu, and with `open` it is a script: never under a running
                // script or a person's hold (§3 `install`).
                if self.embed.script.is_some() {
                    return refuse(ErrorCode::Busy, "a script is running");
                }
                if self.c_held() || self.wheel_held() || self.embed_person_holds() {
                    return refuse(ErrorCode::Busy, "a key or the wheel switch is held");
                }
                if let Err(why) = self.install_app(&app, name, files, main) {
                    // The message holds the person's code: to the host only, never logged.
                    return refuse(ErrorCode::InstallFailed, &why);
                }
                self.embed_end_demo(true);
                // Solo (minor 7, CADR-0089): this app alone in the menu, and it opens at once.
                if solo {
                    self.embed_solo(&app);
                }
                let open = open || solo;
                if !open {
                    self.embed_ack(seq, id);
                    return Vec::new();
                }
                // (After a solo install the app was just registered, so the plan exists.)
                let Some(steps) = self.embed_open_plan(&app, side) else {
                    return refuse(ErrorCode::OpenFailed, "the app is not in the menu");
                };
                self.embed_start(id, seq, None, steps);
                if let Some(sc) = self.embed.script.as_mut() {
                    sc.open = Some(app);
                }
                if instant {
                    self.embed_show_app(autoplay, side);
                }
                Vec::new()
            }
        }
    }

    /// One frame at real time `now`, called **at the end of the frame**, after the device's
    /// end-of-frame turn, `redraw()` and `step_response()` (design §4; WS-CL-1 item 10). Apply
    /// the script inputs that are due (all of them for `gap_ms: 0`), then return, in this order
    /// (§4 "Order"): the funnel events of this frame in the order they happened; at most one
    /// `screen` (from `calc_device::shell_screen_text`), if the text differs from the baseline;
    /// then the `ack`s and `error stopped`s of the messages that finished this frame, in arrival
    /// order. **Before [`Self::embed_attach`] it returns nothing and discards** this frame's
    /// events and screen change: nothing from before attach is ever sent later (design §4
    /// exception 2). The one thing it does not spend is `first-key`, which stays unsent for the
    /// first input after attach. It does not move the device clock: the caller syncs it first
    /// (`frame_ui` does; tests call `sync_clock(now)`). **EMB1-T1.**
    pub fn embed_poll(&mut self, now: f64) -> Vec<SimMsg> {
        // What the person did since the last frame (evals, menu, off), then the script's inputs.
        self.embed_observe();
        if self.embed.demo && !mem::scoped(|| self.dev.demo_on()) {
            self.embed_end_demo(true); // its player failed, or the device went off
        }
        if self.embed.demo_ending.is_some_and(|t| self.embed_now_ms() >= t)
            && !self.embed_person_holds()
        {
            self.embed_end_demo(true);
        }
        // A lost `up` (the page went away): nobody holds a key for a minute, and a held C turns off.
        let t = self.embed_now_ms();
        if self.embed.live_key.is_some_and(|(_, end)| t >= end) {
            self.embed_live_up();
        }
        for side in Side::ALL {
            if self.embed.live_wheel[side.index()].is_some_and(|end| t >= end) {
                self.embed_live_wheel_up(side, now);
            }
        }
        self.embed_run_script(now);
        self.follow_sound_pref();
        // The link's frames for the other side, in order (CADR-0182).
        if let Some(l) = self.embed.link.clone() {
            while let Some(f) = mem::scoped(|| l.take_outgoing()) {
                self.embed.events.push(Event::LinkOut(f));
            }
        }
        if !self.embed.attached {
            // §4 exception 2: nothing from before attach is ever sent later.
            self.embed.events.clear();
            self.embed.done.clear();
            return Vec::new();
        }
        let mut out: Vec<SimMsg> = self.embed.events.drain(..).map(SimMsg::Event).collect();
        let screen = self.embed_screen();
        if self.embed.baseline.as_ref() != Some(&screen) {
            let (line1, line2, off) = screen.clone();
            out.push(SimMsg::Screen { line1, line2, off });
            self.embed.baseline = Some(screen);
        }
        let app = self.embed_app();
        if self.embed.seen_app.as_ref() != Some(&app) {
            out.push(SimMsg::App(app.clone()));
            self.embed.seen_app = Some(app);
        }
        if self.embed.frames && self.embed.last_frame.as_ref() != Some(self.framebuffer()) {
            let fb = self.framebuffer().clone();
            let (w, h) = fb.size_px();
            out.push(SimMsg::Frame {
                w,
                h,
                bits: frame_bits(&fb),
            });
            self.embed.last_frame = Some(fb);
        }
        let mut done = std::mem::take(&mut self.embed.done);
        done.sort_by_key(|(seq, _)| *seq); // message-arrival order (the sort is stable)
        out.extend(done.into_iter().map(|(_, m)| m));
        out
    }

    /// The host is known: the wasm glue (EMB1-T2) calls this once, when `hostOrigin` is set (by
    /// `?host=` at load, or by the first message from the parent with an allowed origin,
    /// accepted or not). It sets the `screen` baseline to the screen now and starts the funnel:
    /// the next key or wheel input is `first-key` (design §4 exception 2, §5; WS-CL-1 item 9).
    /// Calling it again does nothing. **EMB1-T1.**
    pub fn embed_attach(&mut self) {
        if self.embed.attached {
            return;
        }
        self.embed.attached = true;
        self.embed.armed = true;
        self.embed.baseline = Some(self.embed_screen());
        self.embed.seen_app = Some(self.embed_app());
        self.embed_resync();
    }

    /// The `ready` message for this embed now (build hash, panel id, resolution, key ids, the
    /// screen text), and **reset the `screen` baseline** to that screen, so the next `screen` is
    /// a change after it (design §4 exception 2; WS-CL-1 item 2). `&mut self` for that reason.
    /// Used by `embed_apply` for `hello`, and by the wasm glue for the unasked `ready` at load
    /// with `?host=`. **EMB1-T1.**
    pub fn embed_take_ready(&mut self) -> SimMsg {
        self.embed_attach();
        let screen = self.embed_screen();
        self.embed.baseline = Some(screen.clone());
        let app = self.embed_app();
        self.embed.seen_app = Some(app.clone());
        let (line1, line2, off) = screen;
        let panel = self.panel();
        SimMsg::Ready {
            build: env!("CALC_SIM_GIT_HASH").to_string(),
            panel: panel.id.to_string(),
            res: panel.res,
            keys: all_keys().into_iter().map(key_id).collect(),
            apps: self.embed_app_ids(),
            line1,
            line2,
            off,
            theme: self.theme().id.to_string(),
            sound: self.sound_on(),
            face: {
                let f = self.embed_face();
                (f.x, f.y)
            },
            text_sizes: panel_text_sizes(panel).to_vec(),
            text_size: Some(self.device().text_size())
                .filter(|s| panel_text_sizes(panel).contains(s))
                .unwrap_or_default(),
            autoplay: self.embed.demo,
            wheel_hints: self.wheel_hints(),
            frames: self.embed.frames,
            app,
        }
    }

    fn embed_app(&self) -> AppInfo {
        let sh = self.dev.shell();
        let theirs = mem::scoped(|| sh.front_keys().0);
        // The copy is the host's; the app's own list goes back inside a scope.
        let keys = theirs.as_deref().cloned();
        mem::scoped(|| drop(theirs));
        AppInfo {
            id: sh.current_id().as_str().to_string(),
            keys,
        }
    }

    // ---- private helpers ------------------------------------------------------------------

    /// The shell's app ids in menu order (`ready.apps`; the ids `open` accepts).
    fn embed_app_ids(&self) -> Vec<String> {
        mem::scoped(|| {
            self.dev
                .shell()
                .app_ids()
                .into_iter()
                .map(|a| a.as_str().to_string())
                .collect()
        })
    }

    /// `instant`: the running `open` puts its app in front now, with no menu and no animation, so
    /// the script has only its check left. On an off device nothing changes: the plan wakes it.
    fn embed_show_app(&mut self, autoplay: bool, side: Side) {
        let Some(app) = self.embed.script.as_ref().and_then(|s| s.open.clone()) else {
            return;
        };
        let shown = mem::scoped(|| {
            let ids = self.dev.shell().app_ids();
            ids.into_iter()
                .find(|a| a.as_str() == app)
                .is_some_and(|id| self.dev.show_app(id, side))
        });
        if !shown {
            return;
        }
        if let Some(sc) = self.embed.script.as_mut() {
            sc.steps.clear();
        }
        if autoplay && mem::scoped(|| self.dev.set_demo(true)) {
            self.embed.demo = true;
            self.embed.demo_ending = None;
            self.embed.events.push(Event::AutoplayStart);
        }
    }

    /// The inputs that bring `app` to the front, as a person would do it (WS-CL-2): wake the
    /// device with a click if it is off; open the menu with a long press if it is closed (its
    /// focus starts on the app in front); turn to the app's row (menu focus follows the app order
    /// and stops at the ends; a positive turn moves toward the first row); click to launch. If
    /// the app is already in front and the menu is closed, nothing (the `ack` follows). `None`:
    /// no such app. The plan is fixed now; a person's input stops it (design §3).
    fn embed_open_plan(&self, app: &str, side: Side) -> Option<VecDeque<(u64, Act)>> {
        let (ids, current, focus, menu, off) = mem::scoped(|| {
            let sh = self.dev.shell();
            (
                sh.app_ids(),
                sh.current_id(),
                sh.focus_id(),
                sh.menu_open(),
                self.dev.view().off,
            )
        });
        let index = |id| ids.iter().position(|a| *a == id);
        let target = ids.iter().position(|a| a.as_str() == app)?;
        let mut steps = VecDeque::new();
        let mut t = self.embed_now_ms();
        let press = |steps: &mut VecDeque<(u64, Act)>, t: &mut u64, long: bool| {
            let (hold, settle) = if long {
                (LONG_PRESS_MS + 50, LONG_SETTLE_MS)
            } else {
                (CLICK_HOLD_MS, CLICK_SETTLE_MS)
            };
            steps.push_back((*t, Act::WheelDown(side)));
            steps.push_back((*t + hold, Act::WheelUp(side)));
            *t += hold + settle;
            steps.push_back((*t, Act::Settle));
        };
        // Off: the first wheel press wakes into exactly where the device was, and is used up.
        if off {
            press(&mut steps, &mut t, false);
        }
        let focus = if menu {
            index(focus)?
        } else if index(current)? == target {
            return Some(steps);
        } else {
            press(&mut steps, &mut t, true);
            // The menu shows on the app in front for a while before the turn.
            t += OPEN_SHOW_MS;
            index(current)?
        };
        let turn = focus as i32 - target as i32;
        if turn != 0 {
            steps.push_back((t, Act::Turn(turn, side)));
            // The menu shows on the target's row for a while before the click.
            t += OPEN_SHOW_MS;
        }
        press(&mut steps, &mut t, false);
        Some(steps)
    }

    /// The last `config.keypad` the host sent (`None` if it never did): whether the page draws
    /// its own keypad. EMB1-T2's glue reads it.
    pub fn embed_keypad(&self) -> Option<bool> {
        self.embed.keypad
    }

    /// True while a script is playing (the frame loop keeps repainting so it advances).
    pub(crate) fn embed_script_running(&self) -> bool {
        self.embed.script.is_some()
    }

    /// Stop the running script, if any, as `stop` does: it lets go of what it holds, a lesson
    /// sends `lesson-done` with `stopped: true`, and a script with an `id` gets `error stopped`.
    /// `power_cycle` calls it: a script cannot outlive the editor it drives (design §3).
    pub(crate) fn embed_stop_script(&mut self) {
        if let Some(old) = self.embed.script.take() {
            self.embed_stop(old, false);
        }
    }

    /// True while the key matrix has a key down or the wheel switch is closed that a script did
    /// not close (a person's hold that the app's own flags do not show).
    fn embed_person_holds(&self) -> bool {
        mem::scoped(|| self.dev.matrix().held().is_some()
                || Side::ALL.into_iter().any(|s| self.dev.encoder_pins_on(s).sw_low()))
    }

    fn embed_now_ms(&self) -> u64 {
        mem::scoped(|| self.dev.now_ms())
    }

    /// The shell's screen text and the off flag now.
    fn embed_screen(&self) -> Screen {
        mem::scoped(|| {
            let (l1, l2) = calc_device::shell_screen_text(&self.dev.shell_view());
            (l1, l2, self.dev.view().off)
        })
    }

    /// Queue the `ack` of message `seq` for the next `embed_poll`, if it had an `id`.
    fn embed_ack(&mut self, seq: u64, id: Option<f64>) {
        if let Some(id) = id {
            self.embed.done.push((seq, SimMsg::Ack { id }));
        }
    }

    fn embed_start(
        &mut self,
        id: Option<f64>,
        seq: u64,
        lesson: Option<String>,
        steps: VecDeque<(u64, Act)>,
    ) {
        self.embed_end_demo(true);
        self.embed.script = Some(Script {
            id,
            seq,
            lesson,
            steps,
            held: None,
            open: None,
            shows: Vec::new(),
            clear: false,
        });
    }

    /// A person's frame-side key is down (not a live one of the host's page).
    fn embed_person_holds_key(&self) -> bool {
        self.embed.live_key.is_none() && mem::scoped(|| self.dev.matrix().held().is_some())
    }

    /// The live key of the host's page comes up.
    /// True while the host's page holds a key (the UI keeps repainting so a held C can turn off).
    pub(crate) fn embed_live_held(&self) -> bool {
        self.embed.live_key.is_some()
    }

    pub(crate) fn embed_live_up(&mut self) {
        if self.embed.live_key.take().is_some() {
            mem::scoped(|| self.dev.key_up());
        }
    }

    /// The live wheel press of the host's page ends.
    fn embed_live_wheel_up(&mut self, side: Side, now: f64) {
        if self.embed.live_wheel[side.index()].take().is_some() {
            self.deliver_input(PcInput::WheelUp, side, now);
        }
    }

    /// End the demo, if one plays: its player lets go of its key.
    pub(crate) fn embed_end_demo(&mut self, stopped: bool) {
        if std::mem::take(&mut self.embed.demo) {
            self.embed.events.push(Event::AutoplayDone { stopped });
        } else if self.embed.demo_ending.is_none() {
            return;
        }
        self.embed.demo_ending = None;
        mem::scoped(|| self.dev.set_demo(false));
    }

    /// A person's input ends the demo. The app ends it when the input reaches it, and swallows
    /// that input (a click becomes a gesture only after its release); one that never reaches it
    /// ends the demo a moment later (`embed_poll`).
    fn embed_person_ends_demo(&mut self) {
        if std::mem::take(&mut self.embed.demo) {
            self.embed.demo_ending = Some(self.embed_now_ms() + DEMO_ENDS_MS);
            self.embed.events.push(Event::AutoplayDone { stopped: true });
        }
    }

    /// The funnel's `first-key`: the first input after attach (design §5). Input before attach
    /// does not use it up.
    fn embed_count_input(&mut self, source: Source) {
        if self.embed.attached && self.embed.armed {
            self.embed.armed = false;
            self.embed.events.push(Event::FirstKey { source });
        }
    }

    /// A person's input (pointer or keyboard) is about to be applied: it stops a running script,
    /// counts for `first-key` with `source: "user"`, and is the "Continue" after a lesson that had
    /// ended (design §3 "Scripts and overlap", §5). `app.rs` calls this from the person's paths.
    pub(crate) fn embed_user_input(&mut self) {
        // In the frame: the matrix holds one key, and this is the newer one.
        self.embed_live_up();
        self.embed_person_input();
    }

    /// `embed_user_input` for an input from the host's page too (minor 14).
    fn embed_person_input(&mut self) {
        self.embed_person_ends_demo();
        if let Some(old) = self.embed.script.take() {
            // The input that stops a lesson is not its "Continue".
            self.embed_stop(old, false);
        }
        self.embed_count_input(Source::User);
        if let Some(lesson) = self.embed.last_lesson.take()
            && self.embed.attached
        {
            self.embed.events.push(Event::UserAfterLesson { lesson });
        }
    }

    /// Clear the Calculator's line, as its AC key does, when a script left half a form on it.
    /// `wake`: an off device wakes first (its first input does only that); without it an off device is
    /// left alone, so a person's key on it stays the wake it is. Never while a person holds a key (a
    /// tap would let go of it).
    fn embed_clear_line(&mut self, wake: bool) {
        if self.embed_person_holds() || self.c_held() {
            return;
        }
        mem::scoped(|| {
            if self.dev.view().off {
                if !wake || self.dev.view().buffer.is_empty() {
                    return;
                }
                self.dev.tap_key(Key::Shift);
            }
            let sh = self.dev.shell();
            if sh.current_id() == calc_core::app::AppId::CALCULATOR
                && !sh.menu_open()
                && !self.dev.view().buffer.is_empty()
            {
                // AC: C alone takes back one token and never a parenthesis.
                if !self.dev.view().shift {
                    self.dev.tap_key(Key::Shift);
                }
                self.dev.tap_key(Key::C);
            }
        });
    }

    /// Stop a script: release what it holds down, send `lesson-done` (`stopped: true`) for a
    /// lesson, and `error stopped` for a script with an `id`. `remember`: the lesson counts as
    /// ended, so the person's next input is `user-after-lesson`.
    fn embed_stop(&mut self, script: Script, remember: bool) {
        self.embed.show = None;
        self.embed.show_changed = false; // nothing left to draw: the next frame keeps its time
        match script.held {
            Some(Held::Key) => mem::scoped(|| self.dev.key_up()),
            Some(Held::Wheel(side)) => {
                // Lets go only if no person holds that wheel as well.
                self.embed.wheel_held = None;
                self.wheel_edge(side, false, 0.0);
            }
            None => {}
        }
        if script.clear {
            self.embed_clear_line(false);
        }
        if let Some(lesson) = script.lesson {
            if remember {
                self.embed.last_lesson = Some(lesson.clone());
            }
            self.embed.events.push(Event::LessonDone {
                lesson,
                stopped: true,
            });
        }
        if let Some(id) = script.id {
            self.embed.done.push((
                script.seq,
                SimMsg::Error {
                    id: Some(id),
                    code: ErrorCode::Stopped,
                    message: "the script was stopped".to_string(),
                },
            ));
        }
    }

    /// The device time (ms) of the running script's next input, if a script runs. `sync_clock`
    /// stops the clock there, so each input is applied at its own device time.
    pub(crate) fn embed_next_due(&self) -> Option<u64> {
        self.embed
            .script
            .as_ref()
            .and_then(|s| s.steps.front().map(|(at, _)| *at))
    }

    /// Apply the script inputs that are due at the device's clock; finish the script when the last
    /// one has been applied. `sync_clock` calls it at each input's due time; `embed_poll` calls it
    /// again at the end of the frame.
    pub(crate) fn embed_run_script(&mut self, now: f64) {
        let Some(mut sc) = self.embed.script.take() else {
            return;
        };
        let now_ms = self.embed_now_ms();
        while let Some(&(at, act)) = sc.steps.front() {
            if at > now_ms {
                break;
            }
            sc.steps.pop_front();
            self.embed_step(&mut sc, act, now);
            self.embed_observe();
        }
        if !sc.steps.is_empty() {
            self.embed.script = Some(sc);
            return;
        }
        if let Some(lesson) = sc.lesson {
            self.embed.last_lesson = Some(lesson.clone());
            self.embed.events.push(Event::LessonDone {
                lesson,
                stopped: false,
            });
        }
        // An `open` checks its result: a plan fixed at arrival can stop matching the device (the
        // menu closes itself after its idle time, say). Then the host gets an error, not an ack.
        if let Some(app) = sc.open {
            let (front, menu) = mem::scoped(|| {
                (
                    // The `AppId` (it is `Copy`); `as_str()` borrows from it (WS-CL-7 item 1).
                    self.dev.shell().current_id(),
                    self.dev.shell().menu_open(),
                )
            });
            if front.as_str() != app || menu {
                if let Some(id) = sc.id {
                    self.embed.done.push((
                        sc.seq,
                        SimMsg::Error {
                            id: Some(id),
                            code: ErrorCode::OpenFailed,
                            message: format!("{app:?} is not in front"),
                        },
                    ));
                }
                return;
            }
        }
        self.embed_ack(sc.seq, sc.id);
    }

    /// One scripted input, through the same paths as a person's, without the person's hook.
    fn embed_step(&mut self, sc: &mut Script, act: Act, now: f64) {
        match act {
            Act::Tap(k) => {
                self.embed_count_input(Source::Script);
                if k == Key::Eq {
                    self.embed.eq_pressed = true;
                }
                self.deliver_input(PcInput::Key(k), Side::Right, now);
            }
            Act::Down(k) => {
                self.embed_count_input(Source::Script);
                if k == Key::Eq {
                    self.embed.eq_pressed = true; // `=` evaluates at key-down
                }
                mem::scoped(|| self.dev.key_down(k));
                sc.held = Some(Held::Key);
            }
            Act::Up => {
                mem::scoped(|| self.dev.key_up());
                sc.held = None;
            }
            Act::Turn(n, side) => {
                self.embed_count_input(Source::Script);
                let ev = if n > 0 {
                    EncoderEvent::Cw
                } else {
                    EncoderEvent::Ccw
                };
                for _ in 0..n.unsigned_abs() {
                    self.deliver_input(PcInput::Encoder(ev), side, now);
                }
                // The frame's detents reach the shell as one batched turn.
                mem::scoped(|| self.dev.end_frame());
            }
            Act::WheelDown(side) => {
                self.embed_count_input(Source::Script);
                self.deliver_input(PcInput::WheelDown, side, now);
                sc.held = Some(Held::Wheel(side));
                self.embed.wheel_held = Some(side);
            }
            Act::WheelUp(side) => {
                // Clear first: `wheel_edge` opens the switch only when nothing holds it.
                self.embed.wheel_held = None;
                self.deliver_input(PcInput::WheelUp, side, now);
                sc.held = None;
            }
            Act::Settle => {}
            Act::Type(c) => {
                self.embed_count_input(Source::Script);
                mem::scoped(|| self.dev.inject(c));
            }
            Act::Show { which, len } => {
                self.embed.show = sc.shows.get(which).map(|s| s.chars().take(len).collect());
                self.embed.show_changed = true;
            }
            Act::ShowEnd => self.embed.show = None,
        }
    }

    /// Note what changed in the device since the last look: a form evaluated (`eval`), the menu
    /// opened (`menu`), the device turned off (`off`). Never the form or the value (§5).
    fn embed_observe(&mut self) {
        const TAIL: usize = 16;
        let (count, flags, menu, off) = mem::scoped(|| {
            let hist = self.dev.view().history;
            let mut flags = [true; TAIL];
            let k = hist.len().min(TAIL);
            for i in 0..k {
                flags[TAIL - k + i] = hist[hist.len() - k + i].output.is_ok();
            }
            (
                self.dev.eval_count(),
                flags,
                self.dev.shell().menu_open(),
                self.dev.view().off,
            )
        });
        // A rebuilt editor (power cycle) starts its count again: no events for that.
        // Only an `=` press counts (M+, M- and MC run forms too): at most one `eval` per press.
        let rise = count.saturating_sub(self.embed.seen_evals);
        if self.embed.eq_pressed && rise > 0 {
            self.embed.events.push(Event::Eval {
                ok: flags[TAIL - 1],
            });
        }
        self.embed.eq_pressed = false;
        if menu && !self.embed.seen_menu {
            self.embed.events.push(Event::Menu);
        }
        if off && !self.embed.seen_off {
            self.embed.events.push(Event::Off);
        }
        self.embed.seen_evals = count;
        self.embed.seen_menu = menu;
        self.embed.seen_off = off;
        // An app in front that stopped: its APP ERROR screen, once (clojure_app.rs `fail`).
        let failed = mem::scoped(|| {
            let s = self.dev.shell();
            app_error_lines(&s.view()).map(|(w, a)| (s.current_id().as_str().to_string(), w, a))
        });
        if let Some((app, what, at)) = &failed
            && !self.embed.seen_app_error
        {
            self.embed.events.push(Event::AppError { app: app.clone(), what: what.clone(), at: at.clone() });
        }
        self.embed.seen_app_error = failed.is_some();
    }

    /// Take the device's current state as the starting point for `embed_observe`.
    fn embed_resync(&mut self) {
        let (count, menu, off) = mem::scoped(|| {
            (
                self.dev.eval_count(),
                self.dev.shell().menu_open(),
                self.dev.view().off,
            )
        });
        self.embed.seen_evals = count;
        self.embed.seen_menu = menu;
        self.embed.seen_off = off;
        // An error screen already up is not news (nothing from before attach is sent later).
        self.embed.seen_app_error = mem::scoped(|| app_error_lines(&self.dev.shell().view()).is_some());
    }

    /// Load `files` as a Clojure app and put it in the menu under `app` (replacing an installed
    /// app of that id, or the oldest when all slots are full). `app` was checked by
    /// [`install_id_ok`]; the source's own `defapp` id and name are not used (§3 `install`).
    /// Nothing changes on an error.
    pub(crate) fn install_app(
        &mut self,
        app: &str,
        name: String,
        files: Vec<String>,
        main: String,
    ) -> Result<(), String> {
        // A new install that fails again says so again, even while the old error screen is up.
        self.embed.seen_app_error = false;
        use crate::builtin_apps as b;
        // The simulator is the host here, as the `plisp` command is: it expands the game macros
        // before the device side loads the code (CADR-0074). A workbench that sends expanded
        // source skips this, since it then names no macro.
        let mut expanded = Vec::with_capacity(files.len());
        for (i, f) in files.into_iter().enumerate() {
            if calc_core::expand::mentions_macros(&f) {
                let e = calc_core::expand::expand_source(&f)
                    .map_err(|e| cap_error(format!("file {}: {e}", i + 1)))?;
                expanded.push(e);
            } else {
                expanded.push(f);
            }
        }
        let mut files = expanded;
        // A native module the app requires comes with it as its namespace, generated from the module's api.edn;
        // its calls run the module's wasm build (`native_wasm::install`, CADR-0203).
        let ns = crate::native_wasm::namespaces_for(&files);
        files.extend(ns);
        let mut src = calc_core::clojure_app::AppSource {
            // Checked under a placeholder id: only source that loads takes one of the ids.
            id: calc_core::app::AppId::from_static("user/pending"),
            name: name.into(),
            files: files
                .into_iter()
                .map(std::borrow::Cow::Owned)
                .collect::<Vec<_>>()
                .into(),
            app_var: main.into(),
            screen: b::screen(),
            check_manifest: false,
        };
        // A game in front holds its heap; if the check runs out of memory beside it, the
        // resident app ends (as when a person leaves it) and the check runs once more, with the
        // memory a device has when only the Calculator runs. Any other failure changes nothing.
        let check = |s: &calc_core::clojure_app::AppSource| {
            mem::scoped(|| calc_core::clojure_app::ClojureApp::check(s))
        };
        match check(&src) {
            Ok(()) => {}
            Err(e) if e.contains("OutOfMemory") || e.contains("out of memory") => {
                mem::scoped(|| self.dev.evict_resident());
                check(&src).map_err(cap_error)?;
            }
            Err(e) => return Err(cap_error(e)),
        }
        let id = b::intern(app).ok_or("too many installed app ids: reload the page")?;
        src.id = id;
        let (n, old) = b::choose_slot(id);
        mem::scoped(|| {
            if let Some(old) = old {
                self.dev.unregister_app(old);
            }
            b::fill_slot(n, src);
            self.dev
                .register_app(b::SLOT_FACTORIES[n])
                .map_err(|e| format!("{e:?}"))
        })
    }

    /// A solo install (minor 7, CADR-0089): the baked apps and every other installed app leave
    /// the menu, so a page about one app shows only it (with the device's own Calculator,
    /// Preferences and About). `reset` puts the baked apps back.
    fn embed_solo(&mut self, app: &str) {
        use crate::builtin_apps as b;
        mem::scoped(|| {
            if !self.embed.solo {
                for (id, _) in b::BUILTINS {
                    self.dev
                        .unregister_app(calc_core::app::AppId::from_static(id));
                }
            }
            for id in b::slot_ids() {
                if id.as_str() != app {
                    self.dev.unregister_app(id);
                }
            }
        });
        b::keep_only_slot(app);
        self.embed.solo = true;
    }

    /// Remove every installed app (`reset`).
    fn clear_installed(&mut self) {
        use crate::builtin_apps as b;
        mem::scoped(|| {
            for id in b::slot_ids() {
                self.dev.unregister_app(id);
            }
        });
        b::clear_slots();
    }

    /// `reset`: a cold boot with an empty store, as a fresh page; the funnel starts again, and
    /// installed apps are removed.
    fn embed_reset(&mut self) {
        self.clear_installed();
        if std::mem::take(&mut self.embed.solo) {
            mem::scoped(|| {
                for (id, make) in crate::builtin_apps::BUILTINS {
                    let _ = self.dev.register_app(make).map_err(|e| (id, e));
                }
            });
        }
        let sound = self.sound_on(); // `reset` keeps it
        let svc = self.dev.services();
        {
            let mut store = svc.0.borrow_mut();
            store.saved = None;
            store.prefs.clear();
            store.store.clear();
        }
        drop(svc);
        self.set_sound(sound);
        self.embed_sound_defaults();
        // The host's text size ends too: back to the preference.
        self.embed.text_size = None;
        self.forget_wheel_turns();
        self.power_cycle();
        self.embed.armed = true;
        self.embed.last_lesson = None;
        self.embed_resync();
    }
}

type Screen = (String, String, bool);

impl EmbedState {
    /// True while a script holds the wheel switch down.
    pub(crate) fn wheel_held_on(&self, side: Side) -> bool {
        self.wheel_held == Some(side) || self.live_wheel[side.index()].is_some()
    }
    /// The person's turn that learned the wheel: the event `wheel-learned`, to a known host.
    pub(crate) fn note_wheel_learned(&mut self) {
        if self.attached {
            self.events.push(Event::WheelLearned);
        }
    }
    /// The device's own Sound preference changed (not by the host's `sound`).
    pub(crate) fn note_sound(&mut self, on: bool) {
        if self.attached {
            self.events.push(Event::Sound { on });
        }
    }
    /// An `=` key press by a person, noted for the `eval` event.
    pub(crate) fn note_eq(&mut self) {
        self.eq_pressed = true;
    }
}

/// Long enough for a click to become its gesture (debounce and the double-click window).
const DEMO_ENDS_MS: u64 = 700;

/// How long a scripted wheel click holds the switch down, device ms (as `press_encoder_events`).
const CLICK_HOLD_MS: u64 = 60;
/// After a click's release, the recognizer holds the `Click` for the double-click window and the
/// debounce (as `SimDevice::press_encoder_events`): the script settles that long before its `ack`.
const CLICK_SETTLE_MS: u64 = DOUBLE_CLICK_MS + 2 * DEBOUNCE_MS;
/// After a long press's release, the release gesture arrives one debounce later (twice, to be safe).
const LONG_SETTLE_MS: u64 = 2 * DEBOUNCE_MS;
/// How long an `open` lets each menu screen show (after the long press, after the turn), device
/// ms. A person can see where the open goes; and §4 sends at most one `screen` per frame, so two
/// menu screens fold into one only if a frame stalls this long (IP-7 compares a one-send case's
/// messages exactly; EMB1 open cases).
const OPEN_SHOW_MS: u64 = 300;

/// One scripted input.
#[derive(Debug, Clone, Copy)]
enum Act {
    Tap(Key),
    /// A key pressed and kept down until `Up` (a hold).
    Down(Key),
    Up,
    /// Detents, positive toward the top.
    Turn(i32, Side),
    WheelDown(Side),
    WheelUp(Side),
    /// Does nothing: lets device time pass before the script's `ack`.
    Settle,
    /// One character at the cursor, as the serial port types it (letters and brackets too).
    Type(char),
    /// The result reads the first `len` characters of the script's `shows[which]`.
    Show {
        which: usize,
        len: usize,
    },
    /// The real result again.
    ShowEnd,
}

/// What a script has pressed and not yet released (so a stop can let go of it).
#[derive(Debug, Clone, Copy)]
enum Held {
    Key,
    Wheel(Side),
}

/// The running script (design §3 "Scripts and overlap"): inputs due at device times (ms).
struct Script {
    /// The `id` the host gave; `ack` at the end, or `error stopped`.
    id: Option<f64>,
    /// The arrival number of its message, which orders `ack`s and `error`s (§4 "Order").
    seq: u64,
    lesson: Option<String>,
    steps: VecDeque<(u64, Act)>,
    held: Option<Held>,
    /// For `open`: the app that must be in front, with the menu closed, before the `ack`.
    open: Option<String>,
    /// The texts of its `show` steps.
    shows: Vec<String>,
    /// Stopping it clears the half-typed line first.
    clear: bool,
}

/// Everything the embed API keeps in a `CalcSimApp`.
#[derive(Default)]
pub(crate) struct EmbedState {
    /// `embed_attach` has run: the host is known (§4 exception 2).
    attached: bool,
    /// A demo plays (`autoplay`, CADR-0105): `autoplay-start` went out, `autoplay-done` did not.
    demo: bool,
    /// The host takes `frame`s, and the last one it got.
    frames: bool,
    last_frame: Option<crate::fb::FrameBuffer>,
    /// The app the host knows is in front.
    seen_app: Option<AppInfo>,
    /// A person's key or wheel press on the host's page, and when it lets go by itself (device ms).
    live_key: Option<(Key, u64)>,
    pub(crate) live_wheel: [Option<u64>; 2],
    /// When a demo that a person's input ended is forced off (device ms).
    demo_ending: Option<u64>,
    /// The host's text size (`config {textSize}`): set again after a power cycle.
    pub(crate) text_size: Option<TextSize>,
    /// The next input is `first-key`.
    armed: bool,
    /// The screen the host last got (`ready` or `screen`).
    baseline: Option<Screen>,
    /// Funnel events since the last `embed_poll`, in the order they happened.
    events: Vec<Event>,
    /// `ack`s and `error stopped`s waiting for the next `embed_poll`, by message arrival number.
    done: Vec<(u64, SimMsg)>,
    script: Option<Script>,
    /// What the Calculator's result reads while a `show` step runs (pixels only: the device's value,
    /// `ans` and the `screen` messages are the real ones).
    pub(crate) show: Option<String>,
    /// A `show` step changed the text since the last frame's clock: `CalcSimApp::sync_clock` stops
    /// the clock there, so each step of a show is drawn however late a frame is (issue 1091).
    pub(crate) show_changed: bool,
    /// Arrival number of the last message.
    seq: u64,
    /// A lesson ended and no input from the person has followed yet.
    last_lesson: Option<String>,
    seen_evals: usize,
    seen_menu: bool,
    seen_off: bool,
    /// The app in front shows APP ERROR (one `app-error` event for each time it does).
    seen_app_error: bool,
    /// This embed's side of a link (`link {on: true}`, minor 20).
    link: Option<calc_core::link::Link>,
    /// An `=` key was pressed since the last look: only then does a rise of the eval count
    /// mean "`=` evaluated a form" (design §5); M+, M- and MC run forms too.
    eq_pressed: bool,
    /// A script holds the wheel switch down (`CalcSimApp::wheel_held` counts it).
    wheel_held: Option<Side>,
    /// The last `config.keypad` the host sent (the page draws the keypad; EMB1-T2 reads it).
    keypad: Option<bool>,
    /// A solo install took the baked apps out of the menu (minor 7; `reset` ends it).
    solo: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(json: &str) -> Val {
        Val::parse_json(json).expect("test JSON")
    }

    #[test]
    fn json_round_values() {
        // The JSON escapes for é and 😀 are built from `bs` (a backslash), so the source holds
        // no backslash-u sequence that an editing tool could fold into a literal character.
        let bs = '\\';
        let text =
            format!(r#"{{"a":[1,-2.5e1,true,false,null],"b":"x\"\\{bs}u00e9{bs}ud83d{bs}ude00"}}"#);
        assert!(
            text.contains("u00e9") && !text.contains('é'),
            "escapes, not characters"
        );
        let v = msg(&text);
        assert_eq!(
            v.get("a").unwrap().as_list().unwrap(),
            &[
                Val::Num(1.0),
                Val::Num(-25.0),
                Val::Bool(true),
                Val::Bool(false),
                Val::Null
            ]
        );
        assert_eq!(v.get("b").unwrap().as_str(), Some("x\"\\é😀"));
        assert!(Val::parse_json("{\"a\":1,}").is_err());
        assert!(Val::parse_json("[1] 2").is_err());
        assert!(Val::parse_json(&"[".repeat(100)).is_err(), "depth limit");
        assert!(
            Val::parse_json(r#""\u+041""#).is_err(),
            "a sign is not a hex digit"
        );
        assert!(Val::parse_json(r#""\ud83d""#).is_err(), "lone surrogate");
    }

    #[test]
    fn key_ids_match_the_site_keymap() {
        // web/public/keymap.json is generated from calc-device (CADR-0031); the ids must agree.
        let site = Val::parse_json(include_str!("../../web/public/keymap.json")).unwrap();
        let ids: Vec<String> = site
            .get("rows")
            .unwrap()
            .as_list()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_list().unwrap().iter())
            .map(|k| k.get("id").unwrap().as_str().unwrap().to_string())
            .collect();
        let ours: Vec<String> = all_keys().into_iter().map(key_id).collect();
        assert_eq!(ours, ids);
        assert_eq!(ours.len(), 26);
        for id in &ours {
            assert_eq!(key_id(key_by_id(id).unwrap()), *id, "ids are unique");
        }
    }

    #[test]
    fn not_ours_is_ignored() {
        assert_eq!(parse(&msg(r#"{"type":"press"}"#)), Ok(None));
        assert_eq!(parse(&msg(r#"[1,2]"#)), Ok(None));
        assert_eq!(
            parse(&msg(r#"{"plisp":"other","v":1,"type":"reset"}"#)),
            Ok(None)
        );
    }

    #[test]
    fn wrong_version_or_type_is_bad_message() {
        let e = parse(&msg(r#"{"plisp":"embed","v":2,"type":"reset","id":7}"#)).unwrap_err();
        assert_eq!((e.code, e.id), (ErrorCode::BadMessage, Some(7.0)));
        let e = parse(&msg(r#"{"plisp":"embed","v":1,"type":"dance"}"#)).unwrap_err();
        assert_eq!(e.code, ErrorCode::BadMessage);
    }

    #[test]
    fn press_parses_ids_and_rejects_an_unknown_key_whole() {
        let ok = parse(&msg(
            r#"{"plisp":"embed","v":1,"type":"press","id":3,"keys":["Open","Add","Spc","Digit1","Spc","Digit1","Close","Eq"]}"#,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(ok.id, Some(3.0));
        let HostMsg::Press { keys, gap_ms } = ok.msg else {
            panic!("press")
        };
        assert_eq!(gap_ms, DEFAULT_GAP_MS);
        assert_eq!(keys.first(), Some(&Key::Open));
        assert_eq!(keys.last(), Some(&Key::Eq));
        let e = parse(&msg(
            r#"{"plisp":"embed","v":1,"type":"press","keys":["Digit1","Q"]}"#,
        ))
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::UnknownKey);
        let e = parse(&msg(
            r#"{"plisp":"embed","v":1,"type":"press","keys":["Digit1"],"gap_ms":-1}"#,
        ))
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::BadMessage);
    }

    #[test]
    fn every_type_parses() {
        let cases = [
            (r#"{"type":"hello","want":1}"#, HostMsg::Hello { want: 1 }),
            (
                r#"{"type":"config","panel":"nhd-c12864fa","persist":false}"#,
                HostMsg::Config {
                    panel: Some("nhd-c12864fa".into()),
                    persist: Some(false),
                    keypad: None,
                    frames: None,
                    text_size: None,
                    wheel_hints: None,
                },
            ),
            (
                r#"{"type":"hold","key":"C","ms":2000}"#,
                HostMsg::Hold {
                    key: Key::C,
                    ms: 2000,
                },
            ),
            (
                r#"{"type":"wheel","turn":-3,"click":true}"#,
                HostMsg::Wheel {
                    turn: -3,
                    click: true,
                    long: false,
                    side: Side::Right,
                },
            ),
            (
                r#"{"type":"lesson","lesson":"L1","keys":["Digit2"],"gap_ms":0}"#,
                HostMsg::Lesson {
                    lesson: "L1".into(),
                    steps: vec![Step::Keys(vec![Key::Digit(2)])],
                    gap_ms: 0,
                    clear: false,
                },
            ),
            (
                r#"{"type":"lesson","lesson":"D","clear":true,"steps":[{"keys":["Open","Eq"]},{"show":"Fish","ms":1000},{"wait":300},{"wheel":-2},{"type":"(inc a)"}]}"#,
                HostMsg::Lesson {
                    lesson: "D".into(),
                    steps: vec![
                        Step::Keys(vec![Key::Open, Key::Eq]),
                        Step::Show {
                            text: "Fish".into(),
                            ms: 1000,
                        },
                        Step::Wait(300),
                        Step::Wheel(-2, Side::Right),
                        Step::Type("(inc a)".into()),
                    ],
                    gap_ms: DEFAULT_GAP_MS,
                    clear: true,
                },
            ),
            (r#"{"type":"stop"}"#, HostMsg::Stop),
            (r#"{"type":"reset"}"#, HostMsg::Reset),
            (
                r#"{"type":"load","hash":"ab12"}"#,
                HostMsg::Load {
                    hash: "ab12".into(),
                },
            ),
        ];
        for (body, want) in cases {
            let full = body.replacen('{', r#"{"plisp":"embed","v":1,"#, 1);
            let got = parse(&msg(&full)).unwrap().unwrap();
            assert_eq!(got.msg, want, "{body}");
        }
    }

    #[test]
    fn origins() {
        for ok in [
            "https://playplisp.com",
            "https://www.playplisp.com",
            "http://localhost",
            "http://localhost:8080",
            "http://127.0.0.1:5173",
            "https://pr-104-playplisp-preview.preview.invalid",
            "https://playplisp-room-preview.preview.invalid",
        ] {
            assert!(origin_allowed(ok), "{ok}");
        }
        for no in [
            "https://playplisp.com.evil.example",
            "http://playplisp.com",
            "https://plisplab.com",
            "https://www.plisplab.com",
            "https://evil.example",
            "http://localhost.evil.example",
            "http://localhost:",
            "http://localhost:80a",
            "https://pr--playplisp-preview.preview.invalid",
            "https://pr-1x-playplisp-preview.preview.invalid",
            "https://evil-playplisp-preview.preview.invalid",
            "https://pr-1-playplisp-preview.preview.invalid.evil.example",
            "http://pr-1-playplisp-preview.preview.invalid",
            "https://playplisp-room-preview.preview.invalid.evil.example",
            "http://playplisp-room-preview.preview.invalid",
            "https://x-playplisp-room-preview.preview.invalid",
            "null",
            "",
        ] {
            assert!(!origin_allowed(no), "{no}");
        }
    }

    #[test]
    fn outgoing_messages_carry_the_envelope() {
        let v = SimMsg::Event(Event::Eval { ok: true }).to_val();
        assert_eq!(v.get("plisp").and_then(Val::as_str), Some("embed"));
        assert_eq!(v.get("v").and_then(Val::as_f64), Some(1.0));
        assert_eq!(v.get("type").and_then(Val::as_str), Some("event"));
        assert_eq!(v.get("name").and_then(Val::as_str), Some("eval"));
        let e: SimMsg = Refusal {
            id: Some(4.0),
            code: ErrorCode::Unsupported,
            message: "x".into(),
        }
        .into();
        let v = e.to_val();
        assert_eq!(v.get("code").and_then(Val::as_str), Some("unsupported"));
        assert_eq!(v.get("id").and_then(Val::as_f64), Some(4.0));
    }

    #[test]
    fn a_bad_id_is_refused_not_dropped() {
        for body in [
            r#"{"plisp":"embed","v":1,"type":"reset","id":"7"}"#,
            r#"{"plisp":"embed","v":1,"type":"reset","id":null}"#,
        ] {
            let e = parse(&msg(body)).unwrap_err();
            assert_eq!((e.code, e.id), (ErrorCode::BadMessage, None), "{body}");
        }
        // A JsValue can carry NaN or infinity; JSON cannot, so build the value directly.
        for n in [f64::NAN, f64::INFINITY] {
            let v = Val::map(vec![
                ("plisp", Val::str("embed")),
                ("v", Val::Num(1.0)),
                ("type", Val::str("reset")),
                ("id", Val::Num(n)),
            ]);
            assert_eq!(parse(&v).unwrap_err().code, ErrorCode::BadMessage);
        }
    }

    #[test]
    fn sensors_parse_and_are_bounded() {
        let ok = |j: &str| parse(&msg(j)).unwrap().unwrap().msg;
        assert!(matches!(
            ok(r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":0.5,"ay":-1,"az":9.8}}"#),
            HostMsg::Sensors { accel: [0.5, -1.0, 9.8], gyro: None }
        ));
        assert!(matches!(
            ok(r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":0,"ay":0,"az":9.8,"gx":1,"gy":-2,"gz":3}}"#),
            HostMsg::Sensors { gyro: Some([1.0, -2.0, 3.0]), .. }
        ));
        for bad in [
            r#"{"plisp":"embed","v":1,"type":"sensors"}"#,
            r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":0,"ay":0}}"#,
            r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":"1","ay":0,"az":0}}"#,
            r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":1e9,"ay":0,"az":0}}"#,
            r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":0,"ay":0,"az":0,"gx":1}}"#,
            r#"{"plisp":"embed","v":1,"type":"sensors","motion":{"ax":0,"ay":0,"az":0,"gx":1,"gy":1,"gz":1e6}}"#,
        ] {
            assert_eq!(parse(&msg(bad)).unwrap_err().code, ErrorCode::BadMessage, "{bad}");
        }
    }

    #[test]
    fn the_limits_hold() {
        let long = "x".repeat(MAX_LESSON_CHARS + 1);
        let body = format!(
            r#"{{"plisp":"embed","v":1,"type":"lesson","lesson":"{long}","keys":["Digit1"]}}"#
        );
        assert_eq!(parse(&msg(&body)).unwrap_err().code, ErrorCode::BadMessage);
        let many = vec![r#""Digit1""#; MAX_KEYS + 1].join(",");
        let body = format!(r#"{{"plisp":"embed","v":1,"type":"press","keys":[{many}]}}"#);
        assert_eq!(parse(&msg(&body)).unwrap_err().code, ErrorCode::BadMessage);
        for bad in [
            r#"{"plisp":"embed","v":1,"type":"hold","key":"C","ms":60001}"#,
            r#"{"plisp":"embed","v":1,"type":"wheel","turn":65}"#,
            r#"{"plisp":"embed","v":1,"type":"wheel","turn":1.5}"#,
            r#"{"plisp":"embed","v":1,"type":"press","keys":["Digit1"],"gap_ms":10001}"#,
            r#"{"plisp":"embed","v":1,"type":"load","hash":""}"#,
        ] {
            assert_eq!(
                parse(&msg(bad)).unwrap_err().code,
                ErrorCode::BadMessage,
                "{bad}"
            );
        }
    }

    #[test]
    fn values_over_the_mapping_limits_are_refused() {
        let wrap = |inner: Val| {
            Val::map(vec![
                ("plisp", Val::str("embed")),
                ("v", Val::Num(1.0)),
                ("type", Val::str("reset")),
                ("x", inner),
            ])
        };
        // Depth: the envelope is level 1. Six nested lists around `null` put the `null` at depth 8
        // (allowed); a seventh list puts it at depth 9 (refused).
        let mut deep = Val::Null;
        for _ in 0..(MAX_VAL_DEPTH - 2) {
            deep = Val::List(vec![deep]);
        }
        assert!(parse(&wrap(deep.clone())).is_ok(), "at the depth limit");
        let deeper = Val::List(vec![deep]);
        assert_eq!(
            parse(&wrap(deeper)).unwrap_err().code,
            ErrorCode::BadMessage
        );
        let many = Val::List(vec![Val::Null; MAX_VAL_NODES]);
        assert_eq!(parse(&wrap(many)).unwrap_err().code, ErrorCode::BadMessage);
        let big = Val::Str("x".repeat(MAX_VAL_STRING_BYTES + 1));
        assert_eq!(parse(&wrap(big)).unwrap_err().code, ErrorCode::BadMessage);
        // The refusal still echoes a valid top-level id.
        let body = format!(
            r#"{{"plisp":"embed","v":1,"type":"reset","id":3,"x":"{}"}}"#,
            "x".repeat(MAX_VAL_STRING_BYTES + 1)
        );
        assert_eq!(parse(&msg(&body)).unwrap_err().id, Some(3.0));
        // The largest legal press is inside the limits.
        let keys = vec![r#""Digit1""#; MAX_KEYS].join(",");
        let body = format!(r#"{{"plisp":"embed","v":1,"type":"press","keys":[{keys}]}}"#);
        assert!(parse(&msg(&body)).is_ok());
    }

    #[test]
    fn persist_true_is_unsupported_in_v1() {
        let e = parse(&msg(
            r#"{"plisp":"embed","v":1,"type":"config","id":15,"persist":true}"#,
        ))
        .unwrap_err();
        assert_eq!((e.code, e.id), (ErrorCode::Unsupported, Some(15.0)));
        let ok = parse(&msg(
            r#"{"plisp":"embed","v":1,"type":"config","persist":false}"#,
        ));
        assert!(ok.is_ok());
    }

    #[test]
    fn a_duplicate_key_gives_its_last_value() {
        let v = msg(r#"{"plisp":"embed","v":1,"type":"press","type":"reset"}"#);
        assert_eq!(parse(&v).unwrap().unwrap().msg, HostMsg::Reset);
    }

    // ---- The conformance file (docs/design/sim-embed-api.md §8) -----------------------------

    const TYPES: [&str; 5] = ["ready", "ack", "error", "screen", "event"];
    const EVENTS: [&str; 7] = [
        "first-key",
        "eval",
        "lesson-start",
        "lesson-done",
        "user-after-lesson",
        "menu",
        "off",
    ];
    const CODES: [&str; 10] = [
        "install-failed",
        "bad-message",
        "unknown-key",
        "unknown-panel",
        "unknown-app",
        "unsupported",
        "busy",
        "stopped",
        "open-failed",
        "unknown-theme",
    ];

    fn conformance() -> Vec<Val> {
        let file = Val::parse_json(include_str!("../embed-conformance.json")).unwrap();
        assert_eq!(
            file.get("api").and_then(Val::as_f64),
            Some(EMBED_API as f64)
        );
        file.get("cases").and_then(Val::as_list).unwrap().to_vec()
    }

    #[test]
    fn the_conformance_file_is_well_formed() {
        let cases = conformance();
        assert!(cases.len() >= 5);
        for c in &cases {
            let name = c.get("name").and_then(Val::as_str).unwrap();
            let origin = c
                .get("origin")
                .and_then(Val::as_str)
                .unwrap_or("http://localhost");
            for e in c.get("expect").and_then(Val::as_list).expect("expect") {
                let ty = e.get("type").and_then(Val::as_str).expect("expect.type");
                assert!(TYPES.contains(&ty), "{name}: type {ty}");
                if let Some(n) = e.get("name").and_then(Val::as_str) {
                    assert!(EVENTS.contains(&n), "{name}: event {n}");
                }
                if let Some(code) = e.get("code").and_then(Val::as_str) {
                    assert!(CODES.contains(&code), "{name}: code {code}");
                }
            }
            let selector_ok = |n: &str| {
                TYPES.contains(&n)
                    || n.strip_prefix("event:")
                        .is_some_and(|e| EVENTS.contains(&e))
            };
            let never: Vec<&str> = c
                .get("never")
                .and_then(Val::as_list)
                .unwrap_or(&[])
                .iter()
                .map(|n| n.as_str().expect("never: strings"))
                .collect();
            for n in &never {
                assert!(selector_ok(n), "{name}: never {n}");
            }
            // `racy` (WS-CL-6): the messages a race between two sends decides. The `never`
            // syntax; only on a case with two or more sends; and a racy message cannot also be
            // asserted (`expect`) or forbidden (`never`) by the same case.
            if let Some(racy) = c.get("racy") {
                let racy = racy.as_list().expect("racy: a list");
                let sends = c.get("send").and_then(Val::as_list).map_or(0, <[Val]>::len);
                assert!(sends >= 2, "{name}: racy on a case with {sends} send(s)");
                for r in racy {
                    let r = r.as_str().expect("racy: strings");
                    assert!(selector_ok(r), "{name}: racy {r}");
                    assert!(
                        !never.iter().any(|n| selectors_overlap(r, n)),
                        "{name}: {r} is both racy and never"
                    );
                    let asserted = c
                        .get("expect")
                        .and_then(Val::as_list)
                        .unwrap_or(&[])
                        .iter()
                        .any(|e| expect_may_match(r, e));
                    assert!(!asserted, "{name}: {r} is both racy and expected");
                }
            }
            let expect = c.get("expect").and_then(Val::as_list).unwrap();
            for m in c.get("send").and_then(Val::as_list).unwrap() {
                match parse(m) {
                    Ok(None) => panic!("{name}: a message the sim would ignore"),
                    // A message refused at parse: the case must expect exactly that refusal
                    // (unless the origin is refused first, and nothing may arrive).
                    Err(r) if origin_allowed(origin) => {
                        let first = expect.first().expect("a refusal is expected");
                        assert_eq!(
                            first.get("type").and_then(Val::as_str),
                            Some("error"),
                            "{name}"
                        );
                        assert_eq!(
                            first.get("code").and_then(Val::as_str),
                            Some(r.code.as_str()),
                            "{name}"
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    /// Every field of `want` (a map) equals the same field of `got`.
    fn partial(want: &Val, got: &Val) -> bool {
        match want {
            Val::Map(fields) => fields
                .iter()
                .all(|(k, w)| got.get(k).is_some_and(|g| g == w)),
            other => other == got,
        }
    }

    /// Whether the `never`/`racy` selector `n` names message `m`: `event:<name>` is one event; a
    /// bare type (`event` included) is every message of that type.
    fn selects(n: &str, m: &Val) -> bool {
        let ty = m.get("type").and_then(Val::as_str);
        match n.strip_prefix("event:") {
            Some(e) => ty == Some("event") && m.get("name").and_then(Val::as_str) == Some(e),
            None => ty == Some(n),
        }
    }

    /// Two `never`/`racy` selectors can name the same message: equal, or a bare `event` against
    /// any `event:<name>`.
    fn selectors_overlap(a: &str, b: &str) -> bool {
        a == b
            || (a == "event" && b.starts_with("event:"))
            || (b == "event" && a.starts_with("event:"))
    }

    /// Whether the partial `expect` entry `e` can match a message that selector `r` names. An
    /// entry names only what it gives: `{"type":"event"}` with no `name` matches any event, so it
    /// can match `event:first-key` too (WS-CL-6 review, MINOR).
    fn expect_may_match(r: &str, e: &Val) -> bool {
        if selects(r, e) {
            return true;
        }
        let ty = e.get("type").and_then(Val::as_str);
        r.starts_with("event:") && ty == Some("event") && e.get("name").is_none()
    }

    #[test]
    fn a_racy_selector_and_a_partial_expect_entry_overlap_as_they_would_match() {
        let any_event = msg(r#"{"type":"event"}"#);
        let menu = msg(r#"{"type":"event","name":"menu"}"#);
        assert!(expect_may_match("event:first-key", &any_event));
        assert!(!expect_may_match("event:first-key", &menu));
        assert!(expect_may_match("event", &menu));
        assert!(selectors_overlap("event", "event:first-key"));
        assert!(selectors_overlap("event:first-key", "event"));
        assert!(!selectors_overlap("event:menu", "event:first-key"));
        assert!(!selectors_overlap("screen", "event"));
    }

    #[test]
    fn a_racy_selector_names_what_never_names() {
        let first_key = msg(r#"{"type":"event","name":"first-key","source":"script"}"#);
        let screen = msg(r#"{"type":"screen","line1":"1","line2":"","off":false}"#);
        assert!(selects("event:first-key", &first_key));
        assert!(!selects("event:menu", &first_key));
        assert!(selects("event", &first_key));
        assert!(selects("screen", &screen));
        assert!(!selects("screen", &first_key));
    }

    /// The case's checks (§8) against what the host received.
    fn check(case: &Val, got: &[Val]) -> Result<(), String> {
        let mut rest = got.iter();
        for want in case.get("expect").and_then(Val::as_list).unwrap() {
            if !rest.any(|g| partial(want, g)) {
                return Err(format!("missing, or out of order: {want:?}\n got: {got:?}"));
            }
        }
        for n in case.get("never").and_then(Val::as_list).unwrap_or(&[]) {
            let n = n.as_str().unwrap();
            let hit = got.iter().any(|g| selects(n, g));
            if hit {
                return Err(format!("{n} arrived\n got: {got:?}"));
            }
        }
        Ok(())
    }

    /// The host side of a case's messages (design §8 "How a case runs"), on `app`, from time
    /// `t`, in 50 ms frames: the glue's job (origin check, `embed_attach` when `hostOrigin` is
    /// first set, refusals) and then frames until the sim is idle for 2 s. Returns the messages
    /// the host got, and the time at the end.
    fn drive(app: &mut CalcSimApp, mut t: f64, origin: &str, send: &[Val]) -> (Vec<SimMsg>, f64) {
        let frame = |app: &mut CalcSimApp, t: f64| {
            app.sync_clock(t);
            app.embed_poll(t)
        };
        let mut out = Vec::new();
        for m in send {
            if !origin_allowed(origin) {
                continue; // §6: no reply at all, and `hostOrigin` stays unset
            }
            // Any *embed* message from an allowed parent sets `hostOrigin`, even a malformed one;
            // a non-embed message is ignored whole and sets nothing (§3 step 1a, §4) — as the
            // wasm glue does (`embed_web.rs`).
            match parse(m) {
                Ok(None) => {}
                Err(r) => {
                    app.embed_attach();
                    out.push(SimMsg::from(r));
                }
                Ok(Some(env)) => {
                    app.embed_attach();
                    out.extend(app.embed_apply(env, t));
                }
            }
        }
        // Until the sim has been idle for 2 s of device time (cap: 120 s).
        let mut idle = 0.0;
        let end = t + 120.0;
        while idle < 2.0 && t < end {
            t += 0.05;
            let o = frame(app, t);
            if o.is_empty() {
                idle += 0.05;
            } else {
                idle = 0.0;
                out.extend(o);
            }
        }
        (out, t)
    }

    /// One case on a fresh `CalcSimApp`. For a case whose origin is not allowed it also runs
    /// the positive control (§8 step 5): `hello` from the default origin must get `ready`.
    fn run_case(case: &Val) -> Vec<Val> {
        let mut app = CalcSimApp::new();
        // Settle after load (boot animation); the observed window starts after this.
        let mut t = 0.0;
        while t < 3.0 {
            t += 0.05;
            app.sync_clock(t);
            let _ = app.embed_poll(t);
        }
        let origin = case
            .get("origin")
            .and_then(Val::as_str)
            .unwrap_or("http://localhost");
        let send = case.get("send").and_then(Val::as_list).unwrap();
        let (out, t) = drive(&mut app, t, origin, send);
        if !origin_allowed(origin) {
            let hello = msg(r#"{"plisp":"embed","v":1,"type":"hello","want":1}"#);
            let (control, _) = drive(&mut app, t, "http://localhost", &[hello]);
            assert!(
                control.iter().any(|m| matches!(m, SimMsg::Ready { .. })),
                "positive control: the embed is alive after the disallowed origin: {control:?}"
            );
        }
        out.iter().map(SimMsg::to_val).collect()
    }

    #[test]
    fn the_checker_accepts_and_rejects() {
        // The checker itself, on hand-made output, so the ignored runner below is trustworthy.
        let case = msg(
            r#"{"name":"t","send":[],"expect":[{"type":"event","name":"eval"},{"type":"ack","id":1}],"never":["error"]}"#,
        );
        let eval = SimMsg::Event(Event::Eval { ok: true }).to_val();
        let ack = SimMsg::Ack { id: 1.0 }.to_val();
        let err: Val = SimMsg::from(Refusal {
            id: None,
            code: ErrorCode::Busy,
            message: String::new(),
        })
        .to_val();
        assert!(check(&case, &[eval.clone(), ack.clone()]).is_ok());
        assert!(
            check(&case, &[ack.clone(), eval.clone()]).is_err(),
            "order counts"
        );
        assert!(
            check(&case, &[eval.clone(), ack.clone(), err]).is_err(),
            "never counts"
        );
        // A bare "event" in `never` is any event; `event:<name>` only that one.
        let bare = msg(r#"{"name":"t","send":[],"expect":[],"never":["event"]}"#);
        assert!(check(&bare, std::slice::from_ref(&eval)).is_err());
        assert!(check(&bare, std::slice::from_ref(&ack)).is_ok());
        let named = msg(r#"{"name":"t","send":[],"expect":[],"never":["event:menu"]}"#);
        assert!(check(&named, &[eval]).is_ok());
    }

    // ---- EMB1-T1 fills these (ignored until then) ----------------------------------------------

    #[test]
    fn every_conformance_case_passes_on_the_real_sim() {
        let mut failed = Vec::new();
        for case in conformance() {
            let name = case.get("name").and_then(Val::as_str).unwrap().to_string();
            if let Err(e) = check(&case, &run_case(&case)) {
                failed.push(format!("{name}: {e}"));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n\n"));
    }

    #[test]
    fn input_before_the_host_is_known_does_not_use_up_first_key() {
        // WS-CL-1 item 9 (TB-12-F11): a person types before any `hello`. Nothing is sent then,
        // and the host's funnel still gets its `first-key` with the next input after attach.
        // The person also evaluates (7 =) before attach: that `eval` and its screen change are
        // discarded, never sent later (§4 exception 2).
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        let mut early = Vec::new();
        for frame in 1..=60 {
            t = frame as f64 * 0.05;
            app.sync_clock(t);
            let key = match frame {
                20 => Some(Key::Digit(7)),
                24 => Some(Key::Eq),
                _ => None,
            };
            if let Some(k) = key {
                let _ = app.deliver(crate::app::PcInput::Key(k), t);
            }
            early.extend(app.embed_poll(t));
        }
        assert!(early.is_empty(), "nothing before attach: {early:?}");
        // The `7 =` really evaluated before attach (else the "no Eval" check below tests nothing).
        let entries = calc_core::mem::scoped(|| app.device().view().history.len());
        assert_eq!(entries, 1, "7 = evaluated before attach");
        app.embed_attach();
        let press = msg(r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Digit8"]}"#);
        let (got, _) = drive(&mut app, t, "http://localhost", &[press]);
        assert!(
            matches!(
                got.first(),
                Some(SimMsg::Event(Event::FirstKey {
                    source: Source::Script
                }))
            ),
            "first-key comes first; no stale eval or screen from before attach: {got:?}"
        );
        assert!(
            !got.iter()
                .any(|m| matches!(m, SimMsg::Event(Event::Eval { .. }))),
            "the eval from before attach is never sent: {got:?}"
        );
    }

    #[test]
    fn first_key_is_sent_once() {
        // Two presses, the second sent only after the first has played and the sim is idle, so
        // both really tap a key (a `stop` between them would end the first before its key).
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        let mut got = Vec::new();
        let settle = |app: &mut CalcSimApp, t: &mut f64, got: &mut Vec<SimMsg>| {
            let end = *t + 3.0;
            while *t < end {
                *t += 0.05;
                app.sync_clock(*t);
                got.extend(app.embed_poll(*t));
            }
        };
        settle(&mut app, &mut t, &mut Vec::new()); // after load, not observed
        app.embed_attach(); // the host is known (§4 exception 2): `first-key` counts from here
        for key in ["Digit1", "Digit2"] {
            let body =
                format!(r#"{{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["{key}"]}}"#);
            let env = parse(&msg(&body)).unwrap().unwrap();
            got.extend(app.embed_apply(env, t));
            settle(&mut app, &mut t, &mut got);
        }
        assert!(
            got.iter()
                .filter(|m| matches!(m, SimMsg::Screen { .. }))
                .count()
                >= 2,
            "both presses changed the screen: {got:?}"
        );
        let got: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
        let n = got
            .iter()
            .filter(|g| g.get("name").and_then(Val::as_str) == Some("first-key"))
            .count();
        assert_eq!(n, 1, "{got:?}");
    }

    #[test]
    fn a_stopped_script_gets_error_stopped_and_no_ack() {
        let case = msg(r#"{"name":"stop","send":[
                {"plisp":"embed","v":1,"type":"lesson","id":5,"lesson":"L","gap_ms":500,"keys":["Digit1","Digit2","Digit3"]},
                {"plisp":"embed","v":1,"type":"stop","id":6}],
              "expect":[{"type":"event","name":"lesson-done","lesson":"L","stopped":true},
                        {"type":"error","id":5,"code":"stopped"},
                        {"type":"ack","id":6}],
              "never":[]}"#);
        let got = run_case(&case);
        check(&case, &got).unwrap();
        assert!(
            !got.iter()
                .any(|g| partial(&msg(r#"{"type":"ack","id":5}"#), g)),
            "{got:?}"
        );
    }

    #[test]
    fn a_press_while_a_script_runs_is_busy() {
        let case = msg(r#"{"name":"busy","send":[
                {"plisp":"embed","v":1,"type":"press","id":1,"gap_ms":500,"keys":["Digit1","Digit2"]},
                {"plisp":"embed","v":1,"type":"press","id":2,"keys":["Digit3"]}],
              "expect":[{"type":"error","id":2,"code":"busy"},{"type":"ack","id":1}]}"#);
        check(&case, &run_case(&case)).unwrap();
    }

    // ---- EMB1-T1's own tests -------------------------------------------------------------------

    /// A sim that has settled after load (3 s of device time) and whose host is known.
    fn attached_app() -> (CalcSimApp, f64) {
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        while t < 3.0 {
            t += 0.05;
            app.sync_clock(t);
            let _ = app.embed_poll(t);
        }
        app.embed_attach();
        (app, t)
    }

    /// Frames for `secs` of device time; everything the host got.
    fn frames(app: &mut CalcSimApp, t: &mut f64, secs: f64) -> Vec<SimMsg> {
        let end = *t + secs;
        let mut got = Vec::new();
        while *t < end {
            *t += 0.05;
            app.sync_clock(*t);
            got.extend(app.embed_poll(*t));
        }
        got
    }

    fn send(app: &mut CalcSimApp, t: f64, body: &str) -> Vec<SimMsg> {
        let env = parse(&msg(body)).unwrap().unwrap();
        app.embed_apply(env, t)
    }

    /// The `link-out` events in `got`, as the JSON a host gives the other embed's `link-in`.
    fn link_outs(got: &[SimMsg]) -> Vec<String> {
        got.iter()
            .map(|m| m.to_val())
            .filter(|v| v.get("name").and_then(Val::as_str) == Some("link-out"))
            .map(|v| {
                if let Some(a) = v.get("open").and_then(Val::as_str) {
                    format!(r#""open":"{a}""#)
                } else if let Some(d) = v.get("data").and_then(Val::as_str) {
                    format!(r#""data":"{}""#, d.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
                } else {
                    r#""close":true"#.to_string()
                }
            })
            .collect()
    }

    #[test]
    fn two_embeds_carry_a_link_through_the_host() {
        let (mut a, mut ta) = attached_app();
        let (mut b, mut tb) = attached_app();
        send(
            &mut a,
            ta,
            r#"{"plisp":"embed","v":1,"type":"link","id":1,"on":true,"role":"a"}"#,
        );
        send(
            &mut b,
            tb,
            r#"{"plisp":"embed","v":1,"type":"link","id":1,"on":true,"role":"b"}"#,
        );
        assert!(shape(&frames(&mut a, &mut ta, 0.1)).contains(&"ack".to_string()));
        assert!(shape(&frames(&mut b, &mut tb, 0.1)).contains(&"ack".to_string()));
        let (la, lb) = (a.embed.link.clone().unwrap(), b.embed.link.clone().unwrap());
        assert_eq!(lb.role(), calc_core::link::Role::B);
        la.open("pong");
        lb.open("pong");
        // The host page: each side's link-out, in order, is the other side's link-in.
        for _ in 0..2 {
            for f in link_outs(&frames(&mut a, &mut ta, 0.1)) {
                send(
                    &mut b,
                    tb,
                    &format!(r#"{{"plisp":"embed","v":1,"type":"link-in","id":2,{f}}}"#),
                );
            }
            for f in link_outs(&frames(&mut b, &mut tb, 0.1)) {
                send(
                    &mut a,
                    ta,
                    &format!(r#"{{"plisp":"embed","v":1,"type":"link-in","id":2,{f}}}"#),
                );
            }
        }
        assert!(la.is_up() && lb.is_up());
        la.send(b"[1 \"two\"]".to_vec(), 0).unwrap();
        let outs = link_outs(&frames(&mut a, &mut ta, 0.1));
        assert_eq!(outs, [r#""data":"[1 \"two\"]""#]);
        // The link leaves with the host's message: the other side hears it closed.
        send(
            &mut a,
            ta,
            r#"{"plisp":"embed","v":1,"type":"link","id":3,"on":false}"#,
        );
        assert!(a.embed.link.is_none());
        send(
            &mut b,
            tb,
            r#"{"plisp":"embed","v":1,"type":"link-in","id":4,"close":true}"#,
        );
        assert!(!lb.is_up());
    }

    #[test]
    fn bad_link_messages_are_refused() {
        for body in [
            r#""type":"link""#.to_string(),
            r#""type":"link","on":true,"role":"c""#.into(),
            r#""type":"link-in""#.into(),
            r#""type":"link-in","data":"""#.into(),
            format!(r#""type":"link-in","data":"{}""#, "x".repeat(513)),
        ] {
            let m = msg(&format!(r#"{{"plisp":"embed","v":1,"id":1,{body}}}"#));
            assert_eq!(parse(&m).unwrap_err().code, ErrorCode::BadMessage, "{body}");
        }
    }

    /// `type` and, for an event, `name` of each message: a short form to compare orders.
    fn shape(got: &[SimMsg]) -> Vec<String> {
        got.iter()
            .map(|m| {
                let v = m.to_val();
                let ty = v.get("type").and_then(Val::as_str).unwrap().to_string();
                match v.get("name").and_then(Val::as_str) {
                    Some(n) => format!("{ty}:{n}"),
                    None => match v.get("code").and_then(Val::as_str) {
                        Some(c) => format!("{ty}:{c}"),
                        None => ty,
                    },
                }
            })
            .collect()
    }

    #[test]
    fn bad_steps_are_refused() {
        for (steps, code) in [
            (r#"{}"#.to_string(), ErrorCode::BadMessage),
            (r#"[]"#.into(), ErrorCode::BadMessage),
            (r#"[{}]"#.into(), ErrorCode::BadMessage),
            (r#"[7]"#.into(), ErrorCode::BadMessage),
            (r#"[{"wait":1,"wheel":1}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"wait":-1}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"wait":60001}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"wheel":65}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"wheel":0.5}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"type":""}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"type":"é"}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"type":"a\nb"}]"#.into(), ErrorCode::BadMessage),
            (format!(r#"[{{"type":"{}"}}]"#, "x".repeat(129)), ErrorCode::BadMessage),
            (r#"[{"show":"Fish"}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"show":"0123456789012345678901","ms":1}]"#.into(), ErrorCode::BadMessage),
            (r#"[{"keys":["Nope"]}]"#.into(), ErrorCode::UnknownKey),
            (format!("[{}]", vec![r#"{"wait":1}"#; 129].join(",")), ErrorCode::BadMessage),
            (
                format!("[{}]", vec![format!(r#"{{"type":"{}"}}"#, "x".repeat(128)); 5].join(",")),
                ErrorCode::BadMessage,
            ),
        ] {
            let m = msg(&format!(
                r#"{{"plisp":"embed","v":1,"type":"lesson","lesson":"L","steps":{steps}}}"#
            ));
            assert_eq!(parse(&m).unwrap_err().code, code, "{steps}");
        }
        let both = msg(
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","keys":[],"steps":[{"wait":1}]}"#,
        );
        assert_eq!(parse(&both).unwrap_err().code, ErrorCode::BadMessage);
    }

    /// The panel's pixels now, as text rows.
    fn picture(app: &mut CalcSimApp) -> String {
        app.redraw();
        let mut s = String::new();
        let (w, h) = app.framebuffer().size_px();
        for y in 0..h {
            for x in 0..w {
                s.push(if app.shown_darkness(x, y) > 0.5 { 'X' } else { '.' });
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn a_lesson_of_steps_types_shows_a_text_as_the_result_and_ends_with_the_real_one() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":3,"lesson":"demo","gap_ms":100,"steps":[{"type":"(+ 2 2)"},{"keys":["Eq"]},{"show":"Fish","ms":1000},{"wait":400}]}"#,
        );
        frames(&mut app, &mut t, 0.9); // typed and evaluated, "Fish" on show
        assert_eq!(app.embed.show.as_deref(), Some("Fish"));
        let out = mem::scoped(|| app.device().view().history.last().map(|e| e.output.clone()));
        assert_eq!(out, Some(Ok("4".into())), "the device's result is the real one");
        let fish = picture(&mut app);
        let mut seen = Vec::new();
        let mut got = Vec::new();
        for _ in 0..200 {
            got.extend(frames(&mut app, &mut t, 0.02));
            if seen.last() != Some(&app.embed.show) {
                seen.push(app.embed.show.clone());
            }
        }
        let want: Vec<Option<String>> = ["Fish", "Fis", "Fi", "F", ""]
            .iter()
            .map(|s| Some(s.to_string()))
            .chain([None])
            .collect();
        assert_eq!(seen, want, "deleted letter by letter");
        let real = picture(&mut app);
        assert_ne!(fish, real);
        // The same pixels as an app that only evaluated the form: nothing is left of the show.
        let (mut plain, mut t2) = attached_app();
        send(
            &mut plain,
            t2,
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"p","gap_ms":100,"steps":[{"type":"(+ 2 2)"},{"keys":["Eq"]}]}"#,
        );
        frames(&mut plain, &mut t2, 4.9);
        assert_eq!(real, picture(&mut plain));
        let names = shape(&got);
        assert!(names.contains(&"event:lesson-done".to_string()) && names.contains(&"ack".to_string()), "{names:?}");
    }

    #[test]
    fn each_step_of_a_show_is_drawn_even_when_frames_stall() {
        // Issue 1091: on a busy runner one browser frame can come seconds late. The device clock
        // follows the wall clock, so a late frame ran the whole show (3 s, then the letters)
        // inside one `sync_clock`, and its `redraw` drew only the real result. The clock now
        // stops at each step of a show, so every frame that ends one draws it.
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"fish","gap_ms":120,"steps":[{"type":"(+ 2 2)"},{"keys":["Eq"]},{"show":"Fish","ms":3000}]}"#,
        );
        frames(&mut app, &mut t, 0.5); // half typed
        let mut drawn = Vec::new();
        let mut got = Vec::new();
        for _ in 0..8 {
            t += 6.0; // every frame stalls past the whole show
            app.sync_clock(t);
            drawn.push((app.embed.show.clone(), picture(&mut app)));
            got.extend(app.embed_poll(t));
        }
        let shows: Vec<_> = drawn.iter().map(|(s, _)| s.clone()).collect();
        let want: Vec<Option<String>> = ["Fish", "Fis", "Fi", "F", ""]
            .iter()
            .map(|s| Some(s.to_string()))
            .chain([None, None, None])
            .collect();
        assert_eq!(shows, want, "one stalled frame for each step, each drawn");
        let real = &drawn[7].1;
        assert!(drawn[..5].iter().all(|(_, p)| p != real), "each step looks unlike the result");
        assert_eq!(&drawn[5].1, real, "the real result stands at the end");
        let names = shape(&got);
        assert!(names.contains(&"event:lesson-done".to_string()), "{names:?}");
    }

    #[test]
    fn a_persons_key_clears_the_half_typed_line_of_a_clear_lesson() {
        for (clear, want) in [("true", "9"), ("false", "(+ 29")] {
            let (mut app, mut t) = attached_app();
            send(
                &mut app,
                t,
                &format!(r#"{{"plisp":"embed","v":1,"type":"lesson","lesson":"L","gap_ms":0,"clear":{clear},"steps":[{{"type":"(+ 2"}},{{"wait":5000}},{{"type":")"}}]}}"#),
            );
            frames(&mut app, &mut t, 0.5);
            let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(9)), t);
            frames(&mut app, &mut t, 1.0);
            assert_eq!(mem::scoped(|| app.device().view().buffer.to_string()), want);
        }
    }

    #[test]
    fn a_clear_lesson_that_replaces_another_starts_on_an_empty_line() {
        // the maintainer, 2026-11-24: "((pow 2 100))". Stopped by `stop`, by the new lesson, or after the
        // person had typed something.
        for (first, mid) in [
            (r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"demo","gap_ms":100,"clear":true,"steps":[{"type":"(+ 1 1)"}]}"#, r#"{"plisp":"embed","v":1,"type":"stop"}"#),
            (r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"demo","gap_ms":100,"steps":[{"type":"(+ 1 1)"}]}"#, r#"{"plisp":"embed","v":1,"type":"hello"}"#),
            (r#"{"plisp":"embed","v":1,"type":"press","gap_ms":100,"keys":["Open","Add","Digit1","Digit2"]}"#, r#"{"plisp":"embed","v":1,"type":"stop"}"#),
        ] {
            let (mut app, mut t) = attached_app();
            send(&mut app, t, first);
            frames(&mut app, &mut t, 0.25);
            assert!(!mem::scoped(|| app.device().view().buffer.is_empty()), "half typed");
            send(&mut app, t, mid);
            send(
                &mut app,
                t,
                r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"home","gap_ms":50,"clear":true,"keys":["Open","Shift","Mul","Digit2","Spc","Digit1","Digit0","Close"]}"#,
            );
            frames(&mut app, &mut t, 1.5);
            let typed = mem::scoped(|| app.device().view().buffer.to_string());
            assert_eq!(typed, "(pow 2 10)", "{first}");
        }
    }

    #[test]
    fn clearing_the_line_of_an_off_device() {
        let half = r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","gap_ms":0,"clear":true,"steps":[{"type":"(+ 2"},{"wait":60000}]}"#;
        let off = |app: &mut CalcSimApp, t: &mut f64| {
            send(app, *t, half);
            frames(app, t, 0.3);
            mem::scoped(|| app.dev.key_down(Key::C));
            frames(app, t, 2.5);
            mem::scoped(|| app.dev.key_up());
            frames(app, t, 0.2);
            assert!(mem::scoped(|| app.device().view().off), "C held: off");
        };
        // A person's key on the off device only wakes it.
        let (mut app, mut t) = attached_app();
        off(&mut app, &mut t);
        let before = mem::scoped(|| app.device().view().buffer.to_string());
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(9)), t);
        frames(&mut app, &mut t, 0.3);
        let (now, still_off) = mem::scoped(|| (app.device().view().buffer.to_string(), app.device().view().off));
        assert!(!still_off);
        assert_eq!(now, before, "the wake types nothing and clears nothing");
        // A new clear lesson on it wakes it and starts on an empty line.
        let (mut app, mut t) = attached_app();
        off(&mut app, &mut t);
        send(&mut app, t, r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"N","gap_ms":0,"clear":true,"steps":[{"type":"(inc 1)"}]}"#);
        frames(&mut app, &mut t, 0.5);
        assert_eq!(mem::scoped(|| app.device().view().buffer.to_string()), "(inc 1)");
    }

    #[test]
    fn a_person_ends_a_show_at_once() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","gap_ms":0,"clear":true,"steps":[{"type":"(+ 2 2)"},{"keys":["Eq"]},{"show":"Fish","ms":5000}]}"#,
        );
        frames(&mut app, &mut t, 0.5);
        assert!(app.embed.show.is_some());
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(9)), t);
        assert!(app.embed.show.is_none());
        frames(&mut app, &mut t, 0.5);
        assert_eq!(mem::scoped(|| app.device().view().buffer.to_string()), "9");
    }

    #[test]
    fn a_persons_tap_stops_a_lesson() {
        let (mut app, mut t) = attached_app();
        let none = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":5,"lesson":"L","gap_ms":500,"keys":["Digit1","Digit2"]}"#,
        );
        assert!(none.is_empty());
        // The person taps before the lesson's first key is due: the lesson stops, the tap counts.
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(9)), t);
        let got = frames(&mut app, &mut t, 2.0);
        assert_eq!(
            shape(&got),
            [
                "event:lesson-start",
                "event:lesson-done",
                "event:first-key",
                "screen",
                "error:stopped"
            ],
            "{got:?}"
        );
        let vals: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
        assert_eq!(vals[1].get("stopped").and_then(Val::as_bool), Some(true));
        assert_eq!(vals[2].get("source").and_then(Val::as_str), Some("user"));
        // The person's tap, and none of the lesson's keys, reached the device.
        let typed = mem::scoped(|| app.device().view().buffer.to_string());
        assert_eq!(typed, "9");
    }

    #[test]
    fn user_after_lesson_is_sent_once_for_the_first_input_after_a_lesson() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","gap_ms":0,"keys":["Digit1"]}"#,
        );
        let got = frames(&mut app, &mut t, 1.0);
        let names = shape(&got);
        assert!(
            names.contains(&"event:lesson-done".to_string()),
            "{names:?}"
        );
        assert!(!names.contains(&"event:user-after-lesson".to_string()));
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(2)), t);
        let got = frames(&mut app, &mut t, 0.5);
        let after: Vec<&SimMsg> = got
            .iter()
            .filter(|m| matches!(m, SimMsg::Event(Event::UserAfterLesson { .. })))
            .collect();
        assert_eq!(after.len(), 1, "{got:?}");
        assert!(matches!(
            after[0],
            SimMsg::Event(Event::UserAfterLesson { lesson }) if lesson == "L"
        ));
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(3)), t);
        let got = frames(&mut app, &mut t, 0.5);
        assert!(
            !shape(&got).contains(&"event:user-after-lesson".to_string()),
            "only the first input: {got:?}"
        );
    }

    #[test]
    fn reset_rearms_first_key() {
        let (mut app, mut t) = attached_app();
        let press =
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Digit1"]}"#.to_string();
        send(&mut app, t, &press);
        let first = shape(&frames(&mut app, &mut t, 0.5));
        assert_eq!(first.iter().filter(|s| *s == "event:first-key").count(), 1);
        send(&mut app, t, &press);
        let again = shape(&frames(&mut app, &mut t, 0.5));
        assert!(!again.contains(&"event:first-key".to_string()), "{again:?}");
        let got = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"reset","id":9}"#,
        );
        assert!(got.is_empty(), "the ack comes from embed_poll");
        let got = frames(&mut app, &mut t, 3.0);
        assert!(
            shape(&got).contains(&"ack".to_string()),
            "reset is acked: {got:?}"
        );
        let entries = mem::scoped(|| app.device().view().history.len());
        assert_eq!(entries, 0, "an empty store");
        send(&mut app, t, &press);
        let after = shape(&frames(&mut app, &mut t, 0.5));
        assert_eq!(
            after.iter().filter(|s| *s == "event:first-key").count(),
            1,
            "{after:?}"
        );
    }

    #[test]
    fn take_ready_resets_the_screen_baseline() {
        let (mut app, mut t) = attached_app();
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(4)), t);
        // The screen changed since the baseline; `ready` carries it and moves the baseline.
        let ready = app.embed_take_ready();
        let SimMsg::Ready { line1, line2, .. } = &ready else {
            panic!("ready")
        };
        assert!(
            !(line1.is_empty() && line2.is_empty()),
            "the new screen is in ready"
        );
        let got = frames(&mut app, &mut t, 0.5);
        assert!(
            !shape(&got).contains(&"screen".to_string()),
            "no screen for a change `ready` already carried: {got:?}"
        );
        // Without the take_ready, the same kind of change is reported.
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(5)), t);
        let got = frames(&mut app, &mut t, 0.5);
        assert!(shape(&got).contains(&"screen".to_string()), "{got:?}");
    }

    #[test]
    fn hello_is_acked_by_the_next_poll_and_ready_is_immediate() {
        let (mut app, mut t) = attached_app();
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hello","id":1}"#,
        );
        assert!(matches!(now.as_slice(), [SimMsg::Ready { .. }]), "{now:?}");
        let got = frames(&mut app, &mut t, 0.2);
        assert_eq!(shape(&got), ["ack"], "{got:?}");
    }

    #[test]
    fn a_hold_of_c_turns_the_device_off_and_the_wheel_opens_the_menu() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":2,"long":true}"#,
        );
        let got = frames(&mut app, &mut t, 2.0);
        let names = shape(&got);
        assert!(names.contains(&"event:menu".to_string()), "{names:?}");
        assert!(names.contains(&"ack".to_string()), "{names:?}");
        // Then hold C for 2 s (the menu is open): off.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hold","id":3,"key":"C","ms":2100}"#,
        );
        let got = frames(&mut app, &mut t, 4.0);
        let names = shape(&got);
        assert!(names.contains(&"event:off".to_string()), "{names:?}");
        assert!(names.contains(&"ack".to_string()), "{names:?}");
    }

    fn pos(names: &[String], what: &str) -> usize {
        names
            .iter()
            .position(|n| n == what)
            .unwrap_or_else(|| panic!("{what} missing in {names:?}"))
    }

    /// Open the menu (long press) and settle, so a following click or turn acts on it.
    fn open_menu(app: &mut CalcSimApp, t: &mut f64) {
        send(
            app,
            *t,
            r#"{"plisp":"embed","v":1,"type":"wheel","long":true}"#,
        );
        frames(app, t, 2.0);
    }

    #[test]
    fn a_wheel_click_shows_its_screen_before_its_ack() {
        let (mut app, mut t) = attached_app();
        open_menu(&mut app, &mut t);
        // A turn works: the menu focus moves, so the screen changes before the ack.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":1,"turn":-1}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 1.0));
        assert!(pos(&names, "screen") < pos(&names, "ack"), "{names:?}");
        // A click launches the focused app: the screen changes, and only then the ack.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":2,"click":true}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 2.0));
        assert!(
            pos(&names, "screen") < pos(&names, "ack"),
            "the click's effect comes before its ack: {names:?}"
        );
    }

    #[test]
    fn a_wheel_click_in_the_calculator_shows_its_screen_before_its_ack() {
        // The Calculator uses double-click: the recognizer holds the `Click` for 300 ms after the
        // release. Two entries, then a click recalls the older one into the buffer.
        let (mut app, mut t) = attached_app();
        for form in ["Digit1", "Digit2"] {
            send(
                &mut app,
                t,
                &format!(
                    r#"{{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["{form}","Eq"]}}"#
                ),
            );
            frames(&mut app, &mut t, 1.0);
        }
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":8,"click":true}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 2.0));
        assert!(
            pos(&names, "screen") < pos(&names, "ack"),
            "the click's effect comes before its ack: {names:?}"
        );
    }

    #[test]
    fn a_hold_of_eq_sends_eval() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Digit7"]}"#,
        );
        frames(&mut app, &mut t, 0.5);
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hold","id":4,"key":"Eq","ms":100}"#,
        );
        let got = frames(&mut app, &mut t, 1.0);
        assert!(
            got.iter()
                .any(|m| matches!(m, SimMsg::Event(Event::Eval { ok: true }))),
            "{got:?}"
        );
    }

    #[test]
    fn a_wheel_long_press_shows_the_menu_before_its_ack() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":3,"long":true}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 2.0));
        assert!(pos(&names, "event:menu") < pos(&names, "ack"), "{names:?}");
        assert!(pos(&names, "screen") < pos(&names, "ack"), "{names:?}");
    }

    #[test]
    fn m_plus_sends_no_eval_but_equals_does() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Digit5","MPlus"]}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 0.5));
        assert!(!names.contains(&"event:eval".to_string()), "{names:?}");
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Digit7","Eq"]}"#,
        );
        let names = shape(&frames(&mut app, &mut t, 0.5));
        assert_eq!(
            names.iter().filter(|n| *n == "event:eval").count(),
            1,
            "{names:?}"
        );
    }

    #[test]
    fn a_lesson_replaces_a_running_lesson() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":1,"lesson":"A","gap_ms":500,"keys":["Digit1","Digit2"]}"#,
        );
        frames(&mut app, &mut t, 0.1);
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":2,"lesson":"B","gap_ms":0,"keys":["Digit3"]}"#,
        );
        let got = frames(&mut app, &mut t, 1.0);
        let vals: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
        let events: Vec<(String, String, Option<bool>)> = vals
            .iter()
            .filter(|v| v.get("type").and_then(Val::as_str) == Some("event"))
            .filter_map(|v| {
                let n = v.get("name")?.as_str()?.to_string();
                n.starts_with("lesson").then(|| {
                    (
                        n,
                        v.get("lesson").unwrap().as_str().unwrap().to_string(),
                        v.get("stopped").and_then(Val::as_bool),
                    )
                })
            })
            .collect();
        assert_eq!(
            events,
            [
                ("lesson-done".into(), "A".into(), Some(true)),
                ("lesson-start".into(), "B".into(), None),
                ("lesson-done".into(), "B".into(), Some(false)),
            ],
            "{got:?}"
        );
        let names = shape(&got);
        assert!(names.contains(&"error:stopped".to_string()), "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "ack").count(), 1);
    }

    #[test]
    fn hello_and_config_during_a_script_let_it_go_on() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":1,"lesson":"L","gap_ms":300,"keys":["Digit1","Digit2"]}"#,
        );
        let ready = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hello","id":2}"#,
        );
        assert!(matches!(ready.as_slice(), [SimMsg::Ready { .. }]));
        let none = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"config","id":3,"keypad":false,"panel":"nhd-c12864fa"}"#,
        );
        assert!(none.is_empty());
        assert_eq!(app.embed_keypad(), Some(false));
        let got = frames(&mut app, &mut t, 2.0);
        let vals: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
        let names = shape(&got);
        assert!(!names.contains(&"error:stopped".to_string()), "{names:?}");
        let done = vals
            .iter()
            .find(|v| v.get("name").and_then(Val::as_str) == Some("lesson-done"))
            .unwrap();
        assert_eq!(done.get("stopped").and_then(Val::as_bool), Some(false));
        let acks: Vec<f64> = vals
            .iter()
            .filter(|v| v.get("type").and_then(Val::as_str) == Some("ack"))
            .map(|v| v.get("id").and_then(Val::as_f64).unwrap())
            .collect();
        // hello and config are acked by the first poll; the lesson, when its last key is applied.
        assert_eq!(acks, [2.0, 3.0, 1.0], "{got:?}");
    }

    #[test]
    fn a_persons_c_hold_or_wheel_press_stops_a_script() {
        use eframe::egui::{Event as Ev, Key as K, Modifiers};
        let key = |key: K, pressed: bool| Ev::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for k in [K::Escape, K::Tab] {
            let (mut app, mut t) = attached_app();
            send(
                &mut app,
                t,
                r#"{"plisp":"embed","v":1,"type":"lesson","id":1,"lesson":"L","gap_ms":500,"keys":["Digit1","Digit2"]}"#,
            );
            app.handle_events(&[key(k, true)], t);
            let got = frames(&mut app, &mut t, 0.5);
            let vals: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
            let names = shape(&got);
            assert!(
                names.contains(&"error:stopped".to_string()),
                "{k:?}: {names:?}"
            );
            let done = vals
                .iter()
                .find(|v| v.get("name").and_then(Val::as_str) == Some("lesson-done"))
                .unwrap();
            assert_eq!(done.get("stopped").and_then(Val::as_bool), Some(true));
            let first = vals
                .iter()
                .find(|v| v.get("name").and_then(Val::as_str) == Some("first-key"))
                .unwrap();
            assert_eq!(first.get("source").and_then(Val::as_str), Some("user"));
            app.handle_events(&[key(k, false)], t);
        }
    }

    #[test]
    fn gap_ms_spaces_the_inputs_in_device_time() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","id":1,"gap_ms":500,"keys":["Digit1","Digit2","Digit3"]}"#,
        );
        // What the device has typed, read from its own buffer (the screen text may also change
        // with time, for example the input cue).
        let typed = |app: &CalcSimApp| mem::scoped(|| app.device().view().buffer.to_string());
        // Frames until `ms` of device time have passed since the message (a frame is 50 ms).
        let start = app.embed_now_ms();
        let until = |app: &mut CalcSimApp, t: &mut f64, ms: u64| {
            let mut got = Vec::new();
            while app.embed_now_ms() - start < ms {
                got.extend(frames(app, t, 0.05));
            }
            got
        };
        until(&mut app, &mut t, 1);
        assert_eq!(typed(&app), "1", "the first key at once");
        until(&mut app, &mut t, 350);
        assert_eq!(typed(&app), "1", "nothing before 500 ms");
        until(&mut app, &mut t, 520);
        assert_eq!(typed(&app), "12", "the second at 500 ms");
        until(&mut app, &mut t, 850);
        assert_eq!(typed(&app), "12");
        let last = until(&mut app, &mut t, 1020);
        assert_eq!(typed(&app), "123", "the third at 1000 ms");
        assert!(shape(&last).contains(&"ack".to_string()), "{last:?}");
    }

    #[test]
    fn an_eval_error_is_ok_false() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":0,"keys":["Open","Div","Spc","Digit1","Spc","Digit0","Close","Eq"]}"#,
        );
        let got = frames(&mut app, &mut t, 0.5);
        let evals: Vec<&SimMsg> = got
            .iter()
            .filter(|m| matches!(m, SimMsg::Event(Event::Eval { .. })))
            .collect();
        assert_eq!(evals.len(), 1, "{got:?}");
        assert!(matches!(evals[0], SimMsg::Event(Event::Eval { ok: false })));
    }

    // ---- EMB1-T2: the review fixes of EMB1-T1, and the person's inputs ------------------------

    const LESSON: &str = r#"{"plisp":"embed","v":1,"type":"lesson","id":5,"lesson":"L","gap_ms":500,"keys":["Digit1","Digit2"]}"#;

    /// `shape` of the poll output after `act` interrupted a running lesson (frames for 0.5 s).
    fn after_interrupt(act: impl FnOnce(&mut CalcSimApp, f64)) -> (Vec<String>, Vec<Val>) {
        let (mut app, mut t) = attached_app();
        assert!(send(&mut app, t, LESSON).is_empty());
        act(&mut app, t);
        let got = frames(&mut app, &mut t, 0.5);
        (shape(&got), got.iter().map(SimMsg::to_val).collect())
    }

    #[test]
    fn a_persons_scroll_drag_and_inject_stop_a_script() {
        use eframe::egui::MouseWheelUnit;
        type Act = Box<dyn FnOnce(&mut CalcSimApp, f64)>;
        let acts: [(&str, Act); 3] = [
            (
                "scroll",
                Box::new(|a, t| {
                    a.scroll_wheel(MouseWheelUnit::Line, 1.0, t);
                }),
            ),
            (
                "drag",
                Box::new(|a, t| {
                    a.drag_to(-40.0, t);
                    a.end_drag();
                }),
            ),
            (
                "inject",
                Box::new(|a, t| {
                    a.inject_str("a", t);
                }),
            ),
        ];
        for (what, act) in acts {
            let (names, vals) = after_interrupt(act);
            assert!(
                names.contains(&"error:stopped".to_string()),
                "{what}: {names:?}"
            );
            assert!(!names.contains(&"ack".to_string()), "{what}: {names:?}");
            let done = vals
                .iter()
                .find(|v| v.get("name").and_then(Val::as_str) == Some("lesson-done"))
                .unwrap_or_else(|| panic!("{what}: {names:?}"));
            assert_eq!(
                done.get("stopped").and_then(Val::as_bool),
                Some(true),
                "{what}"
            );
            let first = vals
                .iter()
                .find(|v| v.get("name").and_then(Val::as_str) == Some("first-key"))
                .unwrap_or_else(|| panic!("{what}: {names:?}"));
            assert_eq!(
                first.get("source").and_then(Val::as_str),
                Some("user"),
                "{what}"
            );
        }
    }

    #[test]
    fn user_after_lesson_counts_a_wheel_input() {
        use eframe::egui::MouseWheelUnit;
        type Act = Box<dyn Fn(&mut CalcSimApp, f64)>;
        let acts: [(&str, Act); 4] = [
            (
                "scroll",
                Box::new(|a, t| {
                    a.scroll_wheel(MouseWheelUnit::Line, 1.0, t);
                }),
            ),
            (
                "drag",
                Box::new(|a, t| {
                    a.drag_to(-40.0, t);
                    a.end_drag();
                }),
            ),
            (
                "detent",
                Box::new(|a, t| {
                    a.deliver(crate::app::PcInput::Encoder(EncoderEvent::Cw), t);
                }),
            ),
            (
                "wheel press",
                Box::new(|a, t| {
                    a.deliver(crate::app::PcInput::WheelDown, t);
                    a.deliver(crate::app::PcInput::WheelUp, t);
                }),
            ),
        ];
        for (what, act) in acts {
            let (mut app, mut t) = attached_app();
            send(
                &mut app,
                t,
                r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","gap_ms":0,"keys":["Digit1"]}"#,
            );
            let got = frames(&mut app, &mut t, 1.0);
            assert!(
                shape(&got).contains(&"event:lesson-done".to_string()),
                "{what}"
            );
            act(&mut app, t);
            let got = frames(&mut app, &mut t, 0.5);
            let n = shape(&got)
                .iter()
                .filter(|s| *s == "event:user-after-lesson")
                .count();
            assert_eq!(n, 1, "{what}: {got:?}");
        }
    }

    #[test]
    fn hold_is_busy_while_a_person_holds_a_key_or_the_wheel_switch() {
        use eframe::egui::{Event as Ev, Key as K, Modifiers};
        let key = |key: K, pressed: bool| Ev::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let hold = r#"{"plisp":"embed","v":1,"type":"hold","id":9,"key":"Digit1","ms":100}"#;
        let busy = |got: &[SimMsg]| shape(got) == ["error:busy"];
        // C held by Esc, the wheel switch held by Tab: both refuse, and a release lets it through.
        for k in [K::Escape, K::Tab] {
            let (mut app, t) = attached_app();
            app.handle_events(&[key(k, true)], t);
            assert!(busy(&send(&mut app, t, hold)), "{k:?}");
            app.handle_events(&[key(k, false)], t);
            assert!(send(&mut app, t, hold).is_empty(), "{k:?}: free again");
        }
        // Any key the matrix holds (a hold the app's flags do not show).
        let (mut app, t) = attached_app();
        mem::scoped(|| app.dev.key_down(Key::Digit(5)));
        assert!(busy(&send(&mut app, t, hold)));
        mem::scoped(|| app.dev.key_up());
        assert!(send(&mut app, t, hold).is_empty());
        // The refusal carries the id.
        let (mut app, t) = attached_app();
        app.handle_events(&[key(K::Tab, true)], t);
        let v = send(&mut app, t, hold)[0].to_val();
        assert_eq!(v.get("id").and_then(Val::as_f64), Some(9.0));
    }

    #[test]
    fn apply_and_take_ready_attach_if_the_host_was_not_attached() {
        // `embed_apply`: its replies are not dropped by an embed that was never attached.
        let mut app = CalcSimApp::new();
        let mut t = 0.0;
        while t < 3.0 {
            t += 0.05;
            app.sync_clock(t);
            let _ = app.embed_poll(t);
        }
        let out = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hello","id":1}"#,
        );
        assert_eq!(shape(&out), ["ready"]);
        let got = frames(&mut app, &mut t, 0.1);
        assert_eq!(shape(&got), ["ack"], "the ack of `hello` is sent: {got:?}");
        // `embed_take_ready`: the funnel starts (the next input is `first-key`).
        let mut app = CalcSimApp::new();
        let _ = app.embed_take_ready();
        app.deliver(crate::app::PcInput::Key(Key::Digit(1)), 0.0);
        let got = app.embed_poll(0.0);
        assert!(
            shape(&got).contains(&"event:first-key".to_string()),
            "{got:?}"
        );
    }

    #[test]
    fn the_debug_power_cycle_stops_a_running_script() {
        let (mut app, mut t) = attached_app();
        assert!(send(&mut app, t, LESSON).is_empty());
        app.power_cycle();
        let got = frames(&mut app, &mut t, 1.0);
        let names = shape(&got);
        assert!(names.contains(&"error:stopped".to_string()), "{names:?}");
        assert!(
            names.contains(&"event:lesson-done".to_string()),
            "{names:?}"
        );
        assert!(!names.contains(&"ack".to_string()), "{names:?}");
        let vals: Vec<Val> = got.iter().map(SimMsg::to_val).collect();
        let done = vals
            .iter()
            .find(|v| v.get("name").and_then(Val::as_str) == Some("lesson-done"))
            .unwrap();
        assert_eq!(done.get("stopped").and_then(Val::as_bool), Some(true));
        // The lesson's keys never reach the rebuilt editor.
        let typed = mem::scoped(|| app.device().view().buffer.to_string());
        assert_eq!(typed, "");
    }

    #[test]
    fn an_unknown_panel_is_refused() {
        let case = msg(
            r#"{"name":"panel","send":[{"plisp":"embed","v":1,"type":"config","id":2,"panel":"crt"}],
              "expect":[{"type":"error","id":2,"code":"unknown-panel"}],"never":["ack"]}"#,
        );
        check(&case, &run_case(&case)).unwrap();
    }

    // ---- `open` and `ready.apps` (EMB1-T4, WS-CL-2) --------------------------------------

    fn front(app: &CalcSimApp) -> (String, bool) {
        mem::scoped(|| {
            let sh = app.device().shell();
            (sh.current_id().as_str().to_string(), sh.menu_open())
        })
    }

    fn open(app: &mut CalcSimApp, t: &mut f64, id: u32, which: &str) -> Vec<String> {
        let now = send(
            app,
            *t,
            &format!(r#"{{"plisp":"embed","v":1,"type":"open","id":{id},"app":"{which}"}}"#),
        );
        assert!(now.is_empty(), "the ack comes from embed_poll: {now:?}");
        shape(&frames(app, t, 3.0))
    }

    /// Puts an app that is not a built-in one in the menu, for a test about that app.
    fn add_app(app: &mut CalcSimApp, make: fn() -> Box<dyn calc_core::app::App>) {
        mem::scoped(|| app.dev.register_app(make)).expect("a free, valid id");
    }

    #[test]
    fn ready_lists_the_apps_in_menu_order() {
        let (mut app, _t) = attached_app();
        let ready = app.embed_take_ready().to_val();
        let apps: Vec<&str> = ready
            .get("apps")
            .and_then(Val::as_list)
            .expect("apps: a list")
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        // Snake, the baked Clojure app (CADR-0066), sits after the Calculator (WS-CL-7 item 4).
        assert_eq!(
            apps,
            [
                "system/calculator",
                "plisp/snake",
                "plisp/slipstream",
                "plisp/flap",
                "plisp/plot",
                "plisp/steps",
                "plisp/beam",
                "system/preferences",
                "system/about"
            ]
        );
        assert_eq!(
            ready.get("minor").and_then(Val::as_f64),
            Some(EMBED_MINOR as f64)
        );
    }

    /// GRW1-T3: the embed opens Snake through the menu, as a person would, and Snake runs: a
    /// click starts it and frames move it. Its `screen` text is empty (the pixels are the truth).
    #[test]
    fn a_held_key_moves_the_paddle_until_it_is_let_go() {
        // CADR-0077: Paddle gets [:key k] on the press and [:key/up k] on the release, through
        // the key matrix (the embed's `hold` script drives the same pins a finger does).
        let (mut app, mut t) = attached_app();
        add_app(&mut app, crate::builtin_apps::make_paddle);
        let names = open(&mut app, &mut t, 40, "plisp/paddle");
        assert_eq!(
            front(&app),
            ("plisp/paddle".to_string(), false),
            "{names:?}"
        );
        let paddle_y = |app: &CalcSimApp| -> i32 {
            mem::scoped(|| match app.device().shell_view() {
                calc_core::view::ShellView::App {
                    view: calc_core::view::AppView::Draw(cmds),
                    ..
                } => cmds
                    .iter()
                    .find_map(|c| match c {
                        calc_core::view::DrawCmd::Fill {
                            x: 2, y, w: 2, h, ..
                        } if *h > 2 => Some(*y),
                        _ => None,
                    })
                    .expect("the player's paddle"),
                other => panic!("Paddle draws a list: {other:?}"),
            })
        };
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","id":41,"gap_ms":60,"keys":["C","Digit5"]}"#,
        );
        let _ = frames(&mut app, &mut t, 0.5);
        let start = paddle_y(&app);
        // Hold 8 (top half) for 400 ms: the paddle runs up well past one 6 px tap step.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hold","id":42,"key":"Digit8","ms":400}"#,
        );
        let _ = frames(&mut app, &mut t, 0.6);
        let held = paddle_y(&app);
        assert!(start - held > 6, "held: {start} -> {held}");
        // After the release it stays put.
        let _ = frames(&mut app, &mut t, 0.5);
        assert_eq!(paddle_y(&app), held, "let go: stopped");
    }

    /// the maintainer, 2026-11-22: Slipstream "drops inputs when you are adjusting with rapid taps",
    /// holding right and tapping left. On the PC keyboard a keypad key was a tap (down and up at
    /// once), so holding it steered for no frame at all. Now an app in front gets the key held
    /// until the keyboard lets go, and a key let go while an older one is still down gives the
    /// older one back to the matrix.
    #[test]
    fn the_keyboard_holds_keypad_keys_while_an_app_is_in_front() {
        let (mut app, mut t) = attached_app();
        let _ = open(&mut app, &mut t, 60, "plisp/slipstream");
        let key = |k: eframe::egui::Key, pressed: bool| eframe::egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed,
            repeat: false,
            modifiers: eframe::egui::Modifiers::NONE,
        };
        let held = |app: &CalcSimApp| mem::scoped(|| app.device().matrix().held());
        let pos = |k| calc_device::sim::position_of(k);
        t += 0.05;
        app.handle_events(
            &[
                key(eframe::egui::Key::Num4, true),
                eframe::egui::Event::Text("4".into()),
            ],
            t,
        );
        assert_eq!(held(&app), pos(Key::Digit(4)), "4 is held, not tapped");
        t += 0.05;
        app.handle_events(
            &[
                key(eframe::egui::Key::Minus, true),
                eframe::egui::Event::Text("-".into()),
            ],
            t,
        );
        assert_eq!(held(&app), pos(Key::Sub), "the newer key takes the matrix");
        t += 0.05;
        app.handle_events(&[key(eframe::egui::Key::Minus, false)], t);
        assert_eq!(
            held(&app),
            pos(Key::Digit(4)),
            "4 is still down: it is held again"
        );
        t += 0.05;
        app.handle_events(&[key(eframe::egui::Key::Num4, false)], t);
        assert_eq!(held(&app), None);
    }

    /// Deep dive opens in the sim as the site runs it (under the memory meter) and draws its
    /// ready screen, not APP ERROR. (A read error showed only on the site after PR #99.)
    #[test]
    fn open_deepdive_runs_without_an_app_error() {
        let (mut app, mut t) = attached_app();
        add_app(&mut app, crate::builtin_apps::make_deepdive);
        let names = open(&mut app, &mut t, 50, "plisp/deepdive");
        assert_eq!(
            front(&app),
            ("plisp/deepdive".to_string(), false),
            "{names:?}"
        );
        let texts = mem::scoped(|| match app.device().shell_view() {
            calc_core::view::ShellView::App {
                view: calc_core::view::AppView::Draw(cmds),
                ..
            } => cmds
                .iter()
                .filter_map(|c| match c {
                    calc_core::view::DrawCmd::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            other => panic!("Deep dive draws a list: {other:?}"),
        });
        assert!(!texts.iter().any(|t| t == "APP ERROR"), "{texts:?}");
    }

    #[test]
    fn open_snake_runs_the_clojure_app() {
        let (mut app, mut t) = attached_app();
        let names = open(&mut app, &mut t, 40, "plisp/snake");
        assert_eq!(front(&app), ("plisp/snake".to_string(), false), "{names:?}");
        let failed = mem::scoped(|| match app.device().shell_view() {
            calc_core::view::ShellView::App {
                view: calc_core::view::AppView::Draw(cmds),
                ..
            } => cmds.is_empty(),
            other => panic!("Snake draws a list: {other:?}"),
        });
        assert!(!failed, "Snake drew its ready screen");
        // A click starts the game; frames follow while it plays.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":41,"click":true}"#,
        );
        let _ = frames(&mut app, &mut t, 1.0);
        assert!(
            app.device().shell().app_next_wake_ms(0).is_some(),
            "a playing Snake wants frames"
        );
    }

    /// A JSON string literal.
    fn js(s: &str) -> String {
        let mut o = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                '\n' => o.push_str("\\n"),
                '\r' => o.push_str("\\r"),
                '\t' => o.push_str("\\t"),
                c => o.push(c),
            }
        }
        o.push('"');
        o
    }

    /// An `install` of today's Snake source, each file in parts of at most 4096 bytes (the
    /// host's chunking; rules.clj is longer than one string may be).
    fn install_snake(id: u32, app: &str, open: bool) -> String {
        let files: Vec<String> = crate::builtin_apps::SNAKE_FILES
            .iter()
            .map(|f| {
                let parts: Vec<String> = f
                    .as_bytes()
                    .chunks(4000)
                    .map(|c| js(std::str::from_utf8(c).expect("ASCII source")))
                    .collect();
                format!("[{}]", parts.join(","))
            })
            .collect();
        format!(
            r#"{{"plisp":"embed","v":1,"type":"install","id":{id},"app":"{app}","name":"My Snake","main":"plisp.snake.app/snake","open":{open},"files":[{}]}}"#,
            files.join(",")
        )
    }

    /// Minor 19: an installed app that fails when it runs (here in `:init`, after the install's check)
    /// says `app-error` once, with the lines its APP ERROR screen shows.
    #[test]
    fn a_failing_app_says_app_error_once() {
        let (mut app, mut t) = attached_app();
        let src = r#"(ns my.bad) (defn start [cx] (/ 1 0)) (def app {:init start :update (fn [m e cx] [m []]) :view (fn [m s] [])})"#;
        let msg = format!(
            r#"{{"plisp":"embed","v":1,"type":"install","id":70,"app":"user/bad","name":"Bad","main":"my.bad/app","open":true,"files":["{src}"]}}"#
        );
        send(&mut app, t, &msg);
        let got = frames(&mut app, &mut t, 4.0);
        let errs: Vec<Val> = got
            .iter()
            .map(SimMsg::to_val)
            .filter(|v| v.get("name").and_then(Val::as_str) == Some("app-error"))
            .collect();
        assert_eq!(errs.len(), 1, "{:?}", shape(&got));
        let what = errs[0].get("what").and_then(Val::as_str).unwrap_or("");
        assert!(!what.is_empty(), "{:?}", errs[0]);
        assert!(errs[0].get("at").is_some());
        assert_eq!(errs[0].get("app").and_then(Val::as_str), Some("user/bad"));
        // Run again: the same failure is news again.
        send(&mut app, t, &msg.replace(r#""id":70"#, r#""id":71"#));
        let again = frames(&mut app, &mut t, 4.0);
        assert_eq!(again.iter().filter(|m| matches!(m, SimMsg::Event(Event::AppError { .. }))).count(), 1, "{:?}", shape(&again));
        assert!(frames(&mut app, &mut t, 1.0).iter().all(|m| !matches!(m, SimMsg::Event(Event::AppError { .. }))), "once a run");
    }

    /// A 20 fps app runs at full speed whatever the browser's frame rate (the maintainer, 2026-12-02: Slipstream ran at
    /// about 70% on an old iPad Air). The app counts its `[:frame]`s and fails on the 100th, which at 20 a second
    /// is 5 s of device time. The browser's frames come every 1/15 s here, as when a 60 Hz screen draws every
    /// fourth refresh; with one device tick a frame the app got one `[:frame]` a frame, and its 100th came at 6.7 s.
    #[test]
    fn a_20_fps_app_keeps_its_speed_at_15_browser_frames_a_second() {
        let src = r#"(ns my.ct) (defn init [cx] [0 []]) (defn upd [m e cx] (if (= (first e) :frame) (if (>= m 99) [(nth [] 5) []] [(inc m) []]) [m []])) (defn view [m s] []) (defn subs [m] {:frames 20}) (defapp app {:id :user/ct :name \"C\" :input #{:raw}} :init init :update upd :view view :subs subs)"#;
        let (mut app, mut t) = attached_app();
        send(&mut app, t, &format!(r#"{{"plisp":"embed","v":1,"type":"install","id":90,"app":"user/ct","name":"C","main":"my.ct/app","open":true,"instant":true,"files":["{src}"]}}"#));
        let start = t;
        let mut failed_at = None;
        while t < start + 10.0 && failed_at.is_none() {
            t += 1.0 / 15.0;
            app.sync_clock(t);
            let got = app.embed_poll(t);
            if got.iter().map(SimMsg::to_val).any(|v| v.get("name").and_then(Val::as_str) == Some("app-error")) {
                failed_at = Some(t - start);
            }
        }
        let secs = failed_at.expect("the app reached its 100th frame");
        assert!((4.9..=5.3).contains(&secs), "100 frames at 20 a second take 5 s of device time, took {secs:.2} s");
    }

    /// Minor 20 end to end: a person's app with `:link` runs in two embeds; the host page relays each `link-out`
    /// as the other's `link-in`; the shell gives each app the link, and each app's `[:link/send v]` reaches the host.
    #[test]
    fn an_installed_link_app_in_two_embeds_says_hello_across() {
        let src = r#"(ns my.ln) (defn init [cx] [{} []]) (defn upd [m e cx] [m (if (= (first e) :link/up) [[:link/send {:hi (second e)}]] [])]) (defn view [m s] []) (defapp app {:id :user/ln :name \"L\" :uses #{:link} :input #{:raw}} :init init :update upd :view view)"#;
        let install = format!(
            r#"{{"plisp":"embed","v":1,"type":"install","id":80,"app":"user/ln","name":"L","main":"my.ln/app","open":true,"files":["{src}"]}}"#
        );
        let (mut a, mut ta) = attached_app();
        let (mut b, mut tb) = attached_app();
        for (app, t, role) in [(&mut a, ta, "a"), (&mut b, tb, "b")] {
            send(app, t, &format!(r#"{{"plisp":"embed","v":1,"type":"link","id":1,"on":true,"role":"{role}"}}"#));
            send(app, t, &install);
        }
        let (mut from_a, mut from_b) = (Vec::new(), Vec::new());
        for _ in 0..40 {
            let outs = link_outs(&frames(&mut a, &mut ta, 0.1));
            for f in &outs {
                send(&mut b, tb, &format!(r#"{{"plisp":"embed","v":1,"type":"link-in","id":2,{f}}}"#));
            }
            from_a.extend(outs);
            let outs = link_outs(&frames(&mut b, &mut tb, 0.1));
            for f in &outs {
                send(&mut a, ta, &format!(r#"{{"plisp":"embed","v":1,"type":"link-in","id":2,{f}}}"#));
            }
            from_b.extend(outs);
        }
        assert!(from_a.contains(&r#""open":"user/ln""#.to_string()), "{from_a:?}");
        assert!(from_a.contains(&r#""data":"{:hi :a}""#.to_string()), "{from_a:?}");
        assert!(from_b.contains(&r#""data":"{:hi :b}""#.to_string()), "{from_b:?}");
        assert!(a.embed.link.as_ref().unwrap().is_up() && b.embed.link.as_ref().unwrap().is_up());
    }

    /// Minor 7 (CADR-0089): a solo install leaves only that app in the menu (with the device's
    /// own Calculator, Preferences and About), opens it, and `reset` brings the baked apps back.
    #[test]
    fn a_solo_install_is_the_only_app_and_opens_at_once() {
        let (mut app, mut t) = attached_app();
        // Another installed app first: solo takes it out of the menu too.
        send(&mut app, t, &install_snake(60, "user/other", false));
        frames(&mut app, &mut t, 0.2);
        let msg = install_snake(61, "user/mine", false)
            .replace(r#""open":false"#, r#""open":false,"solo":true"#);
        assert!(send(&mut app, t, &msg).is_empty());
        let got = shape(&frames(&mut app, &mut t, 3.0));
        assert!(got.contains(&"ack".to_string()), "{got:?}");
        let ids = |app: &CalcSimApp| -> Vec<String> {
            mem::scoped(|| {
                app.device()
                    .shell()
                    .app_ids()
                    .iter()
                    .map(|a| a.as_str().to_string())
                    .collect()
            })
        };
        assert_eq!(
            ids(&app),
            [
                "system/calculator",
                "user/mine",
                "system/preferences",
                "system/about"
            ]
        );
        assert_eq!(
            front(&app),
            ("user/mine".to_string(), false),
            "it opened, as with open: true"
        );
        // reset: a fresh page, the baked apps back and the installed ones gone.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"reset","id":62}"#,
        );
        frames(&mut app, &mut t, 0.5);
        let after = ids(&app);
        assert!(
            after.contains(&"plisp/snake".to_string()) && !after.contains(&"user/mine".to_string()),
            "{after:?}"
        );
        assert_eq!(
            after.len(),
            crate::builtin_apps::BUILTINS.len() + 3,
            "the baked apps and the three system apps"
        );
    }

    /// Minor 6: `install` puts source in the menu under the host's id; `open: true` brings it
    /// to the front; a second install of the same id replaces it; a broken one is refused with
    /// the reason and changes nothing; `reset` removes installed apps.
    #[test]
    fn install_runs_user_source_and_replaces_it() {
        let (mut app, mut t) = attached_app();
        let now = send(&mut app, t, &install_snake(50, "user/snake", false));
        assert!(now.is_empty(), "{now:?}");
        let got = frames(&mut app, &mut t, 0.2);
        assert!(
            shape(&got).contains(&"ack".to_string()),
            "{:?}",
            shape(&got)
        );
        let ids = |app: &CalcSimApp| -> Vec<String> {
            mem::scoped(|| {
                app.device()
                    .shell()
                    .app_ids()
                    .iter()
                    .map(|a| a.as_str().to_string())
                    .collect()
            })
        };
        assert_eq!(
            ids(&app),
            [
                "system/calculator",
                "plisp/snake",
                "plisp/slipstream",
                "plisp/flap",
                "plisp/plot",
                "plisp/steps",
                "plisp/beam",
                "user/snake",
                "system/preferences",
                "system/about"
            ]
        );
        // `open: true` is a script: the ack follows once the app is in front.
        let now = send(&mut app, t, &install_snake(51, "user/snake", true));
        assert!(now.is_empty(), "{now:?}");
        let got = shape(&frames(&mut app, &mut t, 3.0));
        assert!(got.contains(&"ack".to_string()), "{got:?}");
        assert_eq!(front(&app), ("user/snake".to_string(), false));
        let name = mem::scoped(|| app.device().shell().app_ids().len());
        assert_eq!(name, 10, "replaced, not added");
        // While a script runs, install is busy.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","id":52,"long":true}"#,
        );
        let busy = send(&mut app, t, &install_snake(53, "user/x", false));
        assert_eq!(shape(&busy), ["error:busy"]);
        let _ = frames(&mut app, &mut t, 2.0);
        // Broken source: install-failed with the place, and nothing changes.
        let bad = format!(
            r#"{{"plisp":"embed","v":1,"type":"install","id":54,"app":"user/snake","name":"Bad","main":"my.bad/app","files":[{}]}}"#,
            js("(ns my.bad) (def speed (nope 1))")
        );
        let got = send(&mut app, t, &bad);
        assert_eq!(shape(&got), ["error:install-failed"]);
        let err = got[0].to_val();
        let text = err
            .get("message")
            .and_then(Val::as_str)
            .unwrap()
            .to_string();
        assert!(text.starts_with("my.bad (def speed): "), "{text}");
        assert_eq!(ids(&app).len(), 10);
        // Reserved namespaces and bad shapes are bad-message.
        for body in [
            install_snake(55, "plisp/snake", false),
            install_snake(56, "system/x", false),
            install_snake(57, "nonamespace", false),
            r#"{"plisp":"embed","v":1,"type":"install","id":58,"app":"user/a","name":"A","main":"a/b","files":[]}"#.to_string(),
            r#"{"plisp":"embed","v":1,"type":"install","id":59,"app":"user/a","name":"A","main":"nomain","files":["(ns a)"]}"#.to_string(),
            r#"{"plisp":"embed","v":1,"type":"install","id":60,"app":"user/a","name":"A","main":"a/b","files":[[1]]}"#.to_string(),
            r#"{"plisp":"embed","v":1,"type":"install","id":62,"app":"user/a","name":"A\nB","main":"a/b","files":["(ns a)"]}"#.to_string(),
        ] {
            let r = parse(&msg(&body));
            assert!(
                matches!(&r, Err(Refusal { code: ErrorCode::BadMessage, .. })),
                "{body:.80}: {r:?}"
            );
        }
        // `reset` removes installed apps.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"reset","id":61}"#,
        );
        let _ = frames(&mut app, &mut t, 0.2);
        assert!(
            !ids(&app).contains(&"user/snake".to_string()),
            "{:?}",
            ids(&app)
        );
    }

    #[test]
    fn install_keeps_at_most_four_and_drops_the_oldest() {
        let (mut app, mut t) = attached_app();
        for (i, a) in ["user/a", "user/b", "user/c", "user/d", "user/e"]
            .iter()
            .enumerate()
        {
            send(&mut app, t, &install_snake(70 + i as u32, a, false));
            let _ = frames(&mut app, &mut t, 0.1);
        }
        let ids: Vec<String> = mem::scoped(|| {
            app.device()
                .shell()
                .app_ids()
                .iter()
                .map(|a| a.as_str().to_string())
                .collect()
        });
        assert!(!ids.contains(&"user/a".to_string()), "{ids:?}");
        for a in ["user/b", "user/c", "user/d", "user/e"] {
            assert!(ids.contains(&a.to_string()), "{ids:?}");
        }
    }

    /// GRW1 embed look: `ready.face` (minor 5) is the face's size in points, so a host can give the
    /// frame the face's aspect; with the keys hidden the face is the screen only (shorter).
    #[test]
    fn ready_reports_the_face_size() {
        let (mut app, _t) = attached_app();
        assert!(EMBED_MINOR >= 5);
        let face = |app: &mut CalcSimApp| -> (f64, f64) {
            let r = app.embed_take_ready().to_val();
            let l = r
                .get("face")
                .and_then(Val::as_list)
                .expect("face: a list")
                .to_vec();
            (l[0].as_f64().unwrap(), l[1].as_f64().unwrap())
        };
        let (w, h) = face(&mut app);
        let want = crate::app::face_size(true);
        assert_eq!(
            (w, h),
            (f64::from(want.x.round()), f64::from(want.y.round()))
        );
        assert!(w > 100.0 && h > 100.0, "{w}x{h}");
    }

    /// CADR-0103 decision 6 (minor 10): `config {textSize}` is live, kept over a power cycle, not
    /// stored, ended by `reset`; another value is `bad-message` and changes nothing.
    #[test]
    fn text_size_is_the_hosts_until_reset() {
        let mut app = CalcSimApp::new_embed(true);
        let size_of = |app: &mut CalcSimApp| {
            let r = app.embed_take_ready().to_val();
            let names: Vec<String> = r
                .get("textSizes")
                .and_then(Val::as_list)
                .expect("textSizes")
                .iter()
                .map(|v| v.as_str().expect("a string").to_string())
                .collect();
            assert_eq!(names, ["default", "large", "small", "mixed"]);
            r.get("textSize").and_then(Val::as_str).expect("textSize").to_string()
        };
        assert_eq!(size_of(&mut app), "default");
        app.inject_str("(+ 1 2)", 1.0);
        app.redraw();
        let plain = app.framebuffer().clone();
        let line = app.device().view().buffer.to_string();
        for name in ["large", "small", "mixed", "default", "small"] {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config","textSize":"{name}"}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            assert!(app.embed_apply(env, 1.0).is_empty());
            assert_eq!(size_of(&mut app), name);
            assert_eq!(*app.framebuffer() == plain, name == "default", "{name}: drawn at once");
            assert_eq!(app.device().view().buffer, line, "the line stays");
        }
        assert!(!app.device().prefs().contains_key(calc_core::view::PREF_TEXT_SIZE), "not stored");
        for bad in [r#""huge""#, "3", "null"] {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config","textSize":{bad}}}"#);
            assert_eq!(parse(&msg(&m)).unwrap_err().code, ErrorCode::BadMessage);
        }
        assert_eq!(size_of(&mut app), "small");
        app.power_cycle();
        assert_eq!(size_of(&mut app), "small", "set again after a power cycle");
        // The device shows another size than the host set (the person kept one): the saved one counts.
        app.dev.set_text_size(TextSize::Large);
        app.power_cycle();
        assert_eq!(size_of(&mut app), "default");
        app.set_embed_text_size(TextSize::Mixed);
        let env = parse(&msg(r#"{"plisp":"embed","v":1,"type":"reset"}"#)).expect("parses").expect("an embed message");
        app.embed_apply(env, 2.0);
        assert_eq!(size_of(&mut app), "default", "reset returns to the preference");
    }

    /// CADR-0105 (minor 11): `autoplay` starts the front app's demo without its instructions; a
    /// person's input, `stop`, `reset` and a script end it; its presses are nobody's first key.
    #[test]
    fn autoplay_plays_the_app_in_front_until_anything_else_happens() {
        let mut app = CalcSimApp::new_embed(true);
        app.embed_attach();
        let send = |app: &mut CalcSimApp, body: &str| {
            let m = format!(r#"{{"plisp":"embed","v":1,"id":1,{body}}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            app.embed_apply(env, 0.0)
        };
        let on = r#""type":"autoplay","on":true"#;
        // Device time goes on; every message of the frames.
        let run = |app: &mut CalcSimApp, ms: u64| {
            let mut out = Vec::new();
            for _ in 0..ms / 20 {
                mem::scoped(|| app.dev.advance_ms(20));
                out.extend(app.embed_poll(0.0));
            }
            shape(&out).iter().map(|s| s.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(shape(&send(&mut app, on)), ["error:unsupported"], "the Calculator");
        for bad in [r#""type":"autoplay""#, r#""type":"autoplay","on":1"#] {
            let m = format!(r#"{{"plisp":"embed","v":1,{bad}}}"#);
            assert_eq!(parse(&msg(&m)).unwrap_err().code, ErrorCode::BadMessage);
        }
        let open = r#""type":"open","app":"plisp/flap""#;
        let got = send(&mut app, open);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(shape(&send(&mut app, on)), ["error:busy"], "while it opens");
        run(&mut app, 4000);
        let start = |app: &mut CalcSimApp| {
            assert!(send(app, on).is_empty());
            let got = run(app, 1000);
            assert!(got.contains(&"event:autoplay-start".to_string()), "{got:?}");
            assert!(got.contains(&"ack".to_string()), "{got:?}");
            assert!(mem::scoped(|| app.dev.demo_on()));
        };
        app.embed.armed = true;
        start(&mut app);
        assert!(send(&mut app, on).is_empty(), "on again changes nothing");
        // It plays for five minutes: no auto-off, no event of a person's.
        let got = run(&mut app, 300_000);
        assert!(got.iter().all(|m| m == "ack" || m == "screen"), "{got:?}");
        assert!(app.embed.armed, "its keys are not first-key");
        let done = |app: &mut CalcSimApp, stopped: bool| {
            let out = app.embed_poll(0.0);
            assert!(
                out.contains(&SimMsg::Event(Event::AutoplayDone { stopped })),
                "{out:?}"
            );
            assert!(!mem::scoped(|| app.dev.demo_on()));
        };
        // A person's click ends it and only that: Flap, which a click pauses, plays on.
        app.embed_user_input();
        let out = app.embed_poll(0.0);
        assert!(out.contains(&SimMsg::Event(Event::AutoplayDone { stopped: true })), "{out:?}");
        mem::scoped(|| app.dev.wheel_down());
        run(&mut app, 60);
        mem::scoped(|| app.dev.wheel_up());
        run(&mut app, 600);
        assert!(!mem::scoped(|| app.dev.demo_on()));
        assert!(app.embed.demo_ending.is_some(), "the click ended it, not the clock");
        run(&mut app, 200);
        assert!(app.embed.demo_ending.is_none());
        // An input that never reaches the app ends it too.
        start(&mut app);
        app.embed_user_input();
        assert!(mem::scoped(|| app.dev.demo_on()));
        run(&mut app, 800);
        assert!(!mem::scoped(|| app.dev.demo_on()));
        for end in [r#""type":"stop""#, r#""type":"press","keys":["Digit1"]"#] {
            start(&mut app);
            send(&mut app, end);
            done(&mut app, true);
            run(&mut app, 500);
        }
        start(&mut app);
        send(&mut app, r#""type":"autoplay","on":false"#);
        done(&mut app, false);
        start(&mut app);
        send(&mut app, r#""type":"reset""#);
        done(&mut app, true);
    }

    /// `instant` (minor 13): the app is in front before the next picture, with no menu, no transition
    /// and no Calculator between; `autoplay` starts its demo before its instructions show.
    #[test]
    fn open_instant_switches_at_once() {
        let mut app = CalcSimApp::new_embed(true);
        app.embed_attach();
        let send = |app: &mut CalcSimApp, body: &str| {
            let m = format!(r#"{{"plisp":"embed","v":1,"id":1,"type":"open",{body}}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            app.embed_apply(env, 0.0)
        };
        let front = |app: &CalcSimApp, id: &str| {
            mem::scoped(|| {
                let sh = app.dev.shell();
                assert_eq!(sh.current_id().as_str(), id);
                assert!(!sh.menu_open());
                assert!(matches!(sh.view(), calc_core::view::ShellView::App { .. }));
            });
        };
        assert!(send(&mut app, r#""app":"plisp/flap","instant":true"#).is_empty());
        front(&app, "plisp/flap");
        assert_eq!(shape(&app.embed_poll(0.0)).last().map(|s| s.to_string()), Some("ack".into()));
        assert!(!mem::scoped(|| app.dev.demo_on()));
        send(&mut app, r#""app":"plisp/snake","instant":true"#);
        front(&app, "plisp/snake");
        app.embed_poll(0.0);
        send(&mut app, r#""app":"plisp/flap","instant":true,"autoplay":true"#);
        front(&app, "plisp/flap");
        assert!(mem::scoped(|| app.dev.demo_on()), "no picture of the instructions");
        let out = shape(&app.embed_poll(0.0)).iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(out.contains(&"event:autoplay-start".into()) && out.contains(&"ack".into()), "{out:?}");
        // The checks are `open`'s.
        assert_eq!(shape(&send(&mut app, r#""app":"plisp/none","instant":true"#)), ["error:unknown-app"]);
        assert!(mem::scoped(|| app.dev.demo_on()), "a refused open changes nothing");
        // An app with no player opens without a demo; the old one ended.
        send(&mut app, r#""app":"system/calculator","instant":true,"autoplay":true"#);
        front(&app, "system/calculator");
        let out = app.embed_poll(0.0);
        assert!(out.contains(&SimMsg::Event(Event::AutoplayDone { stopped: true })), "{out:?}");
        assert!(!app.embed.demo);
        // An install over the app in front, solo, instant, with its demo.
        let src = std::fs::read_to_string("../web/public/apps/paddle.clj").expect("paddle");
        for _ in 0..2 {
            assert!(app.embed.script.is_none(), "no script runs");
            let env = Envelope {
                id: Some(9.0),
                msg: HostMsg::Install {
                    app: "user/paddle".into(),
                    name: "Paddle".into(),
                    files: vec![src.clone()],
                    paths: Vec::new(),
                    data: Vec::new(),
                    main: "plisp.paddle/paddle".into(),
                    open: false,
                    solo: true,
                    instant: true,
                    autoplay: true,
                    side: Side::Right,
                },
            };
            let got = app.embed_apply(env, 0.0);
            assert!(got.is_empty(), "{got:?}");
            front(&app, "user/paddle");
            assert!(mem::scoped(|| app.dev.demo_on()));
            app.embed_poll(0.0);
        }
        // An off device: the normal open, which wakes it.
        mem::scoped(|| {
            app.dev.set_auto_off_ms(100);
            app.dev.advance_ms(1000);
        });
        assert!(mem::scoped(|| app.dev.view().off));
        send(&mut app, r#""app":"system/about","instant":true"#);
        assert!(app.embed.script.as_ref().is_some_and(|s| !s.steps.is_empty()));
    }

    /// Minor 14: the pixels, only when asked for and only when they change.
    #[test]
    fn frames_are_sent_on_a_change_to_a_host_that_asks() {
        let mut app = CalcSimApp::new_embed(true);
        app.embed_attach();
        let config = |app: &mut CalcSimApp, on: bool| {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config","frames":{on}}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            assert!(app.embed_apply(env, 0.0).is_empty());
        };
        let frames = |app: &mut CalcSimApp| -> Vec<(u32, u32, String)> {
            app.redraw();
            app.embed_poll(0.0)
                .into_iter()
                .filter_map(|m| match m {
                    SimMsg::Frame { w, h, bits } => Some((w, h, bits)),
                    _ => None,
                })
                .collect()
        };
        app.inject_str("12", 0.0);
        assert!(frames(&mut app).is_empty(), "nobody asked");
        config(&mut app, true);
        let first = frames(&mut app);
        assert_eq!((first.len(), first[0].0, first[0].1), (1, 200, 120));
        assert_eq!(first[0].2.len(), 4000, "3000 bytes in base64");
        assert!(frames(&mut app).is_empty(), "no change");
        app.inject_str("3", 0.0);
        let next = frames(&mut app);
        assert_eq!(next.len(), 1);
        assert_ne!(next[0].2, first[0].2);
        config(&mut app, false);
        app.inject_str("4", 0.0);
        assert!(frames(&mut app).is_empty());
        // The bits: one dark pixel at (9, 1) of a 16 x 2 picture is byte 3, bit 6.
        let mut fb = crate::fb::FrameBuffer::new(16, 2);
        assert_eq!(frame_bits(&fb), "AAAAAA==");
        use embedded_graphics::prelude::*;
        Pixel(Point::new(9, 1), embedded_graphics::pixelcolor::BinaryColor::On)
            .draw(&mut fb)
            .unwrap();
        assert_eq!(frame_bits(&fb), "AAAAQA==");
    }

    /// Minor 14: a person's key, wheel press and turn on the host's page are a person's: they stop a
    /// script, count as the user's, and last until they come up.
    #[test]
    fn live_input_is_a_persons() {
        let mut app = CalcSimApp::new_embed(true);
        app.embed_attach();
        let send = |app: &mut CalcSimApp, body: &str| {
            let m = format!(r#"{{"plisp":"embed","v":1,"id":1,{body}}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            shape(&app.embed_apply(env, 0.0))
        };
        let run = |app: &mut CalcSimApp, ms: u64| {
            let mut out = Vec::new();
            for _ in 0..ms / 20 {
                mem::scoped(|| app.dev.advance_ms(20));
                out.extend(app.embed_poll(0.0));
            }
            out
        };
        let ok: Vec<String> = Vec::new();
        assert_eq!(send(&mut app, r#""type":"key","key":"Digit7","down":true"#), ok);
        let out = run(&mut app, 100);
        assert!(out.contains(&SimMsg::Event(Event::FirstKey { source: Source::User })), "{out:?}");
        assert!(mem::scoped(|| app.dev.matrix().held().is_some()), "held");
        // Another key takes over; the older one's late `up` changes nothing.
        send(&mut app, r#""type":"key","key":"Digit8","down":true"#);
        send(&mut app, r#""type":"key","key":"Digit7","down":false"#);
        assert!(mem::scoped(|| app.dev.matrix().held().is_some()));
        assert_eq!(send(&mut app, r#""type":"hold","key":"Digit1","ms":10"#), ["error:busy"]);
        send(&mut app, r#""type":"key","key":"Digit8","down":false"#);
        assert!(mem::scoped(|| app.dev.matrix().held().is_none()));
        assert_eq!(app.device().view().buffer, "78");
        // It stops a script, as a person's key does.
        send(&mut app, r#""type":"press","keys":["Digit1","Digit2"],"gap_ms":500"#);
        run(&mut app, 100);
        send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        assert!(app.embed.script.is_none());
        // `stop` lets go, and so does time.
        send(&mut app, r#""type":"stop""#);
        assert!(mem::scoped(|| app.dev.matrix().held().is_none()));
        send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        run(&mut app, MAX_HOLD_MS as u64 + 100);
        assert!(app.embed.live_key.is_none() && mem::scoped(|| app.dev.matrix().held().is_none()));
        // A browser's key repeat changes nothing; a refusal neither.
        send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        let end = app.embed.live_key;
        run(&mut app, 100);
        send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        assert_eq!(app.embed.live_key, end);
        // A key in the frame takes over, and the host's late `up` does not let go of it.
        app.embed_user_input();
        mem::scoped(|| app.dev.key_down(Key::Digit(4)));
        send(&mut app, r#""type":"key","key":"Digit9","down":false"#);
        assert!(mem::scoped(|| app.dev.matrix().held().is_some()));
        let busy = send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        assert_eq!(busy, ["error:busy"]);
        mem::scoped(|| app.dev.key_up());
        // A held key goes on through a turn and a press of the wheel; `reset` lets go of all.
        send(&mut app, r#""type":"key","key":"Digit9","down":true"#);
        send(&mut app, r#""type":"wheel","turn":1,"live":true"#);
        send(&mut app, r#""type":"wheel","press":true"#);
        assert!(app.embed.live_key.is_some() && app.wheel_held());
        send(&mut app, r#""type":"reset""#);
        assert!(app.embed.live_key.is_none() && !app.wheel_held());
        run(&mut app, 4000);
        // The wheel: a long press opens the menu, a turn moves in it, a short press launches.
        send(&mut app, r#""type":"wheel","press":true"#);
        run(&mut app, 800);
        send(&mut app, r#""type":"wheel","press":false"#);
        run(&mut app, 200);
        assert!(mem::scoped(|| app.dev.shell().menu_open()));
        send(&mut app, r#""type":"wheel","turn":-1,"live":true"#);
        mem::scoped(|| app.dev.end_frame());
        run(&mut app, 200);
        send(&mut app, r#""type":"wheel","press":true"#);
        run(&mut app, 60);
        send(&mut app, r#""type":"wheel","press":false"#);
        run(&mut app, 600);
        assert!(!mem::scoped(|| app.dev.shell().menu_open()));
        assert_ne!(
            mem::scoped(|| app.dev.shell().current_id()),
            calc_core::app::AppId::CALCULATOR
        );
        for bad in [
            r#""type":"key","key":"Digit7""#,
            r#""type":"key","down":true"#,
            r#""type":"wheel","press":true,"turn":1"#,
            r#""type":"wheel","press":1"#,
            r#""type":"wheel","turn":1,"click":true,"live":true"#,
        ] {
            let m = format!(r#"{{"plisp":"embed","v":1,{bad}}}"#);
            assert_eq!(parse(&msg(&m)).unwrap_err().code, ErrorCode::BadMessage, "{bad}");
        }
    }

    #[test]
    fn a_short_panel_offers_one_text_size() {
        let mut app = CalcSimApp::new_embed(true);
        app.set_embed_text_size(TextSize::Small);
        app.set_panel(crate::panel::PanelProfile {
            res: (128, 32),
            ..*app.panel()
        });
        let ready = |app: &mut CalcSimApp| {
            let r = app.embed_take_ready().to_val();
            let n = r.get("textSizes").and_then(Val::as_list).map_or(0, <[Val]>::len);
            (n, r.get("textSize").and_then(Val::as_str).map(str::to_string))
        };
        assert_eq!(ready(&mut app), (1, Some("default".into())));
        let mut config = |more: &str| {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config",{more}}}"#);
            let env = parse(&msg(&m)).expect("parses").expect("an embed message");
            let out = app.embed_apply(env, 1.0);
            (shape(&out).first().map(|s| s.to_string()), app.panel().res.1)
        };
        let refused = Some("error:bad-message".to_string());
        assert_eq!(config(r#""textSize":"small""#), (refused, 32));
        assert_eq!(config(r#""textSize":"default""#), (None, 32));
        // The panel of the same message counts; a refused message changes neither.
        let unknown = Some("error:unknown-panel".to_string());
        assert_eq!(config(r#""textSize":"mixed","panel":"crt""#), (unknown, 32));
        let ok = r#""textSize":"mixed","panel":"nhd-c12864fa""#;
        assert_eq!(config(ok), (None, 64));
        assert_eq!(ready(&mut app), (4, Some("mixed".into())));
    }

    /// CADR-0106 decision 16 (minor 15): `wheel`, `open` and a lesson's `wheel` step name a wheel; the
    /// right one when they do not.
    #[test]
    fn messages_name_a_wheel() {
        use calc_core::view::ShellView;
        let side = |app: &CalcSimApp| {
            mem::scoped(|| match app.device().shell().view() {
                ShellView::Menu(m) => Some(m.side),
                _ => None,
            })
        };
        for (field, want) in [
            ("", Side::Right),
            (r#","side":"right""#, Side::Right),
            (r#","side":"left""#, Side::Left),
        ] {
            let (mut app, mut t) = attached_app();
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"wheel","id":1,"long":true{field}}}"#);
            app.embed_apply(parse(&msg(&m)).unwrap().unwrap(), t);
            frames(&mut app, &mut t, 1.5);
            assert_eq!(side(&app), Some(want), "{field}");
            assert!(!app.wheel_held());
        }
        // The live wheel (a person on the host's page): each side has its own switch.
        let (mut app, mut t) = attached_app();
        let live = |app: &mut CalcSimApp, t: f64, down: bool, side: &str| {
            let m = format!(
                r#"{{"plisp":"embed","v":1,"type":"wheel","press":{down},"side":"{side}"}}"#
            );
            app.embed_apply(parse(&msg(&m)).unwrap().unwrap(), t);
        };
        live(&mut app, t, true, "left");
        live(&mut app, t, false, "right"); // nothing of the right wheel is down
        frames(&mut app, &mut t, 1.0);
        assert_eq!(side(&app), Some(Side::Left));
        assert!(app.wheel_held_on(Side::Left) && !app.wheel_held_on(Side::Right));
        live(&mut app, t, false, "left");
        assert!(!app.wheel_held());
        let m = r#"{"plisp":"embed","v":1,"type":"wheel","turn":-1,"live":true,"side":"left"}"#;
        match parse(&msg(m)).unwrap().unwrap().msg {
            HostMsg::WheelTurn { turn, side } => assert_eq!((turn, side), (-1, Side::Left)),
            other => panic!("{other:?}"),
        }
        let (mut app, mut t) = attached_app();
        let m = r#"{"plisp":"embed","v":1,"type":"open","id":1,"app":"system/about","side":"left"}"#;
        app.embed_apply(parse(&msg(m)).unwrap().unwrap(), t);
        let mut seen = None;
        for _ in 0..60 {
            frames(&mut app, &mut t, 0.05);
            seen = seen.or(side(&app));
        }
        assert_eq!(seen, Some(Side::Left), "the menu on the way");
        let m = r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","steps":[{"wheel":2,"side":"left"},{"wheel":1}]}"#;
        match parse(&msg(m)).unwrap().unwrap().msg {
            HostMsg::Lesson { steps, .. } => assert_eq!(
                steps,
                [Step::Wheel(2, Side::Left), Step::Wheel(1, Side::Right)]
            ),
            other => panic!("{other:?}"),
        }
        for bad in [
            r#"{"plisp":"embed","v":1,"type":"wheel","turn":1,"side":"both"}"#,
            r#"{"plisp":"embed","v":1,"type":"open","app":"system/about","side":1}"#,
            r#"{"plisp":"embed","v":1,"type":"lesson","lesson":"L","steps":[{"wheel":2,"side":"up"}]}"#,
        ] {
            assert!(parse(&msg(bad)).is_err(), "{bad}");
        }
    }

    /// `config {wheelHints}` and `ready.wheelHints` (minor 12); `reset` keeps the mode.
    #[test]
    fn wheel_hints_are_the_hosts() {
        let (mut app, t) = attached_app();
        let hints = |app: &mut CalcSimApp| {
            let r = app.embed_take_ready().to_val();
            r.get("wheelHints").and_then(Val::as_str).expect("wheelHints").to_string()
        };
        app.start_wheel_hints(WheelHints::Auto);
        assert_eq!(hints(&mut app), "auto");
        for m in ["hide", "show", "auto", "hide"] {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config","wheelHints":"{m}"}}"#);
            app.embed_apply(parse(&msg(&m)).unwrap().unwrap(), t);
        }
        let reset = r#"{"plisp":"embed","v":1,"type":"reset"}"#;
        app.embed_apply(parse(&msg(reset)).unwrap().unwrap(), t);
        assert_eq!(hints(&mut app), "hide");
        for bad in ["\"off\"", "1"] {
            let m = format!(r#"{{"plisp":"embed","v":1,"type":"config","wheelHints":{bad}}}"#);
            assert!(parse(&msg(&m)).is_err(), "{bad}");
        }
    }

    /// `sound` with `keys: "tone"`, then a lesson: each key of the phrase is a tone cue, at the
    /// times the gap and the waits give. The phrase is the opening of the folk song Korobeiniki
    /// (docs/design/sim-embed-api.md §3).
    #[test]
    fn a_lesson_plays_a_melody_on_the_key_tones() {
        let (mut app, mut t) = attached_app();
        for body in [
            r#"{"plisp":"embed","v":1,"type":"sound","id":1,"on":true,"keys":"tone"}"#,
            r#"{"plisp":"embed","v":1,"type":"lesson","id":2,"lesson":"korobeiniki","gap_ms":200,"clear":true,"steps":[{"chord":["Div","Digit3"]},{"wait":200},{"chord":["Digit5","Sub"]},{"keys":["Digit6"]},{"chord":["Mul","Digit3"]},{"wait":200},{"chord":["Digit6","Sub"]},{"keys":["Digit5"]},{"chord":["Digit4","Digit1"]},{"wait":200},{"chord":["Digit4","Digit3"]},{"keys":["Digit6"]},{"chord":["Div","Digit1"]},{"wait":200},{"chord":["Mul","Digit3"]},{"keys":["Digit6"]},{"chord":["Digit5","Digit3"]},{"wait":200},{"keys":["Sub"]},{"keys":["Digit6"]},{"chord":["Mul","Digit3"]},{"wait":200},{"chord":["Div","Sub"]},{"wait":200},{"chord":["Digit6","Digit1"]},{"wait":200},{"chord":["Digit4","Digit3"]},{"wait":200},{"chord":["Digit4","Digit1"]},{"wait":600}]}"#,
        ] {
            let env = parse(&msg(body)).unwrap().unwrap();
            app.embed_apply(env, t);
        }
        let mut heard = Vec::new();
        for _ in 0..240 {
            t += 0.05;
            app.sync_clock(t);
            app.embed_poll(t);
            heard.extend(app.take_sound_cues_for_test());
        }
        use calc_core::shell::SoundCue::Tone;
        assert_eq!(
            heard,
            [
                Tone(Key::Div),
                Tone(Key::Digit(3)),
                Tone(Key::Digit(5)),
                Tone(Key::Sub),
                Tone(Key::Digit(6)),
                Tone(Key::Mul),
                Tone(Key::Digit(3)),
                Tone(Key::Digit(6)),
                Tone(Key::Sub),
                Tone(Key::Digit(5)),
                Tone(Key::Digit(4)),
                Tone(Key::Digit(1)),
                Tone(Key::Digit(4)),
                Tone(Key::Digit(3)),
                Tone(Key::Digit(6)),
                Tone(Key::Div),
                Tone(Key::Digit(1)),
                Tone(Key::Mul),
                Tone(Key::Digit(3)),
                Tone(Key::Digit(6)),
                Tone(Key::Digit(5)),
                Tone(Key::Digit(3)),
                Tone(Key::Sub),
                Tone(Key::Digit(6)),
                Tone(Key::Mul),
                Tone(Key::Digit(3)),
                Tone(Key::Div),
                Tone(Key::Sub),
                Tone(Key::Digit(6)),
                Tone(Key::Digit(1)),
                Tone(Key::Digit(4)),
                Tone(Key::Digit(3)),
                Tone(Key::Digit(4)),
                Tone(Key::Digit(1)),
            ]
        );
        assert!(
            parse(&msg(r#"{"plisp":"embed","v":1,"type":"sound","id":3,"on":true,"keys":"loud"}"#))
                .is_err()
        );
    }

    /// CADR-0114: `app` and `ready.app` say the keys the app in front declares, sets as key ids.
    #[test]
    fn app_tells_the_declared_keys() {
        let (mut app, mut t) = attached_app();
        let id = |v: &Val| v.get("id").and_then(Val::as_str).map(str::to_string);
        let ready = app.embed_take_ready().to_val();
        let now = ready.get("app").unwrap();
        assert_eq!(id(now).as_deref(), Some("system/calculator"));
        assert!(now.get("keys").is_none());
        let src = r#"(ns a) (defn i [cx] [0 []]) (defn u [m e cx] [m []]) (defn v [m s] [[:clear]]) (def app {:id :a/a :name \"A\" :init i :update u :view v :tap :eq :keys {:wheel \"steer\" [:d2 :d8] \"up, down\" [:eq :click] \"go\"}})"#;
        let m = format!(
            r#"{{"plisp":"embed","v":1,"type":"install","id":1,"app":"user/a","name":"A","main":"a/app","open":true,"files":["{src}"]}}"#
        );
        app.embed_apply(parse(&msg(&m)).unwrap().unwrap(), t);
        let mut got = Vec::new();
        for _ in 0..60 {
            got.extend(frames(&mut app, &mut t, 0.1));
        }
        let apps: Vec<Val> = got
            .iter()
            .filter(|m| matches!(m, SimMsg::App(_)))
            .map(SimMsg::to_val)
            .collect();
        assert_eq!(apps.len(), 1, "{got:?}");
        assert_eq!(id(&apps[0]).as_deref(), Some("user/a"));
        assert_eq!(apps[0].get("tap").and_then(Val::as_str), Some("Eq"));
        let rows = apps[0].get("keys").and_then(Val::as_list).unwrap();
        let ids = |r: &Val| -> Vec<String> {
            let l = r.get("keys").and_then(Val::as_list).unwrap();
            l.iter().map(|k| k.as_str().unwrap().to_string()).collect()
        };
        assert_eq!(rows[0].get("wheel").and_then(Val::as_bool), Some(true));
        assert_eq!(ids(&rows[1]), ["Digit8", "Digit2"]);
        assert_eq!(rows[2].get("click").and_then(Val::as_bool), Some(true));
        assert_eq!(rows[2].get("text").and_then(Val::as_str), Some("go"));
    }

    /// Minor 21 (CADR-0199): files may be `{path, text}`; the plain list still works; the two
    /// shapes do not mix, and a bad or repeated path is refused.
    #[test]
    fn install_takes_files_with_paths() {
        let src = r#"(ns a.b) (defn i [cx] [0 []]) (defn u [m e cx] [m []]) (defn v [m s] [[:clear]]) (def app {:id :a/b :name \"A\" :init i :update u :view v})"#;
        let install = |files: &str| {
            format!(r#"{{"plisp":"embed","v":1,"type":"install","id":1,"app":"user/a","name":"A","main":"a.b/app","files":{files}}}"#)
        };
        let paths = |m: &str| match parse(&msg(m)) {
            Ok(Some(Envelope { msg: HostMsg::Install { paths, files, .. }, .. })) => Ok((paths, files.len())),
            Ok(_) => Err("not an install".to_string()),
            Err(r) => Err(format!("{r:?}")),
        };
        let with = install(&format!(r#"[{{"path":"a/b.clj","text":"{src}"}}]"#));
        assert_eq!(paths(&with), Ok((vec!["a/b.clj".to_string()], 1)));
        assert_eq!(paths(&install(&format!(r#"["{src}"]"#))), Ok((vec![], 1)), "the plain list");
        let parts = install(r#"[{"path":"a/b.cljc","text":["(ns a.b)"," (def x 1)"]}]"#);
        assert_eq!(paths(&parts), Ok((vec!["a/b.cljc".to_string()], 1)), "text in parts");
        for bad in [
            r#"[{"path":"a/b.clj","text":"(ns a.b)"},"(ns c)"]"#,
            r#"["(ns c)",{"path":"a/b.clj","text":"(ns a.b)"}]"#,
            r#"[{"path":"a/b.clj","text":"(ns a.b)"},{"path":"a/b.clj","text":"(ns a.b)"}]"#,
            r#"[{"path":"../b.clj","text":"(ns a.b)"}]"#,
            r#"[{"path":"/a/b.clj","text":"(ns a.b)"}]"#,
            r#"[{"path":"a/b.txt","text":"(ns a.b)"}]"#,
            r#"[{"path":"a/b.clj"}]"#,
            r#"[{"text":"(ns a.b)"}]"#,
        ] {
            assert!(paths(&install(bad)).is_err(), "{bad}");
        }
        let edn = install(&format!(r#"[{{"path":"native.edn","text":"{{:ray \"1\"}}"}},{{"path":"a/b.clj","text":"{src}"}}]"#));
        match parse(&msg(&edn)) {
            Ok(Some(Envelope { msg: HostMsg::Install { files, paths, data, .. }, .. })) => {
                assert_eq!((files.len(), paths, data.len()), (1, vec!["a/b.clj".to_string()], 1), "native.edn is data");
            }
            other => panic!("{other:?}"),
        }
        assert!(paths(&install(r#"[{"path":"native.edn","text":"{}"}]"#)).is_err(), "no source");
        let long = format!(r#"[{{"path":"{}.clj","text":"(ns a.b)"}}]"#, "a".repeat(252));
        assert!(paths(&install(&long)).is_err(), "over 255 bytes");
        // It installs and runs like the plain list.
        let (mut app, mut t) = attached_app();
        let _ = app.embed_take_ready();
        app.embed_apply(parse(&msg(&with)).unwrap().unwrap(), t);
        let got: Vec<SimMsg> = (0..5).flat_map(|_| frames(&mut app, &mut t, 0.1)).collect();
        assert!(shape(&got).contains(&"ack".to_string()), "{:?}", shape(&got));
    }

    /// The embed starts muted (the maintainer, 2026-11-24); `sound` turns it on and off and is acked, a
    /// missing or non-boolean `on` is `bad-message`, `reset` keeps it.
    #[test]
    fn the_embed_starts_muted_and_sound_switches_it() {
        let (mut app, mut t) = attached_app();
        app.set_sound(false); // the test app is the plain sim
        assert!(!CalcSimApp::new_embed(true).sound_on());
        for (body, on) in [
            (r#"{"plisp":"embed","v":1,"type":"sound","id":1,"on":true}"#, true),
            (r#"{"plisp":"embed","v":1,"type":"sound","id":2}"#, true),
            (r#"{"plisp":"embed","v":1,"type":"sound","id":3,"on":1}"#, true),
            (r#"{"plisp":"embed","v":1,"type":"reset","id":4}"#, true),
            (r#"{"plisp":"embed","v":1,"type":"sound","id":5,"on":false}"#, false),
        ] {
            match parse(&msg(body)) {
                Ok(env) => {
                    app.embed_apply(env.unwrap(), t);
                }
                Err(r) => assert!(matches!(r.code, ErrorCode::BadMessage), "{body}"),
            }
            frames(&mut app, &mut t, 0.3);
            assert_eq!(app.sound_on(), on, "{body}");
        }
        assert!(CalcSimApp::new().sound_on(), "the plain sim is not muted");
    }

    /// ASK-0104: one sound state. SHIFT 0 on the device changes it and tells the host; the host's
    /// own `sound` does not come back as an event; the plain sim's Sound preference is the same one.
    #[test]
    fn shift_0_changes_the_sound_and_tells_the_host() {
        let (mut app, mut t) = attached_app();
        let shift_0 = r#"{"plisp":"embed","v":1,"type":"press","keys":["Shift","Digit0"],"gap_ms":0}"#;
        let sounds = |out: &[SimMsg]| -> Vec<bool> {
            out.iter()
                .filter_map(|m| match m {
                    SimMsg::Event(Event::Sound { on }) => Some(*on),
                    _ => None,
                })
                .collect()
        };
        app.embed_apply(
            parse(&msg(r#"{"plisp":"embed","v":1,"type":"sound","on":false}"#)).unwrap().unwrap(),
            t,
        );
        assert_eq!(sounds(&frames(&mut app, &mut t, 0.3)), [] as [bool; 0]);
        for on in [true, false] {
            app.embed_apply(parse(&msg(shift_0)).unwrap().unwrap(), t);
            assert_eq!(sounds(&frames(&mut app, &mut t, 1.0)), [on]);
            assert_eq!(app.sound_on(), on);
            assert_eq!(app.audio_muted_for_test(), !on);
        }
        let v = SimMsg::Event(Event::Sound { on: true }).to_val();
        assert_eq!(v.get("name").and_then(Val::as_str), Some("sound"));
    }

    /// GRW1-T2, `docs/design/web-growth-1.md` §1: `ready.theme` (minor 4), `theme` switches at
    /// once and is acked, an unknown id is `unknown-theme` and changes nothing, `reset` keeps it.
    #[test]
    fn theme_switches_refuses_unknown_ids_and_survives_reset() {
        let (mut app, mut t) = attached_app();
        assert!(EMBED_MINOR >= 4);
        let theme_of = |app: &mut CalcSimApp| {
            app.embed_take_ready()
                .to_val()
                .get("theme")
                .and_then(Val::as_str)
                .map(str::to_string)
        };
        assert_eq!(theme_of(&mut app).as_deref(), Some("vapor-arcade"));
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"theme","id":5,"theme":"coal"}"#,
        );
        assert!(now.is_empty(), "{now:?}");
        assert_eq!(app.theme().id, "coal", "applied at once");
        assert_eq!(shape(&frames(&mut app, &mut t, 0.3)), ["ack"]);
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"theme","id":6,"theme":"nope"}"#,
        );
        assert_eq!(shape(&now), ["error:unknown-theme"], "{now:?}");
        assert!(matches!(
            now[0],
            SimMsg::Error {
                code: ErrorCode::UnknownTheme,
                id: Some(6.0),
                ..
            }
        ));
        assert_eq!(app.theme().id, "coal", "an unknown id changes nothing");
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"reset","id":7}"#,
        );
        let _ = frames(&mut app, &mut t, 1.0);
        assert_eq!(
            theme_of(&mut app).as_deref(),
            Some("coal"),
            "reset keeps the theme"
        );
        // The field is 1 to 32 code points, else `bad-message`.
        for bad in [r#""""#, &format!("{:?}", "x".repeat(33)), "7"] {
            let e = parse(&msg(&format!(
                r#"{{"plisp":"embed","v":1,"type":"theme","id":8,"theme":{bad}}}"#
            )))
            .unwrap_err();
            assert_eq!(e.code, ErrorCode::BadMessage, "{bad}");
        }
        // A running script goes on: a theme while a press plays is acked, not busy.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","id":9,"gap_ms":300,"keys":["Digit1","Digit2"]}"#,
        );
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"theme","id":10,"theme":"ocean"}"#,
        );
        assert!(now.is_empty(), "not busy: {now:?}");
        let names = shape(&frames(&mut app, &mut t, 1.5));
        assert_eq!(names.iter().filter(|n| *n == "ack").count(), 2, "{names:?}");
        assert_eq!(app.theme().id, "ocean");
    }

    #[test]
    fn open_brings_an_app_to_the_front_and_back() {
        let (mut app, mut t) = attached_app();
        let names = open(&mut app, &mut t, 1, "system/about");
        assert_eq!(
            front(&app),
            ("system/about".to_string(), false),
            "{names:?}"
        );
        // The screen shows About itself (its first line is the model), not the menu.
        let (line1, _, _) = app.embed_screen();
        assert!(line1.starts_with("Model "), "{line1:?}");
        // The app's screen arrives before the ack (§4 "Order"); the menu opened on the way.
        assert!(pos(&names, "screen") < pos(&names, "ack"), "{names:?}");
        assert!(names.contains(&"event:menu".to_string()), "{names:?}");
        assert_eq!(names.iter().filter(|n| *n == "ack").count(), 1, "{names:?}");
        let names = open(&mut app, &mut t, 2, "system/calculator");
        assert_eq!(
            front(&app),
            ("system/calculator".to_string(), false),
            "{names:?}"
        );
        assert!(names.contains(&"ack".to_string()), "{names:?}");
        let names = open(&mut app, &mut t, 3, "system/preferences");
        assert_eq!(
            front(&app),
            ("system/preferences".to_string(), false),
            "{names:?}"
        );
        assert!(names.contains(&"ack".to_string()), "{names:?}");
    }

    #[test]
    fn open_the_app_in_front_is_only_an_ack() {
        let (mut app, mut t) = attached_app();
        let names = open(&mut app, &mut t, 4, "system/calculator");
        assert_eq!(names, ["ack"], "no input, no menu");
        assert_eq!(front(&app), ("system/calculator".to_string(), false));
    }

    #[test]
    fn open_works_from_an_open_menu() {
        let (mut app, mut t) = attached_app();
        open_menu(&mut app, &mut t);
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"wheel","turn":-2}"#,
        );
        frames(&mut app, &mut t, 1.0);
        let names = open(&mut app, &mut t, 5, "system/preferences");
        assert_eq!(
            front(&app),
            ("system/preferences".to_string(), false),
            "{names:?}"
        );
        assert!(names.contains(&"ack".to_string()), "{names:?}");
        // The menu was open already: open does not open it again.
        assert!(!names.contains(&"event:menu".to_string()), "{names:?}");
    }

    #[test]
    fn open_the_focused_row_of_an_open_menu_is_a_click() {
        let (mut app, mut t) = attached_app();
        open_menu(&mut app, &mut t);
        // The menu opened on the Calculator's row: no turn is needed, only the click.
        let names = open(&mut app, &mut t, 10, "system/calculator");
        assert_eq!(
            front(&app),
            ("system/calculator".to_string(), false),
            "{names:?}"
        );
        assert!(names.contains(&"ack".to_string()), "{names:?}");
    }

    #[test]
    fn an_open_that_does_not_reach_its_app_is_open_failed() {
        let (mut app, mut t) = attached_app();
        // A plan that no longer matches the device (as when the menu closes itself on idle
        // between the plan and its inputs): here its inputs are dropped, so nothing moves.
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"open","id":11,"app":"system/about"}"#,
        );
        app.embed.script.as_mut().expect("open runs").steps.clear();
        let names = shape(&frames(&mut app, &mut t, 3.0));
        assert!(
            names.contains(&"error:open-failed".to_string()),
            "{names:?}"
        );
        assert!(!names.contains(&"ack".to_string()), "{names:?}");
    }

    #[test]
    fn open_wakes_a_device_that_is_off() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"hold","key":"C","ms":2100}"#,
        );
        frames(&mut app, &mut t, 4.0);
        assert!(mem::scoped(|| app.device().view().off), "off first");
        let names = open(&mut app, &mut t, 6, "system/about");
        assert!(!mem::scoped(|| app.device().view().off), "{names:?}");
        assert_eq!(
            front(&app),
            ("system/about".to_string(), false),
            "{names:?}"
        );
        assert!(names.contains(&"ack".to_string()), "{names:?}");
    }

    #[test]
    fn open_an_unknown_app_is_refused_at_once() {
        let (mut app, mut t) = attached_app();
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"open","id":7,"app":"snake"}"#,
        );
        assert_eq!(shape(&now), ["error:unknown-app"], "{now:?}");
        assert_eq!(now[0].to_val().get("id").and_then(Val::as_f64), Some(7.0));
        let later = shape(&frames(&mut app, &mut t, 1.0));
        assert!(!later.contains(&"ack".to_string()), "{later:?}");
        assert_eq!(front(&app), ("system/calculator".to_string(), false));
    }

    #[test]
    fn open_needs_an_app_string() {
        for body in [
            r#"{"plisp":"embed","v":1,"type":"open","id":1}"#,
            r#"{"plisp":"embed","v":1,"type":"open","id":1,"app":""}"#,
            r#"{"plisp":"embed","v":1,"type":"open","id":1,"app":3}"#,
        ] {
            let e = parse(&msg(body)).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadMessage, "{body}");
            assert_eq!(e.id, Some(1.0), "{body}");
        }
        let long = "a".repeat(MAX_APP_CHARS + 1);
        let body = format!(r#"{{"plisp":"embed","v":1,"type":"open","app":"{long}"}}"#);
        assert_eq!(parse(&msg(&body)).unwrap_err().code, ErrorCode::BadMessage);
    }

    #[test]
    fn open_while_a_script_runs_is_busy() {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"press","gap_ms":500,"keys":["Digit1","Digit2"]}"#,
        );
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"open","id":8,"app":"system/about"}"#,
        );
        assert_eq!(shape(&now), ["error:busy"], "{now:?}");
        frames(&mut app, &mut t, 2.0);
        assert_eq!(front(&app), ("system/calculator".to_string(), false));
    }

    #[test]
    fn a_persons_input_stops_an_open() {
        let (mut app, mut t) = attached_app();
        let now = send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"open","id":9,"app":"system/about"}"#,
        );
        assert!(now.is_empty());
        // Partway through the long press, the person taps a key.
        frames(&mut app, &mut t, 0.2);
        let _ = app.deliver(crate::app::PcInput::Key(Key::Digit(9)), t);
        let names = shape(&frames(&mut app, &mut t, 3.0));
        assert!(names.contains(&"error:stopped".to_string()), "{names:?}");
        assert!(!names.contains(&"ack".to_string()), "{names:?}");
        assert_ne!(front(&app).0, "system/about", "{names:?}");
        assert!(!app.wheel_held(), "the script let go of the switch");
    }

    // ---- the listener's choice after mapping (EMB1-T3; EMB1-T2b review NIT 2) -------------

    #[test]
    fn an_array_with_plisp_embed_is_a_bad_message_with_its_id() {
        // What `js_to_val` makes of `Object.assign([1, 2], {plisp: "embed", id: 5})`: the array's
        // elements only (an array maps to a list), so `parse` sees no `plisp`.
        let mapped = Ok(Val::List(vec![Val::Num(1.0), Val::Num(2.0)]));
        let r = classify_mapped(mapped, Some(5.0)).unwrap_err();
        assert_eq!(r.code, ErrorCode::BadMessage);
        assert_eq!(r.id, Some(5.0), "the top-level id is echoed");
        assert_eq!(r.message, "the message must be an object");
        let r = classify_mapped(Ok(Val::List(vec![])), None).unwrap_err();
        assert_eq!((r.code, r.id), (ErrorCode::BadMessage, None));
    }

    #[test]
    fn a_mapping_failure_is_a_bad_message_with_its_id() {
        let r = classify_mapped(Err("a Map is not plain data".into()), Some(7.0)).unwrap_err();
        assert_eq!(r.code, ErrorCode::BadMessage);
        assert_eq!(r.id, Some(7.0));
        assert_eq!(r.message, "a Map is not plain data");
    }

    #[test]
    fn a_mapped_message_is_parsed() {
        let ok = classify_mapped(
            Ok(msg(r#"{"plisp":"embed","v":1,"type":"hello","id":1}"#)),
            Some(1.0),
        )
        .unwrap();
        assert_eq!(ok.id, Some(1.0));
        assert!(matches!(ok.msg, HostMsg::Hello { .. }));
        // `parse`'s own refusal passes through unchanged (its code, its id).
        let r = classify_mapped(
            Ok(msg(
                r#"{"plisp":"embed","v":1,"type":"press","id":2,"keys":["Q"]}"#,
            )),
            Some(2.0),
        )
        .unwrap_err();
        assert_eq!((r.code, r.id), (ErrorCode::UnknownKey, Some(2.0)));
    }

    /// The About `open` at frame time `step` (seconds): everything the host got, in order.
    fn open_about_at(step: f64) -> Vec<Val> {
        let (mut app, mut t) = attached_app();
        send(
            &mut app,
            t,
            r#"{"plisp":"embed","v":1,"type":"open","id":31,"app":"system/about"}"#,
        );
        let mut got = Vec::new();
        let end = t + 3.0;
        while t < end {
            t += step;
            app.sync_clock(t);
            got.extend(app.embed_poll(t));
        }
        assert_eq!(
            front(&app),
            ("system/about".to_string(), false),
            "step {step}"
        );
        got.iter().map(SimMsg::to_val).collect()
    }

    #[test]
    fn open_about_gives_the_same_messages_at_any_frame_rate() {
        // A slow frame used to apply every due script step at one device time, so the long
        // press's release and the click's press reached the debouncer in the same millisecond and
        // the open failed (EMB1 open cases review, MINOR; at 250 ms frames About never opened).
        // `sync_clock` now stops at each step. What must not depend on the frame rate: the app
        // opens; the events, the final screen and the ack are the same. The number of `screen`s
        // may differ: §4 sends at most one per frame, so a slow frame folds the menu's screens
        // into one (each is still a screen the fast run showed, in the same order).
        let kind = |v: &Val| v.get("type").and_then(Val::as_str).unwrap().to_string();
        let fast = open_about_at(1.0 / 60.0);
        let non_screen =
            |l: &[Val]| -> Vec<Val> { l.iter().filter(|v| kind(v) != "screen").cloned().collect() };
        let screens =
            |l: &[Val]| -> Vec<Val> { l.iter().filter(|v| kind(v) == "screen").cloned().collect() };
        for step in [0.06, 0.25] {
            let slow = open_about_at(step);
            assert_eq!(non_screen(&slow), non_screen(&fast), "frame step {step} s");
            let (s, f) = (screens(&slow), screens(&fast));
            assert_eq!(s.last(), f.last(), "the final screen, frame step {step} s");
            let mut at = 0;
            for x in &s {
                at += f[at..]
                    .iter()
                    .position(|y| y == x)
                    .expect("a screen the fast run showed")
                    + 1;
            }
        }
        // The case's own expectations hold on that list.
        let ty = |v: &Val| v.get("type").and_then(Val::as_str).unwrap().to_string();
        let kinds: Vec<String> = fast.iter().map(ty).collect();
        assert_eq!(kinds.last().map(String::as_str), Some("ack"), "{kinds:?}");
        assert!(
            kinds.iter().filter(|k| *k == "screen").count() >= 1,
            "{kinds:?}"
        );
    }

    /// SCR1-T6: on the panel's own screen (the Sharp's 200 x 120, `?screen=panel`) an app made for
    /// 128 x 64 is drawn boxed in the middle, at (36, 28), and an app with `:screen :stretch` gets the
    /// whole screen. Off, the frame stays the 128 x 64 the code draws until SCR1-T9.
    #[test]
    fn on_the_panels_screen_a_128x64_app_is_boxed_in_the_middle() {
        let install = |app: &mut CalcSimApp, t: &mut f64, id: &str, extra: &str, view: &str| {
            let src = format!(
                r#"(ns my.{id}) (defn init [cx] [{{}} []]) (defn upd [m e cx] [m []]) (defn view [m s] {view}) (defapp app {{:id :user/{id} :name \"{id}\"{extra}}} :init init :update upd :view view)"#
            );
            let m = format!(
                r#"{{"plisp":"embed","v":1,"type":"install","id":90,"app":"user/{id}","name":"{id}","main":"my.{id}/app","open":true,"files":["{src}"]}}"#
            );
            let out = send(app, *t, &m);
            assert!(shape(&out).is_empty(), "{out:?}");
            frames(app, t, 3.0);
            app.redraw();
        };
        let corner = "[[:fill 0 0 1 1]]";
        let far = "[[:fill (dec (:w s)) (dec (:h s)) 1 1]]";
        let (lw, lh) = crate::panel::LOGICAL;
        let (bx, by) = ((lw - 128) / 2, (lh - 64) / 2);

        let (mut app, mut t) = attached_app();
        app.set_logical_screen(true);
        assert_eq!(app.framebuffer().size_px(), (lw, lh));
        assert_eq!(app.panel().res, (lw, lh));
        install(&mut app, &mut t, "boxed", "", corner);
        assert_eq!(front(&app).0, "user/boxed");
        let fb = app.framebuffer();
        assert!(fb.lit(bx, by), "the box's top-left at ({bx}, {by})");
        assert!(
            !fb.lit(0, 0) && !fb.lit(bx - 1, by - 1),
            "nothing outside the box"
        );
        install(&mut app, &mut t, "wide", " :screen :stretch", far);
        assert_eq!(front(&app).0, "user/wide");
        assert!(
            app.framebuffer().lit(lw - 1, lh - 1),
            "the whole {lw} x {lh}"
        );

        // A baked app rewritten for the screen (Flap, SCR1-T4: `:screen :stretch`) is not boxed. Every
        // baked app now stretches, so the box is checked on the installed 128 x 64 app above.
        open(&mut app, &mut t, 91, "plisp/flap");
        assert_eq!(front(&app).0, "plisp/flap");
        // Past its help page (a shell page, which takes the whole screen).
        send(&mut app, t, r#"{"plisp":"embed","v":1,"type":"wheel","id":92,"click":true}"#);
        frames(&mut app, &mut t, 1.0);
        let first = mem::scoped(|| match app.device().shell().view() {
            calc_core::view::ShellView::App {
                view: calc_core::view::AppView::Draw(c),
                ..
            } => c.iter().find(|d| matches!(d, calc_core::view::DrawCmd::Clip { .. })).cloned(),
            _ => None,
        });
        assert!(
            !matches!(first, Some(calc_core::view::DrawCmd::Clip { w: 128, h: 64, .. })),
            "not boxed: {first:?}"
        );
        // Switched off, apps get the frame again.
        app.set_logical_screen(false);
        assert_eq!(app.framebuffer().size_px(), crate::panel::FRAME);
        assert_eq!(crate::builtin_apps::screen(), crate::builtin_apps::SCREEN);

    }
}
