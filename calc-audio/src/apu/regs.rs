//! The register map: the raw bytes kept for read-back, the OR masks of §19.5, and the routing of
//! writes to the voices. Contract: docs/CONTRACTS.md §19.5. Owner: T3 (lane A1).

use super::{Apu, Channel};

/// Read-back OR masks for 0x10..=0x26 (index `addr - 0x10`); NR52 (0x26) is built separately.
const MASKS: [u8; 0x17] = [
    0x80, 0x3F, 0x00, 0xFF, 0xBF, // NR10..NR14
    0xFF, 0x3F, 0x00, 0xFF, 0xBF, // 0x15 (unused), NR21..NR24
    0x7F, 0xFF, 0x9F, 0xFF, 0xBF, // NR30..NR34
    0xFF, 0xFF, 0x00, 0x00, 0xBF, // 0x1F (unused), NR41..NR44
    0x00, 0x00, 0x70, // NR50, NR51, NR52
];

/// The raw register bytes, 0x10..=0x26 (index `addr - 0x10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Regs {
    raw: [u8; 0x17],
}

impl Default for Regs {
    fn default() -> Self {
        Self::new()
    }
}

impl Regs {
    pub const fn new() -> Regs {
        Regs { raw: [0; 0x17] }
    }

    /// NR52 bit 7 (power).
    pub const fn powered(&self) -> bool {
        self.raw[0x16] & 0x80 != 0
    }

    /// NR50, the master levels.
    pub const fn nr50(&self) -> u8 {
        self.raw[0x14]
    }

    /// NR51, the panning.
    pub const fn nr51(&self) -> u8 {
        self.raw[0x15]
    }

    fn clear_sound(&mut self) {
        let mut i = 0;
        while i < 0x16 {
            self.raw[i] = 0;
            i += 1;
        }
    }
}

impl Apu {
    pub(super) fn reg_write(&mut self, addr: u8, value: u8) {
        if (0x30..=0x3F).contains(&addr) {
            self.wave.write_ram(addr - 0x30, value);
            return;
        }
        if !(0x10..=0x26).contains(&addr) {
            return;
        }
        if addr == 0x26 {
            let was = self.regs.powered();
            self.regs.raw[0x16] = value & 0x80;
            if was && value & 0x80 == 0 {
                self.power_off();
            }
            return;
        }
        if !self.regs.powered() {
            return; // clean rule 2
        }
        self.regs.raw[usize::from(addr - 0x10)] = value;
        match addr {
            0x10..=0x14 => self.pulse1.write(addr - 0x10, value),
            0x16..=0x19 => self.pulse2.write(addr - 0x15, value),
            0x1A..=0x1E => self.wave.write(addr - 0x1A, value),
            0x20..=0x23 => self.noise.write(addr - 0x1F, value),
            _ => {} // NR50, NR51 (VIN bits stored, ignored); 0x15, 0x1F unused
        }
    }

    /// Turning NR52 off: every register 0x10..=0x25 reads 0 and every voice stops (rule 2). Each
    /// voice gets a zero write (DAC off, nothing triggered); wave RAM is kept.
    fn power_off(&mut self) {
        self.regs.clear_sound();
        for r in 0..5 {
            self.pulse1.write(r, 0);
            self.wave.write(r, 0);
        }
        for r in 1..5 {
            self.pulse2.write(r, 0);
            self.noise.write(r, 0);
        }
        self.pulse1.disable();
        self.pulse2.disable();
        self.wave.disable();
        self.noise.disable();
    }

    pub(super) fn reg_read(&self, addr: u8) -> u8 {
        match addr {
            0x30..=0x3F => self.wave.read_ram(addr - 0x30),
            0x26 => {
                0x70 | (self.regs.raw[0x16] & 0x80)
                    | u8::from(self.pulse1.enabled())
                    | u8::from(self.pulse2.enabled()) << 1
                    | u8::from(self.wave.enabled()) << 2
                    | u8::from(self.noise.enabled()) << 3
            }
            0x10..=0x25 => {
                let i = usize::from(addr - 0x10);
                self.regs.raw[i] | MASKS[i]
            }
            _ => 0xFF,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::apu::Apu;

    #[test]
    fn t3_red_register_round_trip() {
        // A write then a read returns the stored value OR the §19.5 mask.
        let mut a = Apu::new();
        a.write(0x26, 0x80); // power on
        for (addr, value, read_back) in [
            (0x11, 0xC5, 0xFF), // NR11: mask 0x3F
            (0x12, 0xF3, 0xF3), // NR12: mask 0x00
            (0x1A, 0x80, 0xFF), // NR30: mask 0x7F
            (0x1C, 0x20, 0xBF), // NR32: mask 0x9F
            (0x24, 0x77, 0x77), // NR50: mask 0x00
            (0x25, 0xA5, 0xA5), // NR51: mask 0x00
        ] {
            a.write(addr, value);
            assert_eq!(a.read(addr), read_back, "register {addr:#04x}");
        }
    }
}
