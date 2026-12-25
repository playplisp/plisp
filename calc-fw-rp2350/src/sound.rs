//! Sound for the demo image (feature `demo-reel`): the apps' songs and effects, played by the
//! `calc-audio` engine through the MAX98357A (PIO0 I2S, DMA). It renders on its own interrupt
//! executor, below USB, so an app that is slow to draw does not stop the music.
//!
//! 22,050 Hz, as in `ports/rp2350`: half the work of the 44.1 kHz of `docs/CONTRACTS.md` §19.13.
use calc_audio::{Command, Engine, SFX_BASE, SONG_BYTES, Timed};
use calc_core::app::AppSound;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use embassy_executor::InterruptExecutor;
use embassy_rp::gpio::Output;
use embassy_rp::interrupt::{InterruptExt, Priority};
use embassy_rp::peripherals::{DMA_CH0, PIN_12, PIN_13, PIN_14, PIO0};
use embassy_rp::pio::Pio;
use embassy_rp::pio_programs::i2s::{PioI2sOut, PioI2sOutProgram};
use embassy_rp::{Peri, bind_interrupts, dma, interrupt, pio};
use embassy_sync::blocking_mutex::CriticalSectionMutex;
use embassy_time::Instant;
use static_cell::ConstStaticCell;

bind_interrupts!(struct Irqs {
    PIO0_IRQ_0 => pio::InterruptHandler<PIO0>;
    DMA_IRQ_0 => dma::InterruptHandler<DMA_CH0>;
});

const RATE: u32 = 22_050;
/// Stereo frames a buffer: 23 ms.
const FRAMES: usize = 512;
/// What [`set_gain`] asked for. Off until the main loop has read the saved preference.
static GAIN: AtomicU16 = AtomicU16::new(0);

static EXECUTOR: InterruptExecutor = InterruptExecutor::new();
static ENGINE: ConstStaticCell<Engine> = ConstStaticCell::new(Engine::new(RATE));
static BUFFERS: ConstStaticCell<[[u32; FRAMES]; 2]> = ConstStaticCell::new([[0; FRAMES]; 2]);

/// What the main loop asked for and the engine has not taken yet. The newest wins.
struct Asked {
    stop: bool,
    song: Option<usize>,
    sfx: Option<usize>,
    song_bytes: [u8; SFX_BASE],
    sfx_bytes: [u8; SONG_BYTES - SFX_BASE],
}
static ASKED: CriticalSectionMutex<RefCell<Asked>> = CriticalSectionMutex::new(RefCell::new(Asked {
    stop: false,
    song: None,
    sfx: None,
    song_bytes: [0; SFX_BASE],
    sfx_bytes: [0; SONG_BYTES - SFX_BASE],
}));

/// Since the last [`stats`]: songs and effects started, and the longest render of one buffer (µs).
static STARTED: AtomicU32 = AtomicU32::new(0);
static LONGEST: AtomicU32 = AtomicU32::new(0);

#[interrupt]
unsafe fn SWI_IRQ_0() {
    unsafe { EXECUTOR.on_interrupt() }
}

/// Plays what an app asked for (`Shell::take_app_sound`).
pub fn play(sound: AppSound) {
    let effect = match &sound {
        AppSound::Sfx(id) => match calc_audio::sfx::song(id) {
            Some(s) => Some(s),
            None => return,
        },
        _ => None,
    };
    ASKED.lock(|a| {
        let mut a = a.borrow_mut();
        match &sound {
            AppSound::Stop => {
                (a.stop, a.song, a.sfx) = (true, None, None);
            }
            AppSound::Song(b) => {
                if !b.is_empty() && b.len() <= SFX_BASE {
                    a.song_bytes[..b.len()].copy_from_slice(b);
                    a.song = Some(b.len());
                }
            }
            AppSound::Sfx(_) => {
                let b = effect.as_ref().map_or(&[][..], |s| s.bytes());
                if !b.is_empty() && b.len() <= SONG_BYTES - SFX_BASE {
                    a.sfx_bytes[..b.len()].copy_from_slice(b);
                    a.sfx = Some(b.len());
                }
            }
        }
    });
}

/// The engine's gain from the next buffer on (`calc_fw_rp2350::mute::gain`). 0 also turns the amp off. True when it
/// is new.
pub fn set_gain(gain: u16) -> bool {
    let was = GAIN.load(Ordering::Relaxed);
    GAIN.store(gain, Ordering::Relaxed);
    was != gain
}

/// `(sounds started, longest render of a 23 ms buffer in µs)` since the last call.
pub fn stats() -> (u32, u32) {
    (STARTED.swap(0, Ordering::Relaxed), LONGEST.swap(0, Ordering::Relaxed))
}

/// Gives the engine what was asked for. The engine takes `Timed::now` commands at once, so
/// nothing waits in its ring. True when a sound starts.
fn take_asked(eng: &mut Engine, gain: u16) -> bool {
    ASKED.lock(|a| {
        let mut a = a.borrow_mut();
        let mut push = |c| {
            eng.push(Timed::now(c)).ok();
        };
        if core::mem::take(&mut a.stop) || a.song.is_some() {
            push(Command::SongStop);
        }
        if a.song.is_none() && a.sfx.is_none() {
            return false;
        }
        for (addr, value) in [(0x26, 0x80), (0x24, 0x77), (0x25, 0xFF)] {
            push(Command::Reg { addr, value });
        }
        push(Command::HostMaster { gain });
        let mut load = |base: usize, bytes: &[u8]| {
            for (n, chunk) in bytes.chunks(16).enumerate() {
                let mut data = [0u8; 16];
                data[..chunk.len()].copy_from_slice(chunk);
                let offset = (base + n * 16) as u16;
                push(Command::SongData { offset, len: chunk.len() as u8, data });
            }
        };
        let (song, sfx) = (a.song.take(), a.sfx.take());
        if let Some(n) = song {
            load(0, &a.song_bytes[..n]);
        }
        if let Some(n) = sfx {
            load(SFX_BASE, &a.sfx_bytes[..n]);
        }
        if let Some(n) = song {
            push(Command::SongPlay { len: n as u16 });
            STARTED.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(n) = sfx {
            push(Command::SfxPlay { len: n as u16 });
            STARTED.fetch_add(1, Ordering::Relaxed);
        }
        true
    })
}

/// After this many buffers without a sound (4.6 s, longer than any rest in a song) the engine
/// stands still until an app asks for a sound: most apps have none, and it takes CPU time.
const QUIET: u32 = 200;

fn render(eng: &mut Engine, out: &mut [u32; FRAMES], quiet: &mut u32, gain: u16) {
    let from = Instant::now();
    if take_asked(eng, gain) {
        *quiet = 0;
    }
    if *quiet >= QUIET {
        let level = out[FRAMES - 1];
        out.fill(level);
        return;
    }
    let mut pcm = [0i16; 128];
    for words in out.chunks_exact_mut(64) {
        eng.render(&mut pcm);
        for (w, lr) in words.iter_mut().zip(pcm.chunks_exact(2)) {
            *w = (u32::from(lr[0] as u16) << 16) | u32::from(lr[1] as u16);
        }
    }
    *quiet = if out.iter().all(|w| *w == out[0]) { *quiet + 1 } else { 0 };
    LONGEST.fetch_max(from.elapsed().as_micros() as u32, Ordering::Relaxed);
}

/// Starts the engine. `sd` is the amp's shutdown pin, low until there is a gain.
pub fn start(
    pio: Peri<'static, PIO0>,
    dma: Peri<'static, DMA_CH0>,
    din: Peri<'static, PIN_12>,
    bclk: Peri<'static, PIN_13>,
    lrc: Peri<'static, PIN_14>,
    sd: Output<'static>,
) {
    calc_core::clojure_app::set_sound(true);
    let Pio { mut common, sm0, .. } = Pio::new(pio, Irqs);
    let program = PioI2sOutProgram::new(&mut common);
    let mut out =
        PioI2sOut::new(&mut common, sm0, dma, Irqs, din, bclk, lrc, RATE, 16, &program);
    out.start();
    interrupt::SWI_IRQ_0.set_priority(Priority::P3);
    EXECUTOR.start(interrupt::SWI_IRQ_0).spawn(run(out, sd).unwrap());
}

#[embassy_executor::task]
async fn run(mut out: PioI2sOut<'static, PIO0, 0>, mut sd: Output<'static>) {
    let eng = ENGINE.take();
    let [mut playing, mut next] = BUFFERS.take().each_mut();
    let mut quiet = QUIET;
    let mut gain = 0;
    loop {
        let asked = GAIN.load(Ordering::Relaxed);
        if asked != gain {
            gain = asked;
            sd.set_level((gain != 0).into());
            eng.push(Timed::now(Command::HostMaster { gain })).ok();
            quiet = 0; // a song that stood still goes on
        }
        // The next buffer is rendered while the DMA sends this one.
        let sent = out.write(playing);
        render(eng, next, &mut quiet, gain);
        sent.await;
        core::mem::swap(&mut playing, &mut next);
    }
}
