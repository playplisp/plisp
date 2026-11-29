//! The wire encoding of a command batch (S-204): what the main wasm sends to the AudioWorklet, and
//! what any host may use to carry commands as bytes. Contract: docs/CONTRACTS.md §19.11. Frozen and
//! complete (T0b).
//!
//! A batch is records back to back, at most `WIRE_BATCH_MAX` bytes. A record is the `at` byte
//! (`0x00` = `Now`; `0x01` + u64 LE = `Frame`), a command tag, then the tag's fixed payload (LE).

use crate::cmd::{At, Bus, Command, Output, PcmFlags, SystemSound, Timed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// `encode`: the output buffer cannot hold the next record.
    Full,
    /// `decode`: the record starting at byte `at` is cut off by the end of the batch.
    Short { at: usize },
    /// `decode`: the record starting at byte `at` has a bad `at` byte, an unknown tag, or an enum
    /// byte out of range.
    BadByte { at: usize },
}

const AT_NOW: u8 = 0x00;
const AT_FRAME: u8 = 0x01;

const TAG_REG: u8 = 0x01;
const TAG_BUS_GAIN: u8 = 0x02;
const TAG_PCM_DATA: u8 = 0x03;
const TAG_PCM_PLAY: u8 = 0x04;
const TAG_PCM_STOP: u8 = 0x05;
const TAG_SONG_DATA: u8 = 0x06;
const TAG_SONG_PLAY: u8 = 0x07;
const TAG_SONG_STOP: u8 = 0x08;
const TAG_SYSTEM: u8 = 0x09;
const TAG_SYSTEM_STOP: u8 = 0x0A;
const TAG_ALL_OFF: u8 = 0x0B;
const TAG_SFX_PLAY: u8 = 0x0C;
const TAG_HOST_MASTER: u8 = 0x80;
const TAG_HOST_OUTPUT: u8 = 0x81;

/// The payload length of each tag, or `None` for an unknown tag.
const fn payload_len(tag: u8) -> Option<usize> {
    Some(match tag {
        TAG_REG => 2,
        TAG_BUS_GAIN => 3,
        TAG_PCM_DATA | TAG_SONG_DATA => 19,
        TAG_PCM_PLAY => 10,
        TAG_PCM_STOP => 1,
        TAG_SONG_PLAY | TAG_SFX_PLAY => 2,
        TAG_SONG_STOP | TAG_SYSTEM_STOP | TAG_ALL_OFF => 0,
        TAG_SYSTEM => 2,
        TAG_HOST_MASTER => 2,
        TAG_HOST_OUTPUT => 1,
        _ => return None,
    })
}

/// The encoded size of one record.
pub const fn record_len(t: &Timed) -> usize {
    let at = match t.at {
        At::Now => 1,
        At::Frame(_) => 9,
    };
    let tag = tag_of(&t.cmd);
    let payload = match payload_len(tag) {
        Some(n) => n,
        None => 0,
    };
    at + 1 + payload
}

const fn tag_of(c: &Command) -> u8 {
    match c {
        Command::Reg { .. } => TAG_REG,
        Command::BusGain { .. } => TAG_BUS_GAIN,
        Command::PcmData { .. } => TAG_PCM_DATA,
        Command::PcmPlay { .. } => TAG_PCM_PLAY,
        Command::PcmStop { .. } => TAG_PCM_STOP,
        Command::SongData { .. } => TAG_SONG_DATA,
        Command::SongPlay { .. } => TAG_SONG_PLAY,
        Command::SongStop => TAG_SONG_STOP,
        Command::SfxPlay { .. } => TAG_SFX_PLAY,
        Command::System(_) => TAG_SYSTEM,
        Command::SystemStop => TAG_SYSTEM_STOP,
        Command::AllOff => TAG_ALL_OFF,
        Command::HostMaster { .. } => TAG_HOST_MASTER,
        Command::HostOutput(_) => TAG_HOST_OUTPUT,
    }
}

/// A cursor that writes into a slice that is known to be long enough.
struct Out<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl Out<'_> {
    fn u8(&mut self, v: u8) {
        self.buf[self.pos] = v;
        self.pos += 1;
    }

    fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }

    fn bytes(&mut self, v: &[u8]) {
        self.buf[self.pos..self.pos + v.len()].copy_from_slice(v);
        self.pos += v.len();
    }
}

/// Encodes `cmds` into `out`, back to back. Returns the bytes written, or `Full` if `out` cannot
/// hold every record (what was written before then is not meaningful).
pub fn encode(cmds: &[Timed], out: &mut [u8]) -> Result<usize, WireError> {
    let mut o = Out { buf: out, pos: 0 };
    for t in cmds {
        if o.buf.len() - o.pos < record_len(t) {
            return Err(WireError::Full);
        }
        match t.at {
            At::Now => o.u8(AT_NOW),
            At::Frame(n) => {
                o.u8(AT_FRAME);
                o.bytes(&n.to_le_bytes());
            }
        }
        o.u8(tag_of(&t.cmd));
        match t.cmd {
            Command::Reg { addr, value } => {
                o.u8(addr);
                o.u8(value);
            }
            Command::BusGain { bus, gain } => {
                o.u8(match bus {
                    Bus::Chip => 0,
                    Bus::Pcm => 1,
                    Bus::System => 2,
                });
                o.u16(gain);
            }
            Command::PcmData { offset, len, data } | Command::SongData { offset, len, data } => {
                o.u16(offset);
                o.u8(len);
                o.bytes(&data);
            }
            Command::PcmPlay {
                slot,
                start,
                len,
                rate_hz,
                flags,
                gain,
            } => {
                o.u8(slot);
                o.u16(start);
                o.u16(len);
                o.u16(rate_hz);
                o.u8(flags.0);
                o.u16(gain);
            }
            Command::PcmStop { slot } => o.u8(slot),
            Command::SongPlay { len } | Command::SfxPlay { len } => o.u16(len),
            Command::System(s) => match s {
                SystemSound::Click => {
                    o.u8(0);
                    o.u8(0);
                }
                SystemSound::Tone(k) => {
                    o.u8(1);
                    o.u8(k);
                }
            },
            Command::HostMaster { gain } => o.u16(gain),
            Command::HostOutput(out) => o.u8(match out {
                Output::Speaker => 0,
                Output::Headphones => 1,
            }),
            Command::SongStop | Command::SystemStop | Command::AllOff => {}
        }
    }
    Ok(o.pos)
}

/// Decodes `bytes` record by record. For each record it calls `f(record, end_offset)`, where
/// `end_offset` is the byte just past that record. If `f` returns `false`, decoding stops and that
/// record is not consumed. Returns the bytes consumed.
///
/// Decoding stops with an error at the first bad record; the records before it were already given
/// to `f` and stand. A `Tone` key above 25 and a data `len` above 16 decode; the engine rejects them.
pub fn decode(bytes: &[u8], mut f: impl FnMut(Timed, usize) -> bool) -> Result<usize, WireError> {
    let mut pos = 0;
    while pos < bytes.len() {
        let start = pos;
        let short = WireError::Short { at: start };
        let bad = WireError::BadByte { at: start };

        let at = match bytes[pos] {
            AT_NOW => {
                pos += 1;
                At::Now
            }
            AT_FRAME => {
                let b = bytes.get(pos + 1..pos + 9).ok_or(short)?;
                pos += 9;
                At::Frame(u64::from_le_bytes([
                    b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
                ]))
            }
            _ => return Err(bad),
        };

        let tag = *bytes.get(pos).ok_or(short)?;
        let n = payload_len(tag).ok_or(bad)?;
        let p = bytes.get(pos + 1..pos + 1 + n).ok_or(short)?;
        let end = pos + 1 + n;
        let u16_at = |i: usize| u16::from_le_bytes([p[i], p[i + 1]]);
        let data_at = |i: usize| {
            let mut d = [0u8; 16];
            d.copy_from_slice(&p[i..i + 16]);
            d
        };

        let cmd = match tag {
            TAG_REG => Command::Reg {
                addr: p[0],
                value: p[1],
            },
            TAG_BUS_GAIN => Command::BusGain {
                bus: match p[0] {
                    0 => Bus::Chip,
                    1 => Bus::Pcm,
                    2 => Bus::System,
                    _ => return Err(bad),
                },
                gain: u16_at(1),
            },
            TAG_PCM_DATA => Command::PcmData {
                offset: u16_at(0),
                len: p[2],
                data: data_at(3),
            },
            TAG_PCM_PLAY => Command::PcmPlay {
                slot: p[0],
                start: u16_at(1),
                len: u16_at(3),
                rate_hz: u16_at(5),
                flags: PcmFlags(p[7]),
                gain: u16_at(8),
            },
            TAG_PCM_STOP => Command::PcmStop { slot: p[0] },
            TAG_SONG_DATA => Command::SongData {
                offset: u16_at(0),
                len: p[2],
                data: data_at(3),
            },
            TAG_SONG_PLAY => Command::SongPlay { len: u16_at(0) },
            TAG_SONG_STOP => Command::SongStop,
            TAG_SFX_PLAY => Command::SfxPlay { len: u16_at(0) },
            TAG_SYSTEM => Command::System(match (p[0], p[1]) {
                (0, 0) => SystemSound::Click,
                (1, k) => SystemSound::Tone(k),
                _ => return Err(bad),
            }),
            TAG_SYSTEM_STOP => Command::SystemStop,
            TAG_ALL_OFF => Command::AllOff,
            TAG_HOST_MASTER => Command::HostMaster { gain: u16_at(0) },
            TAG_HOST_OUTPUT => Command::HostOutput(match p[0] {
                0 => Output::Speaker,
                1 => Output::Headphones,
                _ => return Err(bad),
            }),
            _ => return Err(bad),
        };

        if !f(Timed { at, cmd }, end) {
            return Ok(start);
        }
        pos = end;
    }
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WIRE_BATCH_MAX;

    fn data(seed: u8) -> [u8; 16] {
        core::array::from_fn(|i| seed.wrapping_add(i as u8 * 17))
    }

    /// One record of every command, both time stamps, and edge values.
    fn every_command() -> Vec<Timed> {
        let cmds = [
            Command::Reg {
                addr: 0x26,
                value: 0x80,
            },
            Command::Reg {
                addr: 0xFF,
                value: 0x00,
            },
            Command::BusGain {
                bus: Bus::Chip,
                gain: 0x8000,
            },
            Command::BusGain {
                bus: Bus::Pcm,
                gain: 0,
            },
            Command::BusGain {
                bus: Bus::System,
                gain: 0xFFFF,
            },
            Command::PcmData {
                offset: 8176,
                len: 16,
                data: data(3),
            },
            Command::PcmData {
                offset: 0,
                len: 200,
                data: data(9),
            },
            Command::PcmPlay {
                slot: 1,
                start: 0x1234,
                len: 0x0F00,
                rate_hz: 22_050,
                flags: PcmFlags(PcmFlags::LOOP | PcmFlags::LEFT),
                gain: 0x4000,
            },
            Command::PcmStop { slot: 0 },
            Command::SongData {
                offset: 4080,
                len: 16,
                data: data(200),
            },
            Command::SongPlay { len: 4096 },
            Command::SfxPlay { len: 300 },
            Command::SongStop,
            Command::System(SystemSound::Click),
            Command::System(SystemSound::Tone(25)),
            Command::System(SystemSound::Tone(200)),
            Command::SystemStop,
            Command::AllOff,
            Command::HostMaster { gain: 0x7FFF },
            Command::HostOutput(Output::Speaker),
            Command::HostOutput(Output::Headphones),
        ];
        let mut v = Vec::new();
        for (i, c) in cmds.into_iter().enumerate() {
            v.push(Timed::now(c));
            v.push(Timed::at(u64::MAX - i as u64, c));
        }
        v
    }

    fn decode_all(bytes: &[u8]) -> (Vec<Timed>, Result<usize, WireError>) {
        let mut got = Vec::new();
        let r = decode(bytes, |t, _| {
            got.push(t);
            true
        });
        (got, r)
    }

    #[test]
    fn every_command_round_trips() {
        let cmds = every_command();
        let mut buf = [0u8; WIRE_BATCH_MAX];
        let n = encode(&cmds, &mut buf).unwrap();
        assert_eq!(n, cmds.iter().map(record_len).sum::<usize>());
        let (got, r) = decode_all(&buf[..n]);
        assert_eq!(r, Ok(n));
        assert_eq!(got, cmds);
    }

    #[test]
    fn record_lengths_match_the_table() {
        assert_eq!(record_len(&Timed::now(Command::AllOff)), 2);
        assert_eq!(record_len(&Timed::at(0, Command::AllOff)), 10);
        assert_eq!(
            record_len(&Timed::now(Command::Reg { addr: 0, value: 0 })),
            4
        );
        let pcm = Command::PcmData {
            offset: 0,
            len: 0,
            data: [0; 16],
        };
        assert_eq!(record_len(&Timed::now(pcm)), 21);
        let play = Command::PcmPlay {
            slot: 0,
            start: 0,
            len: 0,
            rate_hz: 0,
            flags: PcmFlags(0),
            gain: 0,
        };
        assert_eq!(record_len(&Timed::now(play)), 12);
    }

    #[test]
    fn bytes_are_little_endian_as_documented() {
        let mut buf = [0u8; 32];
        let t = Timed::at(
            0x0102,
            Command::BusGain {
                bus: Bus::Pcm,
                gain: 0xABCD,
            },
        );
        let n = encode(&[t], &mut buf).unwrap();
        assert_eq!(
            &buf[..n],
            &[0x01, 0x02, 0x01, 0, 0, 0, 0, 0, 0, 0x02, 0x01, 0xCD, 0xAB]
        );
        let n = encode(
            &[Timed::now(Command::System(SystemSound::Tone(5)))],
            &mut buf,
        )
        .unwrap();
        assert_eq!(&buf[..n], &[0x00, 0x09, 0x01, 0x05]);
    }

    #[test]
    fn encode_reports_full() {
        let cmds = [
            Timed::now(Command::AllOff),
            Timed::now(Command::Reg { addr: 1, value: 2 }),
        ];
        let mut buf = [0u8; 5];
        assert_eq!(encode(&cmds, &mut buf), Err(WireError::Full));
        let mut buf = [0u8; 6];
        assert_eq!(encode(&cmds, &mut buf), Ok(6));
        assert_eq!(encode(&[], &mut []), Ok(0));
    }

    #[test]
    fn decode_stops_early_and_does_not_consume_the_refused_record() {
        let cmds = [
            Timed::now(Command::AllOff),
            Timed::now(Command::SongStop),
            Timed::now(Command::SystemStop),
        ];
        let mut buf = [0u8; 16];
        let n = encode(&cmds, &mut buf).unwrap();
        let mut ends = Vec::new();
        let r = decode(&buf[..n], |_, end| {
            ends.push(end);
            ends.len() < 2
        });
        assert_eq!(ends, [2, 4]);
        assert_eq!(
            r,
            Ok(2),
            "the second record was refused, so only the first is consumed"
        );
        // The rest decodes when pushed again.
        let (got, r) = decode_all(&buf[2..n]);
        assert_eq!(r, Ok(4));
        assert_eq!(got, cmds[1..]);
    }

    #[test]
    fn short_records() {
        let mut buf = [0u8; 64];
        let cmds = [
            Timed::now(Command::AllOff),
            Timed::at(
                9,
                Command::PcmData {
                    offset: 1,
                    len: 2,
                    data: [7; 16],
                },
            ),
        ];
        let n = encode(&cmds, &mut buf).unwrap();
        // Every cut inside the second record is Short at its start; the first record stands.
        for cut in 3..n {
            let (got, r) = decode_all(&buf[..cut]);
            assert_eq!(r, Err(WireError::Short { at: 2 }), "cut at {cut}");
            assert_eq!(got, cmds[..1]);
        }
        assert_eq!(decode_all(&buf[..2]).1, Ok(2));
        assert_eq!(decode_all(&[]).1, Ok(0));
    }

    #[test]
    fn bad_bytes() {
        let cases: &[(&[u8], &str)] = &[
            (&[0x02, 0x0B], "at byte other than 0 or 1"),
            (&[0xFF], "at byte 0xFF"),
            (&[0x00, 0x0D], "unknown tag after AllOff"),
            (&[0x00, 0x00], "tag 0"),
            (&[0x00, 0x7F], "unknown tag 0x7F"),
            (&[0x00, 0x82, 0x00], "unknown host tag"),
            (&[0x00, 0x02, 0x03, 0x00, 0x80], "bus 3"),
            (&[0x00, 0x81, 0x02], "output 2"),
            (&[0x00, 0x09, 0x02, 0x00], "sound 2"),
            (&[0x00, 0x09, 0x00, 0x01], "Click with key 1"),
        ];
        for (bytes, why) in cases {
            let mut batch = vec![0x00, 0x0B]; // a good AllOff first
            batch.extend_from_slice(bytes);
            let (got, r) = decode_all(&batch);
            assert_eq!(r, Err(WireError::BadByte { at: 2 }), "{why}");
            assert_eq!(
                got,
                [Timed::now(Command::AllOff)],
                "{why}: the record before stands"
            );
        }
    }

    #[test]
    fn out_of_range_values_the_engine_rejects_still_decode() {
        let (got, r) = decode_all(&[0x00, 0x09, 0x01, 26]);
        assert_eq!(r, Ok(4));
        assert_eq!(got, [Timed::now(Command::System(SystemSound::Tone(26)))]);
        let mut rec = vec![0x00, 0x03, 0x00, 0x00, 17];
        rec.extend_from_slice(&[0; 16]);
        let (got, r) = decode_all(&rec);
        assert_eq!(r, Ok(21));
        assert!(matches!(got[0].cmd, Command::PcmData { len: 17, .. }));
    }

    #[test]
    fn a_full_batch_of_the_smallest_records_fits() {
        let cmds = vec![Timed::now(Command::AllOff); WIRE_BATCH_MAX / 2];
        let mut buf = [0u8; WIRE_BATCH_MAX];
        assert_eq!(encode(&cmds, &mut buf), Ok(WIRE_BATCH_MAX));
        let (got, r) = decode_all(&buf);
        assert_eq!(r, Ok(WIRE_BATCH_MAX));
        assert_eq!(got.len(), WIRE_BATCH_MAX / 2);
    }
}
