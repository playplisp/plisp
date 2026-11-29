//! Custom glyph bitmaps for the status strip and the "more" arrows (docs/CONTRACTS.md §12.5).
//! Lane C. FONT_6X10 / FONT_5X7 have no `≈`, `‹` or `›`, and no battery symbols, so these are
//! drawn from small const bitmaps: one `u16` per row, the leftmost pixel in bit `w - 1`.
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;

/// A tiny 1-bit bitmap, at most 16 pixels wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub w: u8,
    pub rows: &'static [u16],
}

impl Glyph {
    pub const fn height(&self) -> u8 {
        self.rows.len() as u8
    }

    /// Is pixel (x, y) set? Out-of-range is off.
    pub fn is_set(&self, x: u8, y: u8) -> bool {
        match self.rows.get(y as usize) {
            Some(row) if x < self.w => (row >> (self.w - 1 - x)) & 1 == 1,
            _ => false,
        }
    }

    /// Draw the set pixels (On) with the top-left at `origin`. Unset pixels are left alone.
    pub fn draw<D>(&self, display: &mut D, origin: Point) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = BinaryColor>,
    {
        self.draw_color(display, origin, BinaryColor::On)
    }

    /// Like [`Glyph::draw`] but the set pixels take `color` (Off on a lit background = inverted).
    pub fn draw_color<D>(
        &self,
        display: &mut D,
        origin: Point,
        color: BinaryColor,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = BinaryColor>,
    {
        let g = *self;
        display.draw_iter((0..g.height()).flat_map(move |y| {
            (0..g.w).filter_map(move |x| {
                g.is_set(x, y)
                    .then(|| Pixel(Point::new(origin.x + x as i32, origin.y + y as i32), color))
            })
        }))
    }
}

/// `≈`: two wavy lines (5x7).
pub const APPROX: Glyph = Glyph {
    w: 5,
    rows: &[
        0b00000, 0b01101, 0b10110, 0b00000, 0b01101, 0b10110, 0b00000,
    ],
};

/// Battery outline with a nub on the right and one bar left (10x7).
pub const BATTERY_LOW: Glyph = Glyph {
    w: 10,
    rows: &[
        0b1111111110,
        0b1000000010,
        0b1000000011,
        0b1010000011,
        0b1000000011,
        0b1000000010,
        0b1111111110,
    ],
};

/// The small face's `0` (4x6 cell): the font's own has a cross in it (the maintainer, 2026-11-23).
pub const SMALL_ZERO: Glyph = Glyph {
    w: 3,
    rows: &[0b010, 0b101, 0b101, 0b101, 0b010],
};
/// The small face's `…`.
pub const SMALL_ELLIPSIS: Glyph = Glyph {
    w: 3,
    rows: &[0b101],
};
/// The small face's "more" arrows.
pub const SMALL_MORE_LEFT: Glyph = Glyph {
    w: 3,
    rows: &[0b001, 0b011, 0b111, 0b011, 0b001],
};
pub const SMALL_MORE_RIGHT: Glyph = Glyph {
    w: 3,
    rows: &[0b100, 0b110, 0b111, 0b110, 0b100],
};

/// Lightning bolt (5x7).
pub const CHARGING: Glyph = Glyph {
    w: 5,
    rows: &[
        0b00011, 0b00110, 0b01100, 0b11111, 0b00110, 0b01100, 0b11000,
    ],
};

/// The status-strip battery (§16.2), horizontal in a 9x7 cell: an 8x5 body and a nub at the right.
/// The fill grows from the left: Empty none, Low 1 column, Mid 3, Full all.
pub const BATTERY_EMPTY: Glyph = Glyph {
    w: 9,
    rows: &[
        0,
        0b111111110,
        0b100000010,
        0b100000011,
        0b100000010,
        0b111111110,
    ],
};
pub const BATTERY_LOW_STEP: Glyph = Glyph {
    w: 9,
    rows: &[
        0,
        0b111111110,
        0b110000010,
        0b110000011,
        0b110000010,
        0b111111110,
    ],
};
pub const BATTERY_MID: Glyph = Glyph {
    w: 9,
    rows: &[
        0,
        0b111111110,
        0b111100010,
        0b111100011,
        0b111100010,
        0b111111110,
    ],
};
pub const BATTERY_FULL: Glyph = Glyph {
    w: 9,
    rows: &[
        0,
        0b111111110,
        0b111111110,
        0b111111111,
        0b111111110,
        0b111111110,
    ],
};

/// The charging mark of the status strip (4x7), drawn just left of the battery.
pub const CHARGE_MARK: Glyph = Glyph {
    w: 4,
    rows: &[0b0011, 0b0110, 0b1100, 0b1111, 0b0011, 0b0110, 0b1100],
};

/// `…`: three dots, 6x2, drawn near the baseline of a 6x10 cell (the font has no `…`).
pub const ELLIPSIS: Glyph = Glyph {
    w: 6,
    rows: &[0b101010, 0b101010],
};

/// `‹`: text hidden to the left (5x7).
pub const MORE_LEFT: Glyph = Glyph {
    w: 5,
    rows: &[
        0b00010, 0b00100, 0b01000, 0b10000, 0b01000, 0b00100, 0b00010,
    ],
};

/// `›`: text hidden to the right (5x7).
pub const MORE_RIGHT: Glyph = Glyph {
    w: 5,
    rows: &[
        0b01000, 0b00100, 0b00010, 0b00001, 0b00010, 0b00100, 0b01000,
    ],
};
