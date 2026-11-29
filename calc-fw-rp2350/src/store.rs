//! The envelope: saved state plus system preferences in ONE record (docs/CONTRACTS.md §14.7).
//!
//! Every record carries the preferences, then the editor's snapshot bytes. A preference change
//! rewrites the record with the old state kept; a state save rewrites it with the current
//! preferences. So the newest good record always holds a consistent pair. The store that keeps the
//! records is `lstore.rs` (littlefs2, CADR-0040).
//!
//! Envelope (`ENVELOPE_TAG`, count, then `count` x (key length, key, value u32 little endian),
//! then the state bytes to the end of the record):
//!
//! | off | size | field                                  |
//! |-----|------|----------------------------------------|
//! | 0   | 1    | `ENVELOPE_TAG` (0xE1)                  |
//! | 1   | 1    | n, the number of preferences           |
//! | 2   | ...  | n x { klen u8, key bytes, value u32 }  |
//! | ... | rest | the editor snapshot (may be empty)     |
//!
//! A record whose first byte is not the tag is a record from before preferences existed: it is
//! all state, with no preferences (editor snapshots start with text).
extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

pub const ENVELOPE_TAG: u8 = 0xE1;
pub const MAX_PREFS: usize = 16;
pub const MAX_KEY_LEN: usize = 32;
/// The most the envelope adds to a record; `lstore::MAX_PAYLOAD` leaves 1 KB for it.
pub const ENVELOPE_OVERHEAD_MAX: usize = 2 + MAX_PREFS * (1 + MAX_KEY_LEN + 4);
const _: () = assert!(ENVELOPE_OVERHEAD_MAX <= 1024);

pub type Prefs = BTreeMap<String, u32>;

/// Why a store call did not save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreError {
    /// The record would be over `lstore::MAX_PAYLOAD`.
    TooLarge,
    /// A new preference would be number `MAX_PREFS + 1`.
    TooManyPrefs,
    /// A key longer than `MAX_KEY_LEN` bytes.
    KeyTooLong,
    Flash,
}

/// CRC-32 (IEEE, reflected), one part at a time: start from `CRC_START`, end with `!crc`.
pub const CRC_START: u32 = !0;
pub fn crc_update(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    c
}

pub fn crc32(parts: &[&[u8]]) -> u32 {
    !parts.iter().fold(CRC_START, |c, p| crc_update(c, p))
}

pub fn encode(prefs: &Prefs, state: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + state.len() + prefs.len() * 20);
    out.push(ENVELOPE_TAG);
    out.push(prefs.len().min(MAX_PREFS) as u8);
    for (k, v) in prefs.iter().take(MAX_PREFS) {
        out.push(k.len() as u8);
        out.extend_from_slice(k.as_bytes());
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(state);
    out
}

/// The preferences and the state bytes of a record. `None` when the record claims to be an
/// envelope but is malformed (then neither part is trusted).
pub fn decode(bytes: &[u8]) -> Option<(Prefs, &[u8])> {
    if bytes.first() != Some(&ENVELOPE_TAG) {
        return Some((Prefs::new(), bytes));
    }
    let n = *bytes.get(1)? as usize;
    if n > MAX_PREFS {
        return None;
    }
    let mut at = 2;
    let mut prefs = Prefs::new();
    for _ in 0..n {
        let klen = *bytes.get(at)? as usize;
        if klen > MAX_KEY_LEN {
            return None;
        }
        let key = core::str::from_utf8(bytes.get(at + 1..at + 1 + klen)?).ok()?;
        let vat = at + 1 + klen;
        let v = bytes.get(vat..vat + 4)?;
        prefs.insert(
            String::from(key),
            u32::from_le_bytes([v[0], v[1], v[2], v[3]]),
        );
        at = vat + 4;
    }
    Some((prefs, &bytes[at..]))
}

/// The read-twice repair in the firmware's store (CADR-0059 decision 2): `false` until FW-1
/// measures weak bits on real flash (the WEAK line of the save-storm build; ASK-0066). The
/// measured effect of both: `docs/workstreams/WS-FW/store-1-memo.md` §14.
pub const RELEASE_READ_TWICE: bool = false;

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs(pairs: &[(&str, u32)]) -> Prefs {
        pairs.iter().map(|(k, v)| (String::from(*k), *v)).collect()
    }

    #[test]
    fn envelope_round_trips() {
        let p = prefs(&[("menu_line_style", 3), ("a", u32::MAX)]);
        let bytes = encode(&p, b"state bytes");
        assert_eq!(decode(&bytes), Some((p, &b"state bytes"[..])));
        let empty = encode(&Prefs::new(), &[]);
        assert_eq!(decode(&empty), Some((Prefs::new(), &[][..])));
    }

    #[test]
    fn a_record_without_the_tag_is_all_state() {
        assert_eq!(decode(b"{:ans 3}"), Some((Prefs::new(), &b"{:ans 3}"[..])));
        assert_eq!(decode(b""), Some((Prefs::new(), &[][..])));
    }

    #[test]
    fn a_malformed_envelope_is_refused_whole() {
        let p = prefs(&[("menu_line_style", 3), ("b", 9)]);
        let bytes = encode(&p, b"");
        for cut in 0..bytes.len() {
            assert_eq!(
                decode(&bytes[..cut]),
                if cut == 0 {
                    Some((Prefs::new(), &[][..]))
                } else {
                    None
                },
                "cut {cut}"
            );
        }
        assert!(decode(&[ENVELOPE_TAG, (MAX_PREFS + 1) as u8]).is_none());
        assert!(decode(&[ENVELOPE_TAG, 1, (MAX_KEY_LEN + 1) as u8]).is_none());
        assert!(
            decode(&[ENVELOPE_TAG, 1, 1, 0xFF, 0, 0, 0, 0, 0]).is_none(),
            "key not UTF-8"
        );
    }

    #[test]
    fn the_overhead_budget_holds_for_a_full_envelope() {
        let mut p = Prefs::new();
        for i in 0..MAX_PREFS {
            p.insert(
                alloc::format!("{:0>width$}", i, width = MAX_KEY_LEN),
                i as u32,
            );
        }
        let bytes = encode(&p, &[]);
        assert_eq!(bytes.len(), ENVELOPE_OVERHEAD_MAX);
    }
}
