//! The tearing NOR flash model (CADR-0040 decision 5).
//!
//! A byte-addressed NOR part: erase sets a whole erase unit to 0xFF, program can only clear bits
//! (new = old AND data). Power can be cut after a budget of work units: a program costs one unit
//! per byte, an erase costs `erase_size` units per erase unit. The cut lands on one byte:
//!
//! - **Program cut at byte `b`.** Bytes before `b` hold their data. Byte `b` is half programmed
//!   (a random part of the bits it had to clear). Bytes after `b` are unchanged.
//! - **Erase cut at byte `b` of an erase unit.** Earlier units are erased. In the cut unit, bytes
//!   before `b` are 0xFF, the next 300 bytes are the old bytes with random bits set (stable), and
//!   the rest keeps the old bytes.
//!
//! The `Risk2` profile adds the two failures that the custom journal's own model (`SimFlash`)
//! does not have (CADR-0040, context, risk 2):
//!
//! - **Weak bits after a cut program.** A window of 1 to 8 bytes from the cut byte gets weak bits:
//!   a bit that the program had to clear and did not clear for sure reads 0 or 1 at random on
//!   each read. So a record can read valid at boot and invalid later. A later program that clears
//!   the bit makes it stable.
//! - **A cut erase that reads 0xFF but does not hold.** In half of the erase cuts, the whole unit
//!   reads 0xFF, but the bytes from the cut on are half erased: a program into them reads back
//!   correct until the next power cycle, and then the bits it cleared are weak.
//!
//! A complete erase of a unit heals every weak and half-erased byte in it.
//!
//! **Weak-bit reads are independent of unrelated reads.** The value a weak bit reads depends only
//! on the part's seed, the byte address and how many times that byte has been read while it had
//! weak bits (over the part's life: a heal does not reset the count, so a byte that is weak
//! again after an erase does not replay the same values): one SplitMix64 step over those three. So a store that
//! reads less, or more, at one address (an early return, one read fewer) does not change what
//! the weak bits read anywhere else, and the counts of a run move only where the change is. The
//! cut decisions use their own stream (`rng`), which reads never touch.
//!
//! After a cut, the part is dead: every call fails with `Cut` until `power_cycle`.

use super::rng::Rng;

/// Which failures a cut can leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Profile {
    /// Torn bytes are stable: the failures the journal's `SimFlash` models.
    Clean,
    /// `Clean` plus weak bits, late cuts and half-erased units (CADR-0040 risk 2).
    Risk2,
    /// `Risk2` without late cuts: to see which failures the late cuts cause.
    Risk2NoLate,
}

impl Profile {
    fn risk2(self) -> bool {
        matches!(self, Profile::Risk2 | Profile::Risk2NoLate)
    }
}

/// The power was cut (or is still off).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut;

/// Bytes after an erase cut that hold random set bits.
const ERASE_TEAR_BAND: usize = 300;
/// Most bytes a program cut leaves weak (Risk2).
const WEAK_WINDOW: u64 = 8;
/// NOR flash programs in pages of this size; a late cut finishes the page in flight.
const PROGRAM_PAGE: usize = 256;

#[derive(Clone)]
pub struct TearFlash {
    mem: Vec<u8>,
    /// Bits that read at random.
    weak: Vec<u8>,
    /// Bits programmed into a half-erased byte: they become weak at the next power cycle.
    decay: Vec<u8>,
    /// The byte was left half erased by a cut erase that reads 0xFF.
    half: Vec<bool>,
    erase_size: usize,
    profile: Profile,
    /// Cut decisions.
    rng: Rng,
    /// The seed of weak-bit reads (module comment): reads never touch `rng`, so a store that
    /// reads more or less does not move later cuts.
    read_seed: u64,
    /// Per byte: reads of it while it had weak bits, over the part's life (module comment).
    weak_reads: Vec<u32>,
    /// Work units left before the cut; `None` = no cut armed.
    budget: Option<u64>,
    dead: bool,
    /// Work units done since the last `reset_counters`.
    pub work: u64,
    /// Erase units erased (complete or cut) since the last `reset_counters`.
    pub erases: u64,
    /// Bytes programmed since the last `reset_counters`.
    pub programmed: u64,
    /// What the cuts left, over the life of this part (`reset_counters` keeps them).
    pub events: Events,
}

/// Counts of what the cuts did to the part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Events {
    pub torn_programs: u64,
    pub torn_erases: u64,
    /// Program cuts that left weak bits from the cut byte on (Risk2).
    pub weak_cuts: u64,
    /// Program cuts that finished the page in flight with 1–3 weak bits in it (Risk2).
    pub late_cuts: u64,
    /// Erase cuts that read 0xFF but left the unit half erased (Risk2).
    pub half_erases: u64,
    /// Bytes programmed into a half-erased byte (they decay at the next power cycle).
    pub half_programs: u64,
    /// Cost counters over the life of the part: bytes read (every `read`), mounts and read-twice
    /// repairs (counted by the subjects that report them).
    pub read_bytes: u64,
    pub mounts: u64,
    pub repairs: u64,
}

impl core::ops::AddAssign for Events {
    fn add_assign(&mut self, o: Events) {
        self.read_bytes += o.read_bytes;
        self.mounts += o.mounts;
        self.repairs += o.repairs;
        self.torn_programs += o.torn_programs;
        self.torn_erases += o.torn_erases;
        self.weak_cuts += o.weak_cuts;
        self.late_cuts += o.late_cuts;
        self.half_erases += o.half_erases;
        self.half_programs += o.half_programs;
    }
}

impl TearFlash {
    pub fn new(size: usize, erase_size: usize, profile: Profile, seed: u64) -> Self {
        assert!(erase_size > 0 && size % erase_size == 0);
        TearFlash {
            mem: vec![0xFF; size],
            weak: vec![0; size],
            decay: vec![0; size],
            half: vec![false; size],
            erase_size,
            profile,
            rng: Rng::new(seed),
            read_seed: seed ^ 0x0EAD_0EAD_0EAD_0EAD,
            weak_reads: vec![0; size],
            budget: None,
            dead: false,
            work: 0,
            erases: 0,
            programmed: 0,
            events: Events::default(),
        }
    }

    pub fn erase_size(&self) -> usize {
        self.erase_size
    }

    pub fn size(&self) -> usize {
        self.mem.len()
    }

    /// Cut the power after `units` more work units.
    pub fn arm(&mut self, units: u64) {
        self.budget = Some(units);
    }

    /// The cut happened, and the power is still off.
    pub fn is_dead(&self) -> bool {
        self.dead
    }

    pub fn reset_counters(&mut self) {
        self.work = 0;
        self.erases = 0;
        self.programmed = 0;
    }

    /// Power off and on: the part works again, no cut is armed, and bits programmed into
    /// half-erased bytes become weak.
    pub fn power_cycle(&mut self) {
        self.dead = false;
        self.budget = None;
        for (w, d) in self.weak.iter_mut().zip(self.decay.iter_mut()) {
            *w |= core::mem::take(d);
        }
    }

    /// Take up to `n` work units. Returns how many were done before the cut.
    fn take(&mut self, n: u64) -> u64 {
        let done = match &mut self.budget {
            None => n,
            Some(b) => {
                let d = (*b).min(n);
                *b -= d;
                d
            }
        };
        self.work += done;
        if done < n {
            self.dead = true;
        }
        done
    }

    pub fn read(&mut self, off: usize, buf: &mut [u8]) -> Result<(), Cut> {
        if self.dead {
            return Err(Cut);
        }
        assert!(off + buf.len() <= self.mem.len(), "read out of range");
        self.events.read_bytes += buf.len() as u64;
        for (i, out) in buf.iter_mut().enumerate() {
            let at = off + i;
            let w = self.weak[at];
            *out = if w == 0 {
                self.mem[at]
            } else {
                let n = self.weak_reads[at];
                self.weak_reads[at] = n.wrapping_add(1);
                (self.mem[at] & !w) | (weak_byte(self.read_seed, at, n) & w)
            };
        }
        Ok(())
    }

    /// Erase `[from, to)`, one erase unit at a time (both aligned to `erase_size`).
    pub fn erase(&mut self, from: usize, to: usize) -> Result<(), Cut> {
        if self.dead {
            return Err(Cut);
        }
        assert!(from % self.erase_size == 0 && to % self.erase_size == 0 && to <= self.size());
        let mut unit = from;
        while unit < to {
            self.erases += 1;
            let done = self.take(self.erase_size as u64) as usize;
            if done == self.erase_size {
                self.heal(unit, unit + self.erase_size, true);
            } else {
                self.tear_erase(unit, done);
                return Err(Cut);
            }
            unit += self.erase_size;
        }
        Ok(())
    }

    fn heal(&mut self, from: usize, to: usize, erased: bool) {
        if erased {
            self.mem[from..to].fill(0xFF);
        }
        self.weak[from..to].fill(0);
        self.decay[from..to].fill(0);
        self.half[from..to].fill(false);
    }

    fn tear_erase(&mut self, unit: usize, b: usize) {
        let end = unit + self.erase_size;
        let at = unit + b;
        self.events.torn_erases += 1;
        self.heal(unit, at, true);
        if self.profile.risk2() && self.rng.below(2) == 0 {
            // Reads 0xFF, but the rest of the unit is only half erased.
            self.events.half_erases += 1;
            self.heal(at, end, true);
            self.half[at..end].fill(true);
            return;
        }
        let band = (at + ERASE_TEAR_BAND).min(end);
        for i in at..band {
            let set = self.rng.byte();
            self.mem[i] |= set;
            if self.profile.risk2() {
                // Bits still 0 may be on the way to 1.
                self.weak[i] |= !self.mem[i] & self.rng.byte();
            }
        }
    }

    /// Program `data` at `off` (bits can only go from 1 to 0).
    pub fn program(&mut self, off: usize, data: &[u8]) -> Result<(), Cut> {
        if self.dead {
            return Err(Cut);
        }
        assert!(off + data.len() <= self.size(), "program out of range");
        let done = self.take(data.len() as u64) as usize;
        self.programmed += done as u64;
        // The bytes before this call, so a late cut makes weak only bits that this call cleared.
        let before = if done < data.len() && self.profile.risk2() {
            self.mem[off..off + data.len()].to_vec()
        } else {
            Vec::new()
        };
        for (i, &t) in data[..done].iter().enumerate() {
            self.program_byte(off + i, t);
        }
        if done == data.len() {
            return Ok(());
        }
        // The cut byte: a random part of the bits it had to clear.
        let at = off + done;
        let partial = data[done] | self.rng.byte();
        self.program_byte(at, partial);
        self.events.torn_programs += 1;
        let late = self.profile.risk2() && self.rng.below(2) == 0;
        if late && self.profile == Profile::Risk2 {
            self.late_cut(off, data, &before, done);
        } else if self.profile.risk2() {
            self.events.weak_cuts += 1;
            let window = 1 + self.rng.below(WEAK_WINDOW) as usize;
            for i in done..(done + window).min(data.len()) {
                let p = off + i;
                let to_clear = self.mem[p] & !data[i];
                self.weak[p] |= to_clear & self.rng.byte();
            }
        }
        Err(Cut)
    }

    /// A late cut (Risk2): the program page in flight finished, but 1 to 3 of the bits it
    /// cleared are weak. The record can pass its CRC at boot and fail it later.
    fn late_cut(&mut self, off: usize, data: &[u8], before: &[u8], done: usize) {
        self.events.late_cuts += 1;
        let at = off + done;
        let page_start = (at / PROGRAM_PAGE * PROGRAM_PAGE).max(off);
        let page_end = ((at / PROGRAM_PAGE + 1) * PROGRAM_PAGE).min(off + data.len());
        for p in at..page_end {
            self.program_byte(p, data[p - off]);
        }
        // Bits this call cleared in the page: 1 before it, 0 in the data.
        let zeros: Vec<(usize, u8)> = (page_start..page_end)
            .flat_map(|p| (0..8).map(move |b| (p, b)))
            .filter(|&(p, b)| before[p - off] & !data[p - off] & (1 << b) != 0)
            .collect();
        if zeros.is_empty() {
            return;
        }
        for _ in 0..1 + self.rng.below(3) {
            let (p, b) = zeros[self.rng.below(zeros.len() as u64) as usize];
            self.weak[p] |= 1 << b;
        }
    }

    fn program_byte(&mut self, at: usize, t: u8) {
        let cleared = self.mem[at] & !t;
        self.mem[at] &= t;
        // Programming a 0 again makes a weak bit stable.
        self.weak[at] &= t;
        if self.half[at] {
            self.decay[at] |= cleared;
            if cleared != 0 {
                self.events.half_programs += 1;
            }
        }
    }

    /// Another stream of weak reads (for targeted tests).
    #[cfg(feature = "store1-littlefs")]
    pub fn set_read_seed(&mut self, seed: u64) {
        self.read_seed = seed;
    }

    /// Put a byte back by hand if it still holds `from` (for targeted tests).
    #[cfg(feature = "store1-littlefs")]
    pub fn poke(&mut self, at: usize, from: u8, to: u8) {
        if self.mem[at] == from {
            self.mem[at] = to;
        }
    }

    /// Make bits of one byte weak (for targeted tests).
    pub fn make_weak(&mut self, at: usize, mask: u8) {
        self.weak[at] |= mask;
    }

    /// Bytes that read at random now (for the model's own tests).
    pub fn weak_bytes(&self) -> usize {
        self.weak.iter().filter(|&&w| w != 0).count()
    }
}

/// The random bits of the `n`-th weak read of byte `at` (module comment): one SplitMix64 step
/// over (seed, address, read count). `at` < 2^32 and `n` < 2^32, so each pair is one input.
fn weak_byte(seed: u64, at: usize, n: u32) -> u8 {
    Rng::new(seed ^ (((at as u64) << 32) | n as u64)).next_u64() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flash(p: Profile) -> TearFlash {
        TearFlash::new(4 * 256, 256, p, 7)
    }

    fn read(f: &mut TearFlash, off: usize, n: usize) -> Vec<u8> {
        let mut b = vec![0; n];
        f.read(off, &mut b).unwrap();
        b
    }

    #[test]
    fn program_ands_and_erase_resets() {
        let mut f = flash(Profile::Clean);
        f.program(10, &[0xF0, 0x0F]).unwrap();
        f.program(10, &[0x3C, 0xFF]).unwrap();
        assert_eq!(read(&mut f, 10, 2), vec![0x30, 0x0F]);
        f.erase(0, 256).unwrap();
        assert_eq!(read(&mut f, 10, 2), vec![0xFF, 0xFF]);
        assert_eq!(f.erases, 1);
        assert_eq!(f.work, 2 + 2 + 256);
    }

    #[test]
    fn a_program_cut_tears_at_the_budget_byte_and_kills_the_part() {
        let mut f = flash(Profile::Clean);
        f.arm(3);
        assert_eq!(f.program(0, &[0; 8]), Err(Cut));
        assert!(f.is_dead());
        assert_eq!(f.read(0, &mut [0; 1]), Err(Cut));
        f.power_cycle();
        let got = read(&mut f, 0, 8);
        assert_eq!(&got[..3], &[0, 0, 0]);
        assert_eq!(&got[4..], &[0xFF; 4]);
        // The torn byte is stable in the Clean profile.
        assert_eq!(read(&mut f, 3, 1), read(&mut f, 3, 1));
        assert_eq!(f.weak_bytes(), 0);
    }

    #[test]
    fn an_erase_cut_leaves_a_prefix_erased_and_a_noisy_band() {
        let mut f = flash(Profile::Clean);
        f.program(0, &[0u8; 1024]).unwrap();
        f.arm(256 + 100);
        assert_eq!(f.erase(0, 512), Err(Cut));
        f.power_cycle();
        assert_eq!(read(&mut f, 0, 256), vec![0xFF; 256], "the first unit finished");
        assert_eq!(read(&mut f, 256, 100), vec![0xFF; 100], "prefix of the cut unit");
        assert_eq!(read(&mut f, 512, 512), vec![0; 512], "later units untouched");
    }

    #[test]
    fn risk2_program_cuts_leave_bits_that_change_between_reads() {
        let mut seen_flicker = false;
        for seed in 0..50 {
            let mut f = TearFlash::new(256, 256, Profile::Risk2, seed);
            f.arm(2);
            let _ = f.program(0, &[0; 16]);
            f.power_cycle();
            let a: Vec<_> = (0..20).map(|_| read(&mut f, 2, 8)).collect();
            if a.windows(2).any(|w| w[0] != w[1]) {
                seen_flicker = true;
            }
            // Programming the bits to 0 again makes them stable.
            f.program(0, &[0; 16]).unwrap();
            assert_eq!(read(&mut f, 0, 16), vec![0; 16]);
            assert_eq!(f.weak_bytes(), 0);
        }
        assert!(seen_flicker);
    }

    #[test]
    fn risk2_half_erase_reads_ff_holds_a_program_then_decays_at_power_cycle() {
        let mut seen = false;
        for seed in 0..40 {
            let mut f = TearFlash::new(256, 256, Profile::Risk2, seed);
            f.program(0, &[0; 256]).unwrap();
            f.arm(10);
            let _ = f.erase(0, 256);
            f.power_cycle();
            if read(&mut f, 0, 256) != vec![0xFF; 256] {
                continue; // this seed took the noisy-band path
            }
            f.program(100, &[0x00; 16]).unwrap();
            assert_eq!(read(&mut f, 100, 16), vec![0; 16], "holds before the power cycle");
            f.power_cycle();
            let reads: Vec<_> = (0..20).map(|_| read(&mut f, 100, 16)).collect();
            assert!(reads.iter().any(|r| r != &vec![0; 16]), "decays after it");
            f.erase(0, 256).unwrap();
            f.program(100, &[0x00; 16]).unwrap();
            f.power_cycle();
            assert_eq!(read(&mut f, 100, 16), vec![0; 16], "a full erase heals");
            seen = true;
        }
        assert!(seen);
    }

    #[test]
    fn a_weak_read_does_not_depend_on_reads_of_other_bytes() {
        let mut f = flash(Profile::Risk2);
        f.program(0, &[0; 64]).unwrap();
        f.make_weak(5, 0xFF);
        f.make_weak(40, 0xFF);
        let mut g = f.clone();
        // `g` reads the other weak byte, and other bytes, in between; `f` does not.
        let a: Vec<_> = (0..20).map(|_| read(&mut f, 5, 1)[0]).collect();
        let b: Vec<_> = (0..20)
            .map(|_| {
                read(&mut g, 40, 1);
                read(&mut g, 0, 5);
                read(&mut g, 6, 58);
                read(&mut g, 5, 1)[0]
            })
            .collect();
        assert_eq!(a, b);
        assert!(a.windows(2).any(|w| w[0] != w[1]), "the weak byte reads at random");
    }

    #[test]
    fn a_clone_is_an_independent_snapshot() {
        let mut f = flash(Profile::Risk2);
        f.program(0, &[1]).unwrap();
        let mut g = f.clone();
        g.program(0, &[0]).unwrap();
        assert_eq!(read(&mut f, 0, 1), vec![1]);
        assert_eq!(read(&mut g, 0, 1), vec![0]);
    }
}
