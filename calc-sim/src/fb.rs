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
    px: Vec<bool>,
}

impl FrameBuffer {
    pub fn new(w: u32, h: u32) -> Self {
        Self {
            w,
            h,
            px: vec![false; (w * h) as usize],
        }
    }

    pub fn size_px(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn lit(&self, x: u32, y: u32) -> bool {
        x < self.w && y < self.h && self.px[(y * self.w + x) as usize]
    }

    pub fn lit_count(&self) -> usize {
        self.px.iter().filter(|p| **p).count()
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
                self.px[(p.y as u32 * self.w + p.x as u32) as usize] = c == BinaryColor::On;
            }
        }
        Ok(())
    }
}
