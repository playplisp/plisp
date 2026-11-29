//! The flat simulator's geometry, from the shell (the maintainer, 2026-11-27: "the pcb -> shell -> flat sim gets automated
//! and preserved"). The case outline, the bezel, the panel's window, the keys and the wheel axis are the shell's
//! (`hw/enclosure/calc.scad` by `board3d.py` into `hw/enclosure/board3d.json`, read by `build_face.rs` at build
//! time), so a change of the board, the shell or the panel reaches the sim with no edit here. Only the style is
//! hand-made: colours, fonts, the drop shadow, the key ledges, and the wheels, drawn large outside the case so a
//! thumb can turn them (their axis height is the shell's). There is no copy to drift: the numbers are compiled in.

use eframe::egui::{Pos2, Rect, Vec2, pos2};

/// The case's outer outline (`outer_2d` of calc.scad): a w x h box from (x, y), its top corners round by r, and a
/// bottom edge that arcs `arc` below y in the middle. mm, board frame (origin at the board's lower left, y up).
#[derive(Debug, Clone, Copy)]
pub struct Shell {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
    pub arc: f32,
}

/// A box by its centre and size, mm, board frame.
#[derive(Debug, Clone, Copy)]
pub struct Mm {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

include!(concat!(env!("OUT_DIR"), "/face_geom.rs"));

/// The case's width on screen, in points: the one size the style picks (face v2, 2026-11-22). Every other length
/// is the shell's, at this scale.
pub const BODY_W: f32 = 504.0;

/// Points per mm.
pub fn scale() -> f32 {
    BODY_W / SHELL.w
}

/// The case without its arc, in points.
pub fn body_size() -> Vec2 {
    Vec2::new(BODY_W, SHELL.h * scale())
}

/// The bottom arc's depth and the corner radius, in points.
pub fn body_arc() -> f32 {
    SHELL.arc * scale()
}
pub fn body_r() -> f32 {
    SHELL.r * scale()
}

/// A point of the board frame on the screen, for the case drawn at `body` (its rect without the arc).
pub fn at(body: Rect, x: f32, y: f32) -> Pos2 {
    let s = scale();
    pos2(
        body.min.x + (x - SHELL.x) * s,
        body.min.y + (SHELL.y + SHELL.h - y) * s,
    )
}

/// A box of the board frame on the screen.
pub fn rect(body: Rect, b: Mm) -> Rect {
    Rect::from_center_size(at(body, b.x, b.y), Vec2::new(b.w, b.h) * scale())
}

/// The cap of key (row, column): the function row has 6, the others 5 (calc.scad `rows`).
pub fn key(body: Rect, r: usize, c: usize) -> Rect {
    rect(body, KEYS[if r == 0 { c } else { 6 + (r - 1) * 5 + c }])
}

/// The bezel and the panel's window.
pub fn bezel(body: Rect) -> Rect {
    rect(body, BEZEL)
}
pub fn window(body: Rect) -> Rect {
    rect(body, WINDOW)
}

/// The wheels' axis, as a screen y.
pub fn wheel_y(body: Rect) -> f32 {
    at(body, 0.0, WHEEL_Y).y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_are_the_shells_six_then_four_rows_of_five() {
        assert_eq!(KEYS.len(), 26);
        assert_eq!(KEY_CAPS[0], "SHIFT");
        assert_eq!(KEY_CAPS[25], "=");
        let body = Rect::from_min_size(pos2(0.0, 0.0), body_size());
        for r in 0..5 {
            let n = if r == 0 { 6 } else { 5 };
            for c in 0..n {
                let k = key(body, r, c);
                assert!(body.contains_rect(k), "key {r},{c} {k:?} inside the case");
                if c > 0 {
                    assert!(key(body, r, c - 1).max.x < k.min.x, "a gap between keys");
                }
            }
            if r > 0 {
                assert!(
                    key(body, r - 1, 0).max.y < key(body, r, 0).min.y,
                    "rows go down"
                );
            }
        }
        // The screen sits above the keys, inside the bezel, and the wheel axis is level with the window.
        let (b, w) = (bezel(body), window(body));
        assert!(b.contains_rect(w) && b.max.y < key(body, 0, 0).min.y);
        assert!(body.contains_rect(b));
        assert!((wheel_y(body) - w.center().y).abs() < 0.5);
    }
}
