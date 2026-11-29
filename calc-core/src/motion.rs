//! Motion math: pure, frame-indexed, integer fixed point (`Fx`, 1/16 px), so every target shows the
//! same frames. Contract: docs/CONTRACTS.md §15.5. Signatures lead-owned (T0); lane M3 implements.
//!
//! Sign convention (§15.9 rule 6): `Wheel::Turn(+n)` = toward the top of the device = focus index
//! `-n` (up): `FocusGlide::start(-1, ..)`, and past index 0 it feeds `Spring::detent(-1)` (the top
//! bumper). `Turn(-n)` is the reverse (`+1`, bottom). All math uses `i32` intermediates and
//! saturates to `i16`.
//!
//! Everything advances by `step_frame()` (one `FRAME_MS` frame); there are no clocks and no floats.
use crate::view::{End, FX_ONE, Fx};
use crate::wheel::HOLD_CHARGE_FRAMES;

/// Maximum bumper pull, px (`D`). After n detents in a row the pull is `D * (1 - 2^-n)`.
pub const BUMPER_D_PX: i16 = 12;
/// Frames to pull the bumper toward center.
pub const PULL_FRAMES: u8 = 2;
/// Frames to spring back (ease-out).
pub const RETURN_FRAMES: u8 = 4;
/// Frames for one focus move along the arc.
pub const GLIDE_FRAMES: u8 = 3;
/// Needle drop: frames out, then frames back; peak is `row gap - 1 px`.
pub const NEEDLE_OUT_FRAMES: u8 = 2;
pub const NEEDLE_BACK_FRAMES: u8 = 2;
/// Press sink depth, px, held while the rim is in (ramps over 2 frames).
pub const PRESS_SINK_PX: i16 = 1;
/// Arc inset of the neighbour rows relative to the focused one, px (start value).
pub const NEIGHBOUR_INSET_PX: i16 = 6;
/// Row pitch of the wheel list on the 128x32 display: the focused row is centred and the
/// neighbours are cut in half by the screen edges (half + full + half = two 16 px rows).
/// The single source for the renderer and the apps.
pub const ROW_PITCH_PX: i16 = 16;
/// The arc radius (`Fx`) for the 16 px row pitch and a 6 px neighbour inset:
/// `(256^2 + 96^2) / (2 * 96) = 389` (rounded down). About 24.3 px.
pub const ARC_RADIUS: Fx = 389;
/// Highest detent count used by the spring (the pull is within 1/1024 of `D` there).
const MAX_COUNT: u8 = 10;

/// Ease-out quadratic of `k` frames out of `n`, as an integer `Fx` scale: returns
/// `span * (n^2 - (n - k)^2) / n^2` (truncated toward zero).
fn ease_out(span: i32, k: u8, n: u8) -> i32 {
    let (k, n) = (i32::from(k.min(n)), i32::from(n));
    span * (n * n - (n - k) * (n - k)) / (n * n)
}

// ---- Boot and power animations (§16). Signatures and constants lead-owned (P0); lane P1 refines
// ---- the bodies; the stubs below are correct but minimal (linear, no easing).

/// Boot animation: parens draw in at the screen edges (dither, 4x4 Bayer).
pub const BOOT_PARENS_FRAMES: u8 = 8;
/// Boot animation: the model name appears between the parens. On 128x64 the picture holds still for
/// these and the parens frames: 1 s (CADR-0109).
pub const BOOT_NAME_FRAMES: u8 = 12;
/// Boot animation: the Calculator dithers in.
pub const BOOT_DITHER_FRAMES: u8 = 6;
/// Whole boot animation: 26 frames (1.3 s at 20 fps, CADR-0109). A key ends it at once.
pub const BOOT_FRAMES: u8 = BOOT_PARENS_FRAMES + BOOT_NAME_FRAMES + BOOT_DITHER_FRAMES;
/// How many pictures the 128x64 boot animation picks from (CADR-0108; the pictures are
/// calc-device's `boot_art`). The shell reduces the target's raw pick by this.
pub const BOOT_ART_COUNT: u8 = 8;
/// Plug-in animation: frames 0..=3 the dot travels, frame 4 the charging mark lands 1 px past its
/// place, frame 5 it settles. 6 frames = 300 ms (design principle 5).
pub const PLUG_FRAMES: u8 = 6;
/// Unplug is plug-in played backwards: same length.
pub const UNPLUG_FRAMES: u8 = PLUG_FRAMES;
/// Frames of the dot's travel inside the plug-in animation.
pub const PLUG_TRAVEL_FRAMES: u8 = 4;
/// Power-full animation: two pulses of `FULL_PULSE_FRAMES` frames each.
pub const FULL_PULSE_FRAMES: u8 = 3;
pub const FULL_FRAMES: u8 = 2 * FULL_PULSE_FRAMES;
/// The nearly-dead battery glyph blinks at 1 Hz: on for 500 ms, off for 500 ms.
pub const BLINK_HALF_PERIOD_MS: u64 = 500;
/// A power change that reverts within this time is ignored (§16 debounce).
pub const POWER_DEBOUNCE_MS: u64 = 500;
/// Low battery threshold, percent (`<=`).
pub const LOW_BATTERY_PCT: u8 = 15;
/// Nearly dead threshold, percent (`<=`): the low-battery glyph flashes.
pub const NEARLY_DEAD_PCT: u8 = 3;

/// Screen width the status-strip geometry assumes (the 128x32 display), px.
pub const SCREEN_W_PX: i16 = 128;
/// The status strip is the top `STATUS_STRIP_H_PX` rows (y 0..8).
pub const STATUS_STRIP_H_PX: i16 = 8;
/// The battery glyph's horizontal 9x7 cell: left x, px. It covers x 112..=120, y 1..=7; the
/// charging bolt sits at x 107. The single source for the renderer.
pub const BATTERY_GLYPH_X: i16 = 112;
/// The battery cell's top y, px.
pub const BATTERY_CELL_Y_PX: i16 = 1;
/// The battery cell's size, px.
pub const BATTERY_CELL_W_PX: i16 = 9;
pub const BATTERY_CELL_H_PX: i16 = 7;
/// The plug dot (2x2, y 3) starts at x 126 (the right screen edge, the USB side), `Fx`.
pub const PLUG_EDGE_FX: Fx = 126 * FX_ONE;
/// The plug dot ends at x 122, just right of the glyph, `Fx`.
pub const PLUG_BATTERY_FX: Fx = 122 * FX_ONE;

/// Position of the plug-in dot at `frame` of `PLUG_FRAMES`: moves from `edge_x` (the right screen
/// edge) to `battery_x` (the glyph) over `PLUG_TRAVEL_FRAMES` (ease-out: it decelerates into the
/// glyph), then rests on `battery_x`. For Unplug the caller passes `UNPLUG_FRAMES - 1 - frame`
/// (backwards). With `PLUG_EDGE_FX` and `PLUG_BATTERY_FX`: 2016, 1988, 1968, 1956, 1952, 1952.
pub fn plug_dot_x(frame: u8, edge_x: Fx, battery_x: Fx) -> Fx {
    let span = i32::from(battery_x) - i32::from(edge_x);
    (i32::from(edge_x) + ease_out(span, frame.min(PLUG_TRAVEL_FRAMES), PLUG_TRAVEL_FRAMES)) as Fx
}

/// The charging mark's extra x offset at `frame` of `PLUG_FRAMES` (the 1 px settle): 0 before
/// frame 4 (not yet shown; see `plug_mark_visible`), `FX_ONE` at frame 4 (the mark lands 1 px
/// toward the glyph, to the right of its place: the dot lane is right of the glyph, and the mark
/// sits left of it; it bounces back), 0 from frame 5. Added to the mark's x.
pub fn plug_mark_dx(frame: u8) -> Fx {
    if frame == PLUG_TRAVEL_FRAMES {
        FX_ONE
    } else {
        0
    }
}

/// Whether the charging mark is drawn at `frame` of the plug-in animation (frames 4 and 5).
pub fn plug_mark_visible(frame: u8) -> bool {
    frame >= PLUG_TRAVEL_FRAMES
}

/// Power-full pulse: whether the battery glyph is drawn inverted at `frame` of `FULL_FRAMES`
/// (first frame of each pulse; the double-click rhythm).
pub fn full_pulse_inverted(frame: u8) -> bool {
    frame < FULL_FRAMES && frame % FULL_PULSE_FRAMES == 0
}

/// The 1 Hz blink phase of the nearly-dead warning at `now_ms`: `true` = glyph drawn.
pub fn blink_on(now_ms: u64) -> bool {
    (now_ms / BLINK_HALF_PERIOD_MS) % 2 == 0
}

/// The parens at `frame` of `BOOT_FRAMES` are drawn at Bayer `level` (0..=16): `2 * (frame + 1)`
/// over `BOOT_PARENS_FRAMES` (2, 4, ... 16 on frame 7), solid (16) from then on.
pub fn boot_parens_level(frame: u8) -> u8 {
    let k = u32::from(frame.min(BOOT_PARENS_FRAMES - 1)) + 1;
    (k * 16 / u32::from(BOOT_PARENS_FRAMES)) as u8
}

/// Whether the model name is shown at `frame` of `BOOT_FRAMES`: from the first name frame on (it
/// stays under the dither of the Calculator, which covers it).
pub fn boot_name_visible(frame: u8) -> bool {
    frame >= BOOT_PARENS_FRAMES
}

/// The Bayer level (0..=16) at which the Calculator is dithered in at `frame` of `BOOT_FRAMES`:
/// 0 until the name phase ends, then `16 * (k + 1) / 6` for dither frame `k` (2, 5, 8, 10, 13, 16).
pub fn boot_dither_level(frame: u8) -> u8 {
    let start = BOOT_PARENS_FRAMES + BOOT_NAME_FRAMES;
    if frame < start {
        return 0;
    }
    let k = u32::from((frame - start).min(BOOT_DITHER_FRAMES - 1)) + 1;
    (k * 16 / u32::from(BOOT_DITHER_FRAMES)) as u8
}

/// Floor integer square root.
fn isqrt(v: i32) -> i32 {
    if v <= 0 {
        return 0;
    }
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x
}

/// The circle radius that gives `inset` at vertical distance `row_dy` (both `Fx`):
/// `R = (row_dy^2 + inset^2) / (2 * inset)`. `inset > 0`.
pub fn arc_radius(row_dy: Fx, inset: Fx) -> Fx {
    let (d, i) = (i32::from(row_dy), i32::from(inset));
    if i <= 0 {
        return 0;
    }
    ((d * d + i * i) / (2 * i)).min(i32::from(Fx::MAX)) as Fx
}

/// `R - sqrt(R^2 - dy^2)`: how far right of the focused row's x a row at vertical distance `dy`
/// (either sign) sits. Integer square root; `|dy| >= radius` clamps to `radius`. 0 at dy = 0.
pub fn arc_inset(dy: Fx, radius: Fx) -> Fx {
    let (d, r) = (i32::from(dy).abs(), i32::from(radius));
    if r <= 0 {
        return 0;
    }
    if d >= r {
        return radius;
    }
    (r - isqrt(r * r - d * d)) as Fx
}

/// The list's bumper spring, one per list end that is being pulled. Direction: `+1` = turned
/// toward the end that has no more items below (bottom), `-1` = top; the pulled end is the one
/// being turned into.
///
/// Phases, by `frame`: `0..PULL_FRAMES` pull from `from` to `to` (ease-out); at `PULL_FRAMES` the
/// spring turns (`from = to`, `to = 0`) and returns over `RETURN_FRAMES` (ease-out); after
/// `PULL_FRAMES + RETURN_FRAMES` it is idle (`dir == 0`, `count == 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Spring {
    /// Detents in a row against the same end (resets when at rest or direction changes).
    pub count: u8,
    pub frame: u8,
    pub from: Fx,
    pub to: Fx,
    /// Which end: `+1` bottom, `-1` top, 0 idle.
    pub dir: i8,
}

impl Spring {
    pub const fn new() -> Spring {
        Spring {
            count: 0,
            frame: 0,
            from: 0,
            to: 0,
            dir: 0,
        }
    }

    /// The pull target for `n` detents in a row: `D * (1 - 2^-n)` in `Fx` (96, 144, 168, ...).
    pub fn pull_target(n: u8) -> Fx {
        let n = u32::from(n.clamp(1, MAX_COUNT));
        let d = i32::from(BUMPER_D_PX) * i32::from(FX_ONE);
        (d - (d >> n)) as Fx
    }

    /// A detent turned into the end in `dir`: re-aim from the current offset toward the new pull
    /// target `D * (1 - 2^-count)`, without waiting for rest.
    pub fn detent(&mut self, dir: i8) {
        let dir = if dir >= 0 { 1 } else { -1 };
        // Always re-aim from the current SIGNED position, even across a direction change, so the
        // list passes continuously through 0 and the new bumper grows from there.
        let cur = self.signed_offset();
        if self.dir != dir {
            self.count = 0;
        }
        self.dir = dir;
        self.count = (self.count + 1).min(MAX_COUNT);
        self.from = cur;
        // Overscroll: turning past the Top end (dir -1) pushes the list DOWN (+).
        self.to = -i16::from(dir) * Spring::pull_target(self.count);
        self.frame = 0;
    }

    /// Advance one frame.
    pub fn step_frame(&mut self) {
        if self.dir == 0 {
            return;
        }
        self.frame += 1;
        if self.frame == PULL_FRAMES {
            self.from = self.to;
            self.to = 0;
        } else if self.frame >= PULL_FRAMES + RETURN_FRAMES {
            *self = Spring::new();
        }
    }

    /// Current bumper pull toward center, `Fx` (>= 0), of the end given by `end()`.
    pub fn offset(&self) -> Fx {
        self.signed_offset().saturating_abs()
    }

    /// The spring's position, signed: positive while the Top bumper is pulled, negative for the
    /// Bottom one. This is exactly `ListMotion::list_dy`'s spring part (§15.9 rule 13: bumper and
    /// list move together; past the top the list is pushed down, `+pull`; past the bottom up,
    /// `-pull`), and it is continuous across a direction change.
    pub fn signed_offset(&self) -> Fx {
        if self.dir == 0 {
            return 0;
        }
        let (k, n) = if self.frame < PULL_FRAMES {
            (self.frame, PULL_FRAMES)
        } else {
            (self.frame - PULL_FRAMES, RETURN_FRAMES)
        };
        let span = i32::from(self.to) - i32::from(self.from);
        (i32::from(self.from) + ease_out(span, k, n)) as Fx
    }

    pub fn end(&self) -> Option<End> {
        if self.dir == 0 {
            return None;
        }
        // The end follows the sign of the position; at exactly 0 mid-transit, the aimed end.
        let v = self.signed_offset();
        if v > 0 || (v == 0 && self.dir < 0) {
            Some(End::Top)
        } else {
            Some(End::Bottom)
        }
    }

    pub fn at_rest(&self) -> bool {
        self.dir == 0
    }
}

/// Focus glide: rows move one slot along the arc over `GLIDE_FRAMES`.
///
/// Frame values for a move of `from`: `from`, `from / 3`, an overshoot of 1 px (or less, never more
/// than `|from|`) on the other side, then 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FocusGlide {
    pub frame: u8,
    /// Remaining list_dy at the start, `Fx` (one row gap, signed).
    pub from: Fx,
}

impl FocusGlide {
    /// Focus moved by `dir` (+1 down, -1 up); `row_gap` in `Fx`. Re-aims from the current offset.
    pub fn start(&mut self, dir: i8, row_gap: Fx) {
        let step = if dir >= 0 { row_gap } else { -row_gap };
        self.from = self.offset().saturating_add(step);
        self.frame = 0;
    }

    pub fn step_frame(&mut self) {
        if self.frame < GLIDE_FRAMES {
            self.frame += 1;
        }
    }

    /// Current `ListMotion::list_dy` (0 at rest).
    pub fn offset(&self) -> Fx {
        if self.at_rest() {
            return 0;
        }
        let from = i32::from(self.from);
        let sign = from.signum();
        let v = match self.frame {
            0 => from,
            1 => from / 3,
            _ => -sign * from.abs().min(i32::from(FX_ONE)),
        };
        v as Fx
    }

    pub fn at_rest(&self) -> bool {
        self.from == 0 || self.frame >= GLIDE_FRAMES
    }
}

/// Needle drop: the `>` darts right `NEEDLE_OUT_FRAMES`, back `NEEDLE_BACK_FRAMES`.
///
/// Frame values for reach `r`: `0`, `3r/4`, `r` (landed), `r/2`, `0` (done).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NeedleDrop {
    pub frame: u8,
    pub active: bool,
    /// The peak, `Fx`.
    pub reach: Fx,
}

impl NeedleDrop {
    /// `reach`: the peak, `Fx` (gap between the `>` and the name minus 1 px).
    pub fn start(&mut self, reach: Fx) {
        self.reach = reach.max(0);
        self.frame = 0;
        self.active = true;
    }

    pub fn step_frame(&mut self) {
        if !self.active {
            return;
        }
        self.frame += 1;
        if self.frame >= NEEDLE_OUT_FRAMES + NEEDLE_BACK_FRAMES {
            self.active = false;
        }
    }

    /// `ListMotion::needle_x`.
    pub fn offset(&self) -> Fx {
        let r = i32::from(self.reach);
        if self.frame <= NEEDLE_OUT_FRAMES {
            ease_out(r, self.frame, NEEDLE_OUT_FRAMES) as Fx
        } else {
            let k = self.frame - NEEDLE_OUT_FRAMES;
            (r - r * i32::from(k.min(NEEDLE_BACK_FRAMES)) / i32::from(NEEDLE_BACK_FRAMES)) as Fx
        }
    }

    /// An edge: true for exactly one frame (the frame the peak is reached); the launch animation
    /// starts here.
    pub fn landed(&self) -> bool {
        self.active && self.frame == NEEDLE_OUT_FRAMES
    }

    pub fn done(&self) -> bool {
        !self.active
    }
}

/// Press sink for a rim held `frames_held` frames (0 = released/none): ramps to
/// `PRESS_SINK_PX` over 2 frames. `Fx`.
pub fn press_sink(frames_held: u8) -> Fx {
    let full = PRESS_SINK_PX * FX_ONE;
    match frames_held {
        0 => 0,
        1 => full / 2,
        _ => full,
    }
}

/// Hold charge: how far the parens have slid in at charge frame `frame`
/// (`0..HOLD_CHARGE_FRAMES`), as a part of `travel` (`Fx`). Linear, reaching `travel` on the last
/// frame; frames past the end stay there.
pub fn hold_charge_offset(frame: u8, travel: Fx) -> Fx {
    let f = i32::from(frame.min(HOLD_CHARGE_FRAMES - 1)) + 1;
    (i32::from(travel) * f / i32::from(HOLD_CHARGE_FRAMES)) as Fx
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn radius_and_inset() {
        // 16 px rows (256), 6 px inset (96): R = 389.
        assert_eq!(arc_radius(ROW_PITCH_PX * FX_ONE, 96), 389);
        assert_eq!(ARC_RADIUS, 389);
        assert_eq!(arc_inset(0, 389), 0);
        assert_eq!(arc_inset(256, 389), 97); // ~6.06 px: 389 - isqrt(85785) = 389 - 292
        assert_eq!(arc_inset(-256, 389), 97);
        assert_eq!(arc_inset(128, 389), 22); // half a row: 389 - isqrt(134937) = 389 - 367
        assert_eq!(arc_radius(Fx::MAX, 1), Fx::MAX); // saturates, no overflow
    }

    #[test]
    fn inset_clamps_and_degenerate() {
        assert_eq!(arc_inset(389, 389), 389);
        assert_eq!(arc_inset(900, 389), 389);
        assert_eq!(arc_inset(Fx::MIN, 389), 389);
        assert_eq!(arc_inset(10, 0), 0);
        assert_eq!(arc_radius(256, 0), 0);
    }

    #[test]
    fn isqrt_exact() {
        for v in [0, 1, 2, 3, 4, 15, 16, 17, 7161, 32761] {
            let r = isqrt(v);
            assert!(r * r <= v && (r + 1) * (r + 1) > v);
        }
    }

    #[test]
    fn pull_targets() {
        assert_eq!(Spring::pull_target(1), 96); // 6 px
        assert_eq!(Spring::pull_target(2), 144); // 9 px
        assert_eq!(Spring::pull_target(3), 168); // 10.5 px
        assert!(Spring::pull_target(10) <= 192);
    }

    fn run_spring(s: &mut Spring, frames: u8) -> Vec<Fx> {
        let mut v = Vec::new();
        for _ in 0..frames {
            s.step_frame();
            v.push(s.offset());
        }
        v
    }

    #[test]
    fn spring_single_detent_frames() {
        let mut s = Spring::new();
        assert!(s.at_rest());
        s.detent(1);
        assert_eq!(s.end(), Some(End::Bottom));
        assert_eq!(s.offset(), 0);
        // pull: 3/4 then full of 96; return: 96 -> 0 ease-out over 4 frames.
        assert_eq!(run_spring(&mut s, 6), [72, 96, 54, 24, 6, 0]);
        assert!(s.at_rest());
        assert_eq!(s.count, 0);
        assert_eq!(s.end(), None);
    }

    #[test]
    fn spring_top_end() {
        let mut s = Spring::new();
        s.detent(-1);
        assert_eq!(s.end(), Some(End::Top));
    }

    #[test]
    fn spring_consecutive_detents_stiffen() {
        let mut s = Spring::new();
        s.detent(1);
        run_spring(&mut s, 2);
        assert_eq!(s.offset(), 96);
        s.detent(1);
        assert_eq!(run_spring(&mut s, 2), [132, 144]);
        s.detent(1);
        assert_eq!(run_spring(&mut s, 2), [162, 168]);
        assert_eq!(s.count, 3);
    }

    #[test]
    fn spring_interrupt_during_return_reaims_from_current() {
        let mut s = Spring::new();
        s.detent(1);
        run_spring(&mut s, 3); // 72, 96, 54
        assert_eq!(s.offset(), 54);
        s.detent(1);
        assert_eq!(s.offset(), 54); // no jump
        assert_eq!(s.count, 2);
        // 54 -> 144 over 2 frames, ease-out: 54 + 90*3/4 = 121, then 144.
        assert_eq!(run_spring(&mut s, 2), [121, 144]);
    }

    #[test]
    fn spring_never_passes_d_and_resets_after_rest() {
        let mut s = Spring::new();
        for _ in 0..40 {
            s.detent(-1);
            run_spring(&mut s, 2);
            assert!(s.offset() <= 192);
        }
        run_spring(&mut s, 4);
        assert!(s.at_rest());
        s.detent(-1);
        assert_eq!(s.count, 1);
    }

    #[test]
    fn spring_direction_change_resets() {
        let mut s = Spring::new();
        s.detent(1);
        s.detent(1);
        assert_eq!(s.count, 2);
        s.detent(1);
        s.step_frame();
        s.step_frame(); // pull of count 3 done: Bottom, -168
        s.detent(-1);
        assert_eq!(s.count, 1); // the count resets...
        assert_eq!(s.signed_offset(), -168); // ...but the position does not jump
        assert_eq!(s.end(), Some(End::Bottom)); // still the old end until it crosses 0
        s.step_frame();
        // -168 -> +96, span 264, ease-out 3/4 = 198: crosses 0 to +30 (Top).
        assert_eq!(s.signed_offset(), 30);
        assert_eq!((s.end(), s.offset()), (Some(End::Top), 30));
    }

    /// Per-frame change of the list push across a flip never exceeds the normal ease step, and
    /// there is no jump at the flip itself, in both directions and from full pull.
    #[test]
    fn spring_flip_is_continuous() {
        for (first, second) in [(1i8, -1i8), (-1, 1)] {
            for presses in [1, 8] {
                let mut s = Spring::new();
                for _ in 0..presses {
                    s.detent(first);
                    s.step_frame();
                    s.step_frame();
                }
                let before = s.signed_offset();
                assert_eq!(before.signum(), -i16::from(first));
                s.detent(second);
                assert_eq!(s.signed_offset(), before, "no jump at the flip");
                let max_step = {
                    let span = (i32::from(before) - i32::from(s.to)).abs();
                    (span * 3 / 4) as i16 + 1
                };
                let mut prev = before;
                for _ in 0..PULL_FRAMES + RETURN_FRAMES {
                    s.step_frame();
                    let v = s.signed_offset();
                    assert!((v - prev).abs() <= max_step, "{prev} -> {v}");
                    prev = v;
                }
                assert!(s.at_rest());
            }
        }
    }

    #[test]
    fn glide_frames_down() {
        let mut g = FocusGlide::default();
        assert!(g.at_rest());
        let gap = ROW_PITCH_PX * FX_ONE;
        g.start(1, gap);
        assert_eq!(g.offset(), 256);
        let mut v = Vec::new();
        for _ in 0..3 {
            g.step_frame();
            v.push(g.offset());
        }
        assert_eq!(v, [85, -16, 0]);
        assert!(g.at_rest());
        g.step_frame();
        assert_eq!(g.offset(), 0);
    }

    #[test]
    fn glide_up_and_reaim() {
        let mut g = FocusGlide::default();
        g.start(-1, 256);
        assert_eq!(g.offset(), -256);
        g.step_frame();
        assert_eq!(g.offset(), -85);
        g.start(-1, 256); // re-aim: -85 - 256
        assert_eq!(g.offset(), -341);
        g.step_frame();
        assert_eq!(g.offset(), -113);
        g.step_frame();
        assert_eq!(g.offset(), 16);
    }

    #[test]
    fn needle_frames() {
        let mut n = NeedleDrop::default();
        assert!(n.done() || !n.active);
        n.start(96);
        assert!(!n.done() && !n.landed());
        assert_eq!(n.offset(), 0);
        let mut v = Vec::new();
        let mut landed_at = None;
        for f in 1..=4u8 {
            n.step_frame();
            v.push(n.offset());
            if n.landed() && landed_at.is_none() {
                landed_at = Some(f);
            }
        }
        assert_eq!(v, [72, 96, 48, 0]);
        assert_eq!(landed_at, Some(2));
        assert!(n.done());
        n.step_frame();
        assert_eq!(n.offset(), 0);
    }

    #[test]
    fn press_sink_ramp() {
        assert_eq!(
            [press_sink(0), press_sink(1), press_sink(2), press_sink(9)],
            [0, 8, 16, 16]
        );
    }

    #[test]
    fn battery_cell_geometry() {
        assert_eq!(BATTERY_GLYPH_X, 112);
        assert!(BATTERY_GLYPH_X + BATTERY_CELL_W_PX <= SCREEN_W_PX);
        assert!(BATTERY_CELL_Y_PX + BATTERY_CELL_H_PX <= STATUS_STRIP_H_PX);
        assert_eq!((PLUG_EDGE_FX, PLUG_BATTERY_FX), (2016, 1952));
    }

    #[test]
    fn plug_dot_frames() {
        let v: Vec<Fx> = (0..PLUG_FRAMES)
            .map(|f| plug_dot_x(f, PLUG_EDGE_FX, PLUG_BATTERY_FX))
            .collect();
        assert_eq!(v, [2016, 1988, 1968, 1956, 1952, 1952]);
        // Past the end it rests on the glyph.
        assert_eq!(plug_dot_x(200, PLUG_EDGE_FX, PLUG_BATTERY_FX), 1952);
        // Unplug plays it backwards: the caller passes PLUG_FRAMES - 1 - frame.
        let u: Vec<Fx> = (0..UNPLUG_FRAMES)
            .map(|f| plug_dot_x(PLUG_FRAMES - 1 - f, PLUG_EDGE_FX, PLUG_BATTERY_FX))
            .collect();
        assert_eq!(u, [1952, 1952, 1956, 1968, 1988, 2016]);
    }

    #[test]
    fn plug_mark_frames() {
        let dx: Vec<Fx> = (0..PLUG_FRAMES).map(plug_mark_dx).collect();
        assert_eq!(dx, [0, 0, 0, 0, FX_ONE, 0]);
        let vis: Vec<bool> = (0..PLUG_FRAMES).map(plug_mark_visible).collect();
        assert_eq!(vis, [false, false, false, false, true, true]);
    }

    #[test]
    fn full_pulse_frames() {
        let v: Vec<bool> = (0..FULL_FRAMES).map(full_pulse_inverted).collect();
        assert_eq!(v, [true, false, false, true, false, false]);
        assert!(!full_pulse_inverted(FULL_FRAMES));
    }

    #[test]
    fn blink_phases() {
        assert!(blink_on(0) && blink_on(499));
        assert!(!blink_on(500) && !blink_on(999));
        assert!(blink_on(1000) && !blink_on(1500));
    }

    #[test]
    fn boot_frame_values() {
        let parens: Vec<u8> = (0..BOOT_FRAMES).map(boot_parens_level).collect();
        assert_eq!(
            parens,
            [
                2, 4, 6, 8, 10, 12, 14, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 16,
                16, 16, 16
            ]
        );
        let name: Vec<bool> = (0..BOOT_FRAMES).map(boot_name_visible).collect();
        assert!(name[..8].iter().all(|v| !v) && name[8..].iter().all(|v| *v));
        let dither: Vec<u8> = (0..BOOT_FRAMES).map(boot_dither_level).collect();
        assert_eq!(
            dither,
            [
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 5, 8, 10, 13, 16
            ]
        );
        assert_eq!(boot_dither_level(250), 16);
    }

    #[test]
    fn hold_charge_mapping() {
        assert_eq!(hold_charge_offset(0, 90), 10);
        assert_eq!(hold_charge_offset(4, 90), 50);
        assert_eq!(hold_charge_offset(HOLD_CHARGE_FRAMES - 1, 90), 90);
        assert_eq!(hold_charge_offset(200, 90), 90);
    }
}
