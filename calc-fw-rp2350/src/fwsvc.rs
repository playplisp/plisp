//! The firmware's `Services` (docs/CONTRACTS.md §13, §14.7): state on littlefs2, a millisecond
//! clock, the watchdog, and the C-cancel flag. Build-only until the hardware arrives.
//!
//! * State: `calc_fw_rp2350::lstore`, littlefs2 over the last 1 MB of flash (reserved in
//!   memory.x). embassy-rp's blocking flash driver erases and programs from RAM inside a critical
//!   section, so interrupts (the 1 ms encoder/C sampler) pause for the ~50 ms one 4 KB erase takes.
//!   `RpStore` calls `alive` at each flash call.
//! * Watchdog: started in `main`, fed by the main loop every pass and by `cancel_requested`
//!   (long evaluations poll it), so a long but live evaluation does not reset the chip while a
//!   hung one does.
//! * `alive`: the watchdog feed, plus, on `board-frankenplisp`, the Sharp panel's VCOM keep-alive.
//! * C cancel: see `CScan`.
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use calc_core::editor::SAVE_IDLE_MS;
use calc_core::services::{IoError, IoOp, PowerState, SaveError, StoreWrite};
use calc_core::{DeviceInfo, Key, Services};
use calc_device::{KEYMAP, pins};
use calc_fw_rp2350::cancel::CancelEdge;
use calc_fw_rp2350::rowpin::{RawSio, SioRow, sample_row};
use calc_fw_rp2350::lstore::{BLOCK, BLOCKS, REGION, REGION_OFFSET, Store};
use calc_fw_rp2350::store::StoreError;
use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use embassy_rp::flash::{Blocking, Flash};
use embassy_rp::peripherals::{FLASH, WATCHDOG};
use embassy_rp::watchdog::Watchdog;
use embassy_time::{Duration, Instant};
use littlefs2::consts::{U4, U256};
use littlefs2::driver::Storage;
use littlefs2::io::{Error as LfsError, Result as LfsResult};

/// Pico 2 flash size.
pub const FLASH_SIZE: usize =
    if cfg!(feature = "board-frankenplisp") { 16 * 1024 * 1024 } else { 4 * 1024 * 1024 };
pub const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(1000);

pub type RpFlash = Flash<'static, FLASH, Blocking, FLASH_SIZE>;

/// An evaluation (or any `Editor::input`) is running: the main loop is not scanning the keypad,
/// so the 1 ms sampler may drive the C row itself.
pub static BUSY: AtomicBool = AtomicBool::new(false);
/// C has been held down during an evaluation. Read by `cancel_requested`.
pub static CANCEL: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    /// Provided by memory.x: where the STORE region starts.
    static _store_start: u32;
    static _store_len: u32;
}

/// Boot check: the linker's STORE region is where the store writes.
pub fn check_store_region() {
    let start = (&raw const _store_start) as usize;
    let len = (&raw const _store_len) as usize;
    assert!(start == 0x1000_0000 + REGION_OFFSET as usize);
    assert!(len == REGION);
}

/// Feed the watchdog. `Watchdog` holds no state (a phantom peripheral), so a throw-away handle is
/// as good as the one `main` started.
pub fn feed_watchdog() {
    // SAFETY: the watchdog peripheral is only ever used through this function and `main`'s `start`.
    let mut wd = Watchdog::new(unsafe { WATCHDOG::steal() });
    wd.feed(WATCHDOG_TIMEOUT);
}

/// "The main loop is alive": feed the watchdog and, on `board-frankenplisp`, keep the panel's VCOM
/// moving (`crate::franken_keepalive`; WS-FW-24). Call it from thread mode only.
pub fn alive() {
    feed_watchdog();
    #[cfg(feature = "board-frankenplisp")]
    crate::franken_keepalive();
}

/// Saves that failed (flash error or a snapshot over `MAX_PAYLOAD`). The main loop prints
/// `!! save failed` over UART whenever this grows.
pub static SAVE_ERRORS: AtomicU32 = AtomicU32::new(0);
/// A long evaluation saw `CANCEL` and aborted; the main loop takes it to swallow the C key event.
pub static C_CANCELLED: AtomicBool = AtomicBool::new(false);

/// The store region as a littlefs block device (the geometry of `fuzz/lfs_store.rs`).
pub struct RpStore(RpFlash);

/// Microseconds in the store's flash operations, for the demo's log.
#[cfg(feature = "demo-reel")]
pub static STORE_US: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

struct StoreTimer {
    #[cfg(feature = "demo-reel")]
    from: Instant,
}

impl StoreTimer {
    fn start() -> Self {
        StoreTimer {
            #[cfg(feature = "demo-reel")]
            from: Instant::now(),
        }
    }
}

#[cfg(feature = "demo-reel")]
impl Drop for StoreTimer {
    fn drop(&mut self) {
        STORE_US.fetch_add(self.from.elapsed().as_micros() as u32, Ordering::Relaxed);
    }
}

impl RpStore {
    pub fn new(flash: RpFlash) -> Self {
        RpStore(flash)
    }
}

impl Storage for RpStore {
    const READ_SIZE: usize = 16;
    const WRITE_SIZE: usize = 16;
    const BLOCK_SIZE: usize = BLOCK;
    const BLOCK_COUNT: usize = BLOCKS;
    const BLOCK_CYCLES: isize = 500;
    type CACHE_SIZE = U256;
    type LOOKAHEAD_SIZE = U4;

    fn read(&mut self, off: usize, buf: &mut [u8]) -> LfsResult<usize> {
        alive();
        let _t = StoreTimer::start();
        self.0
            .blocking_read(REGION_OFFSET + off as u32, buf)
            .map_err(|_| LfsError::IO)?;
        Ok(buf.len())
    }
    fn write(&mut self, off: usize, data: &[u8]) -> LfsResult<usize> {
        alive();
        let _t = StoreTimer::start();
        self.0
            .blocking_write(REGION_OFFSET + off as u32, data)
            .map_err(|_| LfsError::IO)?;
        Ok(data.len())
    }
    /// littlefs erases one 4 KB block per call (~50 ms with interrupts off).
    fn erase(&mut self, off: usize, len: usize) -> LfsResult<usize> {
        // Before and after: the panel must be polled between two erases (`frankenplisp`).
        alive();
        let _t = StoreTimer::start();
        let from = REGION_OFFSET + off as u32;
        self.0
            .blocking_erase(from, from + len as u32)
            .map_err(|_| LfsError::IO)?;
        alive();
        Ok(len)
    }
}

/// A wheel `LongPress` is waiting in the gesture queue (A4, §15.9 rule 2). Set by the 1 ms task
/// when it queues one, recomputed by the main loop whenever it takes a gesture off the queue, so
/// it is true exactly while a long press is queued. `cancel_requested` honours it even when the
/// long press arrived just before the evaluation began (keys and gestures are not ordered).
/// Unlike `CANCEL` it does not make the main loop swallow a C key press.
pub static LONG_PENDING: AtomicBool = AtomicBool::new(false);
/// `cancel_requested` stopped an evaluation because of `LONG_PENDING`: the main loop then drops the
/// turns and clicks queued while the device was busy (`GestureQueue::purge_before_long`).
pub static LONG_CANCELLED: AtomicBool = AtomicBool::new(false);

/// The firmware's `Services`: saved state and preferences in one record (`Store`).
/// A preference change is staged in memory and written by `flush_prefs_if_due`, not in the call.
pub struct FlashServices {
    store: Store<RpStore>,
    serial: Option<String>,
    /// When the oldest unwritten preference change was made (ms).
    prefs_since: Option<u64>,
    /// The owner pads (CADR-0137); only an RP2350B build has them.
    #[cfg(feature = "rp235xb")]
    pads: Option<calc_fw_rp2350::io_hw::Pads>,
}

impl FlashServices {
    /// `skip_load`: do not hand the saved state to the editor (3 watchdog resets in a row).
    pub fn new(flash: RpFlash, skip_load: bool) -> Self {
        // The 64-bit chip id from OTP (RP2350 unique id), read once; `None` if it cannot be read.
        let serial = embassy_rp::otp::get_chipid()
            .ok()
            .map(|id| alloc::format!("{id:016X}"));
        FlashServices {
            store: Store::open(RpStore::new(flash), skip_load),
            serial,
            prefs_since: None,
            #[cfg(feature = "rp235xb")]
            pads: None,
        }
    }

    /// Give the pads to apps: `io` then drives them.
    #[cfg(feature = "rp235xb")]
    #[cfg_attr(feature = "board-frankenplisp", allow(dead_code))]
    pub fn with_pads(mut self, pads: calc_fw_rp2350::io_hw::Pads) -> Self {
        self.pads = Some(pads);
        self
    }

    /// A preference change is staged and not written yet.
    pub fn prefs_unsaved(&self) -> bool {
        self.store.prefs_dirty()
    }

    /// Write staged preferences once they have been idle `SAVE_IDLE_MS` (the editor's own save
    /// cadence), or at once when the device is going off. A state save in between carries them.
    pub fn flush_prefs_if_due(&mut self, now_ms: u64, off: bool) {
        if !self.store.prefs_dirty() {
            self.prefs_since = None;
            return;
        }
        let since = *self.prefs_since.get_or_insert(now_ms);
        if off || now_ms.saturating_sub(since) >= SAVE_IDLE_MS {
            self.prefs_since = None;
            alive();
            Self::count(self.store.flush_prefs());
            alive();
        }
    }

    fn count(r: Result<(), StoreError>) {
        // Never silent: a refused or failed save leaves the previous record valid and bumps
        // `SAVE_ERRORS`, which the main loop reports over UART.
        if r.is_err() {
            SAVE_ERRORS.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Services for FlashServices {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.store.load_state()
    }

    fn save_state(&mut self, bytes: &[u8]) {
        alive();
        Self::count(self.store.save_state(bytes));
        alive();
    }

    fn now_ms(&mut self) -> u64 {
        Instant::now().as_millis()
    }

    fn cancel_requested(&mut self) -> bool {
        // Long evaluations poll this, which proves the main loop is alive.
        alive();
        let c = CANCEL.load(Ordering::Acquire);
        if c {
            C_CANCELLED.store(true, Ordering::Release);
        }
        if c {
            return true;
        }
        let long = LONG_PENDING.load(Ordering::Acquire);
        if long {
            LONG_CANCELLED.store(true, Ordering::Release);
        }
        long
    }

    fn device_info(&mut self) -> DeviceInfo {
        let (flash_used, flash_free) = match self.store.storage() {
            Some((u, f)) => (Some(u), Some(f)),
            None => (None, None),
        };
        DeviceInfo {
            model: calc_core::services::MODEL_NAME.into(),
            serial: self.serial.clone(),
            firmware_version: env!("CARGO_PKG_VERSION").into(),
            build_hash: env!("CALC_BUILD_HASH").into(),
            // calc-core's own version (`DeviceInfo::default()` reads it there).
            runtime_version: DeviceInfo::default().runtime_version,
            flash_used,
            flash_free,
            installed_apps: 0,
            power: None, // STUB(lane C): battery sensing is not wired yet.
        }
    }

    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.store.pref_get(key)
    }

    fn pref_set(&mut self, key: &str, value: u32) {
        Self::count(self.store.pref_stage(key, value));
    }

    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        self.store.app_get(app, key)
    }

    /// Never `LowPower`: the boards have no voltage sense yet (CADR-0058 decision 3).
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        alive();
        let r = self.store.app_commit(app, writes);
        alive();
        r
    }

    /// `None`: the board has no VBUS sense pin and no fuel gauge / battery ADC divider yet, so
    /// there is no battery glyph and no power animation (§16.1). Hardware follow-up in §14.7.
    fn power(&mut self) -> Option<PowerState> {
        None
    }

    /// The pads (CADR-0137), or `Unsupported` on a build or board without them.
    fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        #[cfg(feature = "rp235xb")]
        // No watchdog feed: one operation takes at most `IO_TIMEOUT_MS`, and the main loop feeds it,
        // so an app that is stuck in a loop of effects still resets the chip.
        if let Some(pads) = &mut self.pads {
            return pads.io(op, out);
        }
        let _ = (op, out);
        Err(IoError::Unsupported)
    }
}

/// One `Services` per target (§15.9 rule 9): the Editor and the Shell hold clones of this, so
/// there is one clock, one store and one set of preferences. Single core, and only the
/// thread-mode task touches it (the 1 ms task uses atomics), so `Rc<RefCell>` is enough; every
/// call borrows for its own duration only.
pub struct Shared<S>(Rc<RefCell<S>>);

impl<S> Shared<S> {
    pub fn new(s: S) -> Self {
        Shared(Rc::new(RefCell::new(s)))
    }

    pub fn with<R>(&self, f: impl FnOnce(&mut S) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }
}

impl<S> Clone for Shared<S> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }
}

impl<S: Services> Services for Shared<S> {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.0.borrow_mut().load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.0.borrow_mut().save_state(bytes)
    }
    fn now_ms(&mut self) -> u64 {
        self.0.borrow_mut().now_ms()
    }
    fn cancel_requested(&mut self) -> bool {
        self.0.borrow_mut().cancel_requested()
    }
    fn busy(&mut self) {
        self.0.borrow_mut().busy()
    }
    fn device_info(&mut self) -> DeviceInfo {
        self.0.borrow_mut().device_info()
    }
    fn pref_get(&mut self, key: &str) -> Option<u32> {
        self.0.borrow_mut().pref_get(key)
    }
    fn pref_set(&mut self, key: &str, value: u32) {
        self.0.borrow_mut().pref_set(key, value)
    }
    fn power(&mut self) -> Option<PowerState> {
        self.0.borrow_mut().power()
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        self.0.borrow_mut().store_get(app, key)
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<Item = Result<StoreWrite, SaveError>>,
    ) -> Result<(), SaveError> {
        self.0.borrow_mut().store_commit(app, writes)
    }
    fn io(&mut self, op: IoOp<'_>, out: &mut [u8]) -> Result<usize, IoError> {
        self.0.borrow_mut().io(op, out)
    }
}

/// PSM watchdog-select register (RP2350 PSM base 0x40018000, WDSEL at +0x8) and the value the
/// pico-sdk uses: PROC0, PROC1, SIO, XIP and everything else resets except the oscillators and
/// the power-on state machine itself. embassy-rp 0.10's `Watchdog::start` writes the RP2040 mask
/// (`0x0001ffff & !3`), which on RP2350 leaves parts of the chip out of the reset; write the
/// RP2350 value after `start`.
const PSM_WDSEL: usize = 0x4001_8008;
const PSM_WDSEL_RP2350: u32 = 0x01FF_FFF3;

pub fn fix_watchdog_reset_mask() {
    // SAFETY: one aligned 32-bit write to a PSM register, once at boot.
    unsafe { (PSM_WDSEL as *mut u32).write_volatile(PSM_WDSEL_RP2350) };
}

/// Watchdog scratch register 0 counts consecutive watchdog resets (0..3 are free for software on
/// RP2350; 4..7 belong to the boot ROM). Value = `BOOT_COUNT_MAGIC | count`.
const BOOT_COUNT_MAGIC: u32 = 0xCA1C_0000;
/// After this many watchdog resets in a row, boot without the saved state.
pub const MAX_WATCHDOG_BOOTS: u32 = 3;
/// A run this long (ms) counts as healthy and clears the count.
pub const HEALTHY_AFTER_MS: u64 = if cfg!(feature = "demo-reel") { 20_000 } else { 5_000 };

/// Call once at boot, before `Watchdog::start`. Returns the consecutive watchdog-reset count
/// including this boot (0 after a power-on or any other reset).
pub fn count_watchdog_boot(wd: &mut Watchdog) -> u32 {
    let timed_out = matches!(
        wd.reset_reason(),
        Some(embassy_rp::watchdog::ResetReason::TimedOut)
    );
    let prev = wd.get_scratch(0);
    let n = if timed_out && prev & 0xFFFF_0000 == BOOT_COUNT_MAGIC {
        (prev & 0xFFFF) + 1
    } else if timed_out {
        1
    } else {
        0
    };
    wd.set_scratch(0, BOOT_COUNT_MAGIC | n.min(0xFFFF));
    n
}

/// The run has been healthy: forget earlier watchdog resets.
pub fn clear_watchdog_boots() {
    // SAFETY: stateless handle, see `feed_watchdog`.
    let mut wd = Watchdog::new(unsafe { WATCHDOG::steal() });
    wd.set_scratch(0, BOOT_COUNT_MAGIC);
}

/// Reads the C key from the 1 ms interrupt task while the main loop is busy evaluating.
///
/// How it avoids fighting the main loop's matrix scan: the scan runs in thread mode and always
/// leaves every row released, an input with no output enabled (`Keypad::scan` over
/// `rowpin::RowPin`, tested in `rowpin`). The sampler runs above it (interrupt executor), so it
/// can never be interrupted by the scan, and it only touches the pins while `BUSY` is set, which
/// the main loop raises strictly outside `Keypad::scan`. So while it drives the C row, no other
/// row is driven (WS-FW-4: the matrix has no diodes).
///
/// Inside one sampler run (`rowpin::sample_row` over `rowpin::SioRow`, register order tested in
/// `rowpin`): set the C row's output level LOW, then enable its output (so it never drives HIGH
/// first); let the column settle; read the C column; set the level HIGH and hold it for the short
/// `rowpin::HIGH_PULSE_NS` pulse, which recharges the row and the C column through a held key;
/// then disable the output, so the row is released again. All of it is atomic with respect to the
/// main loop. It uses the SIO set/clear/in registers directly (atomic, on pins `main` already
/// configured); pulls and functions are not changed. The output level is left HIGH; the main
/// loop's `RowPin` always writes the level before it enables the output, so that does not matter.
/// It reads the physical key, so C and SHIFT then C both cancel.
#[cfg_attr(
    any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"),
    allow(dead_code)
)]
pub struct CScan {
    row: SioRow<RawSio>,
    col_bit: u32,
    /// Only a C press edge after the evaluation started cancels (`CancelEdge`).
    edge: CancelEdge,
}

/// Consecutive low samples (ms) that make a cancel; one sample is a bounce.
#[cfg_attr(
    any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"),
    allow(dead_code)
)]
const C_DEBOUNCE: u8 = 3;
/// CPU cycles to let the column settle after the row goes low: 10 us at `rowpin::SYS_CLK_HZ`.
const SETTLE_CYCLES: u32 = (10 * calc_fw_rp2350::rowpin::SYS_CLK_HZ as u64 / 1_000_000) as u32;
const _: () = assert!(SETTLE_CYCLES == 1500);

#[cfg_attr(
    any(feature = "board-pb1-two-wheels", feature = "board-frankenplisp"),
    allow(dead_code)
)]
impl CScan {
    /// Finds the C key in `KEYMAP`, so a keymap change needs no edit here.
    pub fn new() -> Self {
        let mut pos = None;
        for (r, row) in KEYMAP.iter().enumerate() {
            for (c, k) in row.iter().enumerate() {
                if *k == Some(Key::C) && pos.is_none() {
                    pos = Some((r, c));
                }
            }
        }
        let (r, c) = pos.expect("C is on the keypad");
        CScan {
            row: SioRow {
                sio: RawSio,
                bit: 1 << pins::ROW_PINS[r],
            },
            col_bit: 1 << pins::COL_PINS[c],
            edge: CancelEdge::new(C_DEBOUNCE),
        }
    }

    /// One 1 ms sample.
    pub fn poll(&mut self) {
        if !BUSY.load(Ordering::Acquire) {
            self.edge.idle();
            CANCEL.store(false, Ordering::Release);
            return;
        }
        // The rows (released, SIO function) and the columns (inputs, pull-up) are set up by `main`
        // before this task starts.
        let col_bit = self.col_bit;
        let down = sample_row(&mut self.row, || {
            cortex_m::asm::delay(SETTLE_CYCLES);
            RawSio::gpio_in() & col_bit == 0
        });
        if self.edge.sample(down) {
            CANCEL.store(true, Ordering::Release);
        }
    }
}
