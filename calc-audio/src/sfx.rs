//! The bank of named game sounds behind the `[:sfx id]` effect (`docs/design/clojure-apps.md`
//! §3.6). An app names a sound with a keyword, so it costs the app's heap nothing; the host turns
//! the name into a short SNG1 song (`docs/CONTRACTS.md` §19.10) for the song player. An id that is
//! not here makes no sound. No allocation: the song is built in a fixed buffer.

/// The most rows of a bank sound.
pub const SFX_ROWS: usize = 16;
/// Header, two instruments, one order entry, the rows.
const SFX_BYTES: usize = 12 + 8 + 1 + SFX_ROWS * 16;

/// A built sound: SNG1 bytes.
pub struct Sfx {
    buf: [u8; SFX_BYTES],
    len: usize,
}

impl Sfx {
    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

/// One sound as data. A row lasts `ticks` sixtieths of a second.
struct Def {
    id: &'static str,
    ticks: u8,
    /// The pulse's duty and length (NR11) and envelope (NR12).
    duty: u8,
    env: u8,
    /// The noise voice's envelope (NR42).
    noise_env: u8,
    /// (pulse note 1..=72 = C2..B7, noise byte NR43 + 1); 0 = nothing new, the last note goes on.
    /// Rows of zeros at the end give the last note time to fade.
    rows: &'static [(u8, u8)],
}

const D12: u8 = 0x00;
const D25: u8 = 0x40;
const D50: u8 = 0x80;
const O: (u8, u8) = (0, 0);

const fn p(note: u8) -> (u8, u8) {
    (note, 0)
}
const fn n(nr43: u8) -> (u8, u8) {
    (0, nr43 + 1)
}

// Notes: C4 = 25, C5 = 37, C6 = 49, C7 = 61.
static BANK: [Def; 19] = [
    Def {
        id: "click",
        ticks: 1,
        duty: D25,
        env: 0x81,
        noise_env: 0,
        rows: &[p(49), O],
    },
    Def {
        id: "start",
        ticks: 4,
        duty: D50,
        env: 0xA2,
        noise_env: 0,
        rows: &[p(37), p(41), p(44), O, O, O],
    },
    Def {
        id: "eat",
        ticks: 3,
        duty: D50,
        env: 0xA1,
        noise_env: 0,
        rows: &[p(44), p(51), O, O, O],
    },
    Def {
        id: "pick",
        ticks: 3,
        duty: D25,
        env: 0xA2,
        noise_env: 0,
        rows: &[p(49), p(53), p(56), O, O, O, O],
    },
    Def {
        id: "point",
        ticks: 4,
        duty: D50,
        env: 0xA2,
        noise_env: 0,
        rows: &[p(48), p(53), O, O, O, O],
    },
    Def {
        id: "level",
        ticks: 5,
        duty: D50,
        env: 0xA3,
        noise_env: 0,
        rows: &[p(37), p(41), p(44), p(49), O, O, O, O],
    },
    Def {
        id: "flap",
        ticks: 2,
        duty: D12,
        env: 0x61,
        noise_env: 0x31,
        rows: &[(27, 0x35), p(32), O, O, O],
    },
    Def {
        id: "hop",
        ticks: 2,
        duty: D25,
        env: 0x81,
        noise_env: 0,
        rows: &[p(30), p(35), p(40), O, O, O],
    },
    Def {
        id: "hit",
        ticks: 3,
        duty: D50,
        env: 0xA1,
        noise_env: 0,
        rows: &[p(37), O, O, O],
    },
    Def {
        id: "wall",
        ticks: 3,
        duty: D50,
        env: 0x71,
        noise_env: 0,
        rows: &[p(25), O, O, O],
    },
    Def {
        id: "whiff",
        ticks: 3,
        duty: D50,
        env: 0,
        noise_env: 0x51,
        rows: &[n(0x32), n(0x22), O, O],
    },
    Def {
        id: "hurt",
        ticks: 4,
        duty: D50,
        env: 0xA2,
        noise_env: 0x92,
        rows: &[(25, 0x56), p(20), O, O, O, O],
    },
    Def {
        id: "crash",
        ticks: 6,
        duty: D50,
        env: 0x93,
        noise_env: 0xC4,
        rows: &[(13, 0x66), n(0x67), O, O, O, O, O, O, O, O],
    },
    Def {
        id: "die",
        ticks: 6,
        duty: D50,
        env: 0xA3,
        noise_env: 0,
        rows: &[p(32), p(29), p(25), p(20), O, O, O, O],
    },
    Def {
        id: "win",
        ticks: 6,
        duty: D50,
        env: 0xA3,
        noise_env: 0,
        rows: &[p(37), p(37), p(41), p(44), p(49), O, O, O, O],
    },
    Def {
        id: "lose",
        ticks: 8,
        duty: D50,
        env: 0xA3,
        noise_env: 0,
        rows: &[p(32), p(28), p(25), O, O, O, O],
    },
    Def {
        id: "tie",
        ticks: 6,
        duty: D25,
        env: 0xA2,
        noise_env: 0,
        rows: &[p(37), p(37), O, O, O],
    },
    Def {
        id: "ping",
        ticks: 4,
        duty: D50,
        env: 0xB5,
        noise_env: 0,
        rows: &[p(56), O, O, O, O, O, O, O, O, O, O, O],
    },
    Def {
        id: "chirp",
        ticks: 2,
        duty: D25,
        env: 0x91,
        noise_env: 0,
        rows: &[p(56), p(60), p(58), O, O, O],
    },
];

/// The song of sound `id`, or `None` when the bank has no such sound.
pub fn song(id: &str) -> Option<Sfx> {
    let d = BANK.iter().find(|d| d.id == id)?;
    let mut s = Sfx {
        buf: [0; SFX_BYTES],
        len: 12 + 8 + 1 + d.rows.len() * 16,
    };
    let b = &mut s.buf;
    b[..4].copy_from_slice(b"SNG1");
    // version, ticks per row, rows, patterns, order length, stop at the end, instruments, writes
    b[4..12].copy_from_slice(&[1, d.ticks, d.rows.len() as u8, 1, 1, 0xFF, 2, 0]);
    b[12..20].copy_from_slice(&[d.duty, d.env, 3, 0, 0, d.noise_env, 3, 0]);
    // b[20] = order: pattern 0
    for (row, (pulse, noise)) in b[21..].chunks_mut(16).zip(d.rows) {
        if *pulse != 0 {
            (row[0], row[1]) = (*pulse, 1);
        }
        if *noise != 0 {
            (row[12], row[13]) = (*noise, 2);
        }
    }
    Some(s)
}

/// Every id of the bank (tests, tools).
pub fn ids() -> impl Iterator<Item = &'static str> {
    BANK.iter().map(|d| d.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Engine, Timed};

    /// Every sound plays through the engine: it is heard, it ends within 2 s, and it ends silent.
    #[test]
    fn every_sound_is_heard_and_ends() {
        for id in ids() {
            let s = song(id).unwrap();
            let mut e = Engine::new(48_000);
            for (addr, value) in [(0x26, 0x80), (0x24, 0x77), (0x25, 0xFF)] {
                e.push(Timed::now(Command::Reg { addr, value })).unwrap();
            }
            for (i, c) in s.bytes().chunks(16).enumerate() {
                let mut data = [0; 16];
                data[..c.len()].copy_from_slice(c);
                e.push(Timed::now(Command::SongData {
                    offset: (i * 16) as u16,
                    len: c.len() as u8,
                    data,
                }))
                .unwrap();
            }
            let len = s.bytes().len() as u16;
            e.push(Timed::now(Command::SongPlay { len })).unwrap();
            let mut peak = 0;
            let mut last = 0;
            let mut buf = [0i16; 2 * 480];
            for t in 0..200 {
                e.render(&mut buf);
                let p = buf.iter().map(|x| i32::from(*x).abs()).max().unwrap();
                peak = peak.max(p);
                if p > 64 {
                    last = t;
                }
            }
            assert_eq!(e.stats().rejected, 0, "{id}");
            assert!(peak > 1000, "{id}: peak {peak}");
            assert!(last < 100, "{id}: still heard after {last} x 10 ms");
        }
    }

    #[test]
    fn an_unknown_sound_is_none() {
        assert!(song("no-such-sound").is_none());
    }
}
