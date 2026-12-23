//! A one-bit frame buffer the firmware draws into first, so the slow flush runs only when the
//! picture really changed ("redraw only when the view changes"). Pure, host-tested.
//!
//! The size is two const generics: `W` columns and `PAGES` pages of 8 rows (WS-FW-2, CADR-0046:
//! the board profile states the size, nothing hard-codes it). The bytes are stored the way the
//! SSD1306 and the ST7565R take them: page by page, one byte per column, bit 0 the top row of the
//! page. So `page(p)` is exactly the 128 data bytes a flush sends for page `p`.
//!
//! The SSD1306 board uses [`FrameBuf128x32`] (4 pages); the perfboard board (P-CALC-PB1, feature
//! `board-pb1`) uses [`FrameBuf128x64`] (8 pages), the size of `calc_board::NHD_C12864FA`.
use embedded_graphics::Pixel;
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PointsIter, Rectangle};

/// `W` columns × `PAGES * 8` rows, one bit per pixel, page-packed.
#[derive(Clone, PartialEq, Eq)]
pub struct FrameBuf<const W: usize, const PAGES: usize> {
    pages: [[u8; W]; PAGES],
}

/// The SSD1306 OLED board (default build): 128 × 32.
pub type FrameBuf128x32 = FrameBuf<128, 4>;
/// The NHD-C12864FA panel (P-CALC-PB1): 128 × 64.
pub type FrameBuf128x64 = FrameBuf<128, 8>;

// The perfboard buffer is the profile's size (CADR-0046): a change in `calc-board` that this
// type does not follow is a compile error.
const _: () = {
    assert!(FrameBuf128x64::W == calc_board::NHD_C12864FA.w_px as usize);
    assert!(FrameBuf128x64::H == calc_board::NHD_C12864FA.h_px as usize);
    assert!(calc_board::NHD_C12864FA.depth_bits == 1);
};

impl<const W: usize, const PAGES: usize> Default for FrameBuf<W, PAGES> {
    fn default() -> Self {
        FrameBuf { pages: [[0; W]; PAGES] }
    }
}

impl<const W: usize, const PAGES: usize> FrameBuf<W, PAGES> {
    /// Width in pixels.
    pub const W: usize = W;
    /// Height in pixels.
    pub const H: usize = PAGES * 8;
    /// Number of 8-row pages.
    pub const PAGES: usize = PAGES;

    /// The pixel at (`x`, `y`); `false` outside the buffer.
    pub fn get(&self, x: u32, y: u32) -> bool {
        let (x, y) = (x as usize, y as usize);
        if x >= W || y >= Self::H {
            return false;
        }
        self.pages[y / 8][x] >> (y % 8) & 1 != 0
    }

    /// Page `p` (rows `8p` to `8p + 7`): byte `x` holds column `x`, bit 0 the top row.
    pub fn page(&self, p: usize) -> &[u8; W] {
        &self.pages[p]
    }

    pub fn clear(&mut self) {
        self.pages = [[0; W]; PAGES];
    }
}

impl<const W: usize, const PAGES: usize> OriginDimensions for FrameBuf<W, PAGES> {
    fn size(&self) -> Size {
        Size::new(W as u32, Self::H as u32)
    }
}

impl<const W: usize, const PAGES: usize> DrawTarget for FrameBuf<W, PAGES> {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;

    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x < 0 || p.y < 0 || p.x as usize >= W || p.y as usize >= Self::H {
                continue;
            }
            let (x, y) = (p.x as usize, p.y as usize);
            let byte = &mut self.pages[y / 8][x];
            if c == BinaryColor::On {
                *byte |= 1 << (y % 8);
            } else {
                *byte &= !(1 << (y % 8));
            }
        }
        Ok(())
    }

    /// The whole-screen copy of a draw-list app comes here: rows without a check per pixel.
    fn fill_contiguous<I: IntoIterator<Item = BinaryColor>>(
        &mut self,
        area: &Rectangle,
        colors: I,
    ) -> Result<(), Self::Error> {
        if self.bounding_box().intersection(area) != *area || area.is_zero_sized() {
            return self.draw_iter(area.points().zip(colors).map(|(p, c)| Pixel(p, c)));
        }
        let (x0, y0) = (area.top_left.x as usize, area.top_left.y as usize);
        let (w, h) = (area.size.width as usize, area.size.height as usize);
        // `for_each`, not `next`: the renderer's iterator is nested, and only then a plain loop.
        let (mut x, mut y) = (x0, y0);
        colors.into_iter().take(w * h).for_each(|c| {
            let (byte, bit) = (&mut self.pages[y / 8][x], y % 8);
            *byte = *byte & !(1 << bit) | u8::from(c.is_on()) << bit;
            x += 1;
            if x == x0 + w {
                (x, y) = (x0, y + 1);
            }
        });
        Ok(())
    }

    fn fill_solid(&mut self, area: &Rectangle, color: BinaryColor) -> Result<(), Self::Error> {
        let area = self.bounding_box().intersection(area);
        let (x0, y0) = (area.top_left.x as usize, area.top_left.y as usize);
        let (w, h) = (area.size.width as usize, area.size.height as usize);
        for y in y0..y0 + h {
            let bit = 1u8 << (y % 8);
            for byte in &mut self.pages[y / 8][x0..x0 + w] {
                if color == BinaryColor::On {
                    *byte |= bit;
                } else {
                    *byte &= !bit;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_graphics::primitives::PrimitiveStyle;

    /// The two fast fills draw what `draw_iter` draws, inside the buffer and across its edges.
    #[test]
    fn fills_match_single_pixels() {
        for (x, y, w, h) in [(0, 0, 128, 32), (3, 5, 40, 13), (-4, -3, 20, 9), (120, 28, 20, 20), (5, 5, 0, 4), (200, 1, 3, 3)] {
            let area = Rectangle::new(Point::new(x, y), Size::new(w, h));
            let on = |i: usize| BinaryColor::from(i % 3 == 0);
            // One start with every pixel on, so that a missing Off shows too.
            for start in [BinaryColor::Off, BinaryColor::On] {
                let mut a = FrameBuf128x32::default();
                a.draw_iter(a.bounding_box().points().map(|p| Pixel(p, start))).unwrap();
                let mut b = a.clone();
                a.fill_contiguous(&area, (0..).map(on)).unwrap();
                b.draw_iter(area.points().zip((0..).map(on)).map(|(p, c)| Pixel(p, c))).unwrap();
                assert!(a == b, "{area:?}");
                a.fill_solid(&area, start.invert()).unwrap();
                b.draw_iter(area.points().map(|p| Pixel(p, start.invert()))).unwrap();
                assert!(a == b, "solid {area:?}");
            }
        }
    }

    #[test]
    fn draws_clips_and_compares() {
        let mut a = FrameBuf128x32::default();
        let b = a.clone();
        Rectangle::new(Point::new(120, 28), Size::new(20, 20))
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(&mut a)
            .unwrap();
        assert!(a.get(127, 31) && a.get(120, 28) && !a.get(119, 28));
        assert!(a != b);
        a.clear();
        assert!(a == b);
        Pixel(Point::new(-1, 5), BinaryColor::On)
            .draw(&mut a)
            .unwrap();
        assert!(a == b, "off-screen pixels are ignored");
    }

    #[test]
    fn sizes_follow_the_type() {
        assert_eq!(FrameBuf128x32::default().size(), Size::new(128, 32));
        assert_eq!(FrameBuf128x64::default().size(), Size::new(128, 64));
        assert_eq!((FrameBuf128x64::W, FrameBuf128x64::H, FrameBuf128x64::PAGES), (128, 64, 8));
        assert_eq!(core::mem::size_of::<FrameBuf128x64>(), 1024);
        assert_eq!(core::mem::size_of::<FrameBuf128x32>(), 512);
    }

    #[test]
    fn the_small_buffer_clips_at_row_32() {
        let mut a = FrameBuf128x32::default();
        Pixel(Point::new(0, 32), BinaryColor::On).draw(&mut a).unwrap();
        assert!(a == FrameBuf128x32::default());
        assert!(!a.get(0, 32));
    }

    #[test]
    fn page_packing_128x64() {
        let mut fb = FrameBuf128x64::default();
        // Top-left, the bottom row of page 0, the top row of page 1, bottom-right.
        for (x, y) in [(0, 0), (5, 7), (5, 8), (127, 63)] {
            Pixel(Point::new(x, y), BinaryColor::On).draw(&mut fb).unwrap();
        }
        assert_eq!(fb.page(0)[0], 0b0000_0001);
        assert_eq!(fb.page(0)[5], 0b1000_0000);
        assert_eq!(fb.page(1)[5], 0b0000_0001);
        assert_eq!(fb.page(7)[127], 0b1000_0000);
        let set: usize = (0..8).map(|p| fb.page(p).iter().map(|b| b.count_ones() as usize).sum::<usize>()).sum();
        assert_eq!(set, 4);
        assert!(fb.get(127, 63) && fb.get(5, 8) && !fb.get(5, 9));
        assert!(!fb.get(128, 0) && !fb.get(0, 64), "outside reads as off");
    }

    #[test]
    fn full_row_is_one_bit_in_every_column_of_its_page() {
        let mut fb = FrameBuf128x64::default();
        Rectangle::new(Point::new(0, 63), Size::new(128, 1))
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(&mut fb)
            .unwrap();
        assert!(fb.page(7).iter().all(|&b| b == 0x80));
        assert!((0..7).all(|p| fb.page(p).iter().all(|&b| b == 0)));
        // Off pixels clear their bit again.
        Pixel(Point::new(3, 63), BinaryColor::Off).draw(&mut fb).unwrap();
        assert_eq!(fb.page(7)[3], 0);
    }
}
