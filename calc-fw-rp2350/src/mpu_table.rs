//! The MPU region table (PMSAv8) as pure data, so the host can check it (`cargo test -p
//! calc-fw-rp2350 --lib`) and the firmware build checks it at compile time (`const _` below).
//! `crash::arm_mpu` programs exactly this table; the rationale and the address map are in its doc
//! comment.

/// MAIR0 attribute index 0: Device-nGnRnE (0x00). Used by the RAM guard bands.
pub const ATTR_DEVICE: u8 = 0;
/// MAIR0 attribute index 1: Normal, write-through, non-transient, read-allocate (0xAA). This is the
/// attribute the default memory map gives the code region 0x0000_0000..0x1FFF_FFFF, so the flash
/// window keeps its behaviour. (The M33 in the RP2350 has no data cache; the value has no effect
/// beyond "Normal, not Device".)
pub const ATTR_NORMAL: u8 = 1;
/// Value for MPU_MAIR0: attr1 in byte 1, attr0 in byte 0.
pub const MAIR0: u32 = 0x0000_AA00;

/// Privileged read-only, unprivileged no access (AP = 0b10) is the only access this table uses:
/// every region is a write trap, never a permission grant.
pub const AP_RO_PRIV: u32 = 0b10 << 1;

#[derive(Clone, Copy)]
pub struct Region {
    /// First byte, 32-byte aligned.
    pub base: u32,
    /// Last byte (inclusive), `base..=last` is a whole number of 32-byte blocks.
    pub last: u32,
    /// Execute-never.
    pub xn: bool,
    /// MAIR0 attribute index.
    pub attr: u8,
}

impl Region {
    /// Value for MPU_RBAR (SH = non-shareable, AP = privileged read-only).
    pub const fn rbar(&self) -> u32 {
        self.base | AP_RO_PRIV | self.xn as u32
    }
    /// Value for MPU_RLAR (enabled).
    pub const fn rlar(&self) -> u32 {
        (self.last & !0x1F) | ((self.attr as u32) << 1) | 1
    }
}

/// XIP window 0 (QMI CS0): 16 MB at 0x1000_0000, of which the Pico 2 has 4 MB of flash (code +
/// store, memory.x FLASH + STORE). The rest mirrors it; a store there is silently downgraded to
/// a read (rp-pac xip_ctrl WRITABLE_M0 = 0), so the guard covers the whole window.
pub const FLASH_BASE: u32 = 0x1000_0000;
pub const FLASH_LAST: u32 = FLASH_BASE + 16 * 1024 * 1024 - 1;

/// Striped SRAM, and the crash note (3 words) inside it: no region may touch either.
pub const RAM_BASE: u32 = 0x2000_0000;
pub const RAM_LAST: u32 = 0x2007_FFFF;
pub const NOTE_BASE: u32 = 0x2007_FFF4;
pub const NOTE_LAST: u32 = NOTE_BASE + 11;

pub const REGIONS: [Region; 3] = [
    // 0: below the flip-link stack at RAM start.
    Region {
        base: 0x1FFF_F000,
        last: 0x1FFF_FFFF,
        xn: true,
        attr: ATTR_DEVICE,
    },
    // 1: past the end of the striped SRAM, over SRAM8/9 (0x2008_0000..0x2008_1FFF, unused by the
    //    link) and the unmapped space after it up to 0x2008_3FFF.
    Region {
        base: 0x2008_0000,
        last: 0x2008_3FFF,
        xn: true,
        attr: ATTR_DEVICE,
    },
    // 2: XIP flash window: privileged read-only, EXECUTABLE (code runs from here), Normal.
    Region {
        base: FLASH_BASE,
        last: FLASH_LAST,
        xn: false,
        attr: ATTR_NORMAL,
    },
];

pub const MAX_REGIONS: usize = 8;

/// Structural checks, usable in a `const` context: count, alignment, order, no overlap.
pub const fn table_ok(t: &[Region]) -> bool {
    if t.len() > MAX_REGIONS {
        return false;
    }
    let mut i = 0;
    while i < t.len() {
        let a = t[i];
        if a.base % 32 != 0 || (a.last.wrapping_add(1)) % 32 != 0 || a.base >= a.last {
            return false;
        }
        let mut j = i + 1;
        while j < t.len() {
            let b = t[j];
            if !(a.last < b.base || b.last < a.base) {
                return false;
            }
            j += 1;
        }
        i += 1;
    }
    true
}

/// True when no region in `t` touches `lo..=last`.
pub const fn clear_of(t: &[Region], lo: u32, last: u32) -> bool {
    let mut i = 0;
    while i < t.len() {
        if !(t[i].last < lo || last < t[i].base) {
            return false;
        }
        i += 1;
    }
    true
}

const _: () = assert!(table_ok(&REGIONS), "MPU region table is malformed");
const _: () = assert!(
    clear_of(&REGIONS, RAM_BASE, RAM_LAST),
    "an MPU region covers striped SRAM"
);
const _: () = assert!(
    clear_of(&REGIONS, NOTE_BASE, NOTE_LAST),
    "an MPU region covers the crash note"
);

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(r: &Region, lo: u32, last: u32) -> bool {
        !(r.last < lo || last < r.base)
    }

    #[test]
    fn table_is_well_formed() {
        assert!(table_ok(&REGIONS));
        assert!(REGIONS.len() <= MAX_REGIONS);
    }

    #[test]
    fn checker_rejects_bad_tables() {
        let ok = Region {
            base: 0x2008_0000,
            last: 0x2008_0FFF,
            xn: true,
            attr: 0,
        };
        let misaligned = Region {
            base: 0x2008_0010,
            ..ok
        };
        let inverted = Region {
            base: 0x2008_1000,
            last: 0x2008_0FFF,
            ..ok
        };
        let overlap = Region {
            base: 0x2008_0800,
            last: 0x2008_17FF,
            ..ok
        };
        assert!(table_ok(&[ok]));
        assert!(!table_ok(&[misaligned]));
        assert!(!table_ok(&[inverted]));
        assert!(!table_ok(&[ok, overlap]));
        assert!(!table_ok(&[ok; 9]));
    }

    #[test]
    fn no_read_only_region_touches_ram_or_the_crash_note() {
        // All of striped SRAM, 0x2000_0000..0x2008_0000, includes the note (3 words at 0x2007_FFF4).
        for r in &REGIONS {
            assert!(
                !overlaps(r, 0x2000_0000, 0x2007_FFFF),
                "{:#x} overlaps RAM",
                r.base
            );
            assert!(!overlaps(r, 0x2007_FFF4, 0x2007_FFF4 + 11));
        }
    }

    #[test]
    fn flash_window_is_executable_and_covers_the_linker_flash() {
        let (origin, len) = memory_x_region("FLASH");
        let (jorigin, jlen) = memory_x_region("STORE");
        assert_eq!(origin, FLASH_BASE);
        assert_eq!(jorigin, origin + len, "journal follows code");
        let end = jorigin + jlen - 1;
        let exec: Vec<_> = REGIONS.iter().filter(|r| !r.xn).collect();
        assert_eq!(exec.len(), 1, "exactly one executable region");
        assert!(
            exec[0].base <= origin && exec[0].last >= end,
            "covers code and journal"
        );
        assert_eq!(exec[0].attr, ATTR_NORMAL);
        // Every XN region is Device and away from flash.
        for r in REGIONS.iter().filter(|r| r.xn) {
            assert!(!overlaps(r, origin, end));
        }
    }

    #[test]
    fn register_values() {
        assert_eq!(
            (REGIONS[0].rbar(), REGIONS[0].rlar()),
            (0x1FFF_F005, 0x1FFF_FFE1)
        );
        assert_eq!(
            (REGIONS[1].rbar(), REGIONS[1].rlar()),
            (0x2008_0005, 0x2008_3FE1)
        );
        assert_eq!(
            (REGIONS[2].rbar(), REGIONS[2].rlar()),
            (0x1000_0004, 0x10FF_FFE3)
        );
    }

    /// `NAME : ORIGIN = 0x..., LENGTH = nK` out of memory.x (the linker script is the authority).
    fn memory_x_region(name: &str) -> (u32, u32) {
        let src = include_str!("../memory.x");
        let line = src
            .lines()
            .find(|l| l.trim_start().starts_with(name) && l.contains("ORIGIN"))
            .expect("region in memory.x");
        let origin = line
            .split("ORIGIN =")
            .nth(1)
            .unwrap()
            .split(',')
            .next()
            .unwrap()
            .trim();
        let (hex, plus) = match origin.split_once('+') {
            Some((a, b)) => (a.trim(), Some(b.trim())),
            None => (origin, None),
        };
        let mut o = u32::from_str_radix(hex.trim_start_matches("0x"), 16).unwrap();
        if let Some(p) = plus {
            o += k(p);
        }
        let len = k(line
            .split("LENGTH =")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .trim());
        (o, len)
    }

    fn k(s: &str) -> u32 {
        s.trim()
            .trim_end_matches('K')
            .trim()
            .parse::<u32>()
            .unwrap()
            * 1024
    }
}
