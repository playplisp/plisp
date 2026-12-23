//! Memory backstops for the board (docs/CONTRACTS.md §18.7, S-105, matrix G15/G16). Bin-only.
//!
//! * MSPLIM + the UsageFault trampoline (copied from calc-qemu): a stack overflow raises STKOF;
//!   the trampoline lifts the limit before any push and records a crash.
//! * An MPU guard against stray stores below the stack and above SRAM (region table at `arm_mpu`).
//! * A crash note in `.uninit` RAM, then a watchdog reset; the next boot prints `CRASH <kind>`.
//!
//! The crash path allocates nothing, formats nothing and uses very little stack: it can run on the
//! stack reserve below MSPLIM, and after an out-of-memory panic.
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use calc_fw_rp2350::mpu_table;
use cortex_m::peripheral::{SCB, scb::Exception};
use cortex_m_rt::exception;
use embassy_rp::peripherals::WATCHDOG;
use embassy_rp::watchdog::Watchdog;

unsafe extern "C" {
    /// Top of the stack (initial SP). flip-link puts it at the start of RAM, growing down.
    static _stack_start: u32;
    /// memory.x: the literal RAM origin, the lowest address the stack can use.
    static _ram_origin: u32;
    static __sdata: u32;
    static __sbss: u32;
    static __suninit: u32;
}

/// Bytes above the RAM origin kept out of normal use: MSPLIM sits at origin + this, and the
/// overflow path runs inside it (after the trampoline lifts the limit).
pub const STACK_RESERVE: usize = 2048;

pub fn stack_top() -> usize {
    (&raw const _stack_start) as usize
}

pub fn stack_bottom() -> usize {
    (&raw const _ram_origin) as usize
}

/// Boot check: the statics sit above the stack top (flip-link in effect) and the stack is larger
/// than its reserve. Pure address compares, no panic path of its own.
pub fn layout_ok() -> bool {
    let top = stack_top();
    top <= (&raw const __sdata) as usize
        && top <= (&raw const __sbss) as usize
        && top <= (&raw const __suninit) as usize
        && stack_bottom() + STACK_RESERVE < top
}

// ---- the crash note ----------------------------------------------------------------------------

const NOTE_MAGIC: u32 = 0xC4A5_11ED;
const NOTE_XOR: u32 = 0xA5A5_A5A5;
const KIND_PANIC: u32 = 1;
const KIND_STACK: u32 = 2;
const KIND_FAULT: u32 = 3;

/// `[magic, kind, magic ^ kind ^ NOTE_XOR]`. `.uninit.*` is a NOLOAD section that cortex-m-rt's
/// link.x places in RAM after `.bss` and never zeroes or initialises, so it keeps its bytes over
/// a watchdog reset (SRAM is not part of what the watchdog resets). After a power-on the words are
/// random; the three-word check makes a false CRASH line 2^-64 likely.
#[unsafe(link_section = ".uninit.CRASH_NOTE")]
static mut NOTE: MaybeUninit<[u32; 3]> = MaybeUninit::uninit();

fn write_note(kind: u32) {
    let p = (&raw mut NOTE) as *mut u32;
    // SAFETY: the note is only written here (single core, interrupts off) and read in `take`.
    unsafe {
        p.write_volatile(NOTE_MAGIC);
        p.add(1).write_volatile(kind);
        p.add(2).write_volatile(NOTE_MAGIC ^ kind ^ NOTE_XOR);
    }
}

/// At boot, after `BOOT`: the kind of the previous run's crash (`"panic"`, `"stack"` or
/// `"fault"`), and the note is cleared. `None` when there is no valid note.
pub fn take() -> Option<&'static str> {
    let p = (&raw mut NOTE) as *mut u32;
    // SAFETY: called once at boot, before anything can write the note.
    let (m, k, c) = unsafe { (p.read_volatile(), p.add(1).read_volatile(), p.add(2).read_volatile()) };
    unsafe {
        p.write_volatile(0);
        p.add(1).write_volatile(0);
        p.add(2).write_volatile(0);
    }
    if m != NOTE_MAGIC || c != (m ^ k ^ NOTE_XOR) {
        return None;
    }
    match k {
        KIND_PANIC => Some("panic"),
        KIND_STACK => Some("stack"),
        KIND_FAULT => Some("fault"),
        _ => None,
    }
}

/// Write the note, then reset through the watchdog. The watchdog is used (not `SCB::sys_reset`)
/// because (1) a watchdog reset is what the rest of the firmware already survives and counts: the
/// reset reason is `TimedOut`, so `fwsvc::count_watchdog_boot` sees a crash loop and the third
/// repeat boots without the saved state (a `trigger_reset` would read as `Forced` and not count);
/// (2) it resets the whole chip through the PSM mask, including peripherals a fault may have left
/// in a bad state. The timeout is one millisecond, then spin.
fn crash(kind: u32) -> ! {
    cortex_m::interrupt::disable();
    write_note(kind);
    // SAFETY: stateless handle, see `fwsvc::feed_watchdog`.
    let mut wd = Watchdog::new(unsafe { WATCHDOG::steal() });
    wd.pause_on_debug(false);
    wd.start(embassy_time::Duration::from_millis(1));
    crate::fwsvc::fix_watchdog_reset_mask();
    // Backstop: the watchdog counts on the tick that `embassy_rp::init` sets up. A crash before
    // that (the layout assert, `arm`) would spin for ever, so bound the wait and reset by SCB.
    for _ in 0..10_000_000u32 {
        cortex_m::asm::nop();
    }
    SCB::sys_reset()
}

const CFSR: usize = 0xE000_ED28;
const HFSR: usize = 0xE000_ED2C;
/// CFSR.UFSR.STKOF (bit 4 of UFSR, UFSR is CFSR[31:16]).
const CFSR_STKOF: u32 = 1 << 20;
/// HFSR.FORCED: a configurable fault escalated to HardFault.
const HFSR_FORCED: u32 = 1 << 30;

#[inline(never)]
fn read_reg(a: usize) -> u32 {
    // SAFETY: architectural SCB registers.
    unsafe { (a as *const u32).read_volatile() }
}

/// A UsageFault that is not a stack overflow (UNDEFINSTR, INVSTATE, NOCP, UNALIGNED, ...).
extern "C" fn usage_fault_report() -> ! {
    crash(KIND_FAULT)
}

/// Starts in a row that never got healthy (`demo-reel`): `[magic, count, magic ^ count]`. In RAM, not
/// from the watchdog's reset reason, so a restart of any kind counts.
#[cfg(feature = "demo-reel")]
#[unsafe(link_section = ".uninit.STARTS")]
static mut STARTS: MaybeUninit<[u32; 3]> = MaybeUninit::uninit();

#[cfg(feature = "demo-reel")]
fn write_starts(n: u32) {
    let p = (&raw mut STARTS) as *mut u32;
    // SAFETY: written only from `main`, or with interrupts off on the way to the ROM loader.
    unsafe {
        p.write_volatile(NOTE_MAGIC);
        p.add(1).write_volatile(n);
        p.add(2).write_volatile(NOTE_MAGIC ^ n);
    }
}

/// Counts this start and returns how many came before it without a healthy run. Once, at boot.
#[cfg(feature = "demo-reel")]
pub fn count_start() -> u32 {
    let p = (&raw const STARTS) as *const u32;
    // SAFETY: plain words; the check refuses what a power-on left there.
    let [m, n, c] = [0, 1, 2].map(|i| unsafe { p.add(i).read_volatile() });
    let n = if m == NOTE_MAGIC && c == m ^ n { n } else { 0 };
    write_starts(n + 1);
    n
}

/// The run is healthy, or the ROM loader is next: forget the starts.
#[cfg(feature = "demo-reel")]
pub fn clear_starts() {
    write_starts(0);
}

/// Where the last panic was (`demo-reel`): the line, and the end of the file's name.
#[cfg(feature = "demo-reel")]
#[unsafe(link_section = ".uninit.CRASH_AT")]
static mut AT: MaybeUninit<(u32, [u8; 32])> = MaybeUninit::uninit();

#[cfg(feature = "demo-reel")]
fn write_at(info: &PanicInfo) {
    let mut at = (0u32, [b' '; 32]);
    if let Some(l) = info.location() {
        at.0 = l.line();
        let f = l.file().as_bytes();
        let n = f.len().min(32);
        for i in 0..n {
            at.1[i] = f[f.len() - n + i];
        }
    }
    // SAFETY: written only here, with interrupts off after it, and read at boot.
    unsafe { ((&raw mut AT) as *mut (u32, [u8; 32])).write_volatile(at) }
}

/// The place `write_at` kept. Only meaningful after `take` gave `"panic"`.
#[cfg(feature = "demo-reel")]
pub fn panic_at() -> (u32, [u8; 32]) {
    // SAFETY: plain bytes, any value is valid.
    unsafe { ((&raw const AT) as *const (u32, [u8; 32])).read_volatile() }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    #[cfg(feature = "demo-reel")]
    write_at(_info);
    crash(KIND_PANIC)
}

// Stack overflow: MSPLIM makes the push that would cross it raise a UsageFault (STKOF). The
// hardware writes no frame; the handler starts at the limit, so its first act (before any Rust
// prologue push) is to drop the limit and use the reserve below it. Same code as calc-qemu.
core::arch::global_asm!(
    ".section .text.UsageFault,\"ax\"",
    ".global UsageFault",
    ".type UsageFault,%function",
    ".thumb_func",
    "UsageFault:",
    "movs r0, #0",
    "msr MSPLIM, r0",
    // CFSR.STKOF (bit 20) decides the kind; registers only, nothing is pushed.
    "movw r1, #0xED28",
    "movt r1, #0xE000",
    "ldr r1, [r1]",
    "tst r1, #0x100000",
    "bne {stack}",
    "b {other}",
    stack = sym stack_overflow_report,
    other = sym usage_fault_report,
);

extern "C" fn stack_overflow_report() -> ! {
    crash(KIND_STACK)
}

#[exception]
fn MemoryManagement() -> ! {
    crash(KIND_FAULT)
}

#[exception]
fn BusFault() -> ! {
    crash(KIND_FAULT)
}

#[exception]
unsafe fn HardFault(_frame: &cortex_m_rt::ExceptionFrame) -> ! {
    // embassy-rp interrupts run at priority 0, the same as UsageFault, so an overflow inside one
    // escalates to HardFault: FORCED + STKOF still means stack overflow.
    if read_reg(HFSR) & HFSR_FORCED != 0 && read_reg(CFSR) & CFSR_STKOF != 0 {
        crash(KIND_STACK)
    }
    crash(KIND_FAULT)
}

/// NMI, SecureFault and unbound interrupts: leave a note instead of looping until the watchdog.
#[exception]
unsafe fn DefaultHandler(_irqn: i16) -> ! {
    crash(KIND_FAULT)
}

// ---- arming ------------------------------------------------------------------------------------

const MPU_TYPE: usize = 0xE000_ED90;
const MPU_CTRL: usize = 0xE000_ED94;
const MPU_RNR: usize = 0xE000_ED98;
const MPU_RBAR: usize = 0xE000_ED9C;
const MPU_RLAR: usize = 0xE000_EDA0;
const MPU_MAIR0: usize = 0xE000_EDC0;

/// SCB.CCR.STKOFHFNMIGN: ignore MSPLIM inside NMI and HardFault handlers, so a fault taken near the
/// limit can still run its handler.
const CCR_STKOFHFNMIGN: u32 = 1 << 10;

/// Install all backstops. Call first thing in `main`, after the heap is initialised.
pub fn arm() {
    // SAFETY: single-core start-up; touches only SCB, MSPLIM and the MPU.
    unsafe {
        let scb = &*SCB::PTR;
        scb.ccr.modify(|v| v | CCR_STKOFHFNMIGN);
        let mut p = cortex_m::Peripherals::steal();
        p.SCB.enable(Exception::UsageFault);
        p.SCB.enable(Exception::MemoryManagement);
        p.SCB.enable(Exception::BusFault);
        cortex_m::register::msplim::write((stack_bottom() + STACK_RESERVE) as u32);
    }
    arm_mpu();
}

/// MPU (PMSAv8, 8 regions on the RP2350; this uses 3, table in `calc_fw_rp2350::mpu_table`).
///
/// PMSAv8 has no "no access" AP encoding, and with `PRIVDEFENA = 0` every address the firmware
/// touches (flash/XIP and its aliases, boot ROM for flash programming, SRAM and the SRAM
/// mirrors, APB/AHB peripherals, SIO, USB DPRAM, the PPB) would need a region of its own; eight
/// do not cover that, and a missing one cannot be tested without the chip. So the choice is
/// `PRIVDEFENA = 1` (the default map stays for privileged code) and three regions that are
/// privileged read-only. Those bands therefore fault on WRITE (and, for the XN ones, execute);
/// a read of them is not trapped by the MPU (above SRAM the RP2350 bus faults on a read of an
/// unmapped address anyway; below RAM it reads the XIP window).
///
/// | # | Base | Last byte | Attr | What it catches |
/// |---|------------|------------|--------------------------|-----------------------------------|
/// | 0 | 0x1FFF_F000 | 0x1FFF_FFFF | RO priv, XN, Device-nGnRnE | a store past the stack bottom: flip-link puts the stack at 0x2000_0000, growing down into the XIP window just below it (4 KB) |
/// | 1 | 0x2008_0000 | 0x2008_3FFF | RO priv, XN, Device-nGnRnE | a store past the end of striped SRAM (the statics end at 0x2008_0000), over SRAM8/9 (0x2008_0000..0x2008_1FFF: memory.x declares them but nothing is linked there) and the unmapped space after (16 KB) |
/// | 2 | 0x1000_0000 | 0x10FF_FFFF | RO priv, executable, Normal WT (MAIR attr 1 = 0xAA) | a stray store into XIP window 0 (16 MB; the 4 MB flash with code and journal, mirrored above). Without the guard such a store is silently downgraded to a read (rp-pac xip_ctrl WRITABLE_M0 = 0). Executable so code still runs; Normal like the default map gives it |
///
/// Left unguarded on purpose: the XIP aliases 0x1100_0000+ (QMI CS1 / PSRAM, a future need),
/// 0x1400_0000 (no-alloc; `embassy-rp` reads it in `BackgroundRead::drop`), 0x1800_0000 (the
/// cache-maintenance window that the boot ROM's `flash_flush_cache` writes) and 0x1C00_0000
/// (uncached, untranslated alias; region 0 already sits in it at 0x1FFF_F000), plus the 16 KB
/// XIP-cache-as-SRAM at 0x13FF_C000. Flash is written only by the boot
/// ROM `flash_range_erase`/`flash_range_program` (QMI direct mode, from RAM, embassy-rp
/// `flash.rs`); the firmware never stores into the 0x1000_0000 window itself, so region 2 does not
/// touch that path. SRAM8/9 stay unlinked, but the boot ROM uses them as its scratch after a
/// reset: no ROM call the firmware makes is known to write there (the flash ROM calls run on the
/// caller's stack), unproven until the chip (HARDWARE-DAY-1.md section 4).
///
/// MSPLIM is the primary stack guard: it catches every SP-based push. The MPU catches what MSPLIM
/// cannot, a store through another register (a big array indexed past the end). A fault here is
/// MemManage, reported as `CRASH fault`.
fn arm_mpu() {
    // The table is `mpu_table::REGIONS` (host-tested, and checked at compile time).
    let regions = &mpu_table::REGIONS;
    // SAFETY: fixed architectural register addresses of the (secure) MPU, written once at start-up.
    unsafe {
        let w = |a: usize, v: u32| (a as *mut u32).write_volatile(v);
        let n = ((MPU_TYPE as *const u32).read_volatile() >> 8) & 0xFF;
        if (n as usize) < regions.len() {
            return;
        }
        cortex_m::asm::dmb();
        w(MPU_CTRL, 0);
        w(MPU_MAIR0, mpu_table::MAIR0); // attr 0 = Device-nGnRnE, attr 1 = Normal WT (0xAA)
        for (i, r) in regions.iter().enumerate() {
            w(MPU_RNR, i as u32);
            w(MPU_RBAR, r.rbar());
            w(MPU_RLAR, r.rlar());
        }
        // Regions the firmware does not use stay off, whatever the boot ROM left in them.
        for i in regions.len()..n as usize {
            w(MPU_RNR, i as u32);
            w(MPU_RLAR, 0);
        }
        w(MPU_CTRL, 0b101); // ENABLE | PRIVDEFENA
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
    }
}
