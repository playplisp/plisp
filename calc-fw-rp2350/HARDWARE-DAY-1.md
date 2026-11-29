# Hardware day 1: memory backstops (MS5)

Run by hand on the Pico 2 + Debug Probe. Nothing here is proven by the build: it only compiles
(S-105). Contract: `docs/CONTRACTS.md` §18.3, §18.7. Code: `src/crash.rs`, `memory.x`.

Run `FW-1.md` first: flashing, the UART smoke test, the watchdog test and the 20 power pulls (FW-1 / IP-2). This file is its later section 7.

What is installed: `Metered<LlffHeap>` (heap = `HEAP_BUDGET`), MSPLIM = `_ram_origin` + 2 KB with
the UsageFault trampoline, CCR.STKOFHFNMIGN, UsageFault/MemManage/BusFault enabled, an MPU guard
(3 regions, `PRIVDEFENA=1`, privileged read-only; table `src/mpu_table.rs`), and a panic/fault handler that writes a
3-word note to `.uninit.CRASH_NOTE` and resets through the watchdog (1 ms timeout, reason
`TimedOut`, so the 3-resets boot-loop guard still counts it). The next boot prints `CRASH <kind>`.

## Before you start
- [ ] Flash the release build. UART0 GP0/GP1 at 115200 shows `BOOT`, and no `CRASH` line after a
      power-on (the note holds random RAM; a CRASH here means the magic check is too weak).
- [ ] Probe attached: `probe-rs` can halt and read memory. Find `NOTE` (`.uninit.CRASH_NOTE`) and
      `_stack_start`, `__sbss` in the ELF; check the stack top is below `__sdata`/`__sbss`.
      (`assert!(crash::layout_ok())` passes: `BOOT` appears at all.)
- [ ] Read MSPLIM (probe-rs register view) = `0x20000800`. Read `SCB->CCR` bit 10 = 1.
- [ ] Read MPU_TYPE.DREGION = 8; MPU_CTRL = 5; MPU_MAIR0 = `0x0000AA00`; region 0 RBAR/RLAR =
      `0x1FFFF005`/`0x1FFFFFE1`; region 1 = `0x20080005`/`0x20083FE1`; region 2 (XIP flash) =
      `0x10000004`/`0x10FFFFE3`; regions 3..7 RLAR read 0 (disabled).
- [ ] `NOTE` is at about `0x2007FFF4` (end of the statics, next to the boot ROM's scratch
      SRAM8/9). Check it is not inside the boot ROM's reach after a reset.

## 1. Panic -> reset -> CRASH panic
- [ ] Add a temporary `panic!()` on a key (or `Option::None.unwrap()`), flash, trigger it.
- [ ] Expect: the device resets within ~1 s with no hang, UART shows `BOOT` then `CRASH panic`.
- [ ] Reset again (RUN pin / power): no `CRASH` line (the note was cleared).
- [ ] Watchdog scratch0 count went up by one. The count clears after `HEALTHY_AFTER_MS` (5 s) of
      run time, so trigger the panic within 5 s of `BOOT`, three times in a row: then the boot
      prints the "3 watchdog resets" line and starts without the saved state.
- [ ] WARNING: the crash path calls `pause_on_debug(false)`. A chip that crashes while the probe
      has it halted resets anyway, and the debug session drops. Expected, not a fault.
- [ ] If the CRASH line never appears: `.uninit` RAM did not survive the reset. Look at `NOTE`
      right after the reset (halt on reset vector). Fallback: put the note in watchdog scratch
      1..3 (free for software; 4..7 are the boot ROM's).

## 2. Heap OOM (the meter)
- [ ] Type `(def a1 (pow 2 16000))` repeatedly (T-X1) until `!! out of memory`.
- [ ] Expect: the line prints, the next form works (`(+ 1 1)` -> `2`), no reset, no `CRASH`.
- [ ] Expect: the display and the wheel stay live while the heap is near full (the 1 ms task
      allocates small `Vec`s: if it panics, `CRASH panic` appears after the next boot: report it).
- [ ] The save after an OOM run: wait the idle time, `!! save failed` must not appear because of
      memory. Check the RESERVE value with the MS9 numbers.

## 3. Stack overflow (MSPLIM)
- [ ] Scratch build with `MAX_EVAL_DEPTH` raised (T-S7), or a recursive test function on a key.
- [ ] Expect: the device resets, the next boot prints `BOOT` then `CRASH stack`. No lockup: the
      LED/display come back. (If it locks up: the trampoline did not run, check MSPLIM and that
      `UsageFault` in the ELF is the trampoline, not `DefaultHandler`.)
- [ ] Same with a float op live in every frame (CONTROL.FPCA = 1; T-S9) and with SysTick/an
      interrupt firing at the limit (T-S8): stacking at the limit must also give `CRASH stack`.
- [ ] Overflow inside a priority-0 interrupt (a recursive call in the SWI_IRQ_1 task, or an
      embassy-rp IRQ): P0 equals the UsageFault priority, so the fault escalates to HardFault.
      Expect `CRASH stack` (HFSR.FORCED + CFSR.STKOF), not `CRASH fault`.
- [ ] A UsageFault that is not a stack overflow (execute a `udf` instruction on a key): expect
      `CRASH fault`, not `CRASH stack`.
- [ ] Not a stack overflow: a deep eval that stays under `MAX_EVAL_DEPTH` must print
      `!! stack overflow` with no reset.

## 4. MPU guard
- [ ] Scratch code: write one word at `0x2008_2000` (above SRAM). Expect `CRASH fault`.
- [ ] Scratch code: write one word at `0x1FFF_FFFC` (below the stack bottom, XIP window).
      Expect `CRASH fault` (MemManage). Note what the chip does WITHOUT the guard first if you
      can: ignored write, or BusFault.
- [ ] Read of `0x2008_2000`: expect a BusFault (`CRASH fault`) from the bus, not the MPU. Read of
      `0x1FFF_FFFC`: expected to succeed (the MPU guard is write/execute only, see `arm_mpu`).
- [ ] A normal session (typing, wheel, save to flash, About) runs for 10 minutes with the MPU on:
      no `CRASH fault`. (Proves the default map was left intact.)
- [ ] XIP flash guard (region 2, `0x1000_0000..0x10FF_FFFF`, RO + executable): scratch code writes
      one word at `0x1000_1000` (inside `.text`). Expect `CRASH fault` (MemManage). Without the
      region the write is silently ignored (the XIP window is not writable, rp-pac `xip_ctrl`
      WRITABLE_M0 = 0, so the store is downgraded to a read); that is why the guard exists.
- [ ] Same for `0x103F_FFFC` (end of the journal) and `0x10FF_FFFC` (end of the window):
      `CRASH fault`. A READ of each must work.
- [ ] Flash save path with the guard on: type, wait the idle time, `save` 10 times, reset: state
      restored, no `CRASH fault`. If a `CRASH fault` appears during a save, read MMFAR/CFSR: a hit
      in `0x1000_0000..` means the flash write path stores into the window (delete region 2); a hit
      in `0x2008_0000..` means the boot ROM wrote SRAM8/9 (shrink region 1 to `0x2008_2000..`).
- [ ] SRAM8/9 guard (region 1 from `0x2008_0000`): scratch write at `0x2008_0000`. Expect
      `CRASH fault`. (Nothing is linked there; memory.x names the banks SRAM8/SRAM9.)
- [ ] Left unguarded on purpose: XIP aliases `0x1100_0000+`, `0x1400_0000`, `0x1800_0000`,
      `0x1C00_0000` and XIP-cache-as-SRAM `0x13FF_C000` (boot ROM cache maintenance, embassy-rp
      reads, future PSRAM). A stray store there is not trapped.
- [ ] Crash before `embassy_rp::init` (the layout assert): the 1 ms watchdog may never count; the
      bounded spin then calls `SCB::sys_reset()`. Test by a temporary `assert!(false)` first in
      `main`: the chip must reset within about a second.
- [ ] A write one word below `_ram_origin + 0x800` through a non-SP pointer is NOT caught by
      anything (known gap: MSPLIM sees SP writes only).

## 5. Report back
Paste the UART log of 1-4, the MSPLIM/MPU register reads, and the free stack at idle (paint the
stack as calc-qemu does if you want the number). Anything that differs goes in
`docs/design/memory-spike-test-matrix.md` §9.
