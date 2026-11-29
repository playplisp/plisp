//! The display test image for the perfboard handheld (feature `panel-test`, PANEL-TEST.md;
//! `hw/perfboard-calc/ASSEMBLY.md` step 4.9). Pure drawing, host-tested; `main.rs` sends it.
//!
//! What it shows, and what each part checks:
//! - a 1-pixel border on all four edges: the column offset (left and right) and all 64 rows;
//! - a filled 4 × 4 square in each corner, with the labels TL, TR, BL, BR beside them: the
//!   orientation (a mirrored panel shows TL on the right, or mirrored letters);
//! - the text "p'lisp 128x64" in FONT_6X10 (the font the calculator screen uses);
//! - two checkerboards, 1-pixel and 4-pixel squares: pixel sharpness and contrast.
use crate::framebuf::FrameBuf128x64;
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::mono_font::ascii::FONT_6X10;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

/// The text line.
pub const TEXT: &str = "p'lisp 128x64";
/// Where the text starts (top-left), centred: (128 - 13 × 6) / 2 = 25.
pub const TEXT_AT: Point = Point::new(25, 14);
/// The 1-pixel checkerboard.
pub const CHECKER_1: Rectangle = Rectangle::new(Point::new(24, 28), Size::new(32, 20));
/// The 4-pixel checkerboard.
pub const CHECKER_4: Rectangle = Rectangle::new(Point::new(72, 28), Size::new(32, 20));

/// The electronic volume steps the test cycles through, lightest first. 0x3F is the datasheet's
/// p.10 value; the two lower steps show whether a lighter setting reads better.
pub const CONTRAST_STEPS: [u8; 3] = [0x20, 0x30, 0x3F];
/// How long each contrast step stays, milliseconds (the panel's response time is 170 ms rise
/// and 280 ms fall, datasheet p.5; 4 s leaves time to judge).
pub const STEP_MS: u64 = 4_000;

/// Draws the test image into `fb` (cleared first).
pub fn draw(fb: &mut FrameBuf128x64) {
    fb.clear();
    let on = PrimitiveStyle::with_fill(BinaryColor::On);
    let w = FrameBuf128x64::W as i32;
    let h = FrameBuf128x64::H as i32;
    Rectangle::new(Point::zero(), Size::new(w as u32, h as u32))
        .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
        .draw(fb)
        .ok();
    for (x, y) in [(2, 2), (w - 6, 2), (2, h - 6), (w - 6, h - 6)] {
        Rectangle::new(Point::new(x, y), Size::new(4, 4)).into_styled(on).draw(fb).ok();
    }
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    for (label, x, y) in [("TL", 8, 2), ("TR", w - 20, 2), ("BL", 8, h - 12), ("BR", w - 20, h - 12)] {
        Text::with_baseline(label, Point::new(x, y), style, Baseline::Top).draw(fb).ok();
    }
    Text::with_baseline(TEXT, TEXT_AT, style, Baseline::Top).draw(fb).ok();
    for (area, cell) in [(CHECKER_1, 1), (CHECKER_4, 4)] {
        let pixels = area.points().filter(|p| {
            let q = *p - area.top_left;
            ((q.x / cell) + (q.y / cell)) % 2 == 0
        });
        fb.draw_iter(pixels.map(|p| Pixel(p, BinaryColor::On))).ok();
    }
}

/// The UART line for contrast step `i` (0-based).
pub fn step_line(i: usize) -> ([u8; 48], usize) {
    use core::fmt::Write;
    struct Buf([u8; 48], usize);
    impl Write for Buf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let b = s.as_bytes();
            let end = self.1 + b.len();
            if end > self.0.len() {
                return Err(core::fmt::Error);
            }
            self.0[self.1..end].copy_from_slice(b);
            self.1 = end;
            Ok(())
        }
    }
    let mut buf = Buf([0; 48], 0);
    let _ = write!(
        buf,
        "CONTRAST {}/{} volume=0x{:02X} ({})",
        i + 1,
        CONTRAST_STEPS.len(),
        CONTRAST_STEPS[i],
        CONTRAST_STEPS[i]
    );
    (buf.0, buf.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> FrameBuf128x64 {
        let mut fb = FrameBuf128x64::default();
        draw(&mut fb);
        fb
    }

    #[test]
    fn border_on_all_four_edges() {
        let fb = image();
        for x in 0..128 {
            assert!(fb.get(x, 0) && fb.get(x, 63), "column {x}");
        }
        for y in 0..64 {
            assert!(fb.get(0, y) && fb.get(127, y), "row {y}");
        }
        // Just inside the border is blank away from the marks.
        assert!(!fb.get(1, 30) && !fb.get(126, 30) && !fb.get(64, 1) && !fb.get(64, 62));
    }

    #[test]
    fn corner_squares() {
        let fb = image();
        for (x, y) in [(2, 2), (122, 2), (2, 58), (122, 58)] {
            for dx in 0..4 {
                for dy in 0..4 {
                    assert!(fb.get(x + dx, y + dy), "corner at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn checkerboards() {
        let fb = image();
        let (x0, y0) = (24, 28);
        for dy in 0..20 {
            for dx in 0..32 {
                assert_eq!(fb.get(x0 + dx, y0 + dy), (dx + dy) % 2 == 0, "1px at {dx},{dy}");
            }
        }
        let (x0, y0) = (72, 28);
        for dy in 0..20 {
            for dx in 0..32 {
                assert_eq!(fb.get(x0 + dx, y0 + dy), (dx / 4 + dy / 4) % 2 == 0, "4px at {dx},{dy}");
            }
        }
    }

    #[test]
    fn text_is_drawn_and_the_image_is_not_mirror_symmetric() {
        let fb = image();
        let text_px = (25..103).flat_map(|x| (14..24).map(move |y| (x, y)));
        assert!(text_px.filter(|&(x, y)| fb.get(x, y)).count() > 50);
        let mirrored = (0..128).any(|x| (0..64).any(|y| fb.get(x, y) != fb.get(127 - x, y)));
        let flipped = (0..128).any(|x| (0..64).any(|y| fb.get(x, y) != fb.get(x, 63 - y)));
        assert!(mirrored && flipped, "a mirrored or flipped panel must look different");
    }

    #[test]
    fn contrast_lines() {
        assert_eq!(CONTRAST_STEPS.len(), 3);
        assert!(CONTRAST_STEPS.iter().all(|&v| v <= 0x3F));
        let (b, n) = step_line(2);
        assert_eq!(core::str::from_utf8(&b[..n]).unwrap(), "CONTRAST 3/3 volume=0x3F (63)");
        let (b, n) = step_line(0);
        assert_eq!(core::str::from_utf8(&b[..n]).unwrap(), "CONTRAST 1/3 volume=0x20 (32)");
    }
}
