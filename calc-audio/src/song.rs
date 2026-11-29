//! The song player and the decoder of the song format (S-209). Contract: docs/CONTRACTS.md §19.10.
//! Owner: T7 (lane A4).
//!
//! The song stays in song memory as bytes. `play` only checks it and records where each section
//! starts; every row, instrument and write is read from `mem` when it is due, so nothing is
//! decoded into a second copy and nothing allocates.
//!
//! Choices where §19.10 is silent (also in docs/design/sound-divergences.md, clean rules):
//! - Writes at a tick run before that tick's row, so a tick-0 write can power the chip first.
//! - A row that ends the song plays its full length; then the four voices stop.
//! - A note on a voice with no instrument chosen yet uses duty 50 %, volume 15, both sides.
//! - Instrument 0xFF is a note off; a note byte on the same cell is ignored.
//! - Notes above 72 on a tonal voice, and instrument numbers above `n_instruments`, are ignored.
//! - A slide acts on every tick of a row except the first; it never sets the trigger bit.
//! - Effect 0x0C acts on a triggering cell only (an envelope write changes nothing until a trigger).
//! - Effect 0x0F accepts any non-zero `param` (the header limit of 32 is not applied to it).

use crate::{SFX_BASE, SONG_BYTES};
use crate::apu::Apu;

/// Why a song was refused (§19.10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongError {
    /// Not "SNG1".
    Magic,
    /// Not version 1.
    Version,
    /// A header field outside its range.
    Range,
    /// A section ends past `len` or past `SONG_BYTES`.
    Length,
    /// An order entry ≥ `n_patterns`, or `loop_order` ≥ `order_len` and not 0xFF.
    Order,
}

const HEADER: usize = 12;
const NO_PERIOD: u16 = u16::MAX;

/// Period of notes 1..=72 (C2..B7) for the pulse voices: `2048 - round(131072 / f)`.
const PULSE_PERIOD: [u16; 72] = [
    44, 157, 263, 363, 457, 547, 631, 711, 786, 856, 923, 986, 1046, 1102, 1155, 1205, 1253, 1297,
    1339, 1379, 1417, 1452, 1486, 1517, 1547, 1575, 1602, 1627, 1650, 1673, 1694, 1714, 1732, 1750,
    1767, 1783, 1798, 1812, 1825, 1837, 1849, 1860, 1871, 1881, 1890, 1899, 1907, 1915, 1923, 1930,
    1936, 1943, 1949, 1954, 1959, 1964, 1969, 1974, 1978, 1982, 1985, 1989, 1992, 1995, 1998, 2001,
    2004, 2006, 2009, 2011, 2013, 2015,
];

/// The same notes for the wave voice, whose period sounds an octave lower: `2048 - round(65536 / f)`.
const WAVE_PERIOD: [u16; 72] = [
    1046, 1102, 1155, 1205, 1253, 1297, 1339, 1379, 1417, 1452, 1486, 1517, 1547, 1575, 1602, 1627,
    1650, 1673, 1694, 1714, 1732, 1750, 1767, 1783, 1798, 1812, 1825, 1837, 1849, 1860, 1871, 1881,
    1890, 1899, 1907, 1915, 1923, 1930, 1936, 1943, 1949, 1954, 1959, 1964, 1969, 1974, 1978, 1982,
    1985, 1989, 1992, 1995, 1998, 2001, 2004, 2006, 2009, 2011, 2013, 2015, 2017, 2018, 2020, 2022,
    2023, 2025, 2026, 2027, 2028, 2029, 2030, 2031,
];

/// Register of voice `v` = `BASE[v] + n` for NRx`n` (pulse 2 and noise have no NRx0).
const BASE: [u8; 4] = [0x10, 0x15, 0x1A, 0x1F];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongPlayer {
    mem: [u8; SONG_BYTES],
    song: Track,
    /// A sound effect: a second song, kept at `SFX_BASE`, that takes the voices it triggers from
    /// the song until it ends (§19.10).
    sfx: Track,
    /// The voices the effect holds, as bits.
    held: u8,
}

/// Where one song is: its sections, its position and its voices. The bytes stay in song memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Track {
    /// Where the song's bytes start in song memory.
    base: u16,
    playing: bool,
    // Header, as validated by `play`.
    ticks_per_row: u8,
    rows: u8,
    n_instruments: u8,
    n_patterns: u8,
    n_writes: u8,
    order_len: u8,
    loop_order: u8,
    off_order: u16,
    off_patterns: u16,
    off_writes: u16,
    // Position.
    order_pos: u8,
    row: u8,
    tick_in_row: u8,
    tick: u32,
    looped: bool,
    /// Output frames left before the next tick.
    countdown: u32,
    /// Carried remainder of `rate / 60`, in sixtieths of a frame.
    rem: u32,
    // Per voice.
    instrument: [u8; 4],
    effect: [u8; 4],
    param: [u8; 4],
    period: [u16; 4],
    len_bit: [u8; 4],
}

impl Default for SongPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl SongPlayer {
    pub const fn new() -> SongPlayer {
        SongPlayer {
            mem: [0; SONG_BYTES],
            song: Track::new(),
            sfx: Track::new(),
            held: 0,
        }
    }

    /// Copy `data` into song memory at `offset`. `false` = it would pass `SONG_BYTES`.
    pub fn load(&mut self, offset: u16, data: &[u8]) -> bool {
        let start = usize::from(offset);
        match start.checked_add(data.len()) {
            Some(end) if end <= SONG_BYTES => {
                self.mem[start..end].copy_from_slice(data);
                true
            }
            _ => false,
        }
    }

    /// Decode song memory `[0, len)` and start it. A refused song changes nothing.
    pub fn play(&mut self, len: u16, _apu: &mut Apu) -> Result<(), SongError> {
        self.song = Track::start(&self.mem, 0, len)?;
        Ok(())
    }

    /// Decode song memory `[SFX_BASE, SFX_BASE + len)` and start it over the song, in place of the
    /// effect that plays now. A refused one changes nothing.
    pub fn play_sfx(&mut self, len: u16, apu: &mut Apu) -> Result<(), SongError> {
        let t = Track::start(&self.mem, SFX_BASE as u16, len)?;
        self.end_sfx(apu);
        self.sfx = t;
        Ok(())
    }

    /// Stop the song, the effect and the four voices.
    pub fn stop(&mut self, apu: &mut Apu) {
        self.song.playing = false;
        self.sfx.playing = false;
        self.held = 0;
        for v in 0..4 {
            apu.stop_voice(v);
        }
    }

    /// Stop the effect and give its voices back: the song's next note sounds on them.
    fn end_sfx(&mut self, apu: &mut Apu) {
        self.sfx.playing = false;
        for v in 0..4 {
            if self.held & (1 << v) != 0 {
                apu.stop_voice(v);
            }
        }
        self.held = 0;
    }

    /// Once per output frame, after the ring's commands for that frame.
    pub fn frame(&mut self, apu: &mut Apu, out_rate: u32) {
        if self.sfx.playing {
            self.held |= self.sfx.frame(&self.mem, apu, out_rate, 0);
            if !self.sfx.playing {
                self.end_sfx(apu);
            }
        }
        if self.song.playing {
            self.song.frame(&self.mem, apu, out_rate, self.held);
            if !self.song.playing {
                // The song ended: its voices stop, an effect's go on.
                for v in 0..4 {
                    if self.held & (1 << v) == 0 {
                        apu.stop_voice(v);
                    }
                }
            }
        }
    }

    pub fn playing(&self) -> bool {
        self.song.playing || self.sfx.playing
    }
}

impl Track {
    const fn new() -> Track {
        Track {
            base: 0,
            playing: false,
            ticks_per_row: 1,
            rows: 1,
            n_instruments: 0,
            n_patterns: 0,
            n_writes: 0,
            order_len: 1,
            loop_order: 0xFF,
            off_order: 0,
            off_patterns: 0,
            off_writes: 0,
            order_pos: 0,
            row: 0,
            tick_in_row: 0,
            tick: 0,
            looped: false,
            countdown: 0,
            rem: 0,
            instrument: [0; 4],
            effect: [0; 4],
            param: [0; 4],
            period: [NO_PERIOD; 4],
            len_bit: [0; 4],
        }
    }

    /// Check the song at `base` and start it.
    fn start(mem: &[u8], base: u16, len: u16) -> Result<Track, SongError> {
        let len = usize::from(len);
        let m = mem.get(usize::from(base)..).unwrap_or(&[]);
        if !(HEADER..=m.len()).contains(&len) {
            return Err(SongError::Length);
        }
        if &m[0..4] != b"SNG1" {
            return Err(SongError::Magic);
        }
        if m[4] != 1 {
            return Err(SongError::Version);
        }
        let (tpr, rows, n_patterns, order_len) = (m[5], m[6], m[7], m[8]);
        let (loop_order, n_instruments, n_writes) = (m[9], m[10], m[11]);
        if !(1..=32).contains(&tpr) || !(1..=64).contains(&rows) || !(1..=128).contains(&order_len)
        {
            return Err(SongError::Range);
        }
        let off_order = HEADER + 4 * usize::from(n_instruments);
        let off_patterns = off_order + usize::from(order_len);
        let off_writes = off_patterns + usize::from(n_patterns) * usize::from(rows) * 16;
        if off_writes + 6 * usize::from(n_writes) > len {
            return Err(SongError::Length);
        }
        let order = &m[off_order..off_patterns];
        if order.iter().any(|&p| p >= n_patterns) || (loop_order != 0xFF && loop_order >= order_len)
        {
            return Err(SongError::Order);
        }
        Ok(Track {
            base,
            playing: true,
            ticks_per_row: tpr,
            rows,
            n_instruments,
            n_patterns,
            n_writes,
            order_len,
            loop_order,
            // Each offset is at most `len`, which is at most SONG_BYTES.
            off_order: off_order as u16,
            off_patterns: off_patterns as u16,
            off_writes: off_writes as u16,
            ..Track::new()
        })
    }

    /// One output frame. Voices in `blocked` are another track's: nothing is written to them.
    /// Returns the voices triggered or stopped in it, as bits.
    fn frame(&mut self, mem: &[u8], apu: &mut Apu, out_rate: u32, blocked: u8) -> u8 {
        let mut used = 0;
        if self.countdown == 0 {
            used = self.run_tick(mem, apu, blocked);
            if !self.playing {
                return used;
            }
            // A tick is `rate / 60` frames; the remainder is carried (§19.10).
            self.rem += out_rate % 60;
            self.countdown = out_rate / 60;
            if self.rem >= 60 {
                self.rem -= 60;
                self.countdown += 1;
            }
        }
        self.countdown = self.countdown.saturating_sub(1);
        used
    }

    fn run_tick(&mut self, mem: &[u8], apu: &mut Apu, blocked: u8) -> u8 {
        let mut used = 0;
        if self.tick_in_row >= self.ticks_per_row {
            self.next_row();
            if !self.playing {
                return used;
            }
        }
        if !self.looped {
            self.run_writes(mem, apu);
        }
        if self.tick_in_row == 0 {
            used = self.start_row(mem, apu, blocked);
        } else {
            self.slide(apu, blocked);
        }
        self.tick_in_row += 1;
        self.tick = self.tick.wrapping_add(1);
        used
    }

    /// The row that was playing has had all its ticks: move on, loop or stop.
    fn next_row(&mut self) {
        self.tick_in_row = 0;
        self.row += 1;
        if self.row < self.rows {
            return;
        }
        self.row = 0;
        self.order_pos += 1;
        if self.order_pos < self.order_len {
            return;
        }
        if self.loop_order == 0xFF {
            self.playing = false;
        } else {
            self.order_pos = self.loop_order;
            self.looped = true;
        }
    }

    /// Register writes stamped with this tick, in file order (first pass only).
    fn run_writes(&self, mem: &[u8], apu: &mut Apu) {
        let base = usize::from(self.off_writes);
        for i in 0..usize::from(self.n_writes) {
            let w = base + 6 * i;
            let t =
                u32::from_le_bytes([self.at(mem, w), self.at(mem, w + 1), self.at(mem, w + 2), self.at(mem, w + 3)]);
            if t == self.tick {
                apu.write(self.at(mem, w + 4), self.at(mem, w + 5));
            }
        }
    }

    /// A byte of song memory; 0 past the end. Song memory can change while a song plays
    /// (`SongData`), so no read in the playback path may index it unchecked.
    fn at(&self, mem: &[u8], i: usize) -> u8 {
        mem.get(usize::from(self.base) + i).copied().unwrap_or(0)
    }

    fn start_row(&mut self, mem: &[u8], apu: &mut Apu, blocked: u8) -> u8 {
        let mut used = 0;
        let pattern =
            usize::from(self.at(mem, usize::from(self.off_order) + usize::from(self.order_pos)));
        if pattern >= usize::from(self.n_patterns) {
            // The order table was overwritten with an entry `play` never saw: stop cleanly.
            self.playing = false;
            return used;
        }
        let row_at = usize::from(self.off_patterns)
            + (pattern * usize::from(self.rows) + usize::from(self.row)) * 16;
        // Tempo first, so it covers this row.
        for v in 0..4 {
            let c = row_at + 4 * v;
            let (effect, param) = (self.at(mem, c + 2), self.at(mem, c + 3));
            self.effect[v] = effect;
            self.param[v] = param;
            if effect == 0x0F && param != 0 {
                self.ticks_per_row = param;
            }
        }
        for v in 0..4 {
            let c = row_at + 4 * v;
            let (note, inst) = (self.at(mem, c), self.at(mem, c + 1));
            let open = blocked & (1 << v) == 0;
            if inst == 0xFF {
                if open {
                    apu.stop_voice(v as u8);
                }
                continue;
            }
            if inst != 0 && inst <= self.n_instruments {
                self.instrument[v] = inst;
            }
            if note != 0 {
                used |= 1 << v;
                if open {
                    self.trigger(mem, apu, v, note);
                } else {
                    // The other track's voice: forget the pitch, so a slide cannot move it.
                    self.period[v] = NO_PERIOD;
                }
            }
        }
        used
    }

    fn trigger(&mut self, mem: &[u8], apu: &mut Apu, v: usize, note: u8) {
        let n = usize::from(note) - 1;
        let period = match v {
            0 | 1 => PULSE_PERIOD.get(n).copied(),
            2 => WAVE_PERIOD.get(n).copied(),
            _ => Some(u16::from(note - 1)),
        };
        let Some(period) = period else { return };
        let (mut nr1, mut nr2, pan, flags) = match self.instrument[v] {
            0 => (0x80, 0xF0, 3, 0),
            i => {
                let at = HEADER + 4 * (usize::from(i) - 1);
                (
                    self.at(mem, at),
                    self.at(mem, at + 1),
                    self.at(mem, at + 2),
                    self.at(mem, at + 3),
                )
            }
        };
        if self.effect[v] == 0x0C && v != 2 {
            nr2 = (nr2 & 0x0F) | (self.param[v] << 4);
        }
        // NR51: this voice's left bit (4 + v) and right bit (v) from the instrument's pan.
        let keep = apu.read(0x25) & !(0x11 << v);
        apu.write(
            0x25,
            keep | ((pan & 1) << (4 + v)) | (((pan >> 1) & 1) << v),
        );
        if v == 2 {
            apu.write(BASE[2], 0x80); // the wave DAC
        } else if v == 3 {
            nr1 &= 0x3F; // noise: length only
        }
        let len_bit = (flags & 1) << 6;
        self.len_bit[v] = len_bit;
        let b = BASE[v];
        apu.write(b + 1, nr1);
        apu.write(b + 2, nr2);
        if v == 3 {
            apu.write(b + 3, period as u8);
            apu.write(b + 4, 0x80 | len_bit);
        } else {
            self.period[v] = period;
            apu.write(b + 3, period as u8);
            apu.write(b + 4, 0x80 | len_bit | (period >> 8) as u8);
        }
    }

    /// Effects 0x01 and 0x02 on the tonal voices: one step per tick, clamped to 0..=2047.
    fn slide(&mut self, apu: &mut Apu, blocked: u8) {
        for v in 0..3 {
            if self.period[v] == NO_PERIOD || blocked & (1 << v) != 0 {
                continue;
            }
            let p = i32::from(self.period[v]);
            let step = i32::from(self.param[v]);
            let p = match self.effect[v] {
                0x01 => (p + step).min(2047),
                0x02 => (p - step).max(0),
                _ => continue,
            } as u16;
            self.period[v] = p;
            let b = BASE[v];
            apu.write(b + 3, p as u8);
            apu.write(b + 4, self.len_bit[v] | (p >> 8) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t7_red_bad_magic_is_refused_with_a_reason() {
        let mut s = SongPlayer::new();
        let mut apu = Apu::new();
        assert!(s.load(0, b"SNG2\x01\x06\x01\x01\x01\xFF\x00\x00"));
        assert_eq!(s.play(12, &mut apu), Err(SongError::Magic));
        assert!(s.load(0, b"SNG1"));
        assert_ne!(s.play(12, &mut apu), Err(SongError::Magic));
    }

    const RATE: u32 = 44_100;
    const TICK: u32 = 735;
    /// Instrument 1: duty 50 %, volume 15, both sides, no length.
    const INST: [u8; 4] = [0x80, 0xF0, 0x03, 0x00];
    /// The register writes that power the chip (tick 0 of every fixture).
    const POWER: [(u32, u8, u8); 3] = [(0, 0x26, 0x80), (0, 0x24, 0x77), (0, 0x25, 0x00)];

    /// One cell: (pattern, row, voice, [note, instrument, effect, param]).
    type Cell = (usize, usize, usize, [u8; 4]);

    #[allow(clippy::too_many_arguments)]
    fn build(
        tpr: u8,
        rows: u8,
        loop_order: u8,
        instruments: &[[u8; 4]],
        order: &[u8],
        n_patterns: u8,
        cells: &[Cell],
        writes: &[(u32, u8, u8)],
    ) -> Vec<u8> {
        let mut v = b"SNG1".to_vec();
        v.extend([
            1,
            tpr,
            rows,
            n_patterns,
            order.len() as u8,
            loop_order,
            instruments.len() as u8,
            writes.len() as u8,
        ]);
        for i in instruments {
            v.extend(i);
        }
        v.extend(order);
        let mut pats = vec![0u8; usize::from(n_patterns) * usize::from(rows) * 16];
        for &(p, r, voice, c) in cells {
            let at = ((p * usize::from(rows) + r) * 4 + voice) * 4;
            pats[at..at + 4].copy_from_slice(&c);
        }
        v.extend(pats);
        for &(t, a, x) in writes {
            v.extend(t.to_le_bytes());
            v.extend([a, x]);
        }
        v
    }

    fn load_all(s: &mut SongPlayer, data: &[u8]) {
        for (i, ch) in data.chunks(16).enumerate() {
            assert!(s.load((i * 16) as u16, ch));
        }
    }

    fn started(data: &[u8]) -> (SongPlayer, Apu) {
        let mut s = SongPlayer::new();
        let mut apu = Apu::new();
        load_all(&mut s, data);
        assert_eq!(s.play(data.len() as u16, &mut apu), Ok(()));
        (s, apu)
    }

    fn refused(data: &[u8]) -> Result<(), SongError> {
        let mut s = SongPlayer::new();
        let mut apu = Apu::new();
        load_all(&mut s, data);
        s.play(data.len() as u16, &mut apu)
    }

    /// `cycles` DMG cycles, never past an edge.
    fn advance(apu: &mut Apu, mut cycles: u32) {
        while cycles > 0 {
            let n = apu.cycles_to_edge().min(cycles);
            apu.step(n);
            cycles -= n;
        }
    }

    /// Plays `data` beside a reference chip that gets `expect` (frame, writes) directly. They must
    /// agree on every frame's sample and status. Returns how many frames had sound.
    fn lockstep(data: &[u8], rate: u32, frames: u32, expect: &[(u32, &[(u8, u8)])]) -> u32 {
        let (mut s, mut a) = started(data);
        let mut r = Apu::new();
        let mut loud = 0;
        for f in 0..frames {
            s.frame(&mut a, rate);
            for (at, ws) in expect {
                if *at == f {
                    for &(addr, v) in *ws {
                        r.write(addr, v);
                    }
                }
            }
            assert_eq!(a.sample(), r.sample(), "sample at frame {f}");
            assert_eq!(a.read(0x26), r.read(0x26), "status at frame {f}");
            assert_eq!(a.read(0x12), r.read(0x12), "NR12 at frame {f}");
            if a.sample() != (0, 0) {
                loud += 1;
            }
            advance(&mut a, 95);
            advance(&mut r, 95);
        }
        loud
    }

    const SETUP: &[(u8, u8)] = &[(0x26, 0x80), (0x24, 0x77), (0x25, 0x00)];
    /// C4 on pulse 1: period 1547 = 0x60B. C5: 1798 = 0x706.
    const C4: &[(u8, u8)] = &[
        (0x25, 0x11),
        (0x11, 0x80),
        (0x12, 0xF0),
        (0x13, 0x0B),
        (0x14, 0x86),
    ];
    const C5: &[(u8, u8)] = &[
        (0x25, 0x11),
        (0x11, 0x80),
        (0x12, 0xF0),
        (0x13, 0x06),
        (0x14, 0x87),
    ];

    fn at0() -> Vec<(u8, u8)> {
        SETUP.iter().chain(C4).copied().collect()
    }

    #[test]
    fn refuses_a_bad_magic() {
        let mut d = build(1, 1, 0xFF, &[], &[0], 1, &[], &[]);
        d[3] = b'2';
        assert_eq!(refused(&d), Err(SongError::Magic));
    }

    #[test]
    fn refuses_a_bad_version() {
        let mut d = build(1, 1, 0xFF, &[], &[0], 1, &[], &[]);
        d[4] = 2;
        assert_eq!(refused(&d), Err(SongError::Version));
    }

    #[test]
    fn refuses_a_header_field_out_of_range() {
        let ok = build(1, 1, 0xFF, &[], &[0], 1, &[], &[]);
        assert_eq!(refused(&ok), Ok(()));
        for (at, v) in [(5, 0), (5, 33), (6, 0), (6, 65), (8, 0), (8, 129)] {
            let mut d = ok.clone();
            d[at] = v;
            // keep the sections long enough so only the range can be at fault
            d.resize(4096, 0);
            let mut s = SongPlayer::new();
            let mut apu = Apu::new();
            load_all(&mut s, &d);
            assert_eq!(s.play(4096, &mut apu), Err(SongError::Range), "{at}={v}");
        }
    }

    #[test]
    fn refuses_a_section_that_ends_past_len() {
        let d = build(1, 2, 0xFF, &[INST], &[0], 1, &[], &[(0, 0x26, 0x80)]);
        let mut s = SongPlayer::new();
        let mut apu = Apu::new();
        load_all(&mut s, &d);
        for cut in [1, 6, d.len() - 12] {
            assert_eq!(
                s.play((d.len() - cut) as u16, &mut apu),
                Err(SongError::Length),
                "cut {cut}"
            );
        }
        assert_eq!(s.play(11, &mut apu), Err(SongError::Length));
        assert_eq!(s.play(4097, &mut apu), Err(SongError::Length));
        assert_eq!(s.play(d.len() as u16, &mut apu), Ok(()));
    }

    #[test]
    fn refuses_a_bad_order() {
        let d = build(1, 1, 0xFF, &[], &[1], 1, &[], &[]);
        assert_eq!(refused(&d), Err(SongError::Order));
        let d = build(1, 1, 1, &[], &[0], 1, &[], &[]);
        assert_eq!(refused(&d), Err(SongError::Order));
        let d = build(1, 1, 0, &[], &[0], 1, &[], &[]);
        assert_eq!(refused(&d), Ok(()));
    }

    #[test]
    fn a_refused_song_leaves_the_running_one_alone() {
        let d = build(1, 1, 0, &[INST], &[0], 1, &[], &[]);
        let (mut s, mut apu) = started(&d);
        assert!(s.load(0, b"XXXX"));
        assert_eq!(s.play(12, &mut apu), Err(SongError::Magic));
        assert!(s.playing());
    }

    #[test]
    fn load_refuses_data_past_song_memory() {
        let mut s = SongPlayer::new();
        assert!(s.load(4080, &[0; 16]));
        assert!(!s.load(4081, &[0; 16]));
        assert!(!s.load(5000, &[0]));
        assert!(!s.playing());
    }

    #[test]
    fn two_rows_write_their_registers_at_their_frames() {
        let cells = [(0, 0, 0, [25, 1, 0, 0]), (0, 1, 0, [37, 0, 0, 0])];
        let d = build(2, 2, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let a0 = at0();
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (2 * TICK, C5)];
        let loud = lockstep(&d, RATE, 2 * TICK + 700, expect);
        assert!(loud > 1000, "the song made sound: {loud}");
    }

    #[test]
    fn tempo_effect_changes_row_length() {
        // header: 6 ticks a row; row 0 sets 3 ticks a row, so row 1 starts at tick 3
        let cells = [(0, 0, 0, [25, 1, 0x0F, 3]), (0, 1, 0, [37, 0, 0, 0])];
        let d = build(6, 2, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let a0 = at0();
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (3 * TICK, C5)];
        assert!(lockstep(&d, RATE, 4 * TICK, expect) > 500);
        // param 0 is ignored: the header tempo stands
        let cells = [(0, 0, 0, [25, 1, 0x0F, 0]), (0, 1, 0, [37, 0, 0, 0])];
        let d = build(6, 2, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (6 * TICK, C5)];
        assert!(lockstep(&d, RATE, 7 * TICK, expect) > 500);
    }

    #[test]
    fn a_tick_carries_its_remainder() {
        // 44 130 Hz: a tick is 735.5 frames, so ticks 1 and 2 start at frames 735 and 1471
        let cells = [(0, 0, 0, [25, 1, 0, 0]), (0, 1, 0, [37, 0, 0, 0])];
        let d = build(2, 2, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let a0 = at0();
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (1471, C5)];
        assert!(lockstep(&d, 44_130, 2200, expect) > 500);
    }

    #[test]
    fn loop_restarts_at_the_loop_row() {
        // rows 1, 1 tick a row; order A B; loop to order 1: A B B B ...
        let cells = [(0, 0, 0, [25, 1, 0, 0]), (1, 0, 0, [37, 1, 0, 0])];
        let d = build(1, 1, 1, &[INST], &[0, 1], 2, &cells, &POWER);
        let a0 = at0();
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (TICK, C5), (2 * TICK, C5), (3 * TICK, C5)];
        assert!(lockstep(&d, RATE, 4 * TICK, expect) > 1000);
        // loop to order 0: A B A B
        let d = build(1, 1, 0, &[INST], &[0, 1], 2, &cells, &POWER);
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (TICK, C5), (2 * TICK, C4), (3 * TICK, C5)];
        assert!(lockstep(&d, RATE, 4 * TICK, expect) > 1000);
    }

    #[test]
    fn register_writes_apply_once_on_the_first_pass() {
        let cells = [(0, 0, 0, [25, 1, 0, 0])];
        let d = build(1, 1, 0, &[INST], &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        s.frame(&mut apu, RATE);
        assert_eq!(apu.read(0x24), 0x77);
        apu.write(0x24, 0x00);
        for _ in 0..(3 * TICK) {
            s.frame(&mut apu, RATE);
        }
        assert!(s.playing());
        assert_eq!(apu.read(0x24), 0x00, "the tick-0 write did not run again");
    }

    #[test]
    fn a_write_waits_for_its_tick() {
        let cells = [(0, 0, 0, [25, 1, 0, 0])];
        let mut w = POWER.to_vec();
        w.push((2, 0x24, 0x11));
        let d = build(4, 1, 0xFF, &[INST], &[0], 1, &cells, &w);
        let (mut s, mut apu) = started(&d);
        for f in 0..(3 * TICK) {
            s.frame(&mut apu, RATE);
            let want = if f < 2 * TICK { 0x77 } else { 0x11 };
            assert_eq!(apu.read(0x24), want, "frame {f}");
        }
    }

    #[test]
    fn the_end_of_a_song_with_no_loop_stops_it_and_the_voices() {
        let cells = [(0, 0, 0, [25, 1, 0, 0])];
        let d = build(2, 1, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        let mut last = 0;
        for f in 0..(3 * TICK) {
            s.frame(&mut apu, RATE);
            if s.playing() {
                last = f;
            }
        }
        assert!(!s.playing());
        assert_eq!(last, 2 * TICK - 1, "the last row plays its full length");
        assert_eq!(apu.read(0x26) & 0x0F, 0, "the voices are silent");
    }

    #[test]
    fn stop_silences_the_chip_bus() {
        let cells = [
            (0, 0, 0, [25, 1, 0, 0]),
            (0, 0, 2, [25, 1, 0, 0]),
            (0, 0, 3, [30, 1, 0, 0]),
        ];
        let d = build(6, 4, 0, &[INST], &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        let mut loud = false;
        for _ in 0..200 {
            s.frame(&mut apu, RATE);
            advance(&mut apu, 95);
            loud |= apu.sample() != (0, 0);
        }
        assert!(loud);
        assert_eq!(apu.read(0x26) & 0x0F, 0x0D);
        s.stop(&mut apu);
        assert!(!s.playing());
        assert_eq!(apu.sample(), (0, 0));
        assert_eq!(apu.read(0x26) & 0x0F, 0);
        let before = apu.read(0x26);
        for _ in 0..(2 * TICK) {
            s.frame(&mut apu, RATE);
        }
        assert_eq!(apu.read(0x26), before, "a stopped player writes nothing");
    }

    #[test]
    fn note_off_stops_one_voice_and_keeps_the_other() {
        let cells = [
            (0, 0, 0, [25, 1, 0, 0]),
            (0, 0, 1, [29, 1, 0, 0]),
            (0, 1, 0, [0, 0xFF, 0, 0]),
        ];
        let d = build(1, 2, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        s.frame(&mut apu, RATE);
        assert_eq!(apu.read(0x26) & 3, 3);
        for _ in 0..TICK {
            s.frame(&mut apu, RATE);
        }
        assert_eq!(apu.read(0x26) & 3, 2);
    }

    #[test]
    fn slide_moves_the_period_each_tick_and_clamps() {
        // up by 100 per tick: 1547 -> 1647 (0x66F) -> 1747 (0x6D3)
        let cells = [(0, 0, 0, [25, 1, 0x01, 100])];
        let d = build(3, 1, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let a0 = at0();
        let expect: &[(u32, &[(u8, u8)])] = &[
            (0, &a0),
            (TICK, &[(0x13, 0x6F), (0x14, 0x06)]),
            (2 * TICK, &[(0x13, 0xD3), (0x14, 0x06)]),
        ];
        assert!(lockstep(&d, RATE, 3 * TICK - 1, expect) > 500);
        // up by 255: 1802 (0x70A), then clamps at 2047 (0x7FF) and the voice stays on
        let cells = [(0, 0, 0, [25, 1, 0x01, 255])];
        let d = build(3, 1, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let expect: &[(u32, &[(u8, u8)])] = &[
            (0, &a0),
            (TICK, &[(0x13, 0x0A), (0x14, 0x07)]),
            (2 * TICK, &[(0x13, 0xFF), (0x14, 0x07)]),
        ];
        assert!(lockstep(&d, RATE, 3 * TICK - 1, expect) > 500);
        // down by 100: 1447 = 0x5A7
        let cells = [(0, 0, 0, [25, 1, 0x02, 100])];
        let d = build(2, 1, 0xFF, &[INST], &[0], 1, &cells, &POWER);
        let expect: &[(u32, &[(u8, u8)])] = &[(0, &a0), (TICK, &[(0x13, 0xA7), (0x14, 0x05)])];
        assert!(lockstep(&d, RATE, 2 * TICK - 1, expect) > 500);
    }

    #[test]
    fn envelope_volume_effect_and_unknown_effects() {
        let cells = [(0, 0, 0, [25, 1, 0x0C, 0x35]), (0, 0, 1, [29, 1, 0x77, 9])];
        let d = build(2, 1, 0xFF, &[[0x80, 0xF3, 3, 0]], &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        s.frame(&mut apu, RATE);
        assert_eq!(
            apu.read(0x12),
            0x53,
            "volume 5, the instrument's sweep bits"
        );
        assert_eq!(apu.read(0x17), 0xF3, "an unknown effect is ignored");
        assert_eq!(apu.read(0x26) & 3, 3);
    }

    #[test]
    fn instrument_pan_and_the_wave_and_noise_voices() {
        let inst = [[0x00, 0x20, 0x01, 0x00], [0x00, 0xF1, 0x02, 0x00]];
        let cells = [(0, 0, 2, [25, 1, 0, 0]), (0, 0, 3, [30, 2, 0, 0])];
        let d = build(2, 1, 0xFF, &inst, &[0], 1, &cells, &POWER);
        let (mut s, mut apu) = started(&d);
        s.frame(&mut apu, RATE);
        // wave: left only (bit 6), noise: right only (bit 3)
        assert_eq!(apu.read(0x25), 0x40 | 0x08);
        assert_eq!(apu.read(0x1C), 0x20 | 0x9F, "wave level kept");
        assert_eq!(apu.read(0x26) & 0x0C, 0x0C);
        assert_eq!(apu.read(0x21), 0xF1);
    }

    /// A song with every kind of data, looping, so every read path runs again and again.
    fn busy_song() -> Vec<u8> {
        let cells = [
            (0, 0, 0, [25, 1, 0x01, 3]),
            (0, 1, 1, [29, 1, 0x0C, 5]),
            (1, 0, 2, [30, 1, 0x02, 9]),
            (1, 1, 3, [31, 1, 0x0F, 1]),
        ];
        let mut w = POWER.to_vec();
        w.push((3, 0x24, 0x33));
        build(1, 2, 0, &[INST], &[0, 1], 2, &cells, &w)
    }

    /// Plays `d`, overwrites song memory at `offset` mid-play, runs 6000 frames.
    fn overwrite_mid_play(d: &[u8], offset: u16, patch: &[u8]) -> (SongPlayer, Apu) {
        let (mut s, mut apu) = started(d);
        for _ in 0..300 {
            s.frame(&mut apu, RATE);
        }
        assert!(s.load(offset, patch));
        for _ in 0..6000 {
            s.frame(&mut apu, RATE);
            advance(&mut apu, 95);
        }
        (s, apu)
    }

    #[test]
    fn a_bad_order_entry_loaded_mid_play_stops_the_song_cleanly() {
        let d = build(
            1,
            1,
            0,
            &[INST],
            &[0],
            1,
            &[(0, 0, 0, [25, 1, 0, 0])],
            &POWER,
        );
        // the order byte sits after the header (12) and one instrument (4)
        let (s, apu) = overwrite_mid_play(&d, 16, &[0xFF]);
        assert!(!s.playing());
        assert_eq!(apu.read(0x26) & 0x0F, 0, "the voices are stopped");
    }

    #[test]
    fn data_loaded_over_any_section_mid_play_never_panics() {
        let d = busy_song();
        for offset in [0u16, 4, 5, 6, 7, 8, 9, 10, 11, 12, 16, 17, 40, 100] {
            for fill in [0x00u8, 0xFF] {
                let (s, _) = overwrite_mid_play(&d, offset, &[fill; 12]);
                let _ = s.playing();
            }
        }
    }

    #[test]
    fn a_header_that_now_claims_longer_sections_never_panics() {
        let d = busy_song();
        let (mut s, mut apu) = started(&d);
        for _ in 0..100 {
            s.frame(&mut apu, RATE);
        }
        // rows 64, patterns 255, instruments 255, writes 255, tempo 255: all unseen by `play`
        assert!(s.load(5, &[255, 64, 255, 128, 0, 255, 255]));
        for _ in 0..8000 {
            s.frame(&mut apu, RATE);
            advance(&mut apu, 95);
        }
    }

    #[test]
    fn every_byte_overwritten_mid_play_never_panics() {
        let d = busy_song();
        for at in 0..d.len() {
            for fill in [0x00u8, 0xFF] {
                let (s, apu) = overwrite_mid_play(&d, at as u16, &[fill]);
                if !s.playing() {
                    assert_eq!(apu.read(0x26) & 0x0F, 0, "at {at}: stopped means silent");
                }
                let _ = apu.sample();
            }
        }
    }

    /// An effect takes the voices it plays, the song's notes there are silent until it ends, and
    /// the song goes on in time.
    #[test]
    fn an_effect_plays_over_the_song_and_gives_its_voice_back() {
        // The song: a note on both pulses each row, 4 ticks a row, looping.
        let song = build(4, 2, 0, &[INST], &[0], 1,
            &[(0, 0, 0, [10, 1, 0, 0]), (0, 0, 1, [20, 1, 0, 0]),
              (0, 1, 0, [11, 1, 0, 0]), (0, 1, 1, [21, 1, 0, 0])], &POWER);
        // The effect: one note on pulse 1, 2 rows of 3 ticks.
        let sfx = build(3, 2, 0xFF, &[INST], &[0], 1, &[(0, 0, 0, [60, 1, 0, 0])], &[]);
        let (mut s, mut apu) = started(&song);
        for (i, ch) in sfx.chunks(16).enumerate() {
            assert!(s.load((SFX_BASE + i * 16) as u16, ch));
        }
        let run = |s: &mut SongPlayer, apu: &mut Apu, ticks: u32| {
            for _ in 0..ticks * TICK {
                s.frame(apu, RATE);
            }
        };
        run(&mut s, &mut apu, 1);
        assert_eq!(s.play_sfx(sfx.len() as u16, &mut apu), Ok(()));
        run(&mut s, &mut apu, 5); // past the song's second row
        assert_eq!(s.held, 1, "the effect holds pulse 1 only");
        assert_eq!(s.song.row, 1, "the song goes on");
        run(&mut s, &mut apu, 3);
        assert!(!s.sfx.playing && s.song.playing && s.held == 0);
        assert!(s.playing());
        s.stop(&mut apu);
        assert!(!s.playing());
    }

    #[test]
    fn a_bad_effect_is_refused_and_the_one_playing_goes_on() {
        let sfx = build(3, 2, 0xFF, &[INST], &[0], 1, &[(0, 0, 0, [60, 1, 0, 0])], &[]);
        let mut s = SongPlayer::new();
        let mut apu = Apu::new();
        for (i, ch) in sfx.chunks(16).enumerate() {
            assert!(s.load((SFX_BASE + i * 16) as u16, ch));
        }
        let len = sfx.len() as u16;
        assert_eq!(s.play_sfx(len, &mut apu), Ok(()));
        assert_eq!(s.play_sfx(len - 1, &mut apu), Err(SongError::Length));
        assert_eq!(s.play_sfx(u16::MAX, &mut apu), Err(SongError::Length));
        assert!(s.sfx.playing);
    }

    /// The host cost of one rendered frame, silent and with a four-voice song (`--ignored`).
    #[test]
    #[ignore = "a measurement"]
    fn cost_of_a_frame() {
        let cells: Vec<Cell> = (0..64)
            .flat_map(|r| (0..4).map(move |v| (0, r, v, [30 + v as u8 * 4, 1, 0, 0])))
            .collect();
        let song = build(7, 64, 0, &[INST], &[0], 1, &cells, &POWER);
        for playing in [false, true] {
            let mut e = crate::Engine::new(48_000);
            if playing {
                for (i, c) in song.chunks(16).enumerate() {
                    let mut data = [0; 16];
                    data[..c.len()].copy_from_slice(c);
                    let cmd = crate::Command::SongData { offset: (i * 16) as u16, len: c.len() as u8, data };
                    e.push(crate::Timed::now(cmd)).unwrap();
                }
                let len = song.len() as u16;
                e.push(crate::Timed::now(crate::Command::SongPlay { len })).unwrap();
            }
            let mut buf = [0i16; 256];
            let t = std::time::Instant::now();
            for _ in 0..3750 {
                e.render(&mut buf);
            }
            println!("playing {playing}: {:.3} ms per second of sound", t.elapsed().as_secs_f64() * 100.0);
        }
    }
}
