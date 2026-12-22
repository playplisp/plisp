//! The rig's screen: a draw list into a frame of palette indexes, then RGB565 for the panel.
//!
//! **A stub.** The 16-colour TFT thread (WS-PL) is adding `Ink::Color(u8)`, `palette16.json` and
//! `calc_device::screen::render_draw16(cmds, w, h) -> Frame16`, with its own Unifont face. When it
//! lands, `render` becomes a call to it and `font_stub.rs` goes. Until then: index 0 is ink, 1 is
//! paper (the same as theirs), and text is Unifont, 8×16 Latin and 16×16 Han, for every font.
//!
//! The logical screen is 240×160, shown at exactly 2× on a 480×320 panel (theirs: an ST7796S
//! 3.5 inch IPS over SPI, through the kernel's `panel-mipi-dbi`, as `/dev/fb0`).
use crate::font_stub::GLYPHS;
use calc_core::view::{Align, DrawCmd, Ink};

pub const W: i32 = 240;
pub const H: i32 = 160;
pub const SCALE: i32 = 2;

/// The rig16 palette (CADR-0214, `calc-core/palette16.json`): index 0 ink, 1 paper.
pub const PALETTE: [u32; 16] = {
    let mut p = [0; 16];
    let mut i = 0;
    while i < 16 {
        p[i] = calc_core::palette16::PALETTE16[i].rgb;
        i += 1;
    }
    p
};
pub const INK: u8 = 0;
pub const PAPER: u8 = 1;
pub const GREEN: u8 = 9;
pub const AMBER: u8 = 11;
pub const RED: u8 = 13;
pub const DIM: u8 = 5;

/// A framebuffer's shape: pixels, depth and bytes a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbFormat {
    pub w: i32,
    pub h: i32,
    pub bpp: i32,
    pub stride: i32,
}

impl FbFormat {
    /// The CM5's SPI panel (CADR-0214): 480 x 320, 16 bits, used when the kernel gives no numbers.
    pub const TFT: FbFormat = FbFormat {
        w: 480,
        h: 320,
        bpp: 16,
        stride: 960,
    };

    /// Read `/sys/class/graphics/<fb>/` (`bits_per_pixel`, `virtual_size` as `w,h`, `stride` in
    /// bytes), so a DSI panel on KMS (normally 32 bits) is written in its own depth. `dir` is that
    /// folder; a test points it at a temp folder.
    pub fn from_sysfs(dir: &std::path::Path) -> Result<FbFormat, String> {
        let get = |n: &str| {
            std::fs::read_to_string(dir.join(n)).map_err(|e| format!("{}/{n}: {e}", dir.display()))
        };
        let num = |s: &str| {
            s.trim()
                .parse::<i32>()
                .map_err(|_| format!("not a number: {s:?}"))
        };
        let bpp = num(&get("bits_per_pixel")?)?;
        let size = get("virtual_size")?;
        let (w, h) = size.trim().split_once(',').ok_or("virtual_size is `w,h`")?;
        let (w, h) = (num(w)?, num(h)?);
        let stride = num(&get("stride")?)?;
        if w <= 0 || h <= 0 || stride < w * (bpp / 8) {
            return Err(format!("odd framebuffer {w}x{h} {bpp} bit stride {stride}"));
        }
        Ok(FbFormat { w, h, bpp, stride })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame16 {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u8>,
}

impl Frame16 {
    pub fn new(w: i32, h: i32) -> Frame16 {
        Frame16 {
            w,
            h,
            px: vec![PAPER; (w * h) as usize],
        }
    }
    pub fn get(&self, x: i32, y: i32) -> u8 {
        self.px[(y * self.w + x) as usize]
    }
    fn put(&mut self, clip: (i32, i32, i32, i32), x: i32, y: i32, ink: Ink) {
        let (cx, cy, cw, ch) = clip;
        if x < cx.max(0)
            || y < cy.max(0)
            || x >= (cx + cw).min(self.w)
            || y >= (cy + ch).min(self.h)
        {
            return;
        }
        let i = (y * self.w + x) as usize;
        self.px[i] = match ink {
            Ink::Black => INK,
            Ink::White => PAPER,
            Ink::Xor => {
                if self.px[i] == PAPER {
                    INK
                } else {
                    PAPER
                }
            }
            Ink::Color(c) => c & 15,
        };
    }
    /// Fill a rectangle with one palette index (the host's own drawing: the lamp strip).
    pub fn fill_index(&mut self, x: i32, y: i32, w: i32, h: i32, c: u8) {
        for yy in y.max(0)..(y + h).min(self.h) {
            for xx in x.max(0)..(x + w).min(self.w) {
                self.px[(yy * self.w + xx) as usize] = c;
            }
        }
    }
    /// Each pixel as `scale`×`scale` RGB565, little-endian, row by row (what `/dev/fb0` takes).
    pub fn to_rgb565(&self, scale: i32) -> Vec<u8> {
        let mut out = Vec::with_capacity((self.w * self.h * scale * scale * 2) as usize);
        for y in 0..self.h * scale {
            for x in 0..self.w * scale {
                let c = PALETTE[self.get(x / scale, y / scale) as usize & 15];
                let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
                let v = ((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)) as u16;
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }
    /// The frame as the panel's framebuffer wants it: scaled, centred in `fb.w` x `fb.h`, the rest
    /// black, `fb.stride` bytes a row. 16 bits is RGB565, 32 bits is XRGB8888 (both little-endian,
    /// so a 32-bit pixel is the bytes B, G, R, 0). Any other depth is an error, never a guess.
    pub fn to_fb(&self, scale: i32, fb: &FbFormat) -> Result<Vec<u8>, String> {
        let bytes = match fb.bpp {
            16 => 2,
            32 => 4,
            n => {
                return Err(format!(
                    "framebuffer depth {n} bits: only 16 and 32 are written"
                ));
            }
        };
        let (iw, ih) = (self.w * scale, self.h * scale);
        if iw > fb.w || ih > fb.h || fb.stride < fb.w * bytes {
            return Err(format!(
                "frame {iw}x{ih} does not fit the {}x{} panel",
                fb.w, fb.h
            ));
        }
        let (ox, oy) = ((fb.w - iw) / 2, (fb.h - ih) / 2);
        let mut out = vec![0u8; (fb.stride * fb.h) as usize];
        for y in 0..ih {
            for x in 0..iw {
                let c = PALETTE[self.get(x / scale, y / scale) as usize & 15];
                let (r, g, b) = ((c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
                let at = ((oy + y) * fb.stride + (ox + x) * bytes) as usize;
                if bytes == 2 {
                    let v = ((r >> 3) << 11 | (g >> 2) << 5 | (b >> 3)) as u16;
                    out[at..at + 2].copy_from_slice(&v.to_le_bytes());
                } else {
                    out[at..at + 4].copy_from_slice(&[b as u8, g as u8, r as u8, 0]);
                }
            }
        }
        Ok(out)
    }
    /// A binary PPM at `scale` (for tests and pictures; no image crate).
    pub fn to_ppm(&self, scale: i32) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.w * scale, self.h * scale).into_bytes();
        for y in 0..self.h * scale {
            for x in 0..self.w * scale {
                let c = PALETTE[self.get(x / scale, y / scale) as usize & 15];
                out.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8]);
            }
        }
        out
    }
}

fn glyph(c: char) -> Option<&'static (char, u8, [u16; 16])> {
    GLYPHS
        .binary_search_by(|g| g.0.cmp(&c))
        .ok()
        .map(|i| &GLYPHS[i])
}

/// The width of `s` in the stub face (an unknown character is 8 wide and drawn as a box).
pub fn text_width(s: &str) -> i32 {
    s.chars().map(|c| glyph(c).map_or(8, |g| g.1 as i32)).sum()
}

/// Draw a flat draw list (`clojure_app::flatten`'s output) into a new `w`×`h` frame.
pub fn render(cmds: &[DrawCmd], w: i32, h: i32) -> Frame16 {
    let mut f = Frame16::new(w, h);
    let full = (0, 0, w, h);
    let mut clip = full;
    for c in cmds {
        match c {
            DrawCmd::Clear => f.px.iter_mut().for_each(|p| *p = PAPER),
            DrawCmd::Fill { x, y, w, h, ink } => {
                for yy in *y..y.saturating_add(*h) {
                    for xx in *x..x.saturating_add(*w) {
                        f.put(clip, xx, yy, *ink);
                    }
                }
            }
            DrawCmd::Rect { x, y, w, h, ink } => {
                let (x1, y1) = (x + w - 1, y + h - 1);
                for xx in *x..=x1 {
                    f.put(clip, xx, *y, *ink);
                    if y1 != *y {
                        f.put(clip, xx, y1, *ink);
                    }
                }
                for yy in y + 1..y1 {
                    f.put(clip, *x, yy, *ink);
                    if x1 != *x {
                        f.put(clip, x1, yy, *ink);
                    }
                }
            }
            DrawCmd::Line {
                x0,
                y0,
                x1,
                y1,
                ink,
            } => {
                // Bresenham, both ends included.
                let (mut x, mut y) = (*x0, *y0);
                let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
                let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
                let mut err = dx + dy;
                loop {
                    f.put(clip, x, y, *ink);
                    if x == *x1 && y == *y1 {
                        break;
                    }
                    let e2 = 2 * err;
                    if e2 >= dy {
                        err += dy;
                        x += sx;
                    }
                    if e2 <= dx {
                        err += dx;
                        y += sy;
                    }
                }
            }
            DrawCmd::Invert { x, y, w, h } => {
                for yy in *y..y + h {
                    for xx in *x..x + w {
                        f.put(clip, xx, yy, Ink::Xor);
                    }
                }
            }
            DrawCmd::Dither { x, y, w, h, level } => {
                // 0 none .. 4 all, on a 2×2 ordered pattern.
                const ORDER: [[u8; 2]; 2] = [[0, 2], [3, 1]];
                for yy in *y..y + h {
                    for xx in *x..x + w {
                        if ORDER[(yy & 1) as usize][(xx & 1) as usize] < *level {
                            f.put(clip, xx, yy, Ink::Black);
                        }
                    }
                }
            }
            DrawCmd::Clip { x, y, w, h } => clip = (*x, *y, *w, *h),
            DrawCmd::Sprite {
                x,
                y,
                w,
                h,
                bits,
                ink,
            } => {
                let stride = ((w.max(&0) + 7) / 8) as usize;
                for row in 0..*h {
                    for col in 0..*w {
                        let i = row as usize * stride + (col / 8) as usize;
                        if bits.get(i).is_some_and(|b| b & (0x80 >> (col % 8)) != 0) {
                            f.put(clip, x + col, y + row, *ink);
                        }
                    }
                }
            }
            DrawCmd::Text {
                x,
                y,
                text,
                align,
                ink,
                ..
            } => {
                let tw = text_width(text);
                let mut px = match align {
                    Align::Left => *x,
                    Align::Center => x - tw / 2,
                    Align::Right => x - tw,
                };
                for ch in text.chars() {
                    match glyph(ch) {
                        Some((_, gw, rows)) => {
                            for (ry, bits) in rows.iter().enumerate() {
                                for rx in 0..*gw as i32 {
                                    if bits & (0x8000 >> rx) != 0 {
                                        f.put(clip, px + rx, y + ry as i32, *ink);
                                    }
                                }
                            }
                            px += *gw as i32;
                        }
                        None => {
                            for i in 0..8 {
                                f.put(clip, px + i, *y + 2, *ink);
                                f.put(clip, px + i, *y + 13, *ink);
                            }
                            px += 8;
                        }
                    }
                }
            }
        }
    }
    let _ = full;
    f
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::view::Font;

    #[test]
    fn text_draws_han_and_latin_and_rgb565_is_scaled() {
        let cmds = vec![
            DrawCmd::Clear,
            DrawCmd::Text {
                x: 0,
                y: 0,
                text: "合格 OK".into(),
                font: Font::Normal,
                align: Align::Left,
                ink: Ink::Black,
            },
        ];
        let f = render(&cmds, W, H);
        assert_eq!(text_width("合格 OK"), 16 * 2 + 8 * 3);
        assert!(f.px[..(16 * W) as usize].iter().any(|p| *p == INK));
        assert!(f.px[(20 * W) as usize..].iter().all(|p| *p == PAPER));
        assert_eq!(f.to_rgb565(SCALE).len(), (480 * 320 * 2) as usize);
    }

    #[test]
    fn the_frame_is_written_in_the_panels_own_depth_and_centred() {
        let mut f = Frame16::new(W, H);
        f.fill_index(0, 0, 1, 1, GREEN);
        let g = PALETTE[GREEN as usize];
        let big = FbFormat {
            w: 800,
            h: 480,
            bpp: 32,
            stride: 3200,
        };
        let o = f.to_fb(3, &big).unwrap();
        assert_eq!(o.len(), 3200 * 480);
        // 240 x 160 at 3x is 720 x 480: 40 px of black each side, the first pixel at (40, 0).
        assert_eq!(&o[0..4], &[0, 0, 0, 0]);
        let at = 40 * 4;
        assert_eq!(
            &o[at..at + 4],
            &[g as u8, (g >> 8) as u8, (g >> 16) as u8, 0]
        );
        // 16 bits agrees with `to_rgb565` on the CM5's panel.
        assert_eq!(f.to_fb(SCALE, &FbFormat::TFT).unwrap(), f.to_rgb565(SCALE));
        let bad = FbFormat { bpp: 24, ..big };
        assert!(f.to_fb(3, &bad).is_err());
        assert!(f.to_fb(3, &FbFormat { w: 700, ..big }).is_err());
    }

    #[test]
    fn the_framebuffer_shape_comes_from_sysfs() {
        let d = std::env::temp_dir().join(format!("calc-linux-fb-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("bits_per_pixel"), "32\n").unwrap();
        std::fs::write(d.join("virtual_size"), "800,480\n").unwrap();
        std::fs::write(d.join("stride"), "3200\n").unwrap();
        assert_eq!(
            FbFormat::from_sysfs(&d),
            Ok(FbFormat {
                w: 800,
                h: 480,
                bpp: 32,
                stride: 3200
            })
        );
        std::fs::write(d.join("virtual_size"), "800;480").unwrap();
        assert!(FbFormat::from_sysfs(&d).is_err());
    }
}
