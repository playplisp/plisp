//! Fast flash reads for the frankenp'lisp's WeAct board (feature `demo-reel`).
//!
//! The boot ROM leaves the flash at a safe, slow setting: a third of the system clock, with the
//! 8-clock read command before every access. pico-sdk's second-stage loader for this board
//! (`boot2_w25q080.S`, `weact_studio_rp2350b_core.h`) runs it at half the system clock, 75 MHz, in
//! continuous read mode, with no command. The firmware runs from flash through a 16 KB cache, so
//! this is the price of every miss.
//!
//! embassy-rp runs the boot ROM's setup code (a copy at the start of BOOTRAM) again after each
//! erase and write. [`set`] puts the fast setup there, so it lasts.
use core::arch::global_asm;
use embassy_rp::pac::{BOOTRAM, QMI};
use embassy_rp::rom_data;

const BOOTRAM_WORDS: *mut u32 = BOOTRAM.as_ptr() as *mut u32;
/// The size embassy-rp copies.
const WORDS: usize = 64;

// The register values are those of `boot2_w25q080.S`: SCLK 8 mA and fast; the SD pads' Schmitt
// triggers off; COOLDOWN 1, RXDELAY 2, CLKDIV 2; EBh with mode bits A0h; a serial prefix, all else
// quad, 8 suffix bits, 16 dummy bits. One read with the prefix starts continuous mode, then the
// prefix length goes to 0. The status register is not written: `set` refuses a flash that the
// boot ROM does not already read in quad mode.
global_asm!(
    ".section .rodata.xip_fast, \"a\"",
    ".balign 4",
    ".thumb",
    ".global XIP_FAST",
    "XIP_FAST:",
    "    ldr r3, 2f",
    "    movs r0, #0x21",
    "    str r0, [r3, #4]",
    "    ldr r3, 3f",
    "    movs r0, #2",
    "    str r0, [r3, #8]",
    "    str r0, [r3, #12]",
    "    str r0, [r3, #16]",
    "    str r0, [r3, #20]",
    "    ldr r3, 4f",
    "    ldr r0, 5f",
    "    str r0, [r3, #0x0c]",
    "    ldr r0, 6f",
    "    str r0, [r3, #0x14]",
    "    ldr r0, 7f",
    "    str r0, [r3, #0x10]",
    "    dsb",
    "    ldr r1, 8f",
    "    ldr r1, [r1]",
    "    dsb",
    "    ldr r0, 9f",
    "    str r0, [r3, #0x10]",
    "    dsb",
    "    bx lr",
    ".balign 4",
    "2:  .word 0x40040000", // PADS_QSPI
    "3:  .word 0x40043000", // PADS_QSPI, the clear alias
    "4:  .word 0x400d0000", // QMI
    "5:  .word 0x40000202", // M0_TIMING
    "6:  .word 0x0000a0eb", // M0_RCMD
    "7:  .word 0x000492a8", // M0_RFMT with the prefix
    "8:  .word 0x14000000", // the uncached window: a real transfer
    "9:  .word 0x000482a8", // M0_RFMT without it
    ".global XIP_FAST_END",
    "XIP_FAST_END:",
    // Runs [connect, exit XIP, flush the cache, setup] from RAM: the flash is unreadable meanwhile.
    ".section .data.xip_restart, \"awx\"",
    ".balign 4",
    ".global xip_restart",
    ".type xip_restart, %function",
    ".thumb_func",
    "xip_restart:",
    "    push {{r4, lr}}",
    "    mov r4, r0",
    "    ldr r3, [r4]",
    "    blx r3",
    "    ldr r3, [r4, #4]",
    "    blx r3",
    "    ldr r3, [r4, #8]",
    "    blx r3",
    "    ldr r3, [r4, #12]",
    "    blx r3",
    "    pop {{r4, pc}}",
    ".text",
);

unsafe extern "C" {
    static XIP_FAST: u32;
    static XIP_FAST_END: u32;
    fn xip_restart(calls: *const [usize; 4]);
}

/// The boot ROM's setup code, kept to go back to.
static mut SLOW: [u32; WORDS] = [0; WORDS];

/// `M0_TIMING`, `M0_RCMD`, `M0_RFMT`: how the flash is read now.
pub fn regs() -> [u32; 3] {
    let m = QMI.mem(0);
    [m.timing().read().0, m.rcmd().read().0, m.rfmt().read().0]
}

/// Fast reads on or off. False when it did not take: the flash is not in quad mode, or BOOTRAM
/// refused the code. Main thread, one core.
pub fn set(fast: bool) -> bool {
    // SAFETY: core 1 never starts; interrupts are off, and no DMA reads flash, while the flash is
    // away. BOOTRAM's first 256 bytes hold this code and nothing else (RP2350 datasheet, boot RAM).
    critical_section::with(|_| unsafe {
        let slow = &mut *(&raw mut SLOW);
        if slow[0] == 0 {
            for (i, w) in slow.iter_mut().enumerate() {
                *w = BOOTRAM_WORDS.add(i).read_volatile();
            }
        }
        if regs()[1] & 0xff != 0xeb {
            return false;
        }
        let mut code = *slow;
        if fast {
            let from = &raw const XIP_FAST;
            let n = (&raw const XIP_FAST_END).offset_from(from) as usize;
            code = [0; WORDS];
            core::ptr::copy_nonoverlapping(from, code.as_mut_ptr(), n);
        }
        for (i, w) in code.iter().enumerate() {
            BOOTRAM_WORDS.add(i).write_volatile(*w);
        }
        if (0..WORDS).any(|i| BOOTRAM_WORDS.add(i).read_volatile() != code[i]) {
            return false;
        }
        let calls = [
            rom_data::connect_internal_flash::ptr() as usize,
            rom_data::flash_exit_xip::ptr() as usize,
            rom_data::flash_flush_cache::ptr() as usize,
            code.as_ptr() as usize | 1,
        ];
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
        xip_restart(&calls);
        true
    })
}
