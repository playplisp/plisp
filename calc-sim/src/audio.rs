//! calc-sim sound: the audio backend interface, desktop output and the sound panel
//! (docs/CONTRACTS.md §7.5, §19.3, §19.4, §19.12; S-203, S-210). Owned by lane W (SND1-T9).
//!
//! Desktop: a cpal output stream whose callback runs `calc_audio::Engine`, fed by a
//! `Spsc<Timed, 64>` ring that the UI thread fills. The web backend (`audio_web.rs`, SND1-T10)
//! implements `AudioBackend` too. With no output device (or on wasm32 until T10 lands) the backend
//! is silent and the sim keeps running.
//!
//! The device opens lazily, on the first command, so a sim that never makes a sound never touches
//! the audio hardware (and unit tests never do: under `cfg(test)` the device never opens).

use calc_audio::{At, Command, Engine, Output, Spsc, SystemSound, Timed, slider_to_q15};
use calc_core::keys::{ALL_KEYS, Key};
use calc_core::shell::SoundCue;
use std::sync::Arc;

/// The key-sound preference values (`PREF_KEY_SOUND`, §19.12): 0 Off, 1 Click, 2 Tone.
pub const KEY_SOUND_OFF: u32 = 0;
pub const KEY_SOUND_CLICK: u32 = 1;
pub const KEY_SOUND_TONE: u32 = 2;

/// The ring between the UI thread (the one producer) and the audio callback (the one consumer).
/// It holds the longest song (4 096 bytes, 256 chunks) sent in one frame.
pub type CmdRing = Spsc<Timed, 512>;

/// Frames the callback renders per `Engine::render` call (the scratch size). A bigger device
/// buffer is filled in chunks of this size.
pub const SCRATCH_FRAMES: usize = 512;
/// The device buffer asked of cpal, in frames (clamped to the device's range). At 48 kHz that is
/// 5.3 ms; a device that reports no range keeps its own default.
pub const BUFFER_FRAMES: u32 = 256;
/// The master slider's default position, in permille.
pub const DEFAULT_MASTER_PERMILLE: u16 = 700;

/// What a host backend offers the UI. The web backend (T10) implements it too.
pub trait AudioBackend {
    /// Queue one command for the engine. `false` = dropped (no device, or the ring was full).
    fn send(&mut self, t: Timed) -> bool;
}

/// The index of `k` in `ALL_KEYS` (the `Tone` argument, §19.12). A key not in the table maps to 0.
pub fn tone_index(k: Key) -> u8 {
    ALL_KEYS.iter().position(|&x| x == k).unwrap_or(0) as u8
}

/// A shell cue to an engine command, given the key-sound preference (§19.12): Off makes no tone (the
/// shell still queues one `Click` when SHIFT+0 turns the sound on, ASK-0104); `Click` is `SystemSound::Click` and `Tone(k)` is `SystemSound::Tone(i)`, `i` the
/// index of `k` in `ALL_KEYS`.
pub fn cue_command(pref: u32, cue: SoundCue) -> Option<Timed> {
    let s = match cue {
        SoundCue::Tone(_) if pref == KEY_SOUND_OFF => return None,
        SoundCue::Click => SystemSound::Click,
        SoundCue::Tone(k) => SystemSound::Tone(tone_index(k)),
    };
    Some(Timed {
        at: At::Now,
        cmd: Command::System(s),
    })
}

/// A slider position (0.0 = bottom, 1.0 = top; outside is clamped) to permille 0..=1000.
/// Position 0 is permille 0, the mute stop. The curve from permille to gain is
/// `calc_audio::slider_to_q15` (T4's), not ours.
pub fn position_to_permille(pos: f32) -> u16 {
    if pos.is_nan() {
        return 0;
    }
    (pos.clamp(0.0, 1.0) * 1000.0).round() as u16
}

/// The `HostMaster` command for a slider position in permille.
pub fn master_command(permille: u16) -> Timed {
    Timed {
        at: At::Now,
        cmd: Command::HostMaster {
            gain: slider_to_q15(permille.min(1000)),
        },
    }
}

/// The audio callback's whole job, kept free of cpal so it can be tested: pop the ring into the
/// engine, render into a scratch buffer allocated once here, and copy out. `fill` allocates
/// nothing (the scratch never grows; chunks are `SCRATCH_FRAMES` at most).
pub struct Callback {
    engine: Box<Engine>,
    ring: Arc<CmdRing>,
    /// One command popped from the ring that the engine's own ring refused (full); retried first.
    stash: Option<Timed>,
    scratch: Vec<i16>,
}

impl Callback {
    pub fn new(rate_hz: u32, ring: Arc<CmdRing>) -> Callback {
        Callback {
            engine: Box::new(Engine::new(rate_hz)),
            ring,
            stash: None,
            scratch: vec![0; SCRATCH_FRAMES * 2],
        }
    }

    /// The engine's own rate (clamped to its range; may differ from the device rate).
    pub fn rate(&self) -> u32 {
        self.engine.rate()
    }

    /// The scratch capacity in samples (tests check it never changes: no allocation in `fill`).
    pub fn scratch_capacity(&self) -> usize {
        self.scratch.capacity()
    }

    fn drain(&mut self) {
        loop {
            let t = match self.stash.take().or_else(|| self.ring.pop()) {
                Some(t) => t,
                None => return,
            };
            if let Err(t) = self.engine.push(t) {
                self.stash = Some(t);
                return;
            }
        }
    }

    /// Fill `out` (interleaved, `channels` per frame). Channels 0 and 1 carry L and R; more are
    /// silent; one channel carries the mono mix. A trailing partial frame is silent.
    pub fn fill<T: Copy>(
        &mut self,
        out: &mut [T],
        channels: usize,
        silence: T,
        conv: fn(i16) -> T,
    ) {
        if channels == 0 {
            return;
        }
        self.drain();
        for chunk in out.chunks_mut(channels * SCRATCH_FRAMES) {
            let frames = chunk.len() / channels;
            let buf = &mut self.scratch[..frames * 2];
            self.engine.render(buf);
            for (f, frame) in chunk.chunks_mut(channels).enumerate() {
                if frame.len() < channels {
                    frame.fill(silence); // a trailing partial frame
                    continue;
                }
                let (l, r) = (buf[2 * f], buf[2 * f + 1]);
                if channels == 1 {
                    frame[0] = conv(((i32::from(l) + i32::from(r)) / 2) as i16);
                } else {
                    frame[0] = conv(l);
                    frame[1] = conv(r);
                    frame[2..].fill(silence);
                }
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) / 32768.0
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn i16_id(s: i16) -> i16 {
    s
}

/// The output rate to open, given the device default and its supported `(min, max)` rate ranges.
/// The engine clamps to `RATE_MIN..=RATE_MAX`, so a rate outside that would play at the wrong
/// pitch: the default if it is inside; else 48 000, then 44 100, if some range holds it; else the
/// nearest in-range rate any range offers; else `None` (the caller runs silent).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn choose_rate(default_hz: u32, ranges: &[(u32, u32)]) -> Option<u32> {
    use calc_audio::{RATE_MAX, RATE_MIN};
    let ok = |r: u32| (RATE_MIN..=RATE_MAX).contains(&r);
    if ok(default_hz) {
        return Some(default_hz);
    }
    for pref in [48_000, 44_100] {
        if ranges.iter().any(|&(lo, hi)| lo <= pref && pref <= hi) {
            return Some(pref);
        }
    }
    ranges
        .iter()
        .filter_map(|&(lo, hi)| {
            let (lo, hi) = (lo.max(RATE_MIN), hi.min(RATE_MAX));
            (lo <= hi).then(|| default_hz.clamp(lo, hi))
        })
        .min_by_key(|r| r.abs_diff(default_hz))
}

/// The desktop backend. Cheap to construct; the device opens on the first `send`.
pub struct Audio {
    state: State,
    master_permille: u16,
    output: Output,
    /// The host muted the sim: nothing is sent.
    muted: bool,
    /// The calculator's Sound preference is off: nothing is sent.
    off: bool,
    /// The looping song the app asked for last, until it stops it.
    music: Option<Vec<u8>>,
    /// Whether a sound sent in the last frame could be heard.
    audible: bool,
    /// The Volume preference last applied.
    volume: u32,
    /// Commands dropped (no device, or a full ring).
    dropped: u32,
}

enum State {
    /// Not tried yet.
    Closed,
    /// No device or no wasm backend yet, or a failed open: the sim runs silent.
    Silent,
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(test, allow(dead_code))] // never opened under test
    Open {
        ring: Arc<CmdRing>,
        _stream: desktop::Stream,
    },
}

impl Default for Audio {
    fn default() -> Self {
        Audio {
            state: State::Closed,
            master_permille: DEFAULT_MASTER_PERMILLE,
            output: Output::Speaker,
            muted: false,
            off: false,
            music: None,
            audible: false,
            volume: 0,
            dropped: 0,
        }
    }
}

impl Audio {
    /// A backend with no device: every command is dropped and counted. The fallback after a failed
    /// open, and the no-device path of the tests.
    pub fn silent() -> Audio {
        Audio {
            state: State::Silent,
            ..Audio::default()
        }
    }

    /// True when a device is open and the callback runs.
    pub fn has_device(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return matches!(self.state, State::Open { .. });
        #[cfg(target_arch = "wasm32")]
        false
    }

    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    pub fn master_permille(&self) -> u16 {
        self.master_permille
    }

    pub fn output(&self) -> Output {
        self.output
    }

    /// Set the master volume (permille, 0 = mute) and tell the engine.
    pub fn set_master(&mut self, permille: u16) {
        self.master_permille = permille.min(1000);
        self.send(master_command(self.master_permille));
    }

    /// Choose speaker (mono, high-pass) or headphones (stereo) and tell the engine.
    pub fn set_output(&mut self, o: Output) {
        self.output = o;
        self.send(Timed {
            at: At::Now,
            cmd: Command::HostOutput(o),
        });
    }

    /// Send several commands in order. Returns how many were queued.
    pub fn send_all(&mut self, cmds: &[Timed]) -> usize {
        cmds.iter().filter(|&&t| self.send(t)).count()
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Stop what plays, if anything was ever sent.
    pub fn silence(&mut self) {
        if !matches!(self.state, State::Closed) {
            self.send(now(Command::AllOff));
        }
    }

    /// Apply the calculator's Sound and Volume preferences (each frame; a change acts once).
    pub fn set_prefs(&mut self, on: bool, volume: u32) {
        if !on && !self.off {
            self.silence();
        }
        self.off = !on;
        if volume != self.volume {
            self.volume = volume;
            let permille = (volume.min(10) * 100) as u16;
            if matches!(self.state, State::Closed) {
                self.master_permille = permille; // sent when the device opens
            } else {
                self.set_master(permille);
            }
        }
    }

    /// Mute (what plays stops; on the web no audio is loaded while muted) or unmute.
    pub fn set_muted(&mut self, muted: bool) {
        if muted {
            self.silence();
        }
        self.muted = muted;
        #[cfg(target_arch = "wasm32")]
        crate::audio_web::enable(!muted);
    }

    /// Play an SNG1 song (§19.10) in place of the one that plays now. The master level goes with
    /// it: the web page drops everything sent before the first input, the panel's level included.
    /// A looping song is kept, so that it starts when the sound comes on later (an unmute, the
    /// first input on the web).
    pub fn play_song(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || bytes.len() > calc_audio::SFX_BASE {
            return;
        }
        // Header byte 9: 0xFF = the song ends.
        self.music = (bytes.get(9) != Some(&0xFF)).then(|| bytes.to_vec());
        self.send(stop_command());
        self.start_song(bytes);
    }

    fn start_song(&mut self, bytes: &[u8]) {
        self.send(master_command(self.master_permille));
        self.send_all(&song_commands(bytes));
    }

    /// Nothing plays and no music waits (an embed reset).
    pub fn forget_music(&mut self) {
        self.music = None;
        self.silence();
    }

    /// Stop the song and any effect.
    pub fn stop_song(&mut self) {
        self.music = None;
        self.send(stop_command());
    }

    /// Play an SNG1 song over the music (§19.10 `SfxPlay`).
    pub fn play_sfx(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || bytes.len() > calc_audio::SONG_BYTES - calc_audio::SFX_BASE {
            return;
        }
        self.send(master_command(self.master_permille));
        self.send_all(&load_commands(calc_audio::SFX_BASE, bytes));
        self.send(now(Command::SfxPlay {
            len: bytes.len() as u16,
        }));
    }

    /// Once a frame: the music starts when the sound can be heard again.
    pub fn frame(&mut self) {
        #[cfg(target_arch = "wasm32")]
        let ready = crate::audio_web::ready();
        #[cfg(not(target_arch = "wasm32"))]
        let ready = true;
        let audible = ready && !self.muted && !self.off;
        if audible && !self.audible && !matches!(self.state, State::Closed) {
            // A level set while nothing was heard was dropped.
            self.send(master_command(self.master_permille));
        }
        if audible
            && !self.audible
            && let Some(m) = self.music.take()
        {
            self.start_song(&m);
            self.music = Some(m);
        }
        self.audible = audible;
    }

    fn ensure_open(&mut self) {
        if !matches!(self.state, State::Closed) {
            return;
        }
        self.state = State::Silent;
        // The web worklet starts at the engine defaults; replay the panel's state once.
        #[cfg(target_arch = "wasm32")]
        {
            let (m, o) = (self.master_permille, self.output);
            self.send(master_command(m));
            self.send(Timed {
                at: At::Now,
                cmd: Command::HostOutput(o),
            });
        }
        // Unit tests never open the audio hardware.
        #[cfg(all(not(target_arch = "wasm32"), not(test)))]
        match desktop::open() {
            Ok((ring, stream)) => {
                self.state = State::Open {
                    ring,
                    _stream: stream,
                };
                // The engine starts at its own defaults; replay the panel's state.
                let (m, o) = (self.master_permille, self.output);
                self.send(master_command(m));
                self.send(Timed {
                    at: At::Now,
                    cmd: Command::HostOutput(o),
                });
            }
            Err(e) => eprintln!("calc-sim audio: {e}; running silent"),
        }
    }
}

impl AudioBackend for Audio {
    fn send(&mut self, t: Timed) -> bool {
        if self.muted || self.off {
            return false;
        }
        self.ensure_open();
        #[cfg(not(target_arch = "wasm32"))]
        if let State::Open { ring, .. } = &self.state
            && ring.push(t).is_ok()
        {
            return true;
        }
        // The web: the worklet backend (SND1-T10) batches and posts to the page.
        #[cfg(target_arch = "wasm32")]
        if crate::audio_web::WebAudio.send(t) {
            return true;
        }
        let _ = t;
        self.dropped = self.dropped.saturating_add(1);
        false
    }
}

/// Linux builds have no cpal (`calc-sim/Cargo.toml`): the desktop sim runs silent there.
#[cfg(all(not(target_arch = "wasm32"), target_os = "linux"))]
mod desktop {
    use super::*;
    pub struct Stream;

    #[cfg_attr(test, allow(dead_code))] // never called under test
    pub fn open() -> Result<(Arc<CmdRing>, Stream), String> {
        Err("no sound in a Linux build of the desktop sim".into())
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "linux")))]
mod desktop {
    use super::*;
    pub type Stream = cpal::Stream;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::{BufferSize, SampleFormat, SupportedBufferSize};

    #[cfg_attr(test, allow(dead_code))] // never called under test
    pub fn open() -> Result<(Arc<CmdRing>, cpal::Stream), String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "no output device".to_string())?;
        let mut supported = device
            .default_output_config()
            .map_err(|e| format!("no output config: {e}"))?;
        let default_hz = supported.sample_rate();
        // The engine clamps its rate to RATE_MIN..=RATE_MAX; never play at a wrong pitch.
        if !(calc_audio::RATE_MIN..=calc_audio::RATE_MAX).contains(&default_hz) {
            let ranges: Vec<_> = device
                .supported_output_configs()
                .map_err(|e| format!("no output configs: {e}"))?
                .filter(|r| matches!(r.sample_format(), SampleFormat::F32 | SampleFormat::I16))
                .collect();
            let spans: Vec<(u32, u32)> = ranges
                .iter()
                .map(|r| (r.min_sample_rate(), r.max_sample_rate()))
                .collect();
            let rate = choose_rate(default_hz, &spans).ok_or_else(|| {
                format!("the device rate {default_hz} Hz is outside the engine range and no other is offered")
            })?;
            supported = ranges
                .into_iter()
                .find_map(|r| r.try_with_sample_rate(rate))
                .ok_or_else(|| format!("no config at {rate} Hz"))?;
        }
        let mut config = supported.config();
        config.buffer_size = match supported.buffer_size() {
            SupportedBufferSize::Range { min, max } => {
                BufferSize::Fixed(BUFFER_FRAMES.clamp(*min, *max))
            }
            SupportedBufferSize::Unknown => BufferSize::Default,
        };
        let channels = usize::from(config.channels);
        let ring: Arc<CmdRing> = Arc::new(Spsc::new());
        let mut cb = Callback::new(config.sample_rate, Arc::clone(&ring));
        let err = |e| eprintln!("calc-sim audio stream error: {e}");
        let stream = match supported.sample_format() {
            SampleFormat::F32 => device.build_output_stream(
                config,
                move |out: &mut [f32], _| cb.fill(out, channels, 0.0, i16_to_f32),
                err,
                None,
            ),
            SampleFormat::I16 => device.build_output_stream(
                config,
                move |out: &mut [i16], _| cb.fill(out, channels, 0, i16_id),
                err,
                None,
            ),
            f => return Err(format!("unsupported sample format {f:?}")),
        }
        .map_err(|e| format!("cannot open the stream: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("cannot start the stream: {e}"))?;
        Ok((ring, stream))
    }
}

// ---- Demo sounds for the panel buttons (all `At::Now`; each at most 40 commands) --------------

fn reg(addr: u8, value: u8) -> Timed {
    Timed {
        at: At::Now,
        cmd: Command::Reg { addr, value },
    }
}

fn now(cmd: Command) -> Timed {
    Timed { at: At::Now, cmd }
}

/// Power the APU on and route everything to both sides at full level.
fn apu_on() -> Vec<Timed> {
    vec![reg(0x26, 0x80), reg(0x24, 0x77), reg(0x25, 0xFF)]
}

/// The demo voices of the panel: 0 pulse 1, 1 pulse 2, 2 wave, 3 noise.
pub fn demo_voice(voice: u8) -> Vec<Timed> {
    let mut v = apu_on();
    match voice {
        0 => v.extend([
            reg(0x10, 0x00),
            reg(0x11, 0x80),
            reg(0x12, 0xF3),
            reg(0x13, 0xD6),
            reg(0x14, 0x86), // trigger, period 0x6D6: 440 Hz
        ]),
        1 => v.extend([
            reg(0x16, 0x40),
            reg(0x17, 0xF3),
            reg(0x18, 0x39),
            reg(0x19, 0x87), // period 0x739: about 659 Hz
        ]),
        2 => {
            v.push(reg(0x1A, 0x00));
            for i in 0..16u8 {
                // A triangle over 32 samples, high nibble first.
                let a = |n: u8| if n < 16 { n } else { 31 - n };
                v.push(reg(0x30 + i, (a(2 * i) << 4) | a(2 * i + 1)));
            }
            v.extend([
                reg(0x1A, 0x80),
                reg(0x1B, 0xC0), // length: a quarter second
                reg(0x1C, 0x20),
                reg(0x1D, 0xD6),
                reg(0x1E, 0xC6), // trigger + length enable, period 0x6D6: 220 Hz
            ]);
        }
        _ => v.extend([reg(0x21, 0xF1), reg(0x22, 0x55), reg(0x23, 0x80)]),
    }
    v
}

/// A short PCM blip on slot A: 24 cycles of a 750 Hz triangle with a falling level, 32 ms.
pub fn demo_pcm() -> Vec<Timed> {
    const LEN: usize = 384;
    let mut bytes = [0u8; LEN];
    for (i, b) in bytes.iter_mut().enumerate() {
        let p = (i % 16) as i32;
        let tri = if p < 8 { p * 2 - 7 } else { 23 - p * 2 }; // -7..=7 and back
        let level = (LEN - i) as i32;
        *b = (tri * 14 * level / LEN as i32) as i8 as u8;
    }
    let mut v = Vec::new();
    for (n, chunk) in bytes.chunks(16).enumerate() {
        let mut data = [0u8; 16];
        data[..chunk.len()].copy_from_slice(chunk);
        v.push(now(Command::PcmData {
            offset: (n * 16) as u16,
            len: chunk.len() as u8,
            data,
        }));
    }
    v.push(now(Command::PcmPlay {
        slot: 0,
        start: 0,
        len: LEN as u16,
        rate_hz: 12_000,
        flags: calc_audio::PcmFlags(0),
        gain: 0x8000,
    }));
    v
}

/// The demo song bytes (§19.10): one pattern of 8 rows, an arpeggio on pulse 1.
pub fn demo_song_bytes() -> Vec<u8> {
    let mut s = Vec::new();
    // magic, version, ticks_per_row, rows, n_patterns, order_len, loop_order, n_instr, n_writes
    s.extend_from_slice(b"SNG1");
    s.extend_from_slice(&[1, 8, 8, 1, 1, 0xFF, 1, 0]);
    s.extend_from_slice(&[0x80, 0xF3, 0b11, 0]); // instrument 1: duty 50 %, vol 15, both sides
    s.push(0); // order: pattern 0
    // C4 E4 G4 C5 G4 E4 C4 note-off; the other three voices stay empty.
    for (note, instr) in [
        (25, 1),
        (29, 1),
        (32, 1),
        (37, 1),
        (32, 1),
        (29, 1),
        (25, 1),
        (0, 0xFF),
    ] {
        s.extend_from_slice(&[note, instr, 0, 0]);
        s.extend_from_slice(&[0; 12]);
    }
    s
}

/// Stop the app's song and its voices.
pub fn stop_command() -> Timed {
    now(Command::SongStop)
}

/// Load the demo song into song memory and start it.
pub fn demo_song() -> Vec<Timed> {
    song_commands(&demo_song_bytes())
}

/// Load a song into song memory and start it.
pub fn song_commands(bytes: &[u8]) -> Vec<Timed> {
    let mut v = load_commands(0, bytes);
    v.push(now(Command::SongPlay {
        len: bytes.len() as u16,
    }));
    v
}

/// Power the chip and copy `bytes` into song memory at `base`.
fn load_commands(base: usize, bytes: &[u8]) -> Vec<Timed> {
    let mut v = apu_on();
    for (n, chunk) in bytes.chunks(16).enumerate() {
        let mut data = [0u8; 16];
        data[..chunk.len()].copy_from_slice(chunk);
        v.push(now(Command::SongData {
            offset: (base + n * 16) as u16,
            len: chunk.len() as u8,
            data,
        }));
    }
    v
}

/// The system voice demo: `Click`, or `Tone(i)`.
pub fn demo_system(s: SystemSound) -> Vec<Timed> {
    vec![now(Command::System(s))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_cue_off_makes_no_tone_but_the_unmute_click() {
        assert!(cue_command(KEY_SOUND_OFF, SoundCue::Click).is_some());
        assert_eq!(
            cue_command(KEY_SOUND_OFF, SoundCue::Tone(Key::Digit(5))),
            None
        );
    }

    #[test]
    fn audio_cue_click_maps_to_system_click() {
        assert_eq!(
            cue_command(KEY_SOUND_CLICK, SoundCue::Click),
            Some(now(Command::System(SystemSound::Click)))
        );
    }

    #[test]
    fn audio_cue_tone_maps_to_the_index_in_all_keys() {
        for (i, &k) in ALL_KEYS.iter().enumerate() {
            assert_eq!(tone_index(k), i as u8);
            assert_eq!(
                cue_command(KEY_SOUND_TONE, SoundCue::Tone(k)),
                Some(now(Command::System(SystemSound::Tone(i as u8))))
            );
        }
        assert!(ALL_KEYS.len() == 26);
    }

    #[test]
    fn audio_slider_position_maps_to_permille_with_a_mute_stop() {
        assert_eq!(position_to_permille(0.0), 0);
        assert_eq!(position_to_permille(1.0), 1000);
        assert_eq!(position_to_permille(0.5), 500);
        assert_eq!(position_to_permille(-3.0), 0);
        assert_eq!(position_to_permille(9.0), 1000);
        assert_eq!(position_to_permille(f32::NAN), 0);
        // Monotonic.
        let mut last = 0;
        for i in 0..=100 {
            let p = position_to_permille(i as f32 / 100.0);
            assert!(p >= last);
            last = p;
        }
    }

    #[test]
    fn audio_rate_choice_stays_inside_the_engine_range() {
        // A default inside the range is kept.
        assert_eq!(choose_rate(48_000, &[(8_000, 192_000)]), Some(48_000));
        assert_eq!(choose_rate(96_000, &[(8_000, 96_000)]), Some(96_000));
        // A default above the range: prefer 48 000, then 44 100, if offered.
        assert_eq!(choose_rate(192_000, &[(44_100, 192_000)]), Some(48_000));
        assert_eq!(
            choose_rate(192_000, &[(44_100, 44_100), (192_000, 192_000)]),
            Some(44_100)
        );
        // Neither common rate: the nearest in-range rate a range offers.
        assert_eq!(choose_rate(192_000, &[(50_000, 192_000)]), Some(96_000));
        assert_eq!(
            choose_rate(4_000, &[(4_000, 7_000), (90_000, 192_000)]),
            Some(90_000)
        );
        // Nothing inside RATE_MIN..=RATE_MAX: silent.
        assert_eq!(choose_rate(192_000, &[(100_000, 192_000)]), None);
        assert_eq!(choose_rate(4_000, &[(1_000, 7_999)]), None);
        assert_eq!(choose_rate(192_000, &[]), None);
    }

    #[test]
    fn audio_master_command_mutes_at_zero() {
        assert_eq!(master_command(0), now(Command::HostMaster { gain: 0 }));
        // Above the top it is clamped to permille 1000.
        assert_eq!(master_command(5000), master_command(1000));
    }

    #[test]
    fn audio_no_device_backend_stays_silent_and_does_not_panic() {
        let mut a = Audio::silent();
        assert!(!a.has_device());
        assert!(!a.send(now(Command::SystemStop)));
        a.set_master(0);
        a.set_output(Output::Headphones);
        assert_eq!(a.send_all(&demo_voice(0)), 0);
        assert!(a.dropped() >= 3);
        assert_eq!(a.master_permille(), 0);
        assert_eq!(a.output(), Output::Headphones);
        // A default backend never opens a device under test, and also drops.
        let mut d = Audio::default();
        assert!(!d.send(now(Command::SongStop)));
        assert!(!d.has_device());
    }

    #[test]
    fn audio_callback_with_no_commands_renders_silence() {
        let ring: Arc<CmdRing> = Arc::new(Spsc::new());
        let mut cb = Callback::new(48_000, ring);
        let mut out = vec![1i16; 1000 * 2];
        cb.fill(&mut out, 2, 0, i16_id);
        assert!(out.iter().all(|&s| s == 0));
        let mut mono = vec![1.0f32; 300];
        cb.fill(&mut mono, 1, 0.0, i16_to_f32);
        assert!(mono.iter().all(|&s| s == 0.0));
        let mut six = vec![1i16; 6 * 40 + 3];
        cb.fill(&mut six, 6, 0, i16_id);
        assert!(six.iter().all(|&s| s == 0));
        // Degenerate shapes do not panic.
        cb.fill(&mut [] as &mut [i16], 2, 0, i16_id);
        cb.fill(&mut [1i16; 4], 0, 0, i16_id);
    }

    #[test]
    fn audio_callback_does_not_allocate() {
        let ring: Arc<CmdRing> = Arc::new(Spsc::new());
        let mut cb = Callback::new(44_100, ring);
        let cap = cb.scratch_capacity();
        assert!(cap >= SCRATCH_FRAMES * 2);
        // A device buffer much bigger than the scratch is filled in chunks, never by growing it.
        let mut out = vec![0i16; SCRATCH_FRAMES * 2 * 5 + 6];
        for _ in 0..4 {
            cb.fill(&mut out, 2, 0, i16_id);
        }
        assert_eq!(cb.scratch_capacity(), cap);
    }

    #[test]
    fn audio_demo_commands_are_in_range() {
        use calc_audio::{PCM_POOL_BYTES, SONG_BYTES};
        let mut sets = vec![demo_pcm(), demo_song(), demo_system(SystemSound::Click)];
        sets.extend((0..4).map(demo_voice));
        for set in &sets {
            assert!(set.len() <= 60, "a demo must fit the 64-entry ring");
            for t in set {
                assert_eq!(t.at, At::Now);
                match t.cmd {
                    Command::PcmData { offset, len, .. } => {
                        assert!(
                            len <= 16 && usize::from(offset) + usize::from(len) <= PCM_POOL_BYTES
                        )
                    }
                    Command::SongData { offset, len, .. } => {
                        assert!(len <= 16 && usize::from(offset) + usize::from(len) <= SONG_BYTES)
                    }
                    _ => {}
                }
            }
        }
        // The song has the header, one instrument, one order entry and 8 rows of 16 bytes.
        assert_eq!(demo_song_bytes().len(), 12 + 4 + 1 + 8 * 16);
        assert_eq!(&demo_song_bytes()[..4], b"SNG1");
    }
}
