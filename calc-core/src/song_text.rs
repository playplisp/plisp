//! A song as text (`[:chip/song "..."]`, `docs/design/game-macros.md` §3.2): words an app keeps in a
//! string, which costs its heap about a tenth of the same song as a vector of numbers. The host
//! reads it once, when the app plays it, into SNG1 bytes (`docs/CONTRACTS.md` §19.10).
//!
//! ```text
//! tempo=128 step=16 loop
//! pulse1: duty=25 vol=9 decay=5 E5 _ _ A5 -
//! pulse2: vol=8 A2 - A2 A3
//! noise: K - H - S - H -
//! ```
//!
//! Words: a note (`C2` to `B7`, `F#4`, `Bb3`), `-` a rest, `_` the note before goes on. On `noise`:
//! `K` kick, `S` snare, `H` hat, `O` open hat. `tempo` is in quarter notes a minute, `step` the
//! words in a whole note. `vol` is 0 to 15, `decay` 0 (steady) to 7 (slow), `duty` 12, 25, 50 or 75.
//! The song is as long as its longest voice; a shorter voice repeats, so drums are one bar.
use crate::expand::note_number;
use alloc::vec;
use alloc::vec::Vec;

/// The most bytes of a song: song memory less the part sound effects use (§19.10).
pub const MAX_SONG: usize = 3584;

const VOICES: [&str; 4] = ["pulse1:", "pulse2:", "wave:", "noise:"];
/// (word, NR43, NR42): the drums, instruments 5 to 8.
const DRUMS: [(&str, u8, u8); 4] = [
    ("K", 0x66, 0xC1),
    ("S", 0x44, 0xA1),
    ("H", 0x11, 0x51),
    ("O", 0x11, 0x63),
];

/// The song's SNG1 bytes, or what is wrong with it.
pub fn bytes(text: &str) -> Result<Vec<u8>, &'static str> {
    let (mut tempo, mut step, mut looped) = (120u32, 8u32, false);
    // duty/length, envelope of each voice's instrument (wave: NR32).
    let mut inst: [(u8, u8); 4] = [(0x80, 0xF0), (0x80, 0xF0), (0, 0x20), (0, 0xF0)];
    let mut rows: [Vec<(u8, u8)>; 4] = Default::default();
    let mut voice = None;
    for w in text.split_whitespace() {
        if let Some(v) = VOICES.iter().position(|n| *n == w) {
            voice = Some(v);
            continue;
        }
        if let Some((k, n)) = w.split_once('=') {
            let n: u32 = n.parse().map_err(|_| "song: an option needs a number")?;
            match (k, voice) {
                ("tempo", None) if (20..=960).contains(&n) => tempo = n,
                ("step", None) if (1..=64).contains(&n) => step = n,
                ("duty", Some(v @ (0 | 1))) => {
                    inst[v].0 = match n {
                        12 => 0x00,
                        25 => 0x40,
                        50 => 0x80,
                        75 => 0xC0,
                        _ => return Err("song: duty is 12, 25, 50 or 75"),
                    }
                }
                ("vol", Some(v @ (0 | 1))) if n <= 15 => {
                    inst[v].1 = (inst[v].1 & 7) | (n as u8) << 4
                }
                ("decay", Some(v @ (0 | 1))) if n <= 7 => {
                    inst[v].1 = (inst[v].1 & 0xF0) | n as u8
                }
                _ => return Err("song: bad option"),
            }
            continue;
        }
        let Some(v) = voice else {
            if w == "loop" {
                looped = true;
                continue;
            }
            return Err("song: a voice comes first, like pulse1:");
        };
        let cell = match w {
            "-" => (0, 0xFF),
            "_" => (0, 0),
            _ if v == 3 => {
                let i = DRUMS.iter().position(|d| d.0 == w);
                let i = i.ok_or("song: drums are K S H O")?;
                (DRUMS[i].1 + 1, 5 + i as u8)
            }
            _ => match note_number(w) {
                Some(Ok(n)) => (n, v as u8 + 1),
                _ => return Err("song: not a note from C2 to B7"),
            },
        };
        rows[v].push(cell);
    }
    let len = rows.iter().map(Vec::len).max().unwrap_or(0);
    if len == 0 {
        return Err("song: no notes");
    }
    // A step in 1/60 s ticks, rounded.
    let ticks = (14_400 + tempo * step / 2) / (tempo * step);
    if !(1..=32).contains(&ticks) {
        return Err("song: a step lasts 1 to 32 ticks of 1/60 s");
    }
    let per = (1..=len.min(64))
        .rev()
        .find(|r| len % r == 0 && len / r <= 128)
        .ok_or("song: too long")?;
    let patterns = len / per;
    // Tick-0 writes for the wave voice: a triangle, and full level.
    let writes = if rows[2].is_empty() { 0 } else { 17 };
    let head = 12 + 4 * 8 + patterns;
    let size = head + len * 16 + writes * 6;
    if size > MAX_SONG {
        return Err("song: too long");
    }
    let mut out = vec![0u8; size];
    out[..4].copy_from_slice(b"SNG1");
    out[4..12].copy_from_slice(&[
        1,
        ticks as u8,
        per as u8,
        patterns as u8,
        patterns as u8,
        if looped { 0 } else { 0xFF },
        8,
        writes as u8,
    ]);
    for i in 0..8 {
        let (a, b) = if i < 4 { inst[i] } else { (0, DRUMS[i - 4].2) };
        out[12 + 4 * i..16 + 4 * i].copy_from_slice(&[a, b, 3, 0]);
    }
    for p in 0..patterns {
        out[44 + p] = p as u8;
    }
    for r in 0..len {
        for (v, cells) in rows.iter().enumerate() {
            if cells.is_empty() {
                continue;
            }
            let (note, i) = cells[r % cells.len()];
            let at = head + 16 * r + 4 * v;
            (out[at], out[at + 1]) = (note, i);
        }
    }
    if writes > 0 {
        // The wave RAM takes writes while the voice is off; NR30 comes first.
        for k in 0..17usize {
            let (addr, value) = if k == 0 {
                (0x1A, 0)
            } else {
                let tri = |n: usize| if n < 16 { n as u8 } else { 31 - n as u8 };
                let i = 2 * (k - 1);
                (0x30 + (k - 1) as u8, tri(i) << 4 | tri(i + 1))
            };
            let at = head + len * 16 + 6 * k;
            (out[at + 4], out[at + 5]) = (addr, value);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_song_text_becomes_sng1() {
        let b = bytes("tempo=128 step=16 loop pulse1: vol=9 decay=5 C2 _ - C3 noise: K H").unwrap();
        assert_eq!(&b[..12], b"SNG1\x01\x07\x04\x01\x01\x00\x08\x00");
        assert_eq!(&b[12..16], &[0x80, 0x95, 3, 0]);
        let row = |r: usize| &b[45 + 16 * r..61 + 16 * r];
        assert_eq!(&row(0)[..2], &[1, 1]);
        assert_eq!(&row(1)[..2], &[0, 0]);
        assert_eq!(&row(2)[..2], &[0, 0xFF]);
        assert_eq!(&row(3)[..2], &[13, 1]);
        // The shorter drums repeat.
        assert_eq!(&row(0)[12..14], &[0x67, 5]);
        assert_eq!(&row(3)[12..14], &[0x12, 7]);
    }

    #[test]
    fn mistakes_are_refused() {
        for t in [
            "",
            "C4",
            "pulse1: H4",
            "pulse1: C9",
            "noise: C4",
            "tempo=x pulse1: C4",
            "pulse1: vol=16 C4",
            "tempo=0 pulse1: C4",
            "step=0 pulse1: C4",
            "pulse1:",
            "tempo=960 step=64 pulse1: C4",
        ] {
            assert!(bytes(t).is_err(), "{t}");
        }
        assert!(bytes(&alloc::format!("pulse1:{}", " C4".repeat(250))).is_err());
        assert!(bytes("wave: C3 _ -").is_ok());
    }
}
