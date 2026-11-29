//! The `fw1-savestorm` test build (PPL1-T2, `docs/plans/fw1-prep.md` §2): the target-independent
//! part, so the host tests cover it. Pure functions, no I/O. The firmware loop that uses them is
//! `main.rs` (`savestorm_run`, only with `--features fw1-savestorm`).
//!
//! * The state of counter `n` is `n` (4 bytes, little endian) then filler. Its size follows the
//!   cycle `SIZES` by `n`, so the saves stay in one sector, cross blocks.
//! * Every serial line of §2 is made here, with its `\r\n`. A crc is the CRC-32 (IEEE,
//!   `store::crc32`) of the whole state, 8 lowercase hex digits.
//! * `weak_count` is the `k` of `WEAK <k> <m> <len>` (CADR-0059 decision 4). The firmware
//!   counts a re-read that fails (a flash read error) as a read that differs: it gives an
//!   empty buffer, which never equals the accepted bytes.
extern crate alloc;

use crate::store::crc32;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The state sizes, in the order of the counter: `n` = 1 is 300 B, 2 is 3 500 B, 3 is 10 000 B,
/// 4 is 300 B again.
pub const SIZES: [usize; 3] = [300, 3_500, 10_000];
/// How many times the weak-bit check reads the accepted record again (the `m` of `WEAK`).
pub const WEAK_READS: u32 = 8;
/// One save starts about this often (ms).
pub const SAVE_PERIOD_MS: u64 = 200;

/// Bytes in the state of counter `n`.
pub fn state_len(n: u32) -> usize {
    SIZES[(n.wrapping_sub(1) % SIZES.len() as u32) as usize]
}

/// The state of counter `n`: `n` little endian, then filler that depends on `n` and on the
/// position (so two states of the same size differ, and a shifted copy does not match).
pub fn state(n: u32) -> Vec<u8> {
    let len = state_len(n);
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(&n.to_le_bytes());
    out.extend((4..len).map(|i| (i as u32).wrapping_mul(31).wrapping_add(n) as u8 ^ 0x5A));
    out
}

/// CRC-32 (IEEE, `store::crc32`) of the whole state.
pub fn state_crc(state: &[u8]) -> u32 {
    crc32(&[state])
}

/// The counter a loaded state carries: its first 4 bytes, little endian. `None` when the state
/// is shorter than 4 bytes (it is not a save-storm state).
pub fn counter(state: &[u8]) -> Option<u32> {
    let b = state.get(..4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The loaded state is exactly the state of the counter it carries (not a state from another
/// build, and not damaged).
pub fn is_storm_state(state: &[u8]) -> bool {
    counter(state).is_some_and(|n| self::state(n) == state)
}

/// The first counter to save: one more than the restored counter, or 1 after `LOAD none`.
/// Counters are never 0, so `u32::MAX` is followed by 1.
pub fn next_n(restored: Option<u32>) -> u32 {
    match restored {
        None => 1,
        Some(n) => n.wrapping_add(1).max(1),
    }
}

/// `k` of the weak-bit check: how many of the `reads` differ, in any byte (or in length), from
/// the bytes the load accepted. One read counts at most once.
pub fn weak_count<R: AsRef<[u8]>>(accepted: &[u8], reads: impl IntoIterator<Item = R>) -> u32 {
    reads.into_iter().filter(|r| r.as_ref() != accepted).count() as u32
}

pub fn line_boot() -> String {
    String::from("BOOT\r\n")
}

pub fn line_crash(kind: &str) -> String {
    format!("CRASH {kind}\r\n")
}

pub fn line_load_none() -> String {
    String::from("LOAD none\r\n")
}

pub fn line_load(n: u32, crc: u32) -> String {
    format!("LOAD {n} {crc:08x}\r\n")
}

pub fn line_save_start(n: u32) -> String {
    format!("SAVE+ {n}\r\n")
}

pub fn line_save_ok(n: u32, crc: u32) -> String {
    format!("SAVE {n} {crc:08x}\r\n")
}

pub fn line_save_err(n: u32) -> String {
    format!("SAVE! {n}\r\n")
}

pub fn line_weak(k: u32, m: u32, len: usize) -> String {
    format!("WEAK {k} {m} {len}\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn sizes_follow_the_cycle_from_n_1() {
        let want = [300, 3_500, 10_000, 300, 3_500, 10_000, 300];
        for (i, w) in want.iter().enumerate() {
            let n = i as u32 + 1;
            assert_eq!(state_len(n), *w, "n {n}");
            assert_eq!(state(n).len(), *w, "n {n}");
        }
        assert_eq!(state_len(u32::MAX), SIZES[((u32::MAX - 1) % 3) as usize]);
        assert_eq!(state_len(0), 300, "never used, but no panic");
    }

    #[test]
    fn the_counter_round_trips_across_the_cycle() {
        for n in (1..=40).chain([255, 256, 65_536, 0x0102_0304, u32::MAX - 1, u32::MAX]) {
            let s = state(n);
            assert_eq!(&s[..4], &n.to_le_bytes(), "n {n}");
            assert_eq!(counter(&s), Some(n), "n {n}");
            assert!(is_storm_state(&s), "n {n}");
        }
    }

    #[test]
    fn states_differ_and_damage_is_seen() {
        // Same size (n and n + 3), different filler.
        assert_ne!(state(1)[4..], state(4)[4..]);
        assert_ne!(state_crc(&state(1)), state_crc(&state(4)));
        let mut s = state(5);
        *s.last_mut().unwrap() ^= 1;
        assert_eq!(counter(&s), Some(5));
        assert!(!is_storm_state(&s));
        let mut s = state(5);
        s.pop();
        assert!(!is_storm_state(&s), "short");
        assert_eq!(counter(b"abc"), None);
        assert!(!is_storm_state(b"abc"));
        assert!(!is_storm_state(b"{:ans 3}"), "an editor snapshot");
    }

    #[test]
    fn crc_is_ieee_over_the_whole_state() {
        assert_eq!(state_crc(b"123456789"), 0xCBF4_3926);
        let s = state(2);
        assert_eq!(state_crc(&s), crc32(&[&s[..100], &s[100..]]));
    }

    #[test]
    fn next_n_rules() {
        assert_eq!(next_n(None), 1);
        assert_eq!(next_n(Some(1)), 2);
        assert_eq!(next_n(Some(41)), 42);
        assert_eq!(next_n(Some(0)), 1);
        assert_eq!(next_n(Some(u32::MAX)), 1, "never 0");
    }

    #[test]
    fn every_line_byte_for_byte() {
        assert_eq!(line_boot().as_bytes(), b"BOOT\r\n");
        assert_eq!(line_crash("hardfault").as_bytes(), b"CRASH hardfault\r\n");
        assert_eq!(line_load_none().as_bytes(), b"LOAD none\r\n");
        assert_eq!(line_load(7, 0x9a).as_bytes(), b"LOAD 7 0000009a\r\n");
        assert_eq!(
            line_load(u32::MAX, 0xDEAD_BEEF).as_bytes(),
            b"LOAD 4294967295 deadbeef\r\n"
        );
        assert_eq!(line_save_start(1).as_bytes(), b"SAVE+ 1\r\n");
        assert_eq!(line_save_start(123_456).as_bytes(), b"SAVE+ 123456\r\n");
        assert_eq!(line_save_ok(2, 0).as_bytes(), b"SAVE 2 00000000\r\n");
        assert_eq!(
            line_save_ok(3, 0xCBF4_3926).as_bytes(),
            b"SAVE 3 cbf43926\r\n"
        );
        assert_eq!(line_save_err(4).as_bytes(), b"SAVE! 4\r\n");
        assert_eq!(line_weak(0, 8, 10_022).as_bytes(), b"WEAK 0 8 10022\r\n");
        assert_eq!(line_weak(3, 8, 322).as_bytes(), b"WEAK 3 8 322\r\n");
    }

    #[test]
    fn weak_count_counts_reads_that_differ() {
        let acc = vec![1u8, 2, 3, 4];
        let same = vec![acc.clone(); 8];
        assert_eq!(weak_count(&acc, &same), 0, "all equal");
        assert_eq!(weak_count(&acc, Vec::<Vec<u8>>::new()), 0, "no reads");
        let mut reads = same.clone();
        reads[2][3] ^= 0x10;
        assert_eq!(weak_count(&acc, &reads), 1);
        reads[5][0] ^= 0x01;
        assert_eq!(weak_count(&acc, &reads), 2, "counts per read");
        // Many differing bytes in one read count once.
        let mut reads = same.clone();
        reads[0] = vec![0xFF; 4];
        assert_eq!(weak_count(&acc, &reads), 1);
        // A short or long read differs.
        let reads = [vec![1u8, 2, 3], vec![1, 2, 3, 4, 5], acc.clone()];
        assert_eq!(weak_count(&acc, &reads), 2);
        let all: Vec<Vec<u8>> = (0..8).map(|i| vec![i, 0, 0, 0]).collect();
        assert_eq!(weak_count(&acc, &all), 8);
    }
}
