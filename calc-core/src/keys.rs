//! The 26 keycaps, what each one does, and the SHIFT pair table. Contract: docs/CONTRACTS.md §12.1.
//! Spec: docs/requirements/pocket-calculator-v1.md (R§3.1, R§4). Lead-owned and frozen: this file
//! is data. The editor interprets `Action`s; nothing else may hard-code a key's meaning.

/// One physical keycap (R§4). Shifted meanings are not keys; see `SHIFT_PAIRS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    // Function row.
    Shift,
    /// C (rev 6): removes one token; SHIFT+C is AC (clear all); holding it ~2 s is OFF.
    C,
    Del,
    Mr,
    MPlus,
    Sqrt,
    // Main block.
    /// `0..=9`.
    Digit(u8),
    Dot,
    Open,
    Close,
    Mul,
    Div,
    Add,
    Sub,
    Spc,
    Ans,
    Eq,
}

/// All 26 keycaps in R§4 reading order (function row, then the main block row by row).
pub const ALL_KEYS: [Key; 26] = [
    Key::Shift,
    Key::C,
    Key::Del,
    Key::Mr,
    Key::MPlus,
    Key::Sqrt,
    Key::Digit(7),
    Key::Digit(8),
    Key::Digit(9),
    Key::Open,
    Key::Close,
    Key::Digit(4),
    Key::Digit(5),
    Key::Digit(6),
    Key::Mul,
    Key::Div,
    Key::Digit(1),
    Key::Digit(2),
    Key::Digit(3),
    Key::Add,
    Key::Sub,
    Key::Digit(0),
    Key::Dot,
    Key::Spc,
    Key::Ans,
    Key::Eq,
];

/// One step of the side thumbwheel (R§5): one detent clockwise or counter-clockwise, or a push.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EncoderEvent {
    Cw,
    Ccw,
    Press,
}

/// Everything that reaches the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Input {
    /// A keycap press (from the matrix, the simulator, or a key script).
    Key(Key),
    /// Raw text injection (UART, host `--type`, letters the pad cannot type): inserted literally
    /// at the cursor. No auto-space, no SPC rule, no Continue from answer. Control chars ignored.
    Text(char),
    Encoder(EncoderEvent),
    /// A key went down (device path: the matrix scanner, the simulator). Only C needs it: a C
    /// press is acted on at RELEASE if it was short, or becomes OFF if still down after
    /// `HOLD_OFF_MS` (see `Editor`), so a hold never deletes a token. Any other key: same as
    /// `Key`.
    KeyDown(Key),
    /// The matching release. Only meaningful for C; ignored for any other key.
    KeyUp(Key),
    /// A completed long press (key notation `HOLD-C`; no clock needed). `Hold(Key::C)` is OFF (AC with
    /// SHIFT latched, as on the device).
    /// Any other key: same as `Key`.
    Hold(Key),
}

/// What a key does. The editor interprets these (§12.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Insert this text at the cursor (digits, `.`, `(`, `)`, `ans`, `@m`, `sqrt `, `sq `, `pow `,
    /// `% `, and the bare negative sign `-`).
    Insert(&'static str),
    /// An arithmetic operator key: inserts `"<op> "`, or `"(<op> ans "` by Continue from answer
    /// (R§3.2). The `&str` is the bare Clojure symbol (`+`, `-`, `*`, `/`).
    Operator(&'static str),
    /// SPC: inserts `" "` unless the char before the cursor is a space or `(`, or the cursor is at 0.
    Space,
    /// `=`: close open forms, evaluate.
    Eval,
    /// DEL: remove the char before the cursor (or a whole Continue-from-answer insertion).
    Delete,
    /// SHIFT+C = AC: clear the whole entry (`ans`, `m` and history untouched); turns the
    /// calculator on when off.
    Clear,
    /// C: remove the token at the cursor (or just before it), never a parenthesis.
    Remove,
    /// SHIFT: latch for one key; pressing it while latched cancels.
    ShiftLatch,
    /// M+: close forms, evaluate `(m+ <entry>)` (or `(m+ ans)`).
    MemAdd,
    /// SHIFT+M+: the same with `m-`.
    MemSub,
    /// SHIFT+MR: evaluate `(mc)`.
    MemClear,
    /// Hold C for `HOLD_OFF_MS` (not a SHIFT pair any more).
    Off,
    /// SHIFT+DEL: restore what the last DEL, C or AC removed.
    Undo,
    /// SHIFT+ANS: recall the newest history entry; again steps to older ones.
    Replay,
    /// SHIFT+`=`: cycle the result view exact → decimal → scientific (display side).
    CycleView,
    /// SHIFT+`.`: insert `E` (no space) directly after a number's digits; elsewhere ignored with
    /// the input cue (R§3.1 rev 5).
    Exponent,
    /// SHIFT+0: mute or unmute, in every app (ASK-0104). The shell does it (`Shell::input`); in an
    /// editor without a shell it only uses up the SHIFT.
    Mute,
}

/// R§4 priority column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Priority {
    Must,
    Should,
}

/// One row of the R§4 SHIFT pair table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShiftPair {
    pub key: Key,
    pub action: Action,
    /// The shifted legend printed above the key.
    pub legend: &'static str,
    pub priority: Priority,
}

/// The SHIFT pair table (R§4) — the single source of truth for shifted meanings. Keys not listed
/// are unshifted: SHIFT then such a key consumes the latch and the key acts as its primary.
/// (`(` `)` → `[` `]` is LATER in the spec and deliberately absent.)
#[rustfmt::skip]
pub const SHIFT_PAIRS: &[ShiftPair] = &[
    ShiftPair { key: Key::C, action: Action::Clear, legend: "AC", priority: Priority::Must },
    ShiftPair { key: Key::Del, action: Action::Undo, legend: "UNDO", priority: Priority::Must },
    ShiftPair { key: Key::Mr, action: Action::MemClear, legend: "MC", priority: Priority::Must },
    ShiftPair { key: Key::MPlus, action: Action::MemSub, legend: "M\u{2212}", priority: Priority::Must },
    ShiftPair { key: Key::Ans, action: Action::Replay, legend: "REPLAY", priority: Priority::Must },
    ShiftPair { key: Key::Eq, action: Action::CycleView, legend: "VIEW", priority: Priority::Must },
    ShiftPair { key: Key::Sub, action: Action::Insert("-"), legend: "(\u{2212})", priority: Priority::Must },
    ShiftPair { key: Key::Sqrt, action: Action::Insert("sq "), legend: "x\u{B2}", priority: Priority::Should },
    ShiftPair { key: Key::Mul, action: Action::Insert("pow "), legend: "pow", priority: Priority::Should },
    ShiftPair { key: Key::Div, action: Action::Insert("% "), legend: "%", priority: Priority::Should },
    ShiftPair { key: Key::Digit(0), action: Action::Mute, legend: "MUTE", priority: Priority::Should },
    ShiftPair { key: Key::Dot, action: Action::Exponent, legend: "E", priority: Priority::Must },
];

const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// The primary action of a key (R§4 "Primary functions").
pub fn primary(key: Key) -> Action {
    match key {
        Key::Shift => Action::ShiftLatch,
        Key::C => Action::Remove,
        Key::Del => Action::Delete,
        Key::Mr => Action::Insert("@m"),
        Key::MPlus => Action::MemAdd,
        Key::Sqrt => Action::Insert("sqrt "),
        Key::Digit(d) => Action::Insert(DIGITS[(d % 10) as usize]),
        Key::Dot => Action::Insert("."),
        Key::Open => Action::Insert("("),
        Key::Close => Action::Insert(")"),
        Key::Mul => Action::Operator("*"),
        Key::Div => Action::Operator("/"),
        Key::Add => Action::Operator("+"),
        Key::Sub => Action::Operator("-"),
        Key::Spc => Action::Space,
        Key::Ans => Action::Insert("ans"),
        Key::Eq => Action::Eval,
    }
}

/// The shifted action of a key, from `SHIFT_PAIRS`; `None` if the key is unshifted.
pub fn shifted(key: Key) -> Option<Action> {
    SHIFT_PAIRS.iter().find(|p| p.key == key).map(|p| p.action)
}

/// The shifted legend of a key, if it has one.
pub fn shift_legend(key: Key) -> Option<&'static str> {
    SHIFT_PAIRS.iter().find(|p| p.key == key).map(|p| p.legend)
}

/// The primary legend printed on the keycap; also the token in key notation (§12.2).
pub fn keycap(key: Key) -> &'static str {
    match key {
        Key::Shift => "SHIFT",
        Key::C => "C",
        Key::Del => "DEL",
        Key::Mr => "MR",
        Key::MPlus => "M+",
        Key::Sqrt => "\u{221A}",
        Key::Digit(d) => DIGITS[(d % 10) as usize],
        Key::Dot => ".",
        Key::Open => "(",
        Key::Close => ")",
        Key::Mul => "\u{D7}",
        Key::Div => "\u{F7}",
        Key::Add => "+",
        Key::Sub => "\u{2212}",
        Key::Spc => "SPC",
        Key::Ans => "ANS",
        Key::Eq => "=",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twenty_six_distinct_keys() {
        for (i, a) in ALL_KEYS.iter().enumerate() {
            for b in &ALL_KEYS[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn shift_pairs_are_unique_and_never_on_shift() {
        for (i, p) in SHIFT_PAIRS.iter().enumerate() {
            assert_ne!(p.key, Key::Shift);
            assert!(SHIFT_PAIRS[i + 1..].iter().all(|q| q.key != p.key));
        }
    }

    #[test]
    fn operators_never_insert_a_paren() {
        for k in ALL_KEYS {
            for a in [Some(primary(k)), shifted(k)].into_iter().flatten() {
                if let Action::Insert(s) | Action::Operator(s) = a {
                    assert!(!s.contains('(') || k == Key::Open, "{k:?} inserts {s:?}");
                }
            }
        }
    }
}
