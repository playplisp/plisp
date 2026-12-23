//! In-memory 1-bit framebuffer: a `DrawTarget<Color = BinaryColor>` with no SDL and no fs.
use core::convert::Infallible;
use embedded_graphics::{
    Pixel,
    draw_target::DrawTarget,
    geometry::{OriginDimensions, Size},
    pixelcolor::BinaryColor,
};

use crate::panel::PanelProfile;

#[derive(Clone, PartialEq, Eq)]
pub struct FrameBuffer {
    w: u32,
    h: u32,
    /// One bit a pixel, row-major (the sim's host buffer is counted by the 256 KB meter: 3 KB, not 24 KB, at 200 x 120).
    px: Vec<u8>,
}

impl FrameBuffer {
    pub fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![0; (w * h).div_ceil(8) as usize],
        }
    }

    pub fn size_px(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn lit(&self, x: u32, y: u32) -> bool {
        if x >= self.w || y >= self.h {
            return false;
        }
        let i = (y * self.w + x) as usize;
        self.px[i / 8] >> (i % 8) & 1 == 1
    }

    pub fn lit_count(&self) -> usize {
        self.px.iter().map(|b| b.count_ones() as usize).sum()
    }
}

impl FrameBuffer {
    /// A blank framebuffer the size of `panel` (CADR-0046 rule 1: the profile states the
    /// resolution).
    pub fn for_panel(panel: &PanelProfile) -> Self {
        Self::new(panel.res.0, panel.res.1)
    }
}

impl Default for FrameBuffer {
    fn default() -> Self {
        Self::for_panel(&PanelProfile::default())
    }
}

impl OriginDimensions for FrameBuffer {
    fn size(&self) -> Size {
        Size::new(self.w, self.h)
    }
}

impl DrawTarget for FrameBuffer {
    type Color = BinaryColor;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<BinaryColor>>,
    {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 && (p.x as u32) < self.w && (p.y as u32) < self.h {
                let i = (p.y as u32 * self.w + p.x as u32) as usize;
                if c == BinaryColor::On {
                    self.px[i / 8] |= 1 << (i % 8);
                } else {
                    self.px[i / 8] &= !(1 << (i % 8));
                }
            }
        }
        Ok(())
    }
}
