//! Screen renderer over any embedded-graphics BinaryColor target. Contract: docs/CONTRACTS.md §12.5.
//! Lane C.
//!
//! Layout on 128x32 (all y are pixel rows from the top of the display):
//!
//! | rows  | what |
//! |-------|------|
//! | 0-8   | status strip: depth `(`/`)`, `S`, `M`, `≈` on the left; charging + battery-low on the right (FONT_5X7, 5x7 glyph cells drawn at y = 1) |
//! | 9-10  | gap |
//! | 11-20 | line 1, the input (FONT_6X10, `width / 6` = 21 columns) |
//! | 21    | gap |
//! | 22-31 | line 2, the result (FONT_6X10, right-aligned) |
//!
//! On 128x64 and taller (CADR-0046) the calculator has two layouts, and `calc_layout` picks one at
//! runtime from the display's height and capabilities (`DisplayCaps`, CADR-0048,
//! `docs/design/capabilities.md` §12): a pixel pitch of at least `DOUBLE_HEIGHT_BELOW_PITCH_UM`
//! (430 µm) gets history above; a smaller or unknown pitch gets double height. A target under
//! 64 rows keeps the 128x32 table above pixel for pixel.
//!
//! History above (the 2.7" ST7567 panel, ~500 µm):
//!
//! | rows (128x64) | what |
//! |-------|------|
//! | 0-8   | status strip, as on 128x32 |
//! | 10-19, 21-30, 32-41 | three earlier entries, oldest at the top: input left, result right |
//! | 43-52 | line 1, the input (y = height - 21) |
//! | 53    | gap (the cursor underline row) |
//! | 54-63 | line 2, the result (y = height - 10) |
//!
//! Double height (the Newhaven NHD-C12864FA, ~360 µm): line 1 and line 2 drawn as above, then
//! every row twice, at the bottom:
//!
//! | rows (128x64) | what |
//! |-------|------|
//! | 0-8   | status strip, as on 128x32 |
//! | 9-21  | empty |
//! | 22-41 | line 1 at double height (21 columns of 6x20) |
//! | 42-43 | the cursor underline (2 px) |
//! | 44-63 | line 2 at double height |
//!
//! Menus, About and Preferences are the same in both: the wheel's focus row and the boot name are
//! centred at y = (height - 10) / 2 (27 on 128x64); About's two lines are at y 43 and 54.
//!
//! Cursor style: an **underline** under the cell at the cursor index (the char the next insert
//! pushes right; at the end of the buffer, the blank cell after the text): a lit line 5 px wide
//! (cell pixel columns 0-4), 1 px tall, on the spare row y = 21 (line 1 is rows 11-20, line 2 starts
//! at 22, so nothing else uses it). It never touches an inverted cell, so it is always visible. On
//! a display too short to have that row (height <= 21) it falls back to the cell's bottom pixel
//! row, drawn in the opposite colour of the cell. Highlighted parens (`match_pos` and its partner) and the stray `)` are drawn as
//! inverted cells (dark glyph on a lit 6x10 block).
//!
//! The `‹` / `›` "more" arrows replace the text cell in column 0 / the last column.
//!
//! Display spacing: a space cell is shown between `)` and a following atom character. The buffer
//! is unchanged, so buffer indices are mapped to display columns (`cells_before`).
//!
//! Memory: rendering never builds a Vec of the buffer; it streams the characters and only touches
//! the visible window (O(window) heap per frame; the time is O(buffer)).
//!
//! Fonts: FONT_6X10 from `iso_8859_1` (has `÷` and `×`); `…` is a custom glyph.
//!
//! Sources of line 1 / line 2 (first match wins): `off` blank; non-empty buffer: the buffer, line 2
//! = "extra )" while `view.hint` is `ExtraClose`, else the `shown` text; empty buffer with
//! `history_pos == Some(i)`: `history[i].input` (no cursor) and its output; empty buffer with a
//! shown Result/Error: that entry's input and output; otherwise the `shown` text.
use crate::boot_art::{BOOT_ART_200_H, BOOT_ART_200_W, BOOT_ART_H, BOOT_ART_W, boot_art};
use crate::glyphs::{self, Glyph};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use calc_core::motion::{self, arc_inset};
use calc_core::view::{
    AboutView, AppView, BatteryStep, DrawCmd, End, Fx, LinePattern, LineStyle, ListMotion,
    MenuView, PowerAnimKind, PrefsLevel, PrefsView, ShellView, SoundToast, StatusView, TextSize,
};
use calc_core::wheel::{HOLD_CHARGE_FRAMES, Side};
use calc_core::{Entry, Hint, Shown, View, ViewMode};
use embedded_graphics::mono_font::{
    MonoFont, MonoTextStyle, MonoTextStyleBuilder,
    ascii::FONT_5X7,
    iso_8859_1::{FONT_4X6, FONT_6X10, FONT_6X13},
};
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

const CHAR_W: u32 = 6;
const CHAR_H: u32 = 10;

/// A text face of the Calculator's lines: its font and its cell.
#[derive(Clone, Copy)]
struct Face {
    font: &'static MonoFont<'static>,
    w: u32,
    h: u32,
}

/// The system face (6x10).
const FACE: Face = Face {
    font: &FONT_6X10,
    w: CHAR_W,
    h: CHAR_H,
};
/// The default Calculator face on a fine-pitch tall display, "1.5x".
const FACE_13: Face = Face {
    font: &FONT_6X13,
    w: 6,
    h: 13,
};
/// The small Calculator face; its zero is `glyphs::SMALL_ZERO` (the font's has a cross in it).
const FACE_SMALL: Face = Face {
    font: &FONT_4X6,
    w: 4,
    h: 6,
};
/// Top of the input line.
const Y_LINE1: i32 = 11;
/// Top of the result line.
const Y_LINE2: i32 = 22;
/// Top of the 5x7 status glyphs (the strip is rows 0-8).
const Y_STATUS: i32 = 1;

/// Left edge of the battery glyph (a horizontal 9x7 cell, x 112..=120) on a 128 px wide display; the cell
/// is drawn at `Y_STATUS`. The charging mark (4 px wide) sits at `BATTERY_GLYPH_X - 5`; the plug-in
/// dot travels along the strip in the lane right of the glyph (x 122..=127). Wider displays keep
/// these offsets from the right edge.
pub const BATTERY_GLYPH_X: i32 = motion::BATTERY_GLYPH_X as i32;
/// Left edge of the charging mark at rest (`BATTERY_GLYPH_X - 5`: it touches the inverted pulse block,
/// which is 1 px wider than the glyph on each side, but not the glyph).
const CHARGE_MARK_X: i32 = BATTERY_GLYPH_X - 5;
/// Left edge of the strip lane the battery overlay clears (Preferences labels end before it).
const BATTERY_LANE_X: i32 = CHARGE_MARK_X - 1;
/// The plug-in dot (2x2): starts at the right edge, rests just right of the glyph.
const PLUG_DOT_START_X: i32 = (motion::PLUG_EDGE_FX / calc_core::view::FX_ONE) as i32;
const PLUG_DOT_REST_X: i32 = (motion::PLUG_BATTERY_FX / calc_core::view::FX_ONE) as i32;
const PLUG_DOT_Y: i32 = 3;
/// Width of the reference display the `BATTERY_GLYPH_X` family is given for.
const REF_WIDTH: i32 = 128;

/// The smallest display height that gets the tall layout (CADR-0046: the 128×64 panel).
pub const TALL_MIN_HEIGHT: u32 = 64;

/// Where the text rows go on a display of a given height. The renderer reads the height from the
/// draw target, never from a constant (CADR-0046 Decision 1), and picks one of two layouts:
///
/// - **Short** (height < [`TALL_MIN_HEIGHT`], the 128×32 reference): line 1 at y 11, line 2 at
///   y 22, the wheel's focus row at y 11 (the module table). Pixels are as before CADR-0046.
/// - **Tall** (height >= 64): the status strip stays at the top; line 2 is the bottom text row
///   (y = height - 10) and line 1 is the row above it with the same 1 px gap (y = height - 21);
///   the wheel's focus row and the boot name are centred (y = (height - 10) / 2). On 128×64 that
///   is line 1 at 43, line 2 at 54, focus at 27. [`CalcLayout::HistoryAbove`] fills rows 10-41 with
///   earlier entries; [`CalcLayout::DoubleHeight`] draws the lines at its own rows instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Layout {
    /// Top of line 1 (the input).
    line1: i32,
    /// Top of line 2 (the result).
    line2: i32,
    /// Top of the wheel's focused row, the boot name and the menu's hold-charge parens.
    focus: i32,
    /// How many wheel rows the renderer draws on each side of the focus row: every row (or
    /// bumper) that can be on screen while the list slides by up to one row.
    wheel_reach: i32,
}

/// The most wheel rows drawn on each side of the focus row, so a very tall target stays cheap.
const MAX_WHEEL_REACH: i32 = 32;

impl Layout {
    fn for_height(height: u32) -> Self {
        if height < TALL_MIN_HEIGHT {
            return Layout {
                line1: Y_LINE1,
                line2: Y_LINE2,
                focus: Y_FOCUS,
                wheel_reach: 2,
            };
        }
        let h = height.min(i32::MAX as u32) as i32;
        let ch = CHAR_H as i32;
        let focus = (h - ch) / 2;
        // Rows from the focus row to the farther screen edge, plus one for a row cut by the edge
        // and one for the slide (`list_dy` up to one row). 4 on 128x64.
        let reach = (focus.max(h - focus) / ROW_PX + 2).min(MAX_WHEEL_REACH);
        Layout {
            line1: h - 2 * ch - 1,
            line2: h - ch,
            focus,
            wheel_reach: reach,
        }
    }
}

/// The physical facts of the display that the calculator's layout choice needs (CADR-0048).
/// A stand-in for the CapSet of `docs/design/capabilities.md` (§7, §12): the board profile fills
/// it in (`:display/pitch-um`, a number with its unit in the name, CADR-0049), and only
/// [`calc_layout`] reads it, so the CapSet can replace this input in one place. The default is
/// "nothing known". Other crates build it with [`DisplayCaps::with_pitch_um`] or `default()`, so
/// a new field does not break them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisplayCaps {
    /// Pixel pitch (centre to centre), micrometres; `None` if the profile does not say.
    pub pixel_pitch_um: Option<u32>,
}

impl DisplayCaps {
    /// Capabilities with a known pixel pitch, micrometres.
    pub const fn with_pitch_um(um: u32) -> Self {
        DisplayCaps {
            pixel_pitch_um: Some(um),
        }
    }
}

/// A tall display whose pixel pitch is below this gets the double-height lines (CADR-0048).
/// 430 µm sits between the two panels CADR-0043 left open: the Newhaven NHD-C12864FA at about
/// 360 µm (46.05 mm / 128) gets double height, the 2.7" ST7567 at about 500 µm gets history above.
/// Text rows of 6×10 at 360 µm are 3.6 mm tall, too small for three history rows plus the two
/// lines; at double height they are 7.2 mm. A WS-PL choice (CADR-0048 Consequences), recorded in
/// `docs/design/capabilities.md` §12 and Q11.
pub const DOUBLE_HEIGHT_BELOW_PITCH_UM: u32 = 430;

/// The calculator's layout (CADR-0048). Menus, About and Preferences use [`Layout`] in every case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcLayout {
    /// Below 64 rows: the 128×32 layout (module table), pixel for pixel.
    Short,
    /// 64 rows and taller, normal pitch: three earlier entries (input left, result right, newest
    /// at the bottom) above the input and result lines.
    HistoryAbove,
    /// 64 rows and taller, fine pitch. [`TextSize::Default`] is 6×13 with entries above; [`TextSize::Large`] is double height (6×20 cells:
    /// the 6×10 font with every row drawn twice), at the bottom. Columns stay `width / 6`.
    DoubleHeight,
}

/// The one place that picks the calculator's layout from the display (CADR-0048): its height in
/// pixels and its capabilities (`docs/design/capabilities.md` §12). Below 64 rows:
/// [`CalcLayout::Short`]. Taller: history above when the pitch is known and at least
/// [`DOUBLE_HEIGHT_BELOW_PITCH_UM`]; double height when it is below, **or unknown**: "pitch absent
/// means small or unknown; large text is the safe fallback" (§12), so a board whose profile
/// does not state the pitch never shows 3.6 mm text on the small panel.
pub fn calc_layout(height: u32, caps: DisplayCaps) -> CalcLayout {
    if height < TALL_MIN_HEIGHT {
        return CalcLayout::Short;
    }
    match caps.pixel_pitch_um {
        Some(p) if p >= DOUBLE_HEIGHT_BELOW_PITCH_UM => CalcLayout::HistoryAbove,
        _ => CalcLayout::DoubleHeight,
    }
}

/// Earlier entries shown above the lines in [`CalcLayout::HistoryAbove`].
const HISTORY_ROWS: usize = 3;

/// LEGACY battery state of the status strip (the old two-flag glyphs, drawn at fixed slots). The
/// shell now reports `StatusView` (`render_shell_status`); this stays so callers
/// compile until the targets move over, and its pixels are unchanged.
#[derive(Debug, Default, Clone, Copy)]
pub struct DeviceStatus {
    pub battery_low: bool,
    pub charging: bool,
}

// ---------------------------------------------------------------------------------------------
// Logical text
// ---------------------------------------------------------------------------------------------

/// Characters that are atoms for the display-spacing rule (anything but whitespace and parens).
fn is_atom_char(c: char) -> bool {
    !c.is_whitespace() && c != '(' && c != ')'
}

/// The display characters of `s`: a space is added between `)` and a following atom char. Lazy.
fn display_chars(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars()
        .zip(s.chars().skip(1).map(Some).chain(core::iter::once(None)))
        .flat_map(|(c, next)| {
            core::iter::once(c).chain((c == ')' && next.is_some_and(is_atom_char)).then_some(' '))
        })
}

/// Number of display cells before buffer index `idx` (`idx` may equal the length).
fn cells_before(s: &str, idx: usize) -> usize {
    idx + s
        .chars()
        .zip(s.chars().skip(1))
        .take(idx)
        .filter(|&(c, n)| c == ')' && is_atom_char(n))
        .count()
}

/// The buffer index of the paren that pairs with the one at `m` (None if `m` is not a paren or
/// has no partner).
fn partner(s: &str, m: usize) -> Option<usize> {
    let c = s.chars().nth(m)?;
    let mut depth = 0i32;
    if c == '(' {
        for (i, ch) in s.chars().enumerate().skip(m) {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    } else if c == ')' {
        let n = s.chars().count();
        for (k, ch) in s.chars().rev().enumerate().skip(n - 1 - m) {
            match ch {
                ')' => depth += 1,
                '(' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(n - 1 - k);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// An error message without its `eval error: ` / `read error: ` prefix, on one line.
fn short_error(msg: &str) -> String {
    short_error_chars(msg).collect()
}

/// The characters of [`short_error`], lazily (history rows take only what fits).
fn short_error_chars(msg: &str) -> impl Iterator<Item = char> + '_ {
    let m = msg
        .strip_prefix("eval error: ")
        .or_else(|| msg.strip_prefix("read error: "))
        .unwrap_or(msg);
    m.chars().map(|c| if c.is_control() { ' ' } else { c })
}

fn hint_text(h: Hint) -> &'static str {
    h.text()
}

fn entry_output(e: &Entry, mode: ViewMode) -> String {
    match &e.output {
        Ok(v) => calc_core::views::line2(v, mode),
        Err(m) => short_error(m),
    }
}

/// The entry browsed with an empty buffer (`history_pos`), else the shown Result/Error entry.
fn source_entry<'a>(view: &View<'a>) -> Option<&'a Entry> {
    if !view.buffer.is_empty() {
        return None;
    }
    if let Some(e) = view.history_pos.and_then(|i| view.history.get(i)) {
        return Some(e);
    }
    match view.shown {
        Shown::Result(e) | Shown::Error(e) => Some(e),
        _ => None,
    }
}

fn is_extra_close(view: &View<'_>) -> bool {
    matches!(view.hint, Some(Hint::ExtraClose(_)))
}

fn line2_text(view: &View<'_>) -> String {
    if view.off {
        return String::new();
    }
    if is_extra_close(view) {
        return String::from(hint_text(Hint::ExtraClose(0)));
    }
    // The editor's cached, already view-moded text; `entry_output` is the fallback (errors, and
    // hand-built views in tests).
    if let Some(t) = view.result_text {
        return String::from(t);
    }
    if let Some(e) = source_entry(view) {
        return entry_output(e, view.view_mode);
    }
    match view.shown {
        Shown::Hint(h) => String::from(hint_text(h)),
        Shown::Result(e) | Shown::Error(e) => entry_output(e, view.view_mode),
        Shown::Nothing => String::new(),
    }
}

/// The text of line 1 (buffer or an entry's input), before display spacing.
fn line1_source<'a>(view: &View<'a>) -> &'a str {
    match source_entry(view) {
        Some(e) => e.input.as_str(),
        None => view.buffer,
    }
}

/// The full logical text of line 1 and line 2 (no scrolling, no arrows, with the display
/// formatting). `("", "")` when `off`. Line 2 is the bare value (no `=> `). Spec tests compare this.
pub fn screen_text(view: &View<'_>) -> (String, String) {
    if view.off {
        return (String::new(), String::new());
    }
    (
        display_chars(line1_source(view)).collect(),
        line2_text(view),
    )
}

// ---------------------------------------------------------------------------------------------
// Line models
// ---------------------------------------------------------------------------------------------

struct Line1<'a> {
    text: &'a str,
    /// Display cells in total.
    cells: usize,
    /// Display columns drawn inverted (match, its partner, the stray `)`).
    inverted: [Option<usize>; 3],
    /// Display column of the cursor (None = no cursor).
    cursor: Option<usize>,
}

fn line1_model<'a>(view: &View<'a>) -> Line1<'a> {
    let text = line1_source(view);
    let cells = cells_before(text, text.chars().count());
    if source_entry(view).is_some() {
        return Line1 {
            text,
            cells,
            inverted: [None; 3],
            cursor: None,
        };
    }
    let n = text.chars().count();
    let mut inverted = [None; 3];
    let col = |idx: usize| (idx < n).then(|| cells_before(text, idx));
    if let Some(m) = view.match_pos.filter(|&m| m < n) {
        inverted[0] = col(m);
        inverted[1] = partner(text, m).and_then(col);
    }
    let extra = match (view.hint, view.shown) {
        (Some(Hint::ExtraClose(p)), _) | (_, Shown::Hint(Hint::ExtraClose(p))) => Some(p),
        _ => None,
    };
    inverted[2] = extra.and_then(col);
    Line1 {
        text,
        cells,
        inverted,
        cursor: Some(cells_before(text, view.cursor.min(n))),
    }
}

/// First visible column of a line of `total` cells in `w` columns, keeping `focus` visible:
/// the focus is centred and the window clamped to the line, so the start, middle and end of a long
/// buffer scroll the way an editor does.
fn window_start(total: usize, focus: Option<usize>, w: usize) -> usize {
    if total <= w {
        return 0;
    }
    match focus {
        None => 0,
        Some(c) => c.saturating_sub(w / 2).min(total - w),
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------------------------

fn cell_origin(ox: i32, y: i32, col: usize, face: Face) -> Point {
    Point::new(ox + (col as u32 * face.w) as i32, y)
}

fn draw_cell<D>(d: &mut D, at: Point, ch: char, inverted: bool, face: Face) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    if ch == ' ' && !inverted {
        return Ok(());
    }
    let small = face.w == FACE_SMALL.w;
    if ch == '…' && !inverted {
        // Not in the font: three dots near the baseline.
        let (g, dy) = if small {
            (glyphs::SMALL_ELLIPSIS, 4)
        } else {
            (glyphs::ELLIPSIS, face.font.baseline as i32)
        };
        return g.draw(d, Point::new(at.x, at.y + dy));
    }
    if ch == '0' && small {
        let (fg, bg) = if inverted {
            (BinaryColor::Off, BinaryColor::On)
        } else {
            (BinaryColor::On, BinaryColor::Off)
        };
        if inverted {
            Rectangle::new(at, Size::new(face.w, face.h))
                .into_styled(PrimitiveStyle::with_fill(bg))
                .draw(d)?;
        }
        return glyphs::SMALL_ZERO.draw_color(d, at, fg);
    }
    let style = if inverted {
        MonoTextStyleBuilder::new()
            .font(face.font)
            .text_color(BinaryColor::Off)
            .background_color(BinaryColor::On)
            .build()
    } else {
        MonoTextStyle::new(face.font, BinaryColor::On)
    };
    let mut buf = [0u8; 4];
    Text::with_baseline(ch.encode_utf8(&mut buf), at, style, Baseline::Top).draw(d)?;
    Ok(())
}

/// Replace the text cell at `at` with the "more" arrow to the left or the right.
fn draw_arrow<D>(d: &mut D, at: Point, left: bool, face: Face) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    Rectangle::new(at, Size::new(face.w, face.h))
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
        .draw(d)?;
    if face.w == FACE_SMALL.w {
        let g = if left {
            glyphs::SMALL_MORE_LEFT
        } else {
            glyphs::SMALL_MORE_RIGHT
        };
        return g.draw(d, at);
    }
    let (g, dx) = if left {
        (glyphs::MORE_LEFT, 1)
    } else {
        (glyphs::MORE_RIGHT, 0)
    };
    g.draw(d, Point::new(at.x + dx, at.y + (face.h as i32 - 8) / 2))
}

/// Draw `cells` (already advanced to display column `start`; at most `w` are drawn) at row `y`,
/// then the arrows for hidden text.
#[allow(clippy::too_many_arguments)]
fn draw_window<D>(
    d: &mut D,
    ox: i32,
    y: i32,
    w: usize,
    cells: impl Iterator<Item = char>,
    inverted: &[Option<usize>],
    start: usize,
    total: usize,
    shift_right: usize,
    face: Face,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    for (k, ch) in cells.take(w).enumerate() {
        draw_cell(
            d,
            cell_origin(ox, y, k + shift_right, face),
            ch,
            inverted.contains(&Some(start + k)),
            face,
        )?;
    }
    if w >= 4 {
        if start > 0 {
            draw_arrow(d, cell_origin(ox, y, 0, face), true, face)?;
        }
        if start + w < total {
            draw_arrow(d, cell_origin(ox, y, w - 1, face), false, face)?;
        }
    }
    Ok(())
}

fn draw_line1<D>(
    d: &mut D,
    ox: i32,
    w: usize,
    height: u32,
    l: Layout,
    view: &View<'_>,
    face: Face,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let m = line1_model(view);
    let total = match m.cursor {
        Some(c) => m.cells.max(c + 1),
        None => m.cells,
    };
    let start = window_start(total, m.cursor, w);
    let cells = display_chars(m.text).skip(start);
    draw_window(d, ox, l.line1, w, cells, &m.inverted, start, total, 0, face)?;
    if let Some(c) = m.cursor {
        if c >= start && c < start + w {
            let x = cell_origin(ox, l.line1, c - start, face).x;
            let h = height.min(i32::MAX as u32) as i32;
            let (y, colour) = if h > l.line1 + face.h as i32 {
                // The spare row under the cell (y 21 on 128x32, y 53 on 128x64): line 2 starts
                // 1 px lower in both layouts, so nothing else draws there.
                (l.line1 + face.h as i32, BinaryColor::On)
            } else {
                // No spare row on this display: bottom pixel row of the cell, opposite colour.
                let inv = m.inverted.contains(&Some(c));
                (
                    l.line1 + face.h as i32 - 1,
                    if inv {
                        BinaryColor::Off
                    } else {
                        BinaryColor::On
                    },
                )
            };
            Rectangle::new(Point::new(x, y), Size::new(face.w - 1, 1))
                .into_styled(PrimitiveStyle::with_fill(colour))
                .draw(d)?;
        }
    }
    Ok(())
}

fn draw_line2<D>(
    d: &mut D,
    ox: i32,
    w: usize,
    l: Layout,
    view: &View<'_>,
    face: Face,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let text = line2_text(view);
    let len = text.chars().count();
    if len <= w {
        return draw_window(d, ox, l.line2, w, text.chars(), &[], 0, len, w - len, face);
    }
    let start = view.result_scroll.min(len - w);
    draw_window(
        d,
        ox,
        l.line2,
        w,
        text.chars().skip(start),
        &[],
        start,
        len,
        0,
        face,
    )
}

fn depth_text(depth: i32) -> String {
    let (ch, n) = if depth >= 0 {
        ('(', depth.unsigned_abs())
    } else {
        (')', depth.unsigned_abs())
    };
    if n == 0 {
        String::new()
    } else if n <= 3 {
        (0..n).map(|_| ch).collect()
    } else {
        format!("{ch}{n}")
    }
}

fn draw_status<D>(
    d: &mut D,
    ox: i32,
    width: i32,
    view: &View<'_>,
    status: &DeviceStatus,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    // Cue (§14.6): the strip (rows 0-8) is a lit band with the glyphs knocked out of it.
    let fg = if view.cue {
        Rectangle::new(Point::new(ox, 0), Size::new(width.max(0) as u32, 9))
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(d)?;
        BinaryColor::Off
    } else {
        BinaryColor::On
    };
    let style = MonoTextStyle::new(&FONT_5X7, fg);
    let mut x = ox;
    let text = |d: &mut D, s: &str, x: &mut i32| -> Result<(), D::Error> {
        for ch in s.chars() {
            let mut buf = [0u8; 4];
            Text::with_baseline(
                ch.encode_utf8(&mut buf),
                Point::new(*x, Y_STATUS),
                style,
                Baseline::Top,
            )
            .draw(d)?;
            *x += 6;
        }
        *x += 4;
        Ok(())
    };
    let depth = depth_text(view.depth);
    if !depth.is_empty() {
        text(d, &depth, &mut x)?;
    }
    if view.shift {
        text(d, "S", &mut x)?;
    }
    if view.memory_nonzero == Some(true) {
        text(d, "M", &mut x)?;
    }
    if view.approx {
        glyphs::APPROX.draw_color(d, Point::new(x, Y_STATUS), fg)?;
    }
    // Right side: fixed slots, battery in the rightmost, charging just left of it.
    let right = ox + width;
    if status.battery_low {
        glyphs::BATTERY_LOW.draw_color(d, Point::new(right - 11, Y_STATUS), fg)?;
    }
    if status.charging {
        glyphs::CHARGING.draw_color(d, Point::new(right - 18, Y_STATUS), fg)?;
    }
    Ok(())
}

/// Draw the whole screen for `view`: clears to Off, then the status strip, line 1 and line 2 (see
/// the module docs for the layout). `off` leaves it blank. Deterministic: same View and status ->
/// same pixels. Never panics: anything outside the display is clipped, and a display narrower than
/// one column draws nothing. No capabilities are known here, so a tall display gets double height
/// ([`calc_layout`]); use [`render_caps`] to pass the panel's pitch.
pub fn render<D>(view: &View<'_>, status: &DeviceStatus, display: &mut D) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    render_caps(view, status, DisplayCaps::default(), display)
}

/// [`render`] for a display with known capabilities, at the default text size: on a tall display,
/// `caps` picks the calculator's layout through [`calc_layout`] (CADR-0048).
pub fn render_caps<D>(
    view: &View<'_>,
    status: &DeviceStatus,
    caps: DisplayCaps,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    render_sized(view, status, caps, TextSize::Default, display)
}

/// How the Calculator's lines are drawn: the display's layout ([`calc_layout`]) and the text size.
enum Body {
    Short,
    History,
    Double,
    OneAndHalf,
    /// Small text, and the answer in this face.
    Stacked(Face),
}

fn calc_body(height: u32, caps: DisplayCaps, size: TextSize) -> Body {
    match (calc_layout(height, caps), size) {
        (CalcLayout::Short, _) => Body::Short,
        (CalcLayout::HistoryAbove, TextSize::Default) => Body::History,
        (CalcLayout::DoubleHeight, TextSize::Default) => Body::OneAndHalf,
        (_, TextSize::Large) => Body::Double,
        (_, TextSize::Small) => Body::Stacked(FACE_SMALL),
        (_, TextSize::Mixed) => Body::Stacked(FACE_13),
    }
}

fn render_sized<D>(
    view: &View<'_>,
    status: &DeviceStatus,
    caps: DisplayCaps,
    size: TextSize,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    display.clear(BinaryColor::Off)?;
    if view.off {
        return Ok(());
    }
    let bounds = display.bounding_box();
    let ox = bounds.top_left.x;
    let oy = bounds.top_left.y;
    let width = bounds.size.width;
    let w = (width / CHAR_W) as usize;
    let mut clipped = display.clipped(&bounds);
    let mut d = clipped.translated(Point::new(0, oy));
    draw_status(&mut d, ox, width as i32, view, status)?;
    if w == 0 {
        return Ok(());
    }
    let height = bounds.size.height;
    let l = Layout::for_height(height);
    match calc_body(height, caps, size) {
        Body::Short => {
            draw_line1(&mut d, ox, w, height, l, view, FACE)?;
            draw_line2(&mut d, ox, w, l, view, FACE)
        }
        Body::History => {
            draw_history(&mut d, ox, w, l, view)?;
            draw_line1(&mut d, ox, w, height, l, view, FACE)?;
            draw_line2(&mut d, ox, w, l, view, FACE)
        }
        Body::Double => draw_double(&mut d, ox, width, w, height, view),
        Body::OneAndHalf => draw_one_and_half(&mut d, ox, w, height, view),
        Body::Stacked(answer) => draw_stacked(&mut d, ox, width, height, view, answer),
    }
}

/// The 6x13 lines on a display `height` rows tall: the answer at the bottom, two rows for the
/// cursor underline above it, then the input.
fn one_and_half_layout(height: u32) -> Layout {
    let h = height.min(i32::MAX as u32) as i32;
    let ch = FACE_13.h as i32;
    Layout {
        line1: h - 2 * ch - 2,
        line2: h - ch,
        focus: 0,
        wheel_reach: 0,
    }
}

/// Rows of `pitch` that fit between the status strip and `bottom`, at most [`MAX_HISTORY_ROWS`].
fn rows_above(bottom: i32, pitch: i32) -> usize {
    ((bottom - STATUS_STRIP_H) / pitch).clamp(0, MAX_HISTORY_ROWS as i32) as usize
}

/// The most text rows above the answer, so a very tall target stays cheap.
const MAX_HISTORY_ROWS: usize = 16;

/// [`TextSize::Default`]: earlier entries, the input and the answer in 6x13.
fn draw_one_and_half<D>(
    d: &mut D,
    ox: i32,
    w: usize,
    height: u32,
    view: &View<'_>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let l = one_and_half_layout(height);
    let pitch = FACE_13.h as i32;
    let n = rows_above(l.line1, pitch);
    draw_entries(d, ox, w, l.line1, pitch, view, n, FACE_13)?;
    draw_line1(d, ox, w, height, l, view, FACE_13)?;
    draw_line2(d, ox, w, l, view, FACE_13)
}

/// Row pitch of the small face: 6 px and the cursor underline row.
const SMALL_PITCH: i32 = 7;

/// The small rows above an answer at `line2`: (rows that fit, rows the input needs, rows of it shown).
fn stacked_rows(m: &Line1<'_>, w: usize, line2: i32) -> (usize, usize, usize) {
    let rows = rows_above(line2, SMALL_PITCH);
    let total = match m.cursor {
        Some(c) => m.cells.max(c + 1),
        None => m.cells,
    };
    let need = total.div_ceil(w.max(1)).max(1);
    (rows, need, need.min(rows))
}

/// Top of the hold-charge parens in the small layouts: centred on the input's rows, above the answer.
fn stacked_hold_y(m: &Line1<'_>, width: u32, height: u32, answer: Face) -> i32 {
    let line2 = height.min(i32::MAX as u32) as i32 - answer.h as i32;
    let (_, _, shown) = stacked_rows(m, (width / FACE_SMALL.w) as usize, line2);
    let block = SMALL_PITCH * shown as i32;
    let top = line2 - block + (block - CHAR_H as i32) / 2;
    top.min(line2 - CHAR_H as i32)
}

/// [`TextSize::Small`] and [`TextSize::Mixed`]: the answer at the bottom in `answer`; above it the
/// whole input, wrapped, in the small face (a window of rows around the cursor when it is too
/// long, with arrows), and earlier entries in the rows that are left.
fn draw_stacked<D>(
    d: &mut D,
    ox: i32,
    width: u32,
    height: u32,
    view: &View<'_>,
    answer: Face,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let f = FACE_SMALL;
    let w = (width / f.w) as usize;
    let l = Layout {
        line1: 0,
        line2: height.min(i32::MAX as u32) as i32 - answer.h as i32,
        focus: 0,
        wheel_reach: 0,
    };
    let m = line1_model(view);
    let (rows, need, shown) = stacked_rows(&m, w, l.line2);
    let first = window_start(need, m.cursor.map(|c| c / w), rows.max(1)).min(need - shown);
    let top = l.line2 - SMALL_PITCH * shown as i32;
    draw_entries(d, ox, w, top, SMALL_PITCH, view, rows - shown, f)?;
    let mut cells = display_chars(m.text).skip(first * w);
    for r in 0..shown {
        let y = top + r as i32 * SMALL_PITCH;
        let start = (first + r) * w;
        for (k, ch) in cells.by_ref().take(w).enumerate() {
            let inv = m.inverted.contains(&Some(start + k));
            draw_cell(d, cell_origin(ox, y, k, f), ch, inv, f)?;
        }
        if r == 0 && first > 0 {
            draw_arrow(d, cell_origin(ox, y, 0, f), true, f)?;
        }
        if r + 1 == shown && first + shown < need {
            draw_arrow(d, cell_origin(ox, y, w - 1, f), false, f)?;
        }
        if let Some(c) = m.cursor.filter(|c| c / w == first + r) {
            let at = cell_origin(ox, y + f.h as i32, c % w, f);
            Rectangle::new(at, Size::new(f.w - 1, 1))
                .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
                .draw(d)?;
        }
    }
    draw_line2(d, ox, (width / answer.w) as usize, l, view, answer)
}

/// Rows of the double-height block: line 1's 10 rows and its underline row, then line 2's 10
/// rows, each drawn twice. 42 rows, so on 128×64 the block is rows 22-63: line 1 at 22-41, the
/// underline at 42-43, line 2 at 44-63.
const DOUBLE_BLOCK_SRC_ROWS: u32 = 2 * CHAR_H + 1;

/// Top of the double-height block on a display `height` rows tall.
fn double_top(height: u32) -> i32 {
    height.min(i32::MAX as u32) as i32 - 2 * DOUBLE_BLOCK_SRC_ROWS as i32
}

/// [`CalcLayout::DoubleHeight`]: draw line 1 and line 2 at normal size into a frame of
/// `DOUBLE_BLOCK_SRC_ROWS`, by the same code as every other layout (cursor, inverted parens,
/// arrows, scrolling), then blit it with every row twice at the bottom of the display.
fn draw_double<D>(
    d: &mut D,
    ox: i32,
    width: u32,
    w: usize,
    height: u32,
    view: &View<'_>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let src = Layout {
        line1: 0,
        line2: CHAR_H as i32 + 1,
        focus: 0,
        wheel_reach: 0,
    };
    let mut buf = Buf::of_size(Size::new(width, DOUBLE_BLOCK_SRC_ROWS));
    // `buf` never fails; the src height (21) leaves line 1's underline row free (y 10).
    let _ = draw_line1(&mut buf, 0, w, DOUBLE_BLOCK_SRC_ROWS, src, view, FACE);
    let _ = draw_line2(&mut buf, 0, w, src, view, FACE);
    blit(
        d,
        Point::new(ox, double_top(height)),
        Size::new(width, 2 * DOUBLE_BLOCK_SRC_ROWS),
        |x, y| buf.get(x, y / 2),
    )
}

/// The earlier entries for [`CalcLayout::HistoryAbove`], oldest first: up to `rows`
/// entries before the one that line 1 and line 2 show, so the current entry is never also a
/// history row. That entry is the browsed one (`history_pos`, empty buffer), else the shown
/// Result or Error when it is in the history — also with a kept buffer (an error keeps the
/// entry; SHIFT+MR shows `(mc)` over it). Otherwise (typing: `Shown::Nothing`) the newest
/// entries are above.
fn history_above<'a>(view: &View<'a>, rows: usize) -> &'a [Entry] {
    let h = view.history;
    let shown = match view.shown {
        Shown::Result(e) | Shown::Error(e) => h.iter().rposition(|x| core::ptr::eq(x, e)),
        _ => None,
    };
    let browsed = view
        .history_pos
        .filter(|&i| view.buffer.is_empty() && i < h.len());
    let cur = browsed.or(shown).unwrap_or(h.len());
    &h[cur.saturating_sub(rows)..cur]
}

/// Outputs longer than this (bytes of printed text) are not view-moded in a history row: the
/// exact printed text is cut instead, so a frame never formats a long bignum again (the editor
/// view-modes line 2 once, under the memory guard, CONTRACTS §18.4; history rows run every frame).
const HISTORY_VIEW_MAX: usize = 64;

/// At most `n` characters of an entry's output as a history row shows it.
fn history_output(e: &Entry, mode: ViewMode, n: usize) -> Vec<char> {
    match &e.output {
        Ok(v) if v.len() <= HISTORY_VIEW_MAX => {
            calc_core::views::line2(v, mode).chars().take(n).collect()
        }
        Ok(v) => v.chars().take(n).collect(),
        Err(m) => short_error_chars(m).take(n).collect(),
    }
}

/// One history row of `cols` columns: the input (with display spacing) on the left, the output
/// right-aligned. The output keeps priority: it is cut (with `…`) only to leave 4 columns for
/// the input; the input is cut with `…` to the room that is left, with at least one blank between.
fn history_row(e: &Entry, mode: ViewMode, cols: usize) -> Vec<char> {
    let mut row = vec![' '; cols];
    if cols == 0 {
        return row;
    }
    let out_max = cols.saturating_sub(4).max(1);
    // One more than fits, to know whether to cut; never the whole output (a bignum can be
    // thousands of characters).
    let mut out = history_output(e, mode, out_max + 1);
    if out.len() > out_max {
        out.truncate(out_max - 1);
        out.push('…');
    }
    let room = cols.saturating_sub(out.len() + 1);
    let mut inp: Vec<char> = display_chars(&e.input).take(room + 1).collect();
    if inp.len() > room {
        inp.truncate(room.saturating_sub(1));
        if room > 0 {
            inp.push('…');
        }
    }
    row[..inp.len()].copy_from_slice(&inp);
    let start = cols - out.len();
    row[start..].copy_from_slice(&out);
    row
}

/// [`CalcLayout::HistoryAbove`]: the earlier entries in the `HISTORY_ROWS` text rows above line 1
/// (y 10, 21, 32 on 128×64; 1 px apart like line 1 and line 2), newest in the lowest row.
fn draw_history<D>(d: &mut D, ox: i32, w: usize, l: Layout, view: &View<'_>) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let pitch = CHAR_H as i32 + 1;
    draw_entries(d, ox, w, l.line1, pitch, view, HISTORY_ROWS, FACE)
}

/// Up to `rows` earlier entries in rows of `pitch`, the newest just above `bottom`.
#[allow(clippy::too_many_arguments)]
fn draw_entries<D>(
    d: &mut D,
    ox: i32,
    w: usize,
    bottom: i32,
    pitch: i32,
    view: &View<'_>,
    rows: usize,
    face: Face,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    for (k, e) in history_above(view, rows).iter().rev().enumerate() {
        let y = bottom - (k as i32 + 1) * pitch;
        for (col, ch) in history_row(e, view.view_mode, w).into_iter().enumerate() {
            if ch != ' ' {
                draw_cell(d, cell_origin(ox, y, col, face), ch, false, face)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Shell: wheel list, About, Preferences, transitions (CONTRACTS §15.4)
// ---------------------------------------------------------------------------------------------
//
// Wheel list layout on 128x32: a row is `ROW_PX` = 16 px apart. The focused row's text top is at
// y = 11 (FONT_6X10 centred, rows 11-20); the rows above / below sit at y = -5 / 27, so the screen
// edge cuts them in half. `>` is at x = 0, names start at x = `X_NAME` = 8 plus the row's arc inset
// (calc_core::motion::arc_inset from the row's dy, radius for NEIGHBOUR_INSET_PX at one row).
// A bumper is a line `MAX_APP_NAME_COLS * 6` = 84 px long in the empty slot above the first / below
// the last row: 1 px (or 2 px wavy) at y = 2 / 29 at rest, in the half of the slot that stays on
// screen.

/// The longest allowed app name, in columns (the bumper is this many columns of 6 px long).
pub const MAX_APP_NAME_COLS: usize = 14;
/// Length of a bumper line in pixels.
pub const BUMPER_LEN_PX: i32 = MAX_APP_NAME_COLS as i32 * CHAR_W as i32;
/// Vertical distance between wheel list rows, pixels.
const ROW_PX: i32 = calc_core::motion::ROW_PITCH_PX as i32;
/// Top of the focused row's text (rows 11-20).
const Y_FOCUS: i32 = 11;
/// Left edge of names (after the `>` cell).
const X_NAME: i32 = 8;
/// Needle drop reach, pixels: the rest gap between `>` and the name, minus 1 px. The shell passes
/// this (as `Fx`) to `NeedleDrop::start`.
pub const NEEDLE_REACH_PX: i16 = 2;
/// Columns available to a Preferences setting label.
const LABEL_COLS: usize = 16;

/// Fx (1/16 px) to whole pixels, rounded to nearest.
fn px(v: i32) -> i32 {
    (v + 8).div_euclid(16)
}

fn draw_text<D>(d: &mut D, x: i32, y: i32, s: &str, cols: usize) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    for (k, ch) in s.chars().take(cols).enumerate() {
        if ch == ' ' {
            continue;
        }
        let mut buf = [0u8; 4];
        Text::with_baseline(
            ch.encode_utf8(&mut buf),
            Point::new(x + k as i32 * CHAR_W as i32, y),
            style,
            Baseline::Top,
        )
        .draw(d)?;
    }
    Ok(())
}

/// Draw a line of `len` columns with its top-left at (`x`, `y`) in the pattern of a line style.
pub fn draw_line_pattern<D>(
    d: &mut D,
    x: i32,
    y: i32,
    len: i32,
    p: LinePattern,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    d.draw_iter(line_pixels(len, p).map(|(c, r)| Pixel(Point::new(x + c, y + r), BinaryColor::On)))
}

/// The lit pixels (column, row) of a line of `len` columns in a pattern.
fn line_pixels(len: i32, p: LinePattern) -> impl Iterator<Item = (i32, i32)> {
    let period = (p.on as i32 + p.off as i32).max(1);
    (0..len.max(0)).flat_map(move |c| {
        let lit = c % period < p.on as i32;
        let rows = if p.alternate { 1 } else { p.height as i32 };
        (0..rows).filter_map(move |r| {
            let row = if p.alternate { c & 1 } else { r };
            lit.then_some((c, row))
        })
    })
}

/// Which hand a wheel list is drawn for, and the display's width. `Right` is the layout of the
/// module notes; `Left` is its mirror (CADR-0106 decision 11): the needle `<` at the right edge, rows
/// and bumpers aligned right, the arc's circle on the left. Words keep their reading order.
#[derive(Clone, Copy)]
struct Hand {
    side: Side,
    width: i32,
}

impl Hand {
    /// Left edge of something `w` px wide whose left edge is `x` in the right-hand layout.
    fn x(self, x: i32, w: i32) -> i32 {
        match self.side {
            Side::Right => x,
            Side::Left => self.width - x - w,
        }
    }

    /// `x0..x1` of the right-hand layout.
    fn extent(self, (x0, x1): (i32, i32)) -> (i32, i32) {
        match self.side {
            Side::Right => (x0, x1),
            Side::Left => (self.width - x1, self.width - x0),
        }
    }

    /// One row's text, at most `cols` columns.
    fn text<D>(self, d: &mut D, x: i32, y: i32, s: &str, cols: usize) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = BinaryColor>,
    {
        let w = s.chars().count().min(cols) as i32 * CHAR_W as i32;
        draw_text(d, self.x(x, w), y, s, cols)
    }

    /// The needle, `dx` px into its dart.
    fn needle<D>(self, d: &mut D, dx: i32, y: i32) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = BinaryColor>,
    {
        let s = match self.side {
            Side::Right => ">",
            Side::Left => "<",
        };
        draw_text(d, self.x(dx, CHAR_W as i32), y, s, 1)
    }

    /// A line of `len` px in a pattern, mirrored pixel for pixel.
    fn line<D>(self, d: &mut D, x: i32, y: i32, len: i32, p: LinePattern) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = BinaryColor>,
    {
        match self.side {
            Side::Right => draw_line_pattern(d, x, y, len, p),
            Side::Left => {
                let right = self.width - 1 - x;
                d.draw_iter(
                    line_pixels(len, p)
                        .map(|(c, r)| Pixel(Point::new(right - c, y + r), BinaryColor::On)),
                )
            }
        }
    }
}

/// Row pitch of a tall display's wheel list, pixels: a 10 px text row and a 1 px gap.
const TALL_LIST_PITCH: i32 = 11;
/// Rows 0-8 are the status strip.
const STATUS_STRIP_H: i32 = 9;

/// A tall display's list window: (top of its first row, rows shown). The row count comes from
/// the height (the maintainer, 2026-11-22: apps should not be written for one screen size): as many
/// rows as fit under the status strip, made odd so the focus can sit in the middle. On 128×64
/// that is five, "two above two below". `None` on a short display, which keeps the centred wheel
/// of the module table.
fn tall_list_window(l: Layout) -> Option<(i32, i32)> {
    if l.line2 == Y_LINE2 {
        return None;
    }
    let h = l.line2 + CHAR_H as i32;
    let fit = ((h - STATUS_STRIP_H) / TALL_LIST_PITCH).clamp(1, 2 * MAX_WHEEL_REACH + 1);
    let rows = if fit % 2 == 0 { fit - 1 } else { fit };
    let band = rows * TALL_LIST_PITCH;
    Some((
        STATUS_STRIP_H + ((h - STATUS_STRIP_H - band) / 2).max(0),
        rows,
    ))
}

/// The tall wheel list (`rows` rows under the status strip). The window keeps the
/// focus in its middle row, with two rows above and two below, except near the start and the
/// end of the list: there the window stops at the first or the last item and the needle moves
/// to the focused row instead. While the window scrolls, the rows slide (`list_dy`); while it
/// is held, the needle slides from the row it left. Returns the needle row's text top.
#[allow(clippy::too_many_arguments)]
fn draw_tall_wheel<D>(
    d: &mut D,
    hand: Hand,
    (top, rows): (i32, i32),
    n: usize,
    focus: usize,
    m: &ListMotion,
    bumper_style: LineStyle,
    needle: bool,
    row: &mut impl FnMut(&mut D, usize, i32, i32) -> Result<(), D::Error>,
) -> Result<i32, D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let radius = calc_core::motion::ARC_RADIUS;
    let sink = px(m.press_sink as i32);
    let pitch = TALL_LIST_PITCH;
    let (n, focus) = (n as i32, focus as i32);
    // Rows that slide past the window are cut at the band's edge, not the list's.
    let (band_top, band_bottom) = (top, top + rows * pitch);
    // A list that fits with both bumpers sits in the middle of the band (a tall screen with a
    // short list: three apps on 200×120), so it does not hang from the status strip.
    let (top, rows) = if n + 2 < rows {
        (top + (rows - n - 2) / 2 * pitch, n + 2)
    } else {
        (top, rows)
    };
    let half = rows / 2;
    // The window runs over the list with its two bumpers as end rows (-1 and n), so the end of
    // the list shows its bumper as on 128×32. It keeps the focus in the middle row and holds
    // once a bumper row is in view.
    let start_for = |f: i32| (f - half).clamp(-1, (n + 1 - rows).max(-1));
    let start = start_for(focus);
    // Where the focus came from: `list_dy` > 0 after a move down (`FocusGlide::start`), < 0 after
    // a move up. A value with no such neighbour is the bumper spring at an end of the list.
    let prev = match m.list_dy.signum() {
        1 => focus - 1,
        -1 => focus + 1,
        _ => focus,
    };
    let spring = !(0..n).contains(&prev);
    // The rows move when the window moved (or with the bumper spring: list and bumper move as
    // one body, CONTRACTS §15.9 rule 13); else the window held and the needle moves instead.
    let rows_move = spring || start_for(prev) != start;
    // `list_dy` is in 1/16 px of the motion's own row pitch; scale it to this pitch.
    let ldy = (m.list_dy as i32 * pitch).div_euclid(ROW_PX);
    let (rows_dy, needle_dy) = if rows_move { (ldy, 0) } else { (0, -ldy) };
    let slot = focus - start;
    let needle_y = top + slot * pitch + px(needle_dy);
    for s in -1..=rows {
        let idx = start + s;
        let y = top + s * pitch + px(rows_dy);
        // Skip rows wholly outside the band; the caller clips to the band, which cuts a row
        // that slides in or out at its edge.
        if y + CHAR_H as i32 <= band_top || y >= band_bottom {
            continue;
        }
        // The arc inset is measured from the focus slot, so held rows do not move sideways.
        let slot_y = top + slot * pitch;
        let dy16 = ((y - slot_y) * 16 * ROW_PX / pitch).clamp(Fx::MIN as i32, Fx::MAX as i32) as Fx;
        let x = X_NAME + px(arc_inset(dy16, radius) as i32);
        if (0..n).contains(&idx) {
            row(d, idx as usize, x, y + if idx == focus { sink } else { 0 })?;
        } else if idx == -1 || idx == n {
            let p = bumper_style.pattern();
            let ly = y + if idx == -1 { 7 } else { 2 };
            hand.line(d, x, ly, BUMPER_LEN_PX, p)?;
        }
    }
    if needle {
        hand.needle(d, px(m.needle_x as i32), needle_y + sink)?;
    }
    Ok(needle_y)
}

/// The rows of one wheel list: what to draw for item `idx` whose text-top is `y`, left edge `x` in
/// the right-hand layout (`Hand` mirrors it).
/// Returns the text top of the focused row (where the needle and the hold charge go).
// `l` (the focus row and the reach, CADR-0046) made this eight arguments; a struct for the
// other seven, used by three call sites, would hide which value each caller passes.
#[allow(clippy::too_many_arguments)]
fn draw_wheel<D>(
    d: &mut D,
    hand: Hand,
    l: Layout,
    n: usize,
    focus: usize,
    m: &ListMotion,
    bumper_style: LineStyle,
    needle: bool,
    mut row: impl FnMut(&mut D, usize, i32, i32) -> Result<(), D::Error>,
) -> Result<i32, D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    if let Some(win) = tall_list_window(l) {
        return draw_tall_wheel(d, hand, win, n, focus, m, bumper_style, needle, &mut row);
    }
    let radius = calc_core::motion::ARC_RADIUS;
    let sink = px(m.press_sink as i32);
    let y_focus = l.focus;
    for k in -l.wheel_reach..=l.wheel_reach {
        let idx = focus as i32 + k;
        // The bumper and the list move as one body: the bumper rides `list_dy` like a row.
        let dy = k * ROW_PX * 16 + m.list_dy as i32;
        let end = if idx == -1 {
            Some(End::Top)
        } else if idx == n as i32 {
            Some(End::Bottom)
        } else {
            None
        };
        let y = y_focus + px(dy);
        let dy16 = dy.clamp(Fx::MIN as i32, Fx::MAX as i32) as Fx;
        let x = X_NAME + px(arc_inset(dy16, radius) as i32);
        if (0..n as i32).contains(&idx) {
            row(d, idx as usize, x, y + if k == 0 { sink } else { 0 })?;
        } else if let Some(e) = end {
            let p = bumper_style.pattern();
            let ly = y + if e == End::Top { 7 } else { 2 };
            hand.line(d, x, ly, BUMPER_LEN_PX, p)?;
        }
    }
    // The needle: `>` at the left edge, darting right by `needle_x`. It gives way to the hold
    // charge's left paren (`needle == false`).
    if needle {
        hand.needle(d, px(m.needle_x as i32), y_focus + sink)?;
    }
    Ok(y_focus)
}

/// Hold-charge parens: `(` and `)` slide in from the screen edges over `HOLD_CHARGE_FRAMES` and
/// close just outside the content extent `x0..x1` (pixels, clamped to the screen), on the text row
/// whose top is `y`. They are drawn OR-style: nothing under them is erased.
fn draw_hold_charge<D>(
    d: &mut D,
    width: i32,
    y: i32,
    frame: u8,
    (x0, x1): (i32, i32),
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let cw = CHAR_W as i32;
    // Paren ink sits in cell columns 1-3 or so: pull the cell in so the ink hugs the content.
    let left_end = (x0 - 4).clamp(0, (width - cw).max(0));
    let right_end = x1.clamp(0, (width - cw).max(0));
    let n = HOLD_CHARGE_FRAMES as i32;
    let f = (frame as i32 + 1).min(n);
    let lx = -cw + (left_end + cw) * f / n;
    let rx = width + (right_end - width) * f / n;
    draw_text(d, lx, y, "(", 1)?;
    draw_text(d, rx, y, ")", 1)
}

/// Extent of `cols` columns of text starting at pixel `x`.
fn text_extent(x: i32, cols: usize) -> (i32, i32) {
    (x, x + cols as i32 * CHAR_W as i32)
}

fn draw_menu<D>(d: &mut D, hand: Hand, l: Layout, v: &MenuView<'_>) -> Result<i32, D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    draw_wheel(
        d,
        hand,
        l,
        v.items.len(),
        v.focus,
        &v.motion,
        v.line_style,
        v.hold_charge.is_none(),
        |d, i, x, y| hand.text(d, x, y, v.items[i], MAX_APP_NAME_COLS),
    )
}

fn draw_about<D>(
    d: &mut D,
    width: i32,
    right: i32,
    l: Layout,
    v: &AboutView,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let style = MonoTextStyle::new(&FONT_5X7, BinaryColor::On);
    Text::with_baseline(v.title, Point::new(0, Y_STATUS), style, Baseline::Top).draw(d)?;
    if v.pages > 1 {
        let s = format!("{}/{}", v.page as u32 + 1, v.pages);
        let x = right - 6 * s.chars().count() as i32;
        Text::with_baseline(&s, Point::new(x, Y_STATUS), style, Baseline::Top).draw(d)?;
    }
    let cols = (width as u32 / CHAR_W) as usize;
    draw_text(d, 0, l.line1, &v.lines[0], cols)?;
    draw_text(d, 0, l.line2, &v.lines[1], cols)
}

fn draw_prefs<D>(
    d: &mut D,
    hand: Hand,
    l: Layout,
    v: &PrefsView,
    needle: bool,
) -> Result<i32, D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    match v.level {
        PrefsLevel::Settings => draw_wheel(
            d,
            hand,
            l,
            v.labels.len(),
            v.focus,
            &v.motion,
            v.saved_style,
            needle,
            |d, i, x, y| hand.text(d, x, y, v.labels[i], LABEL_COLS),
        ),
        PrefsLevel::Options => draw_wheel(
            d,
            hand,
            l,
            if v.option_labels.is_empty() {
                v.count.min(LineStyle::ALL.len())
            } else {
                v.option_labels.len()
            },
            v.focus,
            &v.motion,
            v.focused_style,
            needle,
            |d, i, x, y| {
                if let Some(s) = v.option_labels.get(i) {
                    return hand.text(d, x, y, s, LABEL_COLS);
                }
                // Each row IS the line: centred on the row's text (rows y+3 .. y+6).
                let p = LineStyle::ALL[i].pattern();
                hand.line(d, x, y + 5 - (p.height as i32 - 1), BUMPER_LEN_PX, p)
            },
        ),
    }
}

/// An in-memory frame, used to blend transitions and to shift the calculator by the press sink.
struct Buf {
    w: u32,
    h: u32,
    /// 1 bit per pixel, row-major.
    bits: Vec<u8>,
}

impl OriginDimensions for Buf {
    fn size(&self) -> Size {
        Size::new(self.w, self.h)
    }
}

impl DrawTarget for Buf {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 && (p.x as u32) < self.w && (p.y as u32) < self.h {
                let i = (p.y as u32 * self.w + p.x as u32) as usize;
                if c == BinaryColor::On {
                    self.bits[i / 8] |= 1 << (i % 8);
                } else {
                    self.bits[i / 8] &= !(1 << (i % 8));
                }
            }
        }
        Ok(())
    }
}

impl Buf {
    fn of_size(s: Size) -> Buf {
        Buf {
            w: s.width,
            h: s.height,
            bits: vec![0; (s.width as usize * s.height as usize).div_ceil(8)],
        }
    }
    fn get(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h {
            return false;
        }
        let i = (y as u32 * self.w + x as u32) as usize;
        self.bits[i / 8] >> (i % 8) & 1 == 1
    }
    fn set(&mut self, x: i32, y: i32, on: bool) {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h {
            return;
        }
        let i = (y as u32 * self.w + x as u32) as usize;
        if on {
            self.bits[i / 8] |= 1 << (i % 8);
        } else {
            self.bits[i / 8] &= !(1 << (i % 8));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Draw-list apps (CADR-0066 Decision 4)
// ---------------------------------------------------------------------------------------------

/// The 3×4 `:tiny` face: each row is 3 bits, the high bit on the left. Digits and the few
/// capitals a score line needs; any other character is a blank cell.
fn tiny_glyph(c: char) -> [u8; 4] {
    match c {
        '0' => [0b111, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b111],
        '2' => [0b110, 0b001, 0b010, 0b111],
        '3' => [0b111, 0b011, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001],
        '5' => [0b111, 0b110, 0b001, 0b110],
        '6' => [0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010],
        '8' => [0b111, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001],
        'H' => [0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b111],
        '-' => [0b000, 0b111, 0b000, 0b000],
        _ => [0; 4],
    }
}

/// What a draw list draws into: the 1-bit `Buf` or the 16-colour `Frame16` (WS-PL-27).
trait Canvas {
    fn size(&self) -> (i32, i32);
    /// Every pixel paper.
    fn clear(&mut self);
    /// One pixel in `ink`; outside the canvas, nothing.
    fn put_ink(&mut self, x: i32, y: i32, ink: calc_core::view::Ink);
    /// The pixels `x0..x1` of row `y` in `ink`; the caller keeps them inside the canvas.
    fn row_ink(&mut self, x0: i32, x1: i32, y: i32, ink: calc_core::view::Ink) {
        for x in x0..x1 {
            self.put_ink(x, y, ink);
        }
    }
}

impl Canvas for Buf {
    fn size(&self) -> (i32, i32) {
        (self.w as i32, self.h as i32)
    }
    fn clear(&mut self) {
        for b in self.bits.iter_mut() {
            *b = 0;
        }
    }
    fn put_ink(&mut self, x: i32, y: i32, ink: calc_core::view::Ink) {
        use calc_core::view::Ink;
        match ink {
            Ink::Black => self.set(x, y, true),
            Ink::White => self.set(x, y, false),
            // A colour falls to its bit (palette16.json `bit`).
            Ink::Color(i) => self.set(x, y, calc_core::palette16::lit(i)),
            Ink::Xor => {
                let v = self.get(x, y);
                self.set(x, y, !v)
            }
        }
    }
    /// Whole bytes at a time: a 200 x 120 fill is 3,000 steps, not 24,000.
    fn row_ink(&mut self, x0: i32, x1: i32, y: i32, ink: calc_core::view::Ink) {
        use calc_core::view::Ink;
        if x0 >= x1 {
            return;
        }
        let row = y as usize * self.w as usize;
        let (from, to) = (row + x0 as usize, row + x1 as usize);
        for (i, b) in self.bits.iter_mut().enumerate().take(to.div_ceil(8)).skip(from / 8) {
            let mut mask = 0xFF;
            if i == from / 8 {
                mask &= 0xFF << (from % 8);
            }
            if i == to / 8 {
                mask &= !(0xFF << (to % 8));
            }
            match ink {
                Ink::Black => *b |= mask,
                Ink::White => *b &= !mask,
                Ink::Color(c) if calc_core::palette16::lit(c) => *b |= mask,
                Ink::Color(_) => *b &= !mask,
                Ink::Xor => *b ^= mask,
            }
        }
    }
}

/// A 16-colour frame (WS-PL-27): one palette index (0..=15, `calc_core::palette16`) per pixel,
/// row by row from the top left. A host with `:display/depth 4` shows it; the factory stations'
/// TFT takes it as RGB565.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame16 {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Frame16 {
    /// A frame of paper.
    pub fn new(w: u32, h: u32) -> Frame16 {
        Frame16 { w, h, px: vec![calc_core::palette16::PAPER; w as usize * h as usize] }
    }
    /// The index at (x, y), or `None` outside.
    pub fn get(&self, x: i32, y: i32) -> Option<u8> {
        if x < 0 || y < 0 || x as u32 >= self.w || y as u32 >= self.h {
            return None;
        }
        Some(self.px[(y as u32 * self.w + x as u32) as usize])
    }
    /// Each pixel as RGB565, row by row (what an SPI panel takes, high byte first on the wire).
    pub fn to_rgb565(&self) -> Vec<u16> {
        self.px.iter().map(|&i| calc_core::palette16::rgb565(i)).collect()
    }
    /// Each pixel as three bytes R, G, B, row by row (for PNGs and the browser).
    pub fn to_rgb888(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.px.len() * 3);
        for &i in &self.px {
            let c = calc_core::palette16::PALETTE16[(i & 15) as usize].rgb;
            out.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8]);
        }
        out
    }
}

impl Canvas for Frame16 {
    fn size(&self) -> (i32, i32) {
        (self.w as i32, self.h as i32)
    }
    fn clear(&mut self) {
        self.px.fill(calc_core::palette16::PAPER);
    }
    fn put_ink(&mut self, x: i32, y: i32, ink: calc_core::view::Ink) {
        use calc_core::palette16::{INK, PAPER};
        use calc_core::view::Ink;
        let Some(old) = self.get(x, y) else { return };
        let new = match ink {
            Ink::Black => INK,
            Ink::White => PAPER,
            Ink::Color(i) => i & 15,
            // As on 1 bit: a colour that falls to ink becomes paper, any other becomes ink, so
            // text and its background still differ after an invert.
            Ink::Xor => {
                if calc_core::palette16::lit(old) {
                    PAPER
                } else {
                    INK
                }
            }
        };
        self.px[(y as u32 * self.w + x as u32) as usize] = new;
    }
}

/// Render a flat draw list (as `flatten` makes it) into a new 16-colour frame of `w` × `h`,
/// starting from paper (WS-PL-27). The same list on a 1-bit host draws each colour as its bit.
pub fn render_draw16(cmds: &[DrawCmd], w: u32, h: u32) -> Frame16 {
    let mut f = Frame16::new(w, h);
    draw_cmds(&mut f, cmds);
    f
}

/// Draw a flat draw list into `buf`, in order, clipped to `buf` and to the current `Clip`.
fn draw_cmds<C: Canvas>(buf: &mut C, cmds: &[DrawCmd]) {
    use calc_core::view::{Align, Font, Ink};
    let (bw, bh) = buf.size();
    let mut clip = (0, 0, bw, bh);
    // One pixel, through the clip and the ink.
    let put = |buf: &mut C, clip: (i32, i32, i32, i32), x: i32, y: i32, ink: Ink| {
        let (cx, cy, cw, ch) = clip;
        if x < cx || y < cy || x >= cx + cw || y >= cy + ch {
            return;
        }
        buf.put_ink(x, y, ink);
    };
    // A solid rectangle, as `put` for each of its pixels.
    let fill = |buf: &mut C, clip: (i32, i32, i32, i32), (x0, y0, x1, y1): (i32, i32, i32, i32), ink: Ink| {
        let (cx, cy, cw, ch) = clip;
        let (x0, x1) = (x0.max(cx).max(0), x1.min(cx + cw).min(bw));
        for y in y0.max(cy).max(0)..y1.min(cy + ch).min(bh) {
            buf.row_ink(x0, x1, y, ink);
        }
    };
    // Rectangles are bounded by the panel before any loop, so a huge size costs nothing.
    let bound = |x: i32, y: i32, w: i32, h: i32| {
        let x0 = x.clamp(-1, bw + 1);
        let y0 = y.clamp(-1, bh + 1);
        let x1 = x.saturating_add(w.max(0)).clamp(-1, bw + 1);
        let y1 = y.saturating_add(h.max(0)).clamp(-1, bh + 1);
        (x0, y0, x1, y1)
    };
    for cmd in cmds {
        match *cmd {
            DrawCmd::Clear => buf.clear(),
            DrawCmd::Fill { x, y, w, h, ink } => {
                fill(buf, clip, bound(x, y, w, h), ink);
            }
            DrawCmd::Rect { x, y, w, h, ink } => {
                if w <= 0 || h <= 0 {
                    continue;
                }
                let (x0, y0, x1, y1) = bound(x, y, w, h);
                let (right, bottom) = (x.saturating_add(w - 1), y.saturating_add(h - 1));
                for xx in x0..x1 {
                    put(buf, clip, xx, y, ink);
                    if bottom != y {
                        put(buf, clip, xx, bottom, ink);
                    }
                }
                for yy in (y0 + 1).max(y + 1)..y1.min(bottom) {
                    put(buf, clip, x, yy, ink);
                    if right != x {
                        put(buf, clip, right, yy, ink);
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
                // Bresenham, with the ends bounded so a far end cannot loop for long.
                let lim = |v: i32, m: i32| v.clamp(-m, 2 * m);
                let (mut x, mut y) = (lim(x0, bw), lim(y0, bh));
                let (ex, ey) = (lim(x1, bw), lim(y1, bh));
                let dx = (ex - x).abs();
                let dy = -(ey - y).abs();
                let (sx, sy) = (if x < ex { 1 } else { -1 }, if y < ey { 1 } else { -1 });
                let mut err = dx + dy;
                loop {
                    put(buf, clip, x, y, ink);
                    if x == ex && y == ey {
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
                fill(buf, clip, bound(x, y, w, h), Ink::Xor);
            }
            DrawCmd::Dither { x, y, w, h, level } => {
                let (x0, y0, x1, y1) = bound(x, y, w, h);
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        let t = BAYER4[yy.rem_euclid(4) as usize][xx.rem_euclid(4) as usize];
                        if t < level.min(16) {
                            put(buf, clip, xx, yy, Ink::Black);
                        }
                    }
                }
            }
            DrawCmd::Clip { x, y, w, h } => {
                let (x0, y0, x1, y1) = bound(x, y, w, h);
                clip = (x0, y0, (x1 - x0).max(0), (y1 - y0).max(0));
            }
            DrawCmd::Sprite {
                x,
                y,
                w,
                h,
                ref bits,
                ink,
            } => {
                // CADR-0075: rows of (w + 7) / 8 bytes, MSB first; a set bit draws `ink`.
                let stride = ((w.max(0) + 7) / 8) as usize;
                for row in 0..h.max(0) {
                    for col in 0..w.max(0) {
                        let i = row as usize * stride + (col / 8) as usize;
                        let on = bits.get(i).is_some_and(|b| b & (0x80 >> (col % 8)) != 0);
                        if on {
                            put(buf, clip, x.saturating_add(col), y.saturating_add(row), ink);
                        }
                    }
                }
            }
            DrawCmd::Text {
                x,
                y,
                ref text,
                font,
                align,
                ink,
            } => {
                let n = text.chars().count() as i32;
                let (cw, gap) = match font {
                    Font::Tiny => (3, 1),
                    Font::Small => (5, 1),
                    Font::Normal => (CHAR_W as i32, 0),
                };
                let width = n * (cw + gap) - gap;
                let left = match align {
                    Align::Left => x,
                    Align::Center => x - width / 2,
                    Align::Right => x - width + 1,
                };
                match font {
                    Font::Tiny => {
                        for (i, c) in text.chars().enumerate() {
                            let gx = left + i as i32 * (cw + gap);
                            for (row, bits) in tiny_glyph(c).iter().enumerate() {
                                for col in 0..3 {
                                    if bits >> (2 - col) & 1 == 1 {
                                        put(buf, clip, gx + col, y + row as i32, ink);
                                    }
                                }
                            }
                        }
                    }
                    Font::Small | Font::Normal => {
                        // Render the glyphs into a scratch frame, then copy its lit pixels.
                        let mono = if font == Font::Small {
                            &FONT_5X7
                        } else {
                            &FONT_6X10
                        };
                        let gh = if font == Font::Small {
                            7
                        } else {
                            CHAR_H as i32
                        };
                        let sw = width.clamp(0, 2 * bw) as u32;
                        let mut scratch = Buf::of_size(Size::new(sw, gh as u32));
                        let style = MonoTextStyle::new(mono, BinaryColor::On);
                        let _ = Text::with_baseline(text, Point::zero(), style, Baseline::Top)
                            .draw(&mut scratch);
                        for yy in 0..gh {
                            for xx in 0..sw as i32 {
                                if scratch.get(xx, yy) {
                                    put(buf, clip, left + xx, y + yy, ink);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// 4x4 Bayer thresholds, 0..15.
const BAYER4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

fn blit<D>(
    display: &mut D,
    origin: Point,
    size: Size,
    f: impl Fn(i32, i32) -> bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    // Not `draw_iter`: a frame buffer has a fast way to take a whole rectangle.
    let f = &f;
    let colors = (0..size.height as i32)
        .flat_map(|y| (0..size.width as i32).map(move |x| BinaryColor::from(f(x, y))));
    display.fill_contiguous(&Rectangle::new(origin, size), colors)
}

/// The battery glyph for a step.
fn battery_glyph(step: BatteryStep) -> Glyph {
    match step {
        BatteryStep::Empty => glyphs::BATTERY_EMPTY,
        BatteryStep::Low => glyphs::BATTERY_LOW_STEP,
        BatteryStep::Mid => glyphs::BATTERY_MID,
        BatteryStep::Full => glyphs::BATTERY_FULL,
    }
}

/// Whether the battery glyph's lane is in use (§16.2): a low battery, or a running power animation.
/// Otherwise the battery is hidden.
fn battery_shown(status: &StatusView) -> bool {
    status
        .battery
        .is_some_and(|b| b.low || status.power_anim.is_some())
}

/// The status-strip overlay of `StatusView` (§16.2, §16.3): the battery glyph (flashing when nearly dead),
/// the charging mark and the plug-in / full / unplug animations. `dx` is the shift of the
/// reference layout to a display of another width; `cue` is whether the strip is a lit band.
/// Draws nothing when the battery is hidden ([`battery_shown`]). Clears the lane it uses first.
fn draw_status_overlay<D>(
    d: &mut D,
    width: i32,
    status: &StatusView,
    cue: bool,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let Some(bat) = status.battery.filter(|_| battery_shown(status)) else {
        return Ok(());
    };
    let dx = width - REF_WIDTH;
    let (fg, bg) = if cue {
        (BinaryColor::Off, BinaryColor::On)
    } else {
        (BinaryColor::On, BinaryColor::Off)
    };
    let lane = BATTERY_LANE_X + dx;
    Rectangle::new(
        Point::new(lane, 0),
        Size::new((width - lane).max(0) as u32, 9),
    )
    .into_styled(PrimitiveStyle::with_fill(bg))
    .draw(d)?;
    let gx = BATTERY_GLYPH_X + dx;
    // Power animation phase: the plug-in sequence index (Unplug plays it backwards).
    let (kind, f) = match status.power_anim {
        Some(a) => (
            Some(a.kind),
            match a.kind {
                PowerAnimKind::Unplug => {
                    motion::PLUG_FRAMES.saturating_sub(a.frame.saturating_add(1))
                }
                _ => a.frame,
            },
        ),
        None => (None, 0),
    };
    let plug_seq = matches!(kind, Some(PowerAnimKind::PlugIn | PowerAnimKind::Unplug));
    let inverted = kind == Some(PowerAnimKind::Full) && motion::full_pulse_inverted(f);
    // The glyph (a nearly dead battery flashes: drawn only in its on phase).
    if bat.blink_on || !bat.low {
        let g = battery_glyph(bat.step);
        if inverted {
            Rectangle::new(
                Point::new(gx - 1, 0),
                Size::new(motion::BATTERY_CELL_W_PX as u32 + 2, 9),
            )
            .into_styled(PrimitiveStyle::with_fill(fg))
            .draw(d)?;
            g.draw_color(d, Point::new(gx, Y_STATUS), bg)?;
        } else {
            g.draw_color(d, Point::new(gx, Y_STATUS), fg)?;
        }
    }
    // The charging mark: animated during plug-in / unplug, else static while plugged.
    let mark_x = if plug_seq {
        motion::plug_mark_visible(f)
            .then(|| CHARGE_MARK_X + dx + px(motion::plug_mark_dx(f) as i32))
    } else {
        bat.charging.then_some(CHARGE_MARK_X + dx)
    };
    if let Some(x) = mark_x {
        glyphs::CHARGE_MARK.draw_color(d, Point::new(x, Y_STATUS), fg)?;
    }
    // The plug-in dot, from the right edge to the lane beside the glyph.
    if plug_seq && !motion::plug_mark_visible(f) {
        let x = px(motion::plug_dot_x(
            f,
            ((PLUG_DOT_START_X + dx) * 16) as Fx,
            ((PLUG_DOT_REST_X + dx) * 16) as Fx,
        ) as i32);
        Rectangle::new(Point::new(x, PLUG_DOT_Y), Size::new(2, 2))
            .into_styled(PrimitiveStyle::with_fill(fg))
            .draw(d)?;
    }
    Ok(())
}

/// Whether the strip of `view` is a lit band (calculator cue).
fn view_cue(view: &ShellView<'_>) -> bool {
    match view {
        ShellView::App {
            view: AppView::Calculator(v),
            ..
        } => v.cue,
        ShellView::Transition {
            frame,
            frames,
            from,
            to,
            ..
        } => view_cue(if *frame * 2 < *frames { from } else { to }),
        _ => false,
    }
}

/// An app that draws its own screen (a draw list, CADR-0066) owns all of it (CADR-0078). A
/// transition to or from such an app counts too, so the strip never flashes over the app while
/// it dithers in or out.
fn full_screen_app(view: &ShellView<'_>) -> bool {
    match view {
        ShellView::App {
            view: AppView::Draw(_),
            ..
        } => true,
        ShellView::Transition { from, to, .. } => full_screen_app(from) || full_screen_app(to),
        _ => false,
    }
}

/// Is the shell showing the blank off screen (rule 15.9.1: nothing is drawn over it).
fn view_off(view: &ShellView<'_>) -> bool {
    matches!(
        view,
        ShellView::App {
            view: AppView::Calculator(v),
            ..
        } if v.off
    )
}

/// Draw whatever the shell shows: clears to Off, then the calculator (via [`render`], pixels
/// unchanged when the press sink and hold charge are idle), the app menu wheel list, About,
/// Preferences, a 4x4 Bayer dither between two views, or the boot animation. Deterministic.
/// The one entry point for the shell's screen, with its `StatusView` (§16): the battery glyph and
/// the power animations are drawn over the status strip of every view except off and boot. A
/// `StatusView` with no battery draws no strip overlay at all. No capabilities are known here, so a
/// tall display's calculator gets double height ([`calc_layout`]); use
/// [`render_shell_status_caps`] to pass the panel's pitch.
pub fn render_shell_status<D>(
    view: &ShellView<'_>,
    status: &StatusView,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    render_shell_status_caps(view, status, DisplayCaps::default(), display)
}

/// [`render_shell_status`] for a display with known capabilities: on a tall display, `caps` picks
/// the calculator's layout through [`calc_layout`] (CADR-0048). The shell never names a panel.
pub fn render_shell_status_caps<D>(
    view: &ShellView<'_>,
    status: &StatusView,
    caps: DisplayCaps,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    render_view(view, &DeviceStatus::default(), status, caps, display)
}

fn render_view<D>(
    view: &ShellView<'_>,
    legacy: &DeviceStatus,
    sv: &StatusView,
    caps: DisplayCaps,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let off = view_off(view);
    // A transition and the boot invert each of their pictures (they come here for them).
    let parts = matches!(view, ShellView::Transition { .. } | ShellView::Boot { .. });
    if sv.dark && !off && !parts && !full_screen_app(view) {
        render_body(view, legacy, sv, caps, &mut Inverted(display))?;
    } else {
        render_body(view, legacy, sv, caps, display)?;
    }
    if sv.dark && !off && !full_screen_app(view) {
        render_overlays(view, sv, &mut Inverted(display))
    } else {
        render_overlays(view, sv, display)
    }
}

/// The dark theme: every pixel drawn is the other colour.
struct Inverted<'a, D>(&'a mut D);

impl<D: DrawTarget<Color = BinaryColor>> Dimensions for Inverted<'_, D> {
    fn bounding_box(&self) -> Rectangle {
        self.0.bounding_box()
    }
}

impl<D: DrawTarget<Color = BinaryColor>> DrawTarget for Inverted<'_, D> {
    type Color = BinaryColor;
    type Error = D::Error;
    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
        &mut self,
        pixels: I,
    ) -> Result<(), Self::Error> {
        self.0
            .draw_iter(pixels.into_iter().map(|Pixel(p, c)| Pixel(p, c.invert())))
    }
    fn fill_solid(&mut self, area: &Rectangle, color: BinaryColor) -> Result<(), Self::Error> {
        self.0.fill_solid(area, color.invert())
    }
    fn clear(&mut self, color: BinaryColor) -> Result<(), Self::Error> {
        self.0.clear(color.invert())
    }
}

/// The status strip and the notes.
fn render_overlays<D>(
    view: &ShellView<'_>,
    sv: &StatusView,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    // No glyph and no power overlay while the boot animation runs (§16.3): the strip appears
    // with the Calculator after boot. An app's draw list owns the whole screen (CADR-0078): the
    // strip is drawn over the Calculator, the menu and the system apps only; an app gets the
    // status as data and draws it if it wants.
    if battery_shown(sv)
        && !view_off(view)
        && !matches!(view, ShellView::Boot { .. })
        && !full_screen_app(view)
    {
        let bounds = display.bounding_box();
        let mut c = display.clipped(&bounds);
        let mut d = c.translated(bounds.top_left);
        draw_status_overlay(&mut d, bounds.size.width as i32, sv, view_cue(view))?;
    }
    if let Some(t) = sv.sound_toast
        && !view_off(view)
        && !matches!(view, ShellView::Boot { .. })
    {
        draw_sound_toast(display, t)?;
    } else if let Some(n) = &sv.save_notice
        && !view_off(view)
        && !matches!(view, ShellView::Boot { .. })
    {
        let at = draw_note_box(display, n.chars().len() as u32, 0)?;
        for (i, c) in n.chars().iter().enumerate() {
            let mut buf = [0; 4];
            let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
            let p = at + Point::new(4 + 6 * i as i32, 3);
            Text::with_baseline(c.encode_utf8(&mut buf), p, style, Baseline::Top).draw(display)?;
        }
    }
    Ok(())
}

/// A speaker: the cone, and one bit a row.
const SPEAKER: [u8; 9] = [
    0b00010000, 0b00110000, 0b01110000, 0b11110000, 0b11110000, 0b11110000, 0b01110000, 0b00110000,
    0b00010000,
];
/// The sound that comes out of it.
const WAVES: [u8; 9] = [
    0b00000000, 0b00000010, 0b00001001, 0b00000101, 0b00000101, 0b00000101, 0b00001001, 0b00000010,
    0b00000000,
];
/// The cross of a muted one.
const CROSS: [u8; 9] = [
    0b00000000, 0b00000000, 0b00000101, 0b00000101, 0b00000010, 0b00000101, 0b00000101, 0b00000000,
    0b00000000,
];

/// An empty box in the middle for `cols` columns of text after `left` px; its top left corner.
fn draw_note_box<D>(display: &mut D, cols: u32, left: u32) -> Result<Point, D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let bounds = display.bounding_box();
    let size = Size::new(4 + left + 6 * cols + 4, 15);
    let at = bounds.top_left
        + Point::new(
            (bounds.size.width as i32 - size.width as i32) / 2,
            (bounds.size.height as i32 - size.height as i32) / 2,
        );
    Rectangle::new(at - Point::new(1, 1), size + Size::new(2, 2))
        .into_styled(PrimitiveStyle::with_fill(BinaryColor::Off))
        .draw(display)?;
    Rectangle::new(at, size)
        .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
        .draw(display)?;
    Ok(at)
}

/// The note about the sound (ASK-0104): a box in the middle, over everything, the app too.
fn draw_sound_toast<D>(display: &mut D, toast: SoundToast) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let (text, extra) = match toast {
        SoundToast::Muted => ("Muted", &CROSS),
        SoundToast::On => ("Sound on", &WAVES),
        SoundToast::Hint => ("SHIFT 0 mutes", &WAVES),
    };
    let at = draw_note_box(display, text.len() as u32, 12)?;
    let rows = SPEAKER.iter().zip(extra).enumerate();
    display.draw_iter(rows.flat_map(|(y, (a, b))| {
        let bits = a | b;
        (0..8)
            .filter(move |x| bits & (0x80 >> x) != 0)
            .map(move |x| Pixel(at + Point::new(4 + x, 3 + y as i32), BinaryColor::On))
    }))?;
    let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
    Text::with_baseline(text, at + Point::new(16, 3), style, Baseline::Top).draw(display)?;
    Ok(())
}

/// The boot animation (§16.3). On a 128x64 or 200x120 screen: picture `art` (drawn for that size),
/// still, then `to` dithers in over it (CADR-0108, CADR-0208). On any other size: the parens dither in at the screen edges, the name appears
/// between them, then `to` dithers in over both. 1-bit only, 4x4 Bayer.
#[allow(clippy::too_many_arguments)]
fn render_boot<D>(
    display: &mut D,
    legacy: &DeviceStatus,
    sv: &StatusView,
    caps: DisplayCaps,
    frame: u8,
    name: &str,
    art: u8,
    to: &ShellView<'_>,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let bounds = display.bounding_box();
    let size = bounds.size;
    let w = size.width as i32;
    // Parens: a 6x10 paren cell scaled 2x, centred vertically, at the edges.
    let mut lp = Buf::of_size(Size::new(CHAR_W, CHAR_H));
    let mut rp = Buf::of_size(Size::new(CHAR_W, CHAR_H));
    let _ = draw_text(&mut lp, 0, 0, "(", 1);
    let _ = draw_text(&mut rp, 0, 0, ")", 1);
    let pw = 2 * CHAR_W as i32;
    let py = (size.height as i32 - 2 * CHAR_H as i32) / 2;
    let plevel = motion::boot_parens_level(frame);
    let mut base = Buf::of_size(size);
    // The pictures spell the brand in pixels, so the unbranded build (PLI-75) never draws them.
    let picture = (!cfg!(feature = "unbranded")
        && (size == Size::new(BOOT_ART_W, BOOT_ART_H)
            || size == Size::new(BOOT_ART_200_W, BOOT_ART_200_H)))
    .then(|| boot_art(art));
    if picture.is_none() && motion::boot_name_visible(frame) {
        let room = ((w - 2 * pw) / CHAR_W as i32).max(0) as usize;
        let n = name.chars().count().min(room);
        let x = (w - n as i32 * CHAR_W as i32) / 2;
        let _ = draw_text(&mut base, x, Layout::for_height(size.height).focus, name, n);
    }
    let paren_on = |x: i32, y: i32| -> bool {
        let sy = (y - py).div_euclid(2);
        if !(0..CHAR_H as i32).contains(&sy) || (y - py) < 0 {
            return false;
        }
        let ink = if x < pw {
            lp.get(x / 2, sy)
        } else if x >= w - pw {
            rp.get((x - (w - pw)) / 2, sy)
        } else {
            false
        };
        ink && BAYER4[(y & 3) as usize][(x & 3) as usize] < plevel
    };
    let dlevel = motion::boot_dither_level(frame);
    let mut next = Buf::of_size(size);
    if dlevel > 0 {
        let _ = render_view(
            to,
            legacy,
            &StatusView {
                text_size: sv.text_size,
                dark: sv.dark,
                ..StatusView::default()
            },
            caps,
            &mut next,
        );
    }
    blit(display, bounds.top_left, size, |x, y| {
        if BAYER4[(y & 3) as usize][(x & 3) as usize] < dlevel {
            next.get(x, y)
        } else if let Some(p) = picture {
            p.get_sized((size.width, size.height), x, y) != sv.dark
        } else {
            (base.get(x, y) || paren_on(x, y)) != sv.dark
        }
    })
}

fn render_body<D>(
    view: &ShellView<'_>,
    status: &DeviceStatus,
    sv: &StatusView,
    caps: DisplayCaps,
    display: &mut D,
) -> Result<(), D::Error>
where
    D: DrawTarget<Color = BinaryColor>,
{
    let bounds = display.bounding_box();
    let size = bounds.size;
    let l = Layout::for_height(size.height);
    match view {
        ShellView::Boot {
            frame,
            name,
            art,
            to,
            ..
        } => render_boot(display, status, sv, caps, *frame, name, *art, to),
        ShellView::Transition {
            frame,
            frames,
            from,
            to,
            ..
        } => {
            let mut a = Buf::of_size(size);
            let mut b = Buf::of_size(size);
            // The real StatusView, so a layout that depends on the battery (About's page
            // counter) does not jump during the transition; the outer call redraws the overlay.
            let _ = render_view(from, status, sv, caps, &mut a);
            let _ = render_view(to, status, sv, caps, &mut b);
            let level = if *frames == 0 {
                16
            } else {
                (*frame as u32 * 16 / *frames as u32).min(16) as u8
            };
            blit(display, bounds.top_left, size, |x, y| {
                if BAYER4[(y & 3) as usize][(x & 3) as usize] < level {
                    b.get(x, y)
                } else {
                    a.get(x, y)
                }
            })
        }
        ShellView::App {
            view: AppView::Calculator(v),
            hold_charge,
            press_sink,
        } => {
            if v.off {
                // Rule 15.9.1: off renders blank, overlays included.
                return display.clear(BinaryColor::Off);
            }
            let sink = px(*press_sink as i32);
            if sink == 0 {
                render_sized(v, status, caps, sv.text_size, display)?;
            } else {
                let mut a = Buf::of_size(size);
                let _ = render_sized(v, status, caps, sv.text_size, &mut a);
                blit(display, bounds.top_left, size, |x, y| a.get(x, y - sink))?;
            }
            if let Some(f) = hold_charge {
                let (l1, l2) = screen_text(v);
                let w = (size.width / CHAR_W) as usize;
                // Line 1 includes the cursor cell (the blank cell after the text at the end).
                let m1 = line1_model(v);
                let n1 = match m1.cursor {
                    Some(c) => m1.cells.max(c + 1),
                    None => l1.chars().count(),
                }
                .min(w);
                let n2 = l2.chars().count().min(w);
                let mut ext: Option<(i32, i32)> = None;
                let mut add = |e: (i32, i32)| {
                    ext = Some(ext.map_or(e, |o| (o.0.min(e.0), o.1.max(e.1))));
                };
                if n1 > 0 {
                    add(text_extent(0, n1));
                }
                if n2 > 0 {
                    add(text_extent(((w - n2) as u32 * CHAR_W) as i32, n2));
                }
                let mid = size.width as i32 / 2;
                let ext = ext.unwrap_or((mid, mid));
                let mut c = display.clipped(&bounds);
                let mut d = c.translated(bounds.top_left);
                // The parens close around the input line (y 11 on 128x32, as before; centred
                // on the double-height line 1, y 27 on 128x64).
                let (hold_y, ext) = match calc_body(size.height, caps, sv.text_size) {
                    Body::Short | Body::History => (l.line1, ext),
                    Body::Double => (double_top(size.height) + CHAR_H as i32 / 2, ext),
                    Body::OneAndHalf => (one_and_half_layout(size.height).line1 + 1, ext),
                    // Wrapped text can fill the width: the parens stay at the edges.
                    Body::Stacked(answer) => (
                        stacked_hold_y(&m1, size.width, size.height, answer),
                        (0, size.width as i32),
                    ),
                };
                draw_hold_charge(&mut d, size.width as i32, hold_y, *f, ext)?;
            }
            Ok(())
        }
        other => {
            display.clear(BinaryColor::Off)?;
            let mut clipped = display.clipped(&bounds);
            let mut tr = clipped.translated(bounds.top_left);
            let d = &mut tr;
            let width = size.width as i32;
            // A tall wheel list draws only inside its band (it never covers the status strip):
            // a row sliding in or out is cut at the band's edge.
            let list = matches!(
                other,
                ShellView::Menu(_)
                    | ShellView::App {
                        view: AppView::Prefs(_),
                        ..
                    }
            );
            let band = tall_list_window(l).filter(|_| list).map(|(top, rows)| {
                Rectangle::new(
                    Point::new(0, top),
                    Size::new(width.max(0) as u32, (rows * TALL_LIST_PITCH) as u32),
                )
            });
            let full = Rectangle::new(Point::zero(), size);
            let mut d = d.clipped(&band.unwrap_or(full));
            let d = &mut d;
            match other {
                ShellView::Menu(m) => {
                    let hand = Hand {
                        side: m.side,
                        width,
                    };
                    let focus_y = draw_menu(d, hand, l, m)?;
                    if let Some(f) = m.hold_charge {
                        let cols = m
                            .items
                            .get(m.focus)
                            .map_or(0, |s| s.chars().count().min(MAX_APP_NAME_COLS));
                        let ext = hand.extent(text_extent(X_NAME, cols));
                        draw_hold_charge(d, width, focus_y, f, ext)?;
                    }
                    Ok(())
                }
                ShellView::App {
                    view: AppView::About(v),
                    hold_charge,
                    ..
                } => {
                    // The page counter gives way to the battery glyph's lane when one is shown.
                    let right = if battery_shown(sv) {
                        width - REF_WIDTH + BATTERY_LANE_X
                    } else {
                        width
                    };
                    draw_about(d, width, right, l, v)?;
                    let cols = v.lines.iter().map(|s| s.chars().count()).max().unwrap_or(0);
                    let cols = cols.min((size.width / CHAR_W) as usize);
                    hold_charge.map_or(Ok(()), |f| {
                        draw_hold_charge(d, width, l.line1, f, text_extent(0, cols))
                    })
                }
                ShellView::App {
                    view: AppView::Prefs(v),
                    hold_charge,
                    ..
                } => {
                    let hand = Hand {
                        side: v.side,
                        width,
                    };
                    let focus_y = draw_prefs(d, hand, l, v, hold_charge.is_none())?;
                    let cols = match v.level {
                        PrefsLevel::Settings => v
                            .labels
                            .get(v.focus)
                            .map_or(0, |s| s.chars().count().min(LABEL_COLS)),
                        PrefsLevel::Options => v
                            .option_labels
                            .get(v.focus)
                            .map_or(MAX_APP_NAME_COLS, |s| s.chars().count().min(LABEL_COLS)),
                    };
                    hold_charge.map_or(Ok(()), |f| {
                        let ext = hand.extent(text_extent(X_NAME, cols));
                        draw_hold_charge(d, width, focus_y, f, ext)
                    })
                }
                ShellView::App {
                    view: AppView::Draw(cmds),
                    ..
                } => {
                    // The app owns the whole panel; no status strip is drawn over it (CADR-0078).
                    let mut buf = Buf::of_size(size);
                    draw_cmds(&mut buf, cmds);
                    // `Buf` has no gaps between its rows, so its bytes in order are the picture.
                    let colors = buf.bits.iter().flat_map(|b| (0..8).map(move |i| BinaryColor::from(b >> i & 1 == 1)));
                    d.fill_contiguous(&Rectangle::new(Point::zero(), size), colors)
                }
                _ => Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use alloc::string::ToString;
    use core::convert::Infallible;

    /// `Buf::row_ink` works on whole bytes: it must give what one pixel at a time gives, for every
    /// ink, at every bit offset, on a width that is not a multiple of 8.
    #[test]
    fn row_ink_matches_single_pixels() {
        use calc_core::view::Ink;
        for ink in [Ink::Black, Ink::White, Ink::Xor, Ink::Color(0), Ink::Color(1)] {
            for x0 in 0..21 {
                for x1 in 0..=21 {
                    let mut a = Buf::of_size(Size::new(21, 5));
                    for (i, b) in a.bits.iter_mut().enumerate() {
                        *b = (i * 77 + 0x35) as u8;
                    }
                    let mut b = Buf { bits: a.bits.clone(), ..a };
                    a.row_ink(x0, x1, 2, ink);
                    for x in x0..x1 {
                        b.put_ink(x, 2, ink);
                    }
                    assert_eq!(a.bits, b.bits, "{ink:?} {x0}..{x1}");
                }
            }
        }
    }

    /// A tiny in-memory mono display.
    struct Mem {
        w: u32,
        h: u32,
        px: Vec<bool>,
    }
    impl Mem {
        fn new(w: u32, h: u32) -> Self {
            Mem {
                w,
                h,
                px: vec![false; (w * h) as usize],
            }
        }
        fn at(&self, x: u32, y: u32) -> bool {
            self.px[(y * self.w + x) as usize]
        }
        fn count(&self, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
            let mut n = 0;
            for y in y0..y1 {
                for x in x0..x1 {
                    n += self.at(x, y) as usize;
                }
            }
            n
        }
        /// Lit pixels in the 6x10 cell `col` of line 1 / line 2.
        fn cell(&self, line: u32, col: u32) -> usize {
            let y = if line == 1 { 11 } else { 22 };
            self.count(col * 6, y, col * 6 + 6, y + 10)
        }
        fn png(&self, name: &str) {
            let dir = std::env::temp_dir().join("calc-device-previews");
            std::fs::create_dir_all(&dir).unwrap();
            let s = 4;
            let mut img = image::GrayImage::new(self.w * s, self.h * s);
            for y in 0..self.h * s {
                for x in 0..self.w * s {
                    let on = self.at(x / s, y / s);
                    img.put_pixel(x, y, image::Luma([if on { 255 } else { 30 }]));
                }
            }
            img.save(dir.join(std::format!("{name}.png"))).unwrap();
        }
    }
    impl OriginDimensions for Mem {
        fn size(&self) -> Size {
            Size::new(self.w, self.h)
        }
    }
    impl DrawTarget for Mem {
        type Color = BinaryColor;
        type Error = Infallible;
        fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(
            &mut self,
            pixels: I,
        ) -> Result<(), Infallible> {
            for Pixel(p, c) in pixels {
                if p.x >= 0 && p.y >= 0 && (p.x as u32) < self.w && (p.y as u32) < self.h {
                    self.px[(p.y as u32 * self.w + p.x as u32) as usize] = c == BinaryColor::On;
                }
            }
            Ok(())
        }
    }

    fn entry(input: &str, out: Result<&str, &str>) -> Entry {
        Entry {
            input: input.to_string(),
            output: out.map(|s| s.to_string()).map_err(|s| s.to_string()),
            approx: false,
        }
    }

    fn mk_view<'a>(history: &'a [Entry], buffer: &'a str) -> View<'a> {
        View {
            buffer,
            cursor: buffer.chars().count(),
            depth: 0,
            match_pos: None,
            hint: None,
            shift: false,
            off: false,
            shown: Shown::Nothing,
            view_mode: ViewMode::Exact,
            result_scroll: 0,
            history,
            history_pos: None,
            ans: None,
            memory_nonzero: None,
            approx: false,
            cue: false,
            result_text: None,
        }
    }

    fn draw(view: &View<'_>, st: &DeviceStatus) -> Mem {
        let mut m = Mem::new(128, 32);
        render(view, st, &mut m).unwrap();
        m
    }

    fn lit_in_strip(m: &Mem) -> usize {
        m.count(0, 0, 128, 9)
    }

    const FACT: &str = "265252859812191058636308480000000N";

    #[test]
    fn spec_table_rows() {
        // R§3.1: buffer -> display text.
        let cases = [
            ("(+ 1 2)", "(+ 1 2)"),
            ("(+ 1 (* 2 3))", "(+ 1 (* 2 3))"),
            ("(* (+ 1 2)3)", "(* (+ 1 2) 3)"),
            ("(- 5)", "(- 5)"),
            ("(* -5 3)", "(* -5 3)"),
            ("((a)(b))", "((a)(b))"),
            ("(f (g)x)", "(f (g) x)"),
        ];
        for (buf, want) in cases {
            let h = [];
            let v = mk_view(&h, buf);
            assert_eq!(screen_text(&v), (want.to_string(), String::new()), "{buf}");
        }
    }

    #[test]
    fn screen_text_after_eval() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[0]);
        assert_eq!(screen_text(&v), ("(+ 1 2)".to_string(), "3".to_string()));
        let h2 = [entry("(* (+ 1 2)3)", Ok("9"))];
        let mut v = mk_view(&h2, "");
        v.shown = Shown::Result(&h2[0]);
        assert_eq!(screen_text(&v).0, "(* (+ 1 2) 3)");
    }

    #[test]
    fn line2_error_hint_and_modes() {
        let h = [entry(
            "(foo)",
            Err("eval error: Unable to resolve symbol: foo"),
        )];
        let mut v = mk_view(&h, "(foo)");
        v.shown = Shown::Error(&h[0]);
        assert_eq!(screen_text(&v).1, "Unable to resolve symbol: foo");
        let e2 = entry("(", Err("read error: unexpected end"));
        v.shown = Shown::Error(&e2);
        assert_eq!(screen_text(&v).1, "unexpected end");
        v.shown = Shown::Hint(Hint::StartWithParen);
        assert_eq!(screen_text(&v).1, "start with (");
        v.shown = Shown::Hint(Hint::ExtraClose(2));
        assert_eq!(screen_text(&v).1, "extra )");

        let big = entry("x", Ok(FACT));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&big);
        assert_eq!(screen_text(&v).1, FACT.trim_end_matches('N'));
        v.view_mode = ViewMode::Decimal;
        assert_eq!(screen_text(&v).1, FACT.trim_end_matches('N'));
        v.view_mode = ViewMode::Scientific;
        let sci = screen_text(&v).1;
        assert_eq!(sci, "2.6525285981219106E32");
        assert!(sci.chars().count() <= 21);
    }

    #[test]
    fn off_is_blank() {
        let h = [];
        let mut v = mk_view(&h, "(+ 1 2)");
        v.off = true;
        v.shift = true;
        v.depth = 2;
        let m = draw(
            &v,
            &DeviceStatus {
                battery_low: true,
                charging: true,
            },
        );
        assert_eq!(m.count(0, 0, 128, 32), 0);
    }

    #[test]
    fn every_status_glyph_on_and_off() {
        let h = [];
        let st = DeviceStatus::default();
        let base = mk_view(&h, "");
        let blank = draw(&base, &st);
        assert_eq!(lit_in_strip(&blank), 0);

        let mut v = base;
        v.depth = 2;
        let m = draw(&v, &st);
        assert!(m.count(0, 0, 12, 9) > 0, "depth parens");
        assert_eq!(m.count(12, 0, 128, 9), 0);
        v.depth = 7;
        assert!(draw(&v, &st).count(0, 0, 12, 9) > 0, "(7");
        v.depth = -1;
        assert!(draw(&v, &st).count(0, 0, 6, 9) > 0, "extra close depth");

        let mut v = base;
        v.shift = true;
        assert!(draw(&v, &st).count(0, 0, 6, 9) > 0, "S");

        let mut v = base;
        v.memory_nonzero = Some(true);
        assert!(draw(&v, &st).count(0, 0, 6, 9) > 0, "M");
        v.memory_nonzero = Some(false);
        assert_eq!(lit_in_strip(&draw(&v, &st)), 0, "M off");
        v.memory_nonzero = None;
        assert_eq!(lit_in_strip(&draw(&v, &st)), 0, "M unknown");

        let mut v = base;
        v.approx = true;
        let m = draw(&v, &st);
        for (x, y) in (0..5u8).flat_map(|x| (0..7u8).map(move |y| (x, y))) {
            assert_eq!(
                m.at(x as u32, 1 + y as u32),
                glyphs::APPROX.is_set(x, y),
                "approx pixel {x},{y}"
            );
        }

        let bat = draw(
            &base,
            &DeviceStatus {
                battery_low: true,
                charging: false,
            },
        );
        assert!(bat.count(117, 0, 128, 9) > 0 && bat.count(0, 0, 100, 9) == 0);
        let chg = draw(
            &base,
            &DeviceStatus {
                battery_low: false,
                charging: true,
            },
        );
        assert!(chg.count(108, 0, 114, 9) > 0 && chg.count(0, 0, 100, 9) == 0);
        let both = draw(
            &base,
            &DeviceStatus {
                battery_low: true,
                charging: true,
            },
        );
        assert_eq!(
            both.count(0, 0, 128, 9),
            bat.count(0, 0, 128, 9) + chg.count(0, 0, 128, 9)
        );
    }

    fn long_buffer() -> String {
        // 60 chars.
        let s = "(+ 1 2 3 4 5 6 7 8 9 1 2 3 4 5 6 7 8 9 1 2 3 4 5 6 7 8 9 12)";
        assert_eq!(s.chars().count(), 60);
        String::from(s)
    }

    /// Is the arrow glyph drawn in the given cell of line 1?
    fn has_arrow(m: &Mem, col: u32, g: Glyph, dx: u32) -> bool {
        (0..g.w).all(|x| {
            (0..g.height()).all(|y| m.at(col * 6 + dx + x as u32, 12 + y as u32) == g.is_set(x, y))
        })
    }

    #[test]
    fn cursor_scroll_start_middle_end() {
        let h = [];
        let buf = long_buffer();
        let st = DeviceStatus::default();
        let bar = |m: &Mem| -> Vec<u32> {
            (0..21u32)
                .filter(|&c| (c * 6..c * 6 + 5).all(|x| m.at(x, 21)))
                .collect()
        };

        let mut v = mk_view(&h, &buf);
        v.cursor = 0;
        let m = draw(&v, &st);
        assert_eq!(bar(&m)[0], 0, "cursor bar at col 0");
        assert!(!has_arrow(&m, 0, glyphs::MORE_LEFT, 1));
        assert!(has_arrow(&m, 20, glyphs::MORE_RIGHT, 0), "hidden right");

        v.cursor = 30;
        let m = draw(&v, &st);
        assert!(has_arrow(&m, 0, glyphs::MORE_LEFT, 1));
        assert!(has_arrow(&m, 20, glyphs::MORE_RIGHT, 0));
        assert!(bar(&m).contains(&10), "centred: {:?}", bar(&m));

        v.cursor = 60;
        let m = draw(&v, &st);
        assert!(has_arrow(&m, 0, glyphs::MORE_LEFT, 1));
        assert!(!has_arrow(&m, 20, glyphs::MORE_RIGHT, 0));
        assert!(bar(&m).contains(&20), "end: {:?}", bar(&m));
        m.png("long-cursor-end");
    }

    #[test]
    fn match_and_cursor_paren_inverted() {
        let h = [];
        let mut v = mk_view(&h, "(+ 1 (* 2 3))");
        v.cursor = 12; // just after the last `)`
        v.match_pos = Some(0);
        let st = DeviceStatus::default();
        let m = draw(&v, &st);
        // Cell 0 is solid-lit at its corners (inverted); cell 1 (`+`) is not.
        assert!(m.at(0, 11) && m.at(5, 20), "match paren inverted");
        assert!(!m.at(6, 11) && !m.at(11, 20));
        assert!(
            m.at(12 * 6 + 1, 11) && m.at(12 * 6 + 5, 20),
            "cursor paren inverted"
        );
        // No match -> nothing inverted.
        v.match_pos = None;
        let m = draw(&v, &st);
        assert!(!m.at(0, 11) && !m.at(5, 20));
        m.png("paren-no-match");
        v.match_pos = Some(0);
        draw(&v, &st).png("paren-match");
    }

    #[test]
    fn extra_close_inverted_live_and_after_eval() {
        let h = [];
        let mut v = mk_view(&h, "1 + 2)");
        v.hint = Some(Hint::ExtraClose(5));
        let m = draw(&v, &DeviceStatus::default());
        assert!(m.at(5 * 6, 11) && m.at(5 * 6 + 4, 20), "stray ) inverted");
        // Live hint: line 2 already shows "extra )".
        assert!(m.count(0, 22, 128, 32) > 0);
        v.hint = None;
        v.shown = Shown::Hint(Hint::ExtraClose(5));
        let m = draw(&v, &DeviceStatus::default());
        assert!(m.at(5 * 6, 11) && m.at(5 * 6 + 4, 20));
        // line 2 shows the hint text, right aligned.
        assert!(m.count(0, 22, 128, 32) > 0);
        assert_eq!(
            m.count(0, 22, 13 * 6, 32),
            0,
            "right aligned: left cells empty"
        );
        m.png("extra-close");
    }

    #[test]
    fn display_spacing_maps_columns() {
        // `(* (+ 1 2)3)`: cursor after `3` (index 11) is at display col 12.
        let h = [];
        let mut v = mk_view(&h, "(* (+ 1 2)3)");
        v.cursor = 10;
        let m = draw(&v, &DeviceStatus::default());
        // The extra space sits at col 9+1: cursor index 10 (`3`) is display col 11.
        assert!(
            (66..71).all(|x| m.at(x, 21)) && m.count(0, 21, 128, 22) == 5,
            "underline under col 11, after the inserted space"
        );
        let mut v2 = v;
        v2.cursor = 9; // on `)` -> col 9
        let m = draw(&v2, &DeviceStatus::default());
        assert!((54..59).all(|x| m.at(x, 21)) && m.count(0, 21, 128, 22) == 5);
    }

    #[test]
    fn underline_cursor_is_always_visible() {
        let st = DeviceStatus::default();
        // Exactly the 5 pixels x0..x0+5 of row 21 are lit, nothing else on that row.
        let only_underline =
            |m: &Mem, x0: u32| (x0..x0 + 5).all(|x| m.at(x, 21)) && m.count(0, 21, 128, 22) == 5;
        // Under a plain cell.
        let mut v = mk_view(&[], "ab");
        v.cursor = 1;
        assert!(only_underline(&draw(&v, &st), 6));
        // At col 0.
        v.cursor = 0;
        assert!(only_underline(&draw(&v, &st), 0));
        // At the end (blank cell after the text).
        v.cursor = 2;
        assert!(only_underline(&draw(&v, &st), 12));
        // Under an inverted cell: the block is untouched, the line is below it.
        let mut v = mk_view(&[], "(a)");
        v.match_pos = Some(0);
        v.cursor = 0;
        let m = draw(&v, &st);
        assert!(only_underline(&m, 0));
        assert!(m.cell(1, 0) >= 30, "block intact");
        // After an inverted cell (cursor at the end, `)` inverted).
        v.cursor = 3;
        let m = draw(&v, &st);
        assert!(only_underline(&m, 18));
        assert!(m.cell(1, 2) >= 30);
        // Between two inverted cells.
        let mut v = mk_view(&[], "()");
        v.match_pos = Some(0);
        v.cursor = 1;
        let m = draw(&v, &st);
        assert!(only_underline(&m, 6));
        m.png("underline-between-inverted");
        let mut v = mk_view(&[], "(+ 1 2)");
        v.match_pos = Some(6);
        v.cursor = 7;
        draw(&v, &st).png("bar-after-inverted");
        // No glyph or line-2 text touches row 21: a busy view with no cursor leaves it blank.
        let e = entry("(* 99 (g y))", Ok("9999999999999999999999999999"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        v.approx = true;
        assert_eq!(draw(&v, &st).count(0, 21, 128, 22), 0);
        // Short display (no spare row): fallback to the cell's bottom row.
        let mut v = mk_view(&[], "ab");
        v.cursor = 1;
        let mut m = Mem::new(128, 21);
        render(&v, &st, &mut m).unwrap();
        assert!((6..11).all(|x| m.at(x, 20)));
    }

    #[test]
    fn pair_is_inverted_not_cursor_guess() {
        let st = DeviceStatus::default();
        let mut v = mk_view(&[], "(+ 1 (* 2 3))");
        v.match_pos = Some(5);
        v.cursor = 3; // nowhere near a paren
        let m = draw(&v, &st);
        assert!(m.at(5 * 6, 11) && m.at(5 * 6 + 4, 20), "match");
        assert!(m.at(11 * 6, 11) && m.at(11 * 6 + 4, 20), "partner");
        assert!(!m.at(12 * 6, 11) && !m.at(0, 11), "others plain");
        assert_eq!(partner("(a (b) c)", 0), Some(8));
        assert_eq!(partner("(a (b) c)", 8), Some(0));
        assert_eq!(partner("(a (b) c)", 5), Some(3));
        assert_eq!(partner("(a", 0), None);
        assert_eq!(partner("a)", 1), None);
        assert_eq!(partner("a", 0), None);
        // No partner: only match_pos.
        let mut v = mk_view(&[], "(a");
        v.match_pos = Some(0);
        let m = draw(&v, &st);
        assert!(m.at(0, 11) && !m.at(6, 11));
    }

    fn cell_pixels(m: &Mem, col: u32) -> Vec<bool> {
        (11..21)
            .flat_map(|y| (col * 6..col * 6 + 6).map(move |x| (x, y)))
            .map(|(x, y)| m.at(x, y))
            .collect()
    }

    #[test]
    fn division_sign_and_ellipsis_are_not_question_marks() {
        let st = DeviceStatus::default();
        let q = draw(&mk_view(&[], "?"), &st);
        for ch in ["÷", "×", "…"] {
            let m = draw(&mk_view(&[], ch), &st);
            assert_ne!(cell_pixels(&m, 0), cell_pixels(&q, 0), "{ch} renders as ?");
            assert!(cell_pixels(&m, 0).iter().any(|&p| p), "{ch} is blank");
        }
        draw(&mk_view(&[], "(÷ 1 3) × 0.333…"), &st).png("div-times-ellipsis");
        // Same in line 2.
        let e = entry("(/ 1 0)", Err("eval error: ÷ by zero"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Error(&e);
        assert_eq!(screen_text(&v).1, "÷ by zero");
        let m = draw(&v, &st);
        let q = entry("x", Err("eval error: ? by zero"));
        v.shown = Shown::Error(&q);
        assert_ne!(m.px, draw(&v, &st).px);
    }

    #[test]
    fn live_extra_close_and_history_browsing_and_off_text() {
        // A: live hint.
        let mut v = mk_view(&[], "1 + 2)");
        v.hint = Some(Hint::ExtraClose(5));
        assert_eq!(
            screen_text(&v),
            ("1 + 2)".to_string(), "extra )".to_string())
        );
        // B: history browsing with an empty buffer.
        let h = [
            entry("(+ 1 2)", Ok("3")),
            entry("(foo)", Err("eval error: Unable to resolve symbol: foo")),
            entry("(* 99999999999 99999999999)", Ok("9999999999800000000001N")),
        ];
        let mut v = mk_view(&h, "");
        v.history_pos = Some(0);
        assert_eq!(screen_text(&v), ("(+ 1 2)".to_string(), "3".to_string()));
        v.history_pos = Some(1);
        assert_eq!(
            screen_text(&v),
            (
                "(foo)".to_string(),
                "Unable to resolve symbol: foo".to_string()
            )
        );
        v.history_pos = Some(2);
        assert_eq!(screen_text(&v).1, "9999999999800000000001");
        v.history_pos = Some(77); // out of range: falls back to shown
        assert_eq!(screen_text(&v), (String::new(), String::new()));
        // No cursor while browsing.
        v.history_pos = Some(0);
        let m = draw(&v, &DeviceStatus::default());
        assert_eq!(m.cell(1, 7), 0);
        assert!(m.count(0, 11, 128, 21) > 0 && m.count(0, 22, 128, 32) > 0);
        // A non-empty buffer ignores history_pos.
        let mut v = mk_view(&h, "7");
        v.history_pos = Some(0);
        assert_eq!(screen_text(&v), ("7".to_string(), String::new()));
        // off: empty text.
        let mut v = mk_view(&h, "7");
        v.shown = Shown::Result(&h[0]);
        v.off = true;
        assert_eq!(screen_text(&v), (String::new(), String::new()));
    }

    #[test]
    fn four_kb_buffer_renders() {
        let big: String = core::iter::repeat_n("(a)b ", 820).collect();
        let mut v = mk_view(&[], &big);
        v.match_pos = Some(0);
        v.cursor = 2000;
        let m = draw(&v, &DeviceStatus::default());
        assert!(m.count(0, 11, 128, 21) > 0);
        assert_eq!(screen_text(&v).0.chars().count(), 820 * 6 - 0);
    }

    #[test]
    fn empty_buffer_shows_entry_input_without_cursor() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[0]);
        let m = draw(&v, &DeviceStatus::default());
        assert!(m.count(0, 11, 42, 21) > 0);
        // No cursor bar at col 7 (end of text) and no inversion at cell 0.
        assert_eq!(m.cell(1, 7), 0);
        assert!(!m.at(0, 11));
        // Result right-aligned in the last cell.
        assert!(m.cell(2, 20) > 0 && m.cell(2, 19) == 0);
        m.png("result-3");
    }

    #[test]
    fn empty_buffer_nothing_shows_only_cursor() {
        let h = [];
        let v = mk_view(&h, "");
        let m = draw(&v, &DeviceStatus::default());
        assert_eq!(m.count(0, 0, 128, 32), 5, "one 5-px underline");
    }

    #[test]
    fn long_result_scroll_with_arrows() {
        let h = [];
        let big = entry("(fact 30)", Ok(FACT));
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&big);
        let st = DeviceStatus::default();
        let line2 = |m: &Mem, col: u32, g: Glyph, dx: u32| {
            (0..g.w).all(|x| {
                (0..g.height())
                    .all(|y| m.at(col * 6 + dx + x as u32, 23 + y as u32) == g.is_set(x, y))
            })
        };
        let m0 = draw(&v, &st);
        assert!(line2(&m0, 20, glyphs::MORE_RIGHT, 0));
        assert!(!line2(&m0, 0, glyphs::MORE_LEFT, 1));
        m0.png("bignum-37-scroll0");
        v.result_scroll = 7;
        let m1 = draw(&v, &st);
        assert!(line2(&m1, 0, glyphs::MORE_LEFT, 1) && line2(&m1, 20, glyphs::MORE_RIGHT, 0));
        assert_ne!(m0.px, m1.px);
        // Scroll past the end clamps to the last window: only the left arrow.
        v.result_scroll = 999;
        let m2 = draw(&v, &st);
        assert!(line2(&m2, 0, glyphs::MORE_LEFT, 1) && !line2(&m2, 20, glyphs::MORE_RIGHT, 0));
        m2.png("bignum-37-scroll-end");
        v.view_mode = ViewMode::Scientific;
        v.result_scroll = 0;
        let m3 = draw(&v, &st);
        assert!(
            !line2(&m3, 20, glyphs::MORE_RIGHT, 0),
            "scientific fits 21 cols"
        );
        m3.png("bignum-scientific");
    }

    #[test]
    fn thirty_seven_char_bignum_is_just_text() {
        let digits = "1234567890123456789012345678901234567"; // 37
        assert_eq!(digits.len(), 37);
        let e = entry("x", Ok(digits));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        assert_eq!(screen_text(&v).1, digits);
        v.view_mode = ViewMode::Scientific;
        assert_eq!(screen_text(&v).1, "1.2345678901234568E36");
    }

    fn line2_of(value: &str, mode: ViewMode) -> String {
        let e = entry("x", Ok(value));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        v.view_mode = mode;
        screen_text(&v).1
    }

    #[test]
    fn decimal_and_scientific_do_not_touch_exact_or_errors() {
        let e = entry("(/ 1 0)", Err("eval error: ÷ by zero"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Error(&e);
        for m in [ViewMode::Exact, ViewMode::Decimal, ViewMode::Scientific] {
            v.view_mode = m;
            assert_eq!(screen_text(&v).1, "÷ by zero");
        }
    }

    #[test]
    fn new_hints_via_screen_text() {
        let mut v = mk_view(&[], "(+ 1/");
        v.shown = Shown::Hint(Hint::FractionsNeedWhole);
        assert_eq!(screen_text(&v).1, "fractions need whole numbers");
        v.shown = Shown::Hint(Hint::FractionNeedsDenominator);
        assert_eq!(screen_text(&v).1, "fraction needs a denominator");
        v.shown = Shown::Hint(Hint::TooLong);
        assert_eq!(screen_text(&v).1, "too long");
        // 29 columns: scrolls with arrows instead of panicking.
        v.shown = Shown::Hint(Hint::FractionsNeedWhole);
        let m = draw(&v, &DeviceStatus::default());
        assert!(m.count(0, 22, 128, 32) > 0);
        draw(&v, &DeviceStatus::default()).png("hint-fractions");
    }

    #[test]
    fn long_hint_honours_result_scroll_like_a_result() {
        let st = DeviceStatus::default();
        let mut v = mk_view(&[], "(+ 1/");
        v.shown = Shown::Hint(Hint::FractionNeedsDenominator); // 28 columns
        let line2 = |m: &Mem, col: u32, g: Glyph, dx: u32| {
            (0..g.w).all(|x| {
                (0..g.height())
                    .all(|y| m.at(col * 6 + dx + x as u32, 23 + y as u32) == g.is_set(x, y))
            })
        };
        let m0 = draw(&v, &st);
        assert!(line2(&m0, 20, glyphs::MORE_RIGHT, 0));
        assert!(!line2(&m0, 0, glyphs::MORE_LEFT, 1));
        v.result_scroll = 4;
        let m1 = draw(&v, &st);
        assert!(line2(&m1, 0, glyphs::MORE_LEFT, 1) && line2(&m1, 20, glyphs::MORE_RIGHT, 0));
        assert_ne!(m0.px, m1.px);
        v.result_scroll = 99; // clamps to the last window
        let m2 = draw(&v, &st);
        assert!(line2(&m2, 0, glyphs::MORE_LEFT, 1) && !line2(&m2, 20, glyphs::MORE_RIGHT, 0));
    }

    #[test]
    fn screen_line2_uses_the_views_module() {
        assert_eq!(line2_of("1/3", ViewMode::Decimal), "0.333333333333…");
        assert_eq!(line2_of("-2/3", ViewMode::Decimal), "-0.666666666666…");
        assert_eq!(line2_of("1/4", ViewMode::Exact), "1/4");
        assert_eq!(
            line2_of("1204400000000000000000000", ViewMode::Scientific),
            "1.2044E24"
        );
        assert_eq!(line2_of("0.005", ViewMode::Scientific), "5E-3");
        assert_eq!(line2_of("-450", ViewMode::Scientific), "-4.5E2");
        assert_eq!(line2_of("7", ViewMode::Decimal), "7");
    }

    #[test]
    fn approx_glyph_follows_view_approx_only() {
        let st = DeviceStatus::default();
        let e = entry("x", Ok("1/3"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        for mode in [ViewMode::Exact, ViewMode::Decimal, ViewMode::Scientific] {
            v.view_mode = mode;
            v.approx = false;
            assert_eq!(lit_in_strip(&draw(&v, &st)), 0, "{mode:?} approx off");
            v.approx = true;
            assert!(lit_in_strip(&draw(&v, &st)) > 0, "{mode:?} approx on");
        }
    }

    #[test]
    fn cue_inverts_status_strip_only() {
        let st = DeviceStatus {
            battery_low: true,
            charging: true,
        };
        let e = entry("(+ 1 2)", Ok("1/3"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        v.shift = true;
        v.depth = 1;
        v.approx = true;
        v.memory_nonzero = Some(true);
        let plain = draw(&v, &st);
        v.cue = true;
        let cued = draw(&v, &st);
        // Everything below the strip is identical.
        for y in 9..32 {
            for x in 0..128 {
                assert_eq!(plain.at(x, y), cued.at(x, y), "pixel {x},{y}");
            }
        }
        // The strip is exactly inverted: every pixel differs.
        for y in 0..9 {
            for x in 0..128 {
                assert_ne!(plain.at(x, y), cued.at(x, y), "strip pixel {x},{y}");
            }
        }
        // Even with an empty strip the band is lit; cue off again restores it.
        let mut v = mk_view(&[], "");
        v.cue = true;
        let m = draw(&v, &DeviceStatus::default());
        assert_eq!(m.count(0, 0, 128, 9), 128 * 9);
        v.cue = false;
        assert_eq!(draw(&v, &DeviceStatus::default()).count(0, 0, 128, 9), 0);
        // off wins over cue.
        v.cue = true;
        v.off = true;
        assert_eq!(draw(&v, &DeviceStatus::default()).count(0, 0, 128, 32), 0);
        let mut v = mk_view(&[], "(+ 1 2)");
        v.cue = true;
        v.approx = true;
        v.depth = 2;
        draw(&v, &st).png("cue-inverted");
    }

    #[test]
    fn long_decimal_view_scrolls_on_line2() {
        let st = DeviceStatus::default();
        let e = entry("x", Ok("1000000000000000000000000000001/3"));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(&e);
        v.view_mode = ViewMode::Decimal;
        let full = screen_text(&v).1;
        assert_eq!(full, "333333333333333333333333333333…");
        assert!(full.chars().count() > 21);
        let m0 = draw(&v, &st);
        v.result_scroll = 5;
        let m1 = draw(&v, &st);
        assert_ne!(m0.px, m1.px);
        v.result_scroll = 999;
        let m2 = draw(&v, &st);
        // Scrolled to the end: the `…` sits in the last cell and no right arrow is drawn.
        assert!(m2.cell(2, 20) > 0);
        assert!(m2.count(0, 22, 6, 32) > 0, "left arrow");
        m2.png("long-decimal-scroll-end");
        draw(&mk_view_result("1/3", ViewMode::Decimal), &st).png("decimal-1-3");
        draw(
            &mk_view_result("1204400000000000000000000", ViewMode::Scientific),
            &st,
        )
        .png("scientific-1-2044E24");
    }

    fn mk_view_result(value: &str, mode: ViewMode) -> View<'static> {
        let e: &'static Entry =
            alloc::boxed::Box::leak(alloc::boxed::Box::new(entry("x", Ok(value))));
        let mut v = mk_view(&[], "");
        v.shown = Shown::Result(e);
        v.view_mode = mode;
        v.approx = mode == ViewMode::Decimal;
        v
    }

    #[test]
    fn render_is_deterministic() {
        let h = [entry("(fact 30)", Ok(FACT))];
        let mut v = mk_view(&h, "(+ 1 (* 2 3))");
        v.match_pos = Some(5);
        v.shift = true;
        v.depth = 1;
        let st = DeviceStatus {
            battery_low: true,
            charging: true,
        };
        assert_eq!(draw(&v, &st).px, draw(&v, &st).px);
        draw(&v, &st).png("full-status");
    }

    // ---- shell rendering (T7) ----

    /// Compare against tests/goldens/<name>.png (1x, RGB, lit = white); `REGEN_APPS_GOLDENS=1`
    /// rewrites. A 4x preview always goes to `temp_dir()/calc-device-previews` for eyeballing.
    fn golden(name: &str, m: &Mem) {
        m.png(name);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tests")
            .join("goldens")
            .join(std::format!("{name}.png"));
        let mut img = image::RgbImage::new(m.w, m.h);
        for y in 0..m.h {
            for x in 0..m.w {
                let v = if m.at(x, y) { 255 } else { 0 };
                img.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        if std::env::var_os("REGEN_APPS_GOLDENS").is_some() {
            img.save(&path).unwrap();
        }
        let want = image::open(&path)
            .unwrap_or_else(|e| panic!("{}: {e} (REGEN_APPS_GOLDENS=1)", path.display()))
            .to_rgb8();
        assert_eq!(want, img, "{name}");
    }

    fn shell(v: &ShellView<'_>) -> Mem {
        let mut m = Mem::new(128, 32);
        render_shell_status(v, &StatusView::default(), &mut m).unwrap();
        m
    }

    fn menu(focus: usize, motion: ListMotion) -> ShellView<'static> {
        ShellView::Menu(MenuView {
            items: vec!["Calculator", "Preferences", "About"],
            focus,
            motion,
            hold_charge: None,
            line_style: LineStyle::WideDash,
            side: Side::Right,
        })
    }

    fn fx(px: i16) -> Fx {
        px * 16
    }

    fn about(page: u8, l0: &str, l1: &str) -> ShellView<'static> {
        ShellView::App {
            view: AppView::About(AboutView {
                title: "(about)",
                page,
                pages: 6,
                lines: [l0.to_string(), l1.to_string()],
            }),
            hold_charge: None,
            press_sink: 0,
        }
    }

    fn prefs(level: PrefsLevel, focus: usize, style: LineStyle) -> ShellView<'static> {
        ShellView::App {
            view: AppView::Prefs(PrefsView {
                level,
                labels: if level == PrefsLevel::Settings {
                    vec![
                        "Menu Line Style",
                        "Auto Off",
                        "Sound",
                        "Volume",
                        "Key sounds",
                    ]
                } else {
                    vec![]
                },
                count: if level == PrefsLevel::Settings { 5 } else { 4 },
                focus,
                focused_style: style,
                saved_style: LineStyle::WideDash,
                motion: ListMotion::default(),
                option_labels: vec![],
                saved_option: LineStyle::WideDash.index() as usize,
                side: Side::Right,
            }),
            hold_charge: None,
            press_sink: 0,
        }
    }

    /// Design art, "Menu Line Style" (rows 1-4, row 4 is two rows).
    #[test]
    fn line_patterns_match_the_design_art() {
        let art: [(LineStyle, [&str; 2]); 4] = [
            (
                LineStyle::WideDash,
                ["######..######..######..######..", ""],
            ),
            (LineStyle::Solid, ["################################", ""]),
            (
                LineStyle::MediumDash,
                ["####....####....####....####....", ""],
            ),
            (
                LineStyle::Wavy,
                [
                    "#.#.#.#.#.#.#.#.#.#.#.#.#.#.#.#.",
                    ".#.#.#.#.#.#.#.#.#.#.#.#.#.#.#.#",
                ],
            ),
        ];
        for (style, rows) in art {
            let mut m = Mem::new(32, 4);
            draw_line_pattern(&mut m, 0, 1, 32, style.pattern()).unwrap();
            for (r, want) in rows.iter().enumerate() {
                let got: String = (0..32)
                    .map(|x| if m.at(x, 1 + r as u32) { '#' } else { '.' })
                    .collect();
                if want.is_empty() {
                    assert_eq!(got, ".".repeat(32), "{style:?} row {r} blank");
                } else {
                    assert_eq!(&got, want, "{style:?} row {r}");
                }
            }
            assert_eq!(m.count(0, 0, 32, 1), 0);
            assert_eq!(m.count(0, 3, 32, 4), 0);
        }
    }

    #[test]
    fn idle_calculator_shell_is_the_old_render() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[0]);
        let a = draw(&v, &DeviceStatus::default());
        let s = ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: None,
            press_sink: 0,
        };
        assert_eq!(a.px, shell(&s).px);
    }

    #[test]
    fn press_sink_and_hold_charge_overlays() {
        let v = mk_view(&[], "(+ 1 2)");
        let plain = draw(&v, &DeviceStatus::default());
        let sunk = shell(&ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: None,
            press_sink: fx(1),
        });
        for y in 1..32 {
            for x in 0..128 {
                assert_eq!(sunk.at(x, y), plain.at(x, y - 1), "{x},{y}");
            }
        }
        let v = mk_view(&[], "(+ 1 2)");
        let early = shell(&ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: Some(0),
            press_sink: 0,
        });
        let v = mk_view(&[], "(+ 1 2)");
        let late = shell(&ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: Some(HOLD_CHARGE_FRAMES - 1),
            press_sink: 0,
        });
        golden("apps-hold-charge-early", &early);
        golden("apps-hold-charge-closed", &late);
        // Closed: the parens only add pixels (the text under them stays), and the right paren
        // sits just after the 7-column text and the cursor cell (x 48..54).
        let base = shell(&ShellView::App {
            view: AppView::Calculator(mk_view(&[], "(+ 1 2)")),
            hold_charge: None,
            press_sink: 0,
        });
        for y in 0..32 {
            for x in 0..128 {
                assert!(!base.at(x, y) || late.at(x, y), "erased {x},{y}");
            }
        }
        assert!(late.count(48, 11, 54, 21) > base.count(48, 11, 54, 21));
    }

    #[test]
    fn off_shell_is_blank_even_with_overlays() {
        let mut v = mk_view(&[], "(+ 1 2)");
        v.off = true;
        let m = shell(&ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: Some(3),
            press_sink: fx(1),
        });
        assert_eq!(m.count(0, 0, 128, 32), 0);
    }

    #[test]
    fn menu_goldens() {
        let rest = ListMotion::default();
        golden("apps-menu-calculator", &shell(&menu(0, rest)));
        golden("apps-menu-preferences", &shell(&menu(1, rest)));
        golden("apps-menu-about", &shell(&menu(2, rest)));
        let pull = |end: End, p: i16, push: i16| ListMotion {
            list_dy: fx(push),
            bumper: Some((end, fx(p))),
            ..ListMotion::default()
        };
        golden(
            "apps-bumper-top-mid-pull",
            &shell(&menu(0, pull(End::Top, 6, 6))),
        );
        golden(
            "apps-bumper-top-full-pull",
            &shell(&menu(0, pull(End::Top, 12, 12))),
        );
        golden(
            "apps-bumper-bottom-mid-pull",
            &shell(&menu(2, pull(End::Bottom, 6, -6))),
        );
        golden(
            "apps-bumper-bottom-full-pull",
            &shell(&menu(2, pull(End::Bottom, 12, -12))),
        );
        // Needle at full dart: `NEEDLE_REACH_PX` right of rest, the peak the shell passes to
        // `NeedleDrop::start` (the rest gap minus 1 px).
        let dart = ListMotion {
            needle_x: fx(NEEDLE_REACH_PX),
            ..ListMotion::default()
        };
        golden("apps-menu-needle-dart", &shell(&menu(1, dart)));
        let sink = ListMotion {
            press_sink: fx(1),
            ..ListMotion::default()
        };
        golden("apps-menu-press-sink", &shell(&menu(1, sink)));
        // Mid-glide between two focus positions.
        let glide = ListMotion {
            list_dy: fx(-8),
            ..ListMotion::default()
        };
        golden("apps-menu-glide", &shell(&menu(1, glide)));
        let ShellView::Menu(mut mv) = menu(1, rest) else {
            unreachable!()
        };
        mv.hold_charge = Some(HOLD_CHARGE_FRAMES - 1);
        golden(
            "apps-menu-hold-charge",
            &shell(&ShellView::Menu(mv.clone())),
        );
        mv.hold_charge = Some(4);
        golden("apps-menu-hold-charge-mid", &shell(&ShellView::Menu(mv)));
    }

    #[test]
    fn menu_rows_are_clipped_and_inset() {
        let m = shell(&menu(1, ListMotion::default()));
        // Focused row text at y 11-20 begins at x = 8; `>` in the first cell.
        assert!(m.count(0, 11, 6, 21) > 0, "cursor");
        assert!(m.count(8, 11, 14, 21) > 0, "name");
        // The neighbours show only the half the screen leaves them.
        assert!(m.count(0, 0, 128, 6) > 0 && m.count(0, 26, 128, 32) > 0);
        assert_eq!(m.count(0, 6, 128, 11) + m.count(0, 21, 128, 26), 0);
    }

    #[test]
    fn about_and_prefs_goldens() {
        golden(
            "apps-about-page1",
            &shell(&about(0, "Pocket Calculator", "SN 00001234")),
        );
        golden(
            "apps-about-page2",
            &shell(&about(1, "fw 0.3.0 a1b2c3d", "clojure 0.1")),
        );
        golden(
            "apps-prefs-settings",
            &shell(&prefs(PrefsLevel::Settings, 0, LineStyle::WideDash)),
        );
        for (i, (n, s)) in [
            ("widedash", LineStyle::WideDash),
            ("solid", LineStyle::Solid),
            ("mediumdash", LineStyle::MediumDash),
            ("wavy", LineStyle::Wavy),
        ]
        .into_iter()
        .enumerate()
        {
            golden(
                &std::format!("apps-prefs-options-{n}"),
                &shell(&prefs(PrefsLevel::Options, i, s)),
            );
        }
        let mut s = prefs(PrefsLevel::Options, 1, LineStyle::WideDash);
        if let ShellView::App {
            view: AppView::Prefs(v),
            ..
        } = &mut s
        {
            v.option_labels = vec!["2 min", "3 min", "5 min", "10 min", "15 min"];
            v.count = 5;
            v.saved_option = 0;
        }
        golden("apps-prefs-auto-off-options", &shell(&s));
    }

    #[test]
    fn transition_dithers_between_views() {
        let tv = |frame| ShellView::Transition {
            kind: calc_core::view::TransitionKind::Launch,
            frame,
            frames: 8,
            from: alloc::boxed::Box::new(menu(0, ListMotion::default())),
            to: alloc::boxed::Box::new(about(0, "Pocket Calculator", "SN 00001234")),
        };
        let from = shell(&menu(0, ListMotion::default()));
        let to = shell(&about(0, "Pocket Calculator", "SN 00001234"));
        assert_eq!(shell(&tv(0)).px, from.px);
        assert_eq!(shell(&tv(8)).px, to.px);
        let mid = shell(&tv(4));
        assert_ne!(mid.px, from.px);
        assert_ne!(mid.px, to.px);
        golden("apps-transition-mid", &mid);
    }

    #[test]
    fn odd_sizes_do_not_panic() {
        let h = [entry("(fact 30)", Ok(FACT))];
        let mut v = mk_view(&h, long_buffer().leak());
        v.cursor = 33;
        v.match_pos = Some(2);
        v.hint = Some(Hint::ExtraClose(500));
        v.shown = Shown::Result(&h[0]);
        v.depth = i32::MIN;
        for (w, hh) in [
            (0, 0),
            (1, 1),
            (5, 5),
            (6, 10),
            (12, 20),
            (18, 32),
            (24, 32),
            (128, 10),
            (160, 68),
            (300, 100),
        ] {
            let mut m = Mem::new(w, hh);
            render(
                &v,
                &DeviceStatus {
                    battery_low: true,
                    charging: true,
                },
                &mut m,
            )
            .unwrap();
        }
        // cursor beyond the buffer, empty fields
        let mut v = mk_view(&[], "ab");
        v.cursor = 99;
        let mut m = Mem::new(128, 32);
        render(&v, &DeviceStatus::default(), &mut m).unwrap();
    }

    // ---- boot and power animations (§16) ----

    use calc_core::view::{BatteryView, PowerAnim};

    fn bat(step: BatteryStep, charging: bool, low: bool, blink_on: bool) -> Option<BatteryView> {
        Some(BatteryView {
            step,
            charging,
            low,
            blink_on,
        })
    }

    fn anim(kind: PowerAnimKind, frame: u8) -> Option<PowerAnim> {
        let frames = if kind == PowerAnimKind::Full {
            motion::FULL_FRAMES
        } else {
            motion::PLUG_FRAMES
        };
        Some(PowerAnim {
            kind,
            frame,
            frames,
        })
    }

    fn calc_shell<'a>(h: &'a [Entry]) -> ShellView<'a> {
        let mut v = mk_view(h, "");
        v.shown = Shown::Result(&h[0]);
        ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: None,
            press_sink: 0,
        }
    }

    fn with_status(v: &ShellView<'_>, s: StatusView) -> Mem {
        let mut m = Mem::new(128, 32);
        render_shell_status(v, &s, &mut m).unwrap();
        m
    }

    #[test]
    fn every_anim_frame_up_to_255_draws_without_panicking() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let s = calc_shell(&h);
        for kind in [
            PowerAnimKind::PlugIn,
            PowerAnimKind::Full,
            PowerAnimKind::Unplug,
        ] {
            for frame in 0..=255u8 {
                let st = StatusView {
                    text_size: TextSize::Default,
                    battery: bat(BatteryStep::Mid, true, false, true),
                    power_anim: Some(PowerAnim {
                        kind,
                        frame,
                        frames: motion::PLUG_FRAMES,
                    }),
                    sound_toast: None,
                    save_notice: None,
                    dark: false,
                };
                let _ = with_status(&s, st);
            }
        }
    }

    #[test]
    fn an_app_draw_list_owns_the_whole_screen() {
        // CADR-0078: no status strip over an app's draw list, even with a battery and a power
        // animation; the Calculator still gets it.
        let blank = [DrawCmd::Clear];
        let app = ShellView::App {
            view: AppView::Draw(&blank),
            hold_charge: None,
            press_sink: 0,
        };
        let st = || StatusView {
            text_size: TextSize::Default,
            battery: bat(BatteryStep::Mid, true, false, true),
            power_anim: Some(PowerAnim {
                kind: PowerAnimKind::PlugIn,
                frame: 3,
                frames: motion::PLUG_FRAMES,
            }),
            sound_toast: None,
            save_notice: None,
            dark: false,
        };
        let m = with_status(&app, st());
        assert!(
            m.count(0, 0, 128, 32) == 0,
            "a cleared app screen stays clear"
        );
        let h = [entry("(+ 1 2)", Ok("3"))];
        let calc = with_status(&calc_shell(&h), st());
        assert!(
            calc.count(0, 0, 128, 9) > 0,
            "the Calculator keeps its strip"
        );
        // Nor while the app dithers in or out: a transition to or from it is clear too.
        let launch = ShellView::Transition {
            kind: calc_core::view::TransitionKind::Launch,
            frame: 3,
            frames: 8,
            from: alloc::boxed::Box::new(app.clone()),
            to: alloc::boxed::Box::new(app.clone()),
        };
        let m = with_status(&launch, st());
        assert_eq!(m.count(0, 0, 128, 32), 0, "no strip during the transition");
    }

    #[test]
    fn boot_frames_ignore_the_battery() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        for frame in 0..=motion::BOOT_FRAMES {
            let v = boot_view(frame, &to);
            let st = StatusView {
                text_size: TextSize::Default,
                battery: bat(BatteryStep::Full, true, false, true),
                power_anim: Some(anim(PowerAnimKind::PlugIn, 1).unwrap()),
                sound_toast: None,
                save_notice: None,
                dark: false,
            };
            assert_eq!(
                shell(&v).px,
                with_status(&v, st).px,
                "boot frame {frame} with a battery"
            );
        }
    }

    /// The same list drawn for the left wheel.
    fn left(v: ShellView<'static>) -> ShellView<'static> {
        match v {
            ShellView::Menu(mut m) => {
                m.side = Side::Left;
                ShellView::Menu(m)
            }
            ShellView::App {
                view: AppView::Prefs(mut p),
                hold_charge,
                press_sink,
            } => {
                p.side = Side::Left;
                ShellView::App {
                    view: AppView::Prefs(p),
                    hold_charge,
                    press_sink,
                }
            }
            _ => panic!("no wheel list"),
        }
    }

    #[test]
    fn left_hand_lists_goldens() {
        let rest = ListMotion::default();
        let dart = ListMotion {
            needle_x: fx(2),
            ..rest
        };
        golden("left-menu", &shell(&left(menu(1, rest))));
        golden("left-menu-needle-dart", &shell(&left(menu(1, dart))));
        golden(
            "left-menu-top-64",
            &shell_sized(&left(menu(0, rest)), 128, 64),
        );
        let ShellView::Menu(mut m) = left(menu(1, rest)) else {
            unreachable!()
        };
        m.hold_charge = Some(4);
        golden("left-menu-hold-charge", &shell(&ShellView::Menu(m)));
        for (name, level, focus) in [
            ("left-prefs-settings-64", PrefsLevel::Settings, 2),
            ("left-prefs-options-64", PrefsLevel::Options, 1),
        ] {
            let v = left(prefs(level, focus, LineStyle::ALL[1]));
            golden(name, &shell_sized(&v, 128, 64));
        }
    }

    #[test]
    fn the_left_list_is_the_mirror_of_the_right_one() {
        // Rows that are lines mirror pixel for pixel: the Options rows and the bumpers. The needle
        // is the one glyph, so its column is left out (and checked on its own).
        for (w, h) in [(128u32, 32u32), (128, 64), (200, 64)] {
            for focus in 0..LineStyle::ALL.len() {
                for style in LineStyle::ALL {
                    let v = prefs(PrefsLevel::Options, focus, style);
                    let r = shell_sized(&v, w, h);
                    let l = shell_sized(&left(v), w, h);
                    for y in 0..h {
                        for x in X_NAME as u32..w {
                            assert_eq!(
                                r.at(x, y),
                                l.at(w - 1 - x, y),
                                "{w}x{h} focus {focus} at {x},{y}"
                            );
                        }
                    }
                    assert!(
                        l.count(w - CHAR_W, 0, w, h) > 0,
                        "the needle is on the right"
                    );
                    assert_eq!(
                        l.count(0, 0, X_NAME as u32, h),
                        0,
                        "nothing on the left edge"
                    );
                }
            }
        }
        // Text rows keep their reading order and end where the mirrored row begins.
        let r = shell_sized(&menu(1, ListMotion::default()), 128, 64);
        let l = shell_sized(&left(menu(1, ListMotion::default())), 128, 64);
        let w = "Preferences".len() as i32 * CHAR_W as i32;
        let lx = 128 - X_NAME - w;
        let focus_y = (0..64)
            .find(|&y| (0..CHAR_W).any(|x| r.at(x, y)))
            .expect("a needle row");
        for y in focus_y.saturating_sub(2)..focus_y + 8 {
            for c in 0..w {
                assert_eq!(
                    r.at((X_NAME + c) as u32, y),
                    l.at((lx + c) as u32, y),
                    "column {c} row {y}"
                );
            }
        }
    }

    #[test]
    fn preferences_labels_stay_out_of_the_battery_lane() {
        assert!(X_NAME + LABEL_COLS as i32 * CHAR_W as i32 <= BATTERY_LANE_X);
    }

    #[test]
    fn no_battery_changes_nothing() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let s = calc_shell(&h);
        let old = shell(&s);
        assert_eq!(old.px, with_status(&s, StatusView::default()).px);
        // An animation without a battery is dropped too (no power information at all).
        let a = StatusView {
            text_size: TextSize::Default,
            battery: None,
            power_anim: anim(PowerAnimKind::PlugIn, 2),
            sound_toast: None,
            save_notice: None,
            dark: false,
        };
        assert_eq!(old.px, with_status(&s, a).px);
        for v in [menu(0, ListMotion::default()), about(0, "a", "b")] {
            assert_eq!(shell(&v).px, with_status(&v, StatusView::default()).px);
        }
    }

    /// The dark theme inverts the Calculator and the menu screens, never an app's, and never off.
    #[test]
    fn dark_inverts_the_system_screens_and_no_app() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let dark = StatusView {
            dark: true,
            battery: bat(BatteryStep::Low, false, true, true),
            ..StatusView::default()
        };
        let light = StatusView {
            dark: false,
            ..dark
        };
        let inverted = |m: &Mem| m.px.iter().map(|p| !p).collect::<Vec<_>>();
        for v in [
            calc_shell(&h),
            menu(1, ListMotion::default()),
            about(0, "a", "b"),
        ] {
            assert_eq!(with_status(&v, dark).px, inverted(&with_status(&v, light)));
            let toast = |s: StatusView| StatusView {
                sound_toast: Some(SoundToast::Muted),
                ..s
            };
            assert_eq!(
                with_status(&v, toast(dark)).px,
                inverted(&with_status(&v, toast(light)))
            );
        }
        let game = || ShellView::App {
            view: AppView::Draw(&[]),
            hold_charge: None,
            press_sink: 0,
        };
        assert_eq!(
            with_status(&game(), dark).px,
            with_status(&game(), light).px
        );
        // A transition to the menu is inverted whole; from the menu to a game, only the menu is.
        let fade = |from, to, frame| ShellView::Transition {
            kind: calc_core::view::TransitionKind::Open,
            frame,
            frames: 4,
            from: std::boxed::Box::new(from),
            to: std::boxed::Box::new(to),
        };
        let m = || menu(0, ListMotion::default());
        let v = fade(calc_shell(&h), m(), 2);
        assert_eq!(with_status(&v, dark).px, inverted(&with_status(&v, light)));
        assert_eq!(
            with_status(&fade(m(), game(), 0), dark).px,
            with_status(&m(), dark).px
        );
        assert_eq!(
            with_status(&fade(m(), game(), 4), dark).px,
            with_status(&game(), light).px
        );
        let boot = ShellView::Boot {
            frame: 2,
            frames: 26,
            name: "Pocket".into(),
            art: 0,
            to: std::boxed::Box::new(calc_shell(&h)),
        };
        assert_eq!(
            with_status(&boot, dark).px,
            inverted(&with_status(&boot, light))
        );
        let mut off = mk_view(&h, "");
        off.off = true;
        let off = ShellView::App {
            view: AppView::Calculator(off),
            hold_charge: None,
            press_sink: 0,
        };
        assert_eq!(with_status(&off, dark).count(0, 0, 128, 32), 0);
    }

    /// The note about the sound (ASK-0104) is over every view, an app's too, and inside the panel.
    #[test]
    fn the_sound_toast_is_drawn_over_everything_and_not_when_off() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let calc = calc_shell(&h);
        let game = ShellView::App {
            view: AppView::Draw(&[]),
            hold_charge: None,
            press_sink: 0,
        };
        for t in [SoundToast::Muted, SoundToast::On, SoundToast::Hint] {
            let st = StatusView {
                sound_toast: Some(t),
                ..StatusView::default()
            };
            for v in [&calc, &game] {
                let (on, plain) = (with_status(v, st), with_status(v, StatusView::default()));
                assert_ne!(on.px, plain.px, "{t:?}");
                assert_eq!(on.count(0, 0, 128, 6), plain.count(0, 0, 128, 6), "{t:?}");
            }
            let n = StatusView {
                save_notice: Some(calc_core::view::NoticeText::new("Not saved (2): Paddle")),
                ..StatusView::default()
            };
            assert_ne!(with_status(&game, n).px, with_status(&game, st).px);
            let mut off = mk_view(&h, "");
            off.off = true;
            let off = ShellView::App {
                view: AppView::Calculator(off),
                hold_charge: None,
                press_sink: 0,
            };
            assert_eq!(with_status(&off, st).count(0, 0, 128, 32), 0);
        }
    }

    #[test]
    fn off_stays_blank_with_a_battery() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.off = true;
        let s = ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: None,
            press_sink: 0,
        };
        let st = StatusView {
            text_size: TextSize::Default,
            battery: bat(BatteryStep::Full, true, false, true),
            power_anim: anim(PowerAnimKind::Full, 0),
            sound_toast: None,
            save_notice: None,
            dark: false,
        };
        assert_eq!(with_status(&s, st).count(0, 0, 128, 32), 0);
    }

    #[test]
    fn glyph_cell_and_blink() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let s = calc_shell(&h);
        let x0 = BATTERY_GLYPH_X as u32;
        let at = |b| {
            with_status(
                &s,
                StatusView {
                    text_size: TextSize::Default,
                    battery: b,
                    power_anim: None,
                    sound_toast: None,
                    save_notice: None,
                    dark: false,
                },
            )
        };
        let on = at(bat(BatteryStep::Empty, false, true, true));
        assert!(on.count(x0, 0, x0 + 9, 9) > 0);
        // Nothing outside the cell (no charging mark, no dot).
        assert_eq!(on.count(x0 + 9, 0, 128, 9), 0);
        assert_eq!(on.count(x0 - 6, 0, x0, 9), 0);
        let off = at(bat(BatteryStep::Empty, false, true, false));
        assert_eq!(off.count(0, 0, 128, 9), 0, "blink off phase draws nothing");
        // Fill grows with the step.
        let n = |st| at(bat(st, false, true, true)).count(x0, 0, x0 + 9, 9);
        assert!(
            n(BatteryStep::Empty) < n(BatteryStep::Low)
                && n(BatteryStep::Low) < n(BatteryStep::Mid)
                && n(BatteryStep::Mid) < n(BatteryStep::Full)
        );
        // Not low: hidden, plugged or not, and the strip is the old one.
        for b in [
            bat(BatteryStep::Full, false, false, true),
            bat(BatteryStep::Mid, true, false, true),
            bat(BatteryStep::Empty, true, false, true),
        ] {
            assert_eq!(at(b).px, shell(&s).px);
        }
        // During a power animation the glyph shows, with the charging mark left of the cell.
        let c = with_status(
            &s,
            StatusView {
                text_size: TextSize::Default,
                battery: bat(BatteryStep::Mid, true, false, true),
                power_anim: anim(PowerAnimKind::Full, 1),
                sound_toast: None,
                save_notice: None,
                dark: false,
            },
        );
        assert!(c.count(x0, 0, x0 + 9, 9) > 0);
        assert!(c.count(x0 - 5, 0, x0 - 1, 9) > 0);
    }

    #[test]
    fn power_goldens() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let s = calc_shell(&h);
        let g = |name: &str, b: Option<BatteryView>, a: Option<PowerAnim>| {
            golden(
                name,
                &with_status(
                    &s,
                    StatusView {
                        text_size: TextSize::Default,
                        battery: b,
                        power_anim: a,
                        sound_toast: None,
                        save_notice: None,
                        dark: false,
                    },
                ),
            )
        };
        g(
            "power-battery-low",
            bat(BatteryStep::Low, false, true, true),
            None,
        );
        g(
            "power-battery-hidden",
            bat(BatteryStep::Full, false, false, true),
            None,
        );
        g(
            "power-low-blink-on",
            bat(BatteryStep::Empty, false, true, true),
            None,
        );
        g(
            "power-low-blink-off",
            bat(BatteryStep::Empty, false, true, false),
            None,
        );
        let plugged = bat(BatteryStep::Mid, true, false, true);
        g("power-plug-mid", plugged, anim(PowerAnimKind::PlugIn, 2));
        g(
            "power-plug-overshoot",
            plugged,
            anim(PowerAnimKind::PlugIn, 4),
        );
        g(
            "power-plug-settled",
            plugged,
            anim(PowerAnimKind::PlugIn, 5),
        );
        let full = bat(BatteryStep::Full, true, false, true);
        g("power-full-pulse", full, anim(PowerAnimKind::Full, 0));
        g("power-full-rest", full, anim(PowerAnimKind::Full, 1));
        let unplugged = bat(BatteryStep::Mid, false, false, true);
        g(
            "power-unplug-mid",
            unplugged,
            anim(PowerAnimKind::Unplug, 2),
        );
        // In a menu the strip still carries it.
        golden(
            "power-menu-plug-mid",
            &with_status(
                &menu(1, ListMotion::default()),
                StatusView {
                    text_size: TextSize::Default,
                    battery: plugged,
                    power_anim: anim(PowerAnimKind::PlugIn, 2),
                    sound_toast: None,
                    save_notice: None,
                    dark: false,
                },
            ),
        );
        golden(
            "power-about-page-counter",
            &with_status(
                &about(2, "line one", "line two"),
                StatusView {
                    text_size: TextSize::Default,
                    battery: plugged,
                    power_anim: None,
                    sound_toast: None,
                    save_notice: None,
                    dark: false,
                },
            ),
        );
    }

    fn boot_view<'a>(frame: u8, to: &'a ShellView<'a>) -> ShellView<'a> {
        ShellView::Boot {
            frame,
            frames: motion::BOOT_FRAMES,
            name: String::from("Pocket"),
            art: 0,
            to: alloc::boxed::Box::new(to.clone()),
        }
    }

    #[test]
    fn boot_goldens() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        golden("power-boot-parens-half", &shell(&boot_view(4, &to)));
        golden("power-boot-name", &shell(&boot_view(11, &to)));
        golden("power-boot-dither-mid", &shell(&boot_view(23, &to)));
        // The last frame is the Calculator itself; frame 0 is the first, faintest paren dither
        // (Bayer level 2 of 16: a few pixels, nothing else).
        assert_eq!(
            shell(&boot_view(motion::BOOT_FRAMES, &to)).px,
            shell(&to).px
        );
        let f0 = shell(&boot_view(0, &to)).count(0, 0, 128, 32);
        assert!(f0 > 0 && f0 < shell(&boot_view(4, &to)).count(0, 0, 128, 32));
        assert_eq!(
            shell(&boot_view(0, &to)).count(16, 0, 96, 32),
            0,
            "only the parens"
        );
    }

    /// Writes every animation's frames (numbered 4x PNGs and a 20 fps GIF) for review. Run with
    /// `cargo test -p calc-device export_animation_frames -- --ignored`; the directory is
    /// `$ANIM_OUT_DIR` or `<workspace>/target/anim`.
    #[test]
    #[ignore]
    fn export_animation_frames() {
        use image::codecs::gif::{GifEncoder, Repeat};
        use image::{Delay, Frame, RgbaImage};
        let dir = std::env::var_os("ANIM_OUT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("..")
                    .join("target")
                    .join("anim")
            });
        std::fs::create_dir_all(&dir).unwrap();
        let h = [entry("(+ 1 2)", Ok("3"))];
        let calc = calc_shell(&h);
        let scale = 4;
        let img = |m: &Mem| {
            let mut i = RgbaImage::new(m.w * scale, m.h * scale);
            for y in 0..m.h * scale {
                for x in 0..m.w * scale {
                    let v = if m.at(x / scale, y / scale) { 255 } else { 30 };
                    i.put_pixel(x, y, image::Rgba([v, v, v, 255]));
                }
            }
            i
        };
        let mut sets: Vec<(&str, Vec<Mem>)> = Vec::new();
        sets.push((
            "boot",
            (0..=motion::BOOT_FRAMES)
                .map(|f| shell(&boot_view(f, &calc)))
                .collect(),
        ));
        let power = |kind: PowerAnimKind, frames: u8, b: BatteryView| -> Vec<Mem> {
            (0..frames)
                .map(|f| {
                    with_status(
                        &calc,
                        StatusView {
                            text_size: TextSize::Default,
                            battery: Some(b),
                            power_anim: Some(PowerAnim {
                                kind,
                                frame: f,
                                frames,
                            }),
                            sound_toast: None,
                            save_notice: None,
                            dark: false,
                        },
                    )
                })
                .collect()
        };
        let mk = |step, charging| BatteryView {
            step,
            charging,
            low: false,
            blink_on: true,
        };
        sets.push((
            "plug-in",
            power(
                PowerAnimKind::PlugIn,
                motion::PLUG_FRAMES,
                mk(BatteryStep::Mid, true),
            ),
        ));
        sets.push((
            "full",
            power(
                PowerAnimKind::Full,
                motion::FULL_FRAMES,
                mk(BatteryStep::Full, true),
            ),
        ));
        sets.push((
            "unplug",
            power(
                PowerAnimKind::Unplug,
                motion::UNPLUG_FRAMES,
                mk(BatteryStep::Mid, false),
            ),
        ));
        for (name, frames) in &sets {
            let sub = dir.join(name);
            std::fs::create_dir_all(&sub).unwrap();
            for (i, m) in frames.iter().enumerate() {
                let rgba = img(m);
                image::DynamicImage::ImageRgba8(rgba)
                    .to_rgb8()
                    .save(sub.join(std::format!("{i:02}.png")))
                    .unwrap();
            }
            let f = std::fs::File::create(dir.join(std::format!("{name}.gif"))).unwrap();
            let mut enc = GifEncoder::new(f);
            enc.set_repeat(Repeat::Infinite).unwrap();
            let last = frames.len() - 1;
            for (i, m) in frames.iter().enumerate() {
                // 20 fps = 50 ms; the last frame rests 500 ms before the loop restarts.
                let ms = if i == last { 500 } else { 50 };
                enc.encode_frame(Frame::from_parts(
                    img(m),
                    0,
                    0,
                    Delay::from_numer_denom_ms(ms, 1),
                ))
                .unwrap();
            }
        }
        std::println!("animation frames written to {}", dir.display());
    }

    // ---- the 128x64 ("tall") layout, CADR-0046 ----

    fn draw_sized(v: &View<'_>, w: u32, h: u32) -> Mem {
        let mut m = Mem::new(w, h);
        render(v, &DeviceStatus::default(), &mut m).unwrap();
        m
    }

    fn shell_sized(v: &ShellView<'_>, w: u32, h: u32) -> Mem {
        let mut m = Mem::new(w, h);
        render_shell_status(v, &StatusView::default(), &mut m).unwrap();
        m
    }

    /// Rows `a0..a1` of `a` equal rows `b0..b1` of `b`, over the full 128 columns.
    fn rows_equal(a: &Mem, a0: u32, b: &Mem, b0: u32, n: u32) -> bool {
        (0..n).all(|r| (0..128).all(|x| a.at(x, a0 + r) == b.at(x, b0 + r)))
    }

    #[test]
    fn layout_for_height_short_and_tall() {
        let short = Layout {
            line1: 11,
            line2: 22,
            focus: 11,
            wheel_reach: 2,
        };
        assert_eq!(Layout::for_height(32), short);
        assert_eq!(Layout::for_height(63), short);
        assert_eq!(
            Layout::for_height(64),
            Layout {
                line1: 43,
                line2: 54,
                focus: 27,
                wheel_reach: 4,
            }
        );
        assert_eq!(
            Layout::for_height(80),
            Layout {
                line1: 59,
                line2: 70,
                focus: 35,
                wheel_reach: 4,
            }
        );
        assert_eq!(
            Layout::for_height(200),
            Layout {
                line1: 179,
                line2: 190,
                focus: 95,
                wheel_reach: 8,
            }
        );
        assert_eq!(Layout::for_height(u32::MAX).wheel_reach, 32);
    }

    #[test]
    fn tall_calculator_lines_at_the_bottom() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[0]);
        let tall = draw_caps(&v, 128, 64, COARSE);
        let short = draw_sized(&v, 128, 32);
        assert_eq!(tall.count(0, 9, 128, 43), 0, "rows 9-42 empty");
        assert!(tall.count(0, 43, 128, 53) > 0, "line 1");
        assert!(tall.count(0, 54, 128, 64) > 0, "line 2");
        assert!(rows_equal(&tall, 0, &short, 0, 9), "status strip");
    }

    #[test]
    fn tall_lines_match_the_short_lines_shifted() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[0]);
        let tall = draw_caps(&v, 128, 64, COARSE);
        let short = draw_sized(&v, 128, 32);
        assert!(rows_equal(&short, 11, &tall, 43, 10), "line 1");
        assert!(rows_equal(&short, 22, &tall, 54, 10), "line 2");
    }

    #[test]
    fn tall_cursor_underline_on_row_53() {
        let mut v = mk_view(&[], "ab");
        v.cursor = 1;
        let m = draw_caps(&v, 128, 64, COARSE);
        let short = draw_sized(&v, 128, 32);
        // The underline is exactly the 5 pixels under cursor cell 1 (x 6..11) and nothing else
        // on row 53 ...
        let lit: std::vec::Vec<u32> = (0..128).filter(|&x| m.at(x, 53)).collect();
        assert_eq!(lit, std::vec![6, 7, 8, 9, 10]);
        // ... and it is the same underline the 32-row render draws on row 21, and the text
        // above it (rows 43..53) is line 1 of the 32-row render.
        let lit32: std::vec::Vec<u32> = (0..128).filter(|&x| short.at(x, 21)).collect();
        assert_eq!(lit, lit32);
        assert!(rows_equal(&short, 11, &m, 43, 10));
    }

    /// The needle `>` is drawn in cell column 0 (x 0..6) on the row whose text top is `y`.
    fn needle_at(m: &Mem, y: i32) -> bool {
        m.count(0, y as u32, 6, y as u32 + 10) > 0
    }

    #[test]
    fn tall_menu_shows_five_rows_with_the_focus_in_the_middle() {
        // 128x64: rows at y 9, 20, 31, 42, 53 (TALL_LIST_PITCH 11 under the 9-row strip).
        let m = shell_sized(&long_menu(8, 3, ListMotion::default()), 128, 64);
        for y in [9, 20, 31, 42, 53] {
            assert!(m.count(8, y, 128, y + 10) > 0, "a row at y {y}");
        }
        assert!(needle_at(&m, 31), "the focus is the middle row");
        for y in [9, 20, 42, 53] {
            assert!(!needle_at(&m, y), "no needle at y {y}");
        }
        // The short display keeps its wheel: focus row at 11, as before.
        let short = shell_sized(&long_menu(8, 3, ListMotion::default()), 128, 32);
        assert!(needle_at(&short, 11));
    }

    #[test]
    fn tall_menu_window_holds_at_the_start_and_the_end_of_the_list() {
        // The window runs over [top bumper, items 0..8, bottom bumper]. Focus 0: the top bumper
        // is the first row (its line at 9 + 7 = 16), the needle on the second row (y 20).
        let m = shell_sized(&long_menu(8, 0, ListMotion::default()), 128, 64);
        assert!(needle_at(&m, 20));
        assert!(m.count(8, 16, 128, 17) > 0, "the top bumper shows");
        for y in [20, 31, 42, 53] {
            assert!(m.count(8, y, 128, y + 10) > 0, "items 0..4, y {y}");
        }
        // Focus 1 is already centred.
        let m = shell_sized(&long_menu(8, 1, ListMotion::default()), 128, 64);
        assert!(needle_at(&m, 31));
        // The end: focus 7 (last) sits on the fourth row, the bottom bumper (line 53 + 2) under.
        let m = shell_sized(&long_menu(8, 7, ListMotion::default()), 128, 64);
        assert!(needle_at(&m, 42));
        assert!(m.count(8, 55, 128, 56) > 0, "the bottom bumper shows");
        let m = shell_sized(&long_menu(8, 6, ListMotion::default()), 128, 64);
        assert!(needle_at(&m, 31));
        // A list of three: top bumper, three items, bottom bumper; nothing wraps.
        let m = shell_sized(&long_menu(3, 2, ListMotion::default()), 128, 64);
        assert!(needle_at(&m, 42));
        assert!(m.count(8, 16, 128, 17) > 0, "top bumper");
        assert!(
            m.count(8, 55, 128, 56) > 0,
            "bottom bumper after the last item"
        );
        // Nothing is drawn over the status strip (rows 0-8) by the list.
        let m = shell_sized(&long_menu(8, 4, ListMotion::default()), 128, 64);
        assert_eq!(m.count(8, 0, 128, 9), 0);
    }

    #[test]
    fn tall_menu_slides_the_rows_while_scrolling_and_the_needle_while_held() {
        // Scrolling (focus 4 of 8, window 2..7): the rows move by list_dy; the needle stays.
        let half_row = ListMotion {
            list_dy: 128, // half a row of the motion's 16 px pitch
            ..ListMotion::default()
        };
        let still = shell_sized(&long_menu(8, 4, ListMotion::default()), 128, 64);
        let moving = shell_sized(&long_menu(8, 4, half_row), 128, 64);
        assert!(needle_at(&moving, 31), "the needle stays on the middle row");
        assert!(!rows_equal(&still, 20, &moving, 20, 10), "the rows moved");
        // The window's first move (focus 1 -> 2; the window starts at -1 then 0): rows move.
        let still = shell_sized(&long_menu(8, 2, ListMotion::default()), 128, 64);
        let moving = shell_sized(&long_menu(8, 2, half_row), 128, 64);
        assert!(needle_at(&moving, 31));
        assert!(!rows_equal(&still, 42, &moving, 42, 10), "the rows moved");
        // Held (focus 0 -> 1; the window starts at -1 both times): the rows stay; the needle
        // starts half a row back. list_dy 128 is 88 in this pitch's 1/16 px: 6 px above y 31.
        let still = shell_sized(&long_menu(8, 1, ListMotion::default()), 128, 64);
        let moving = shell_sized(&long_menu(8, 1, half_row), 128, 64);
        for y in [9, 42, 53] {
            assert!(rows_equal(&still, y, &moving, y, 10), "row at y {y} held");
        }
        assert_eq!(
            still.count(0, 25, 6, 31),
            0,
            "at rest the needle is at y 31"
        );
        assert!(
            moving.count(0, 25, 6, 31) > 0,
            "the needle slides from above"
        );
        // The bumper spring at the top (no item above focus 0): list and bumper move together,
        // clipped to the band, never over the status strip.
        let spring = ListMotion {
            list_dy: 64,
            ..ListMotion::default()
        };
        let rest = shell_sized(&long_menu(8, 0, ListMotion::default()), 128, 64);
        let pulled = shell_sized(&long_menu(8, 0, spring), 128, 64);
        assert!(needle_at(&pulled, 20));
        assert!(
            !rows_equal(&rest, 42, &pulled, 42, 10),
            "the list moves with the spring"
        );
        assert_eq!(pulled.count(8, 0, 128, 9), 0, "nothing over the strip");
    }

    #[test]
    fn tall_boot_name_centred() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        let v = boot_view(11, &to);
        // 128x64 shows the art; every other size keeps the name.
        let tall = shell_sized(&v, 128, 80);
        let short = shell_sized(&v, 128, 32);
        assert!(tall.count(16, 35, 112, 45) > 0, "name visible");
        assert_eq!(tall.count(16, 9, 112, 35), 0);
        assert_eq!(tall.count(16, 45, 112, 80), 0);
        assert!(rows_equal(&short, 11, &tall, 35, 10));
    }

    #[test]
    #[cfg(feature = "unbranded")]
    fn unbranded_boot_never_draws_the_pictures() {
        // PLI-75: the pictures spell the brand in pixels. With `unbranded` every pick, at every size
        // (128x64 and the Sharp's 200x120 included), draws the parens and the model name instead,
        // and the run still ends in the Calculator.
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        let with_art = |frame: u8, n: u8| {
            let mut v = boot_view(frame, &to);
            if let ShellView::Boot { art, .. } = &mut v {
                *art = n;
            }
            v
        };
        for (w, h) in [(128, 64), (200, 120)] {
            let first = shell_sized(&with_art(11, 0), w, h);
            assert!(first.count(0, 0, w, h) > 0, "{w}x{h}: name and parens drawn");
            for n in 1..motion::BOOT_ART_COUNT {
                assert_eq!(shell_sized(&with_art(11, n), w, h).px, first.px, "{w}x{h} pick {n}");
            }
            assert_eq!(
                shell_sized(&with_art(motion::BOOT_FRAMES, 3), w, h).px,
                shell_sized(&to, w, h).px
            );
        }
    }

    #[test]
    #[cfg(not(feature = "unbranded"))]
    fn boot_art_shows_on_128x64_and_200x120_only_and_ends_in_the_calculator() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        let with_art = |frame: u8, n: u8| {
            let mut v = boot_view(frame, &to);
            if let ShellView::Boot { art, .. } = &mut v {
                *art = n;
            }
            v
        };
        let mut seen = Vec::new();
        for n in 0..motion::BOOT_ART_COUNT {
            let first = shell_sized(&with_art(0, n), 128, 64);
            golden(&std::format!("power-boot-art-{n}"), &first);
            // Still until the dither starts.
            for f in 1..motion::BOOT_FRAMES - motion::BOOT_DITHER_FRAMES {
                assert_eq!(shell_sized(&with_art(f, n), 128, 64).px, first.px);
            }
            assert_eq!(
                shell_sized(&with_art(motion::BOOT_FRAMES, n), 128, 64).px,
                shell_sized(&to, 128, 64).px
            );
            // The Sharp's 200x120 has its own drawing of each picture (CADR-0208), still until the
            // dither starts, and ending in the Calculator.
            let big = shell_sized(&with_art(0, n), 200, 120);
            golden(&std::format!("power-boot-art-200x120-{n}"), &big);
            assert!(big.count(0, 0, 200, 120) > 0);
            for f in 1..motion::BOOT_FRAMES - motion::BOOT_DITHER_FRAMES {
                assert_eq!(shell_sized(&with_art(f, n), 200, 120).px, big.px);
            }
            assert_eq!(
                shell_sized(&with_art(motion::BOOT_FRAMES, n), 200, 120).px,
                shell_sized(&to, 200, 120).px
            );
            // Other sizes ignore it.
            for (w, h) in [(128, 32), (128, 80), (160, 64), (160, 120)] {
                assert_eq!(
                    shell_sized(&with_art(11, n), w, h).px,
                    shell_sized(&with_art(11, 0), w, h).px
                );
            }
            assert!(!seen.contains(&first.px), "picture {n} is a duplicate");
            seen.push(first.px);
        }
        golden(
            "power-boot-art-dither-mid",
            &shell_sized(&with_art(23, 0), 128, 64),
        );
    }

    #[test]
    fn tall_off_is_blank() {
        let mut v = mk_view(&[], "(+ 1 2)");
        v.off = true;
        v.shift = true;
        let m = draw_sized(&v, 128, 64);
        assert_eq!(m.count(0, 0, 128, 64), 0);
        let mut v = mk_view(&[], "(+ 1 2)");
        v.off = true;
        let m = shell_sized(
            &ShellView::App {
                view: AppView::Calculator(v),
                hold_charge: Some(3),
                press_sink: fx(1),
            },
            128,
            64,
        );
        assert_eq!(m.count(0, 0, 128, 64), 0);
    }

    #[test]
    fn odd_tall_sizes_do_not_panic() {
        let h = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&h);
        for (w, ht) in [(128, 64), (128, 65), (128, 200), (6, 64), (0, 64)] {
            let mut v = mk_view(&h, "(+ 1 2)");
            v.shown = Shown::Result(&h[0]);
            let _ = draw_sized(&v, w, ht);
            let _ = shell_sized(&menu(1, ListMotion::default()), w, ht);
            let _ = shell_sized(&about(0, "Pocket Calculator", "SN 1"), w, ht);
            let _ = shell_sized(&boot_view(11, &to), w, ht);
            let _ = shell_sized(
                &ShellView::App {
                    view: AppView::Calculator(mk_view(&h, "(+ 1 2)")),
                    hold_charge: Some(5),
                    press_sink: fx(1),
                },
                w,
                ht,
            );
        }
    }

    fn long_menu(n: usize, focus: usize, motion: ListMotion) -> ShellView<'static> {
        let names = [
            "Calculator",
            "Preferences",
            "About",
            "Alpha",
            "Bravo",
            "Charlie",
            "Delta",
            "Echo",
            "Foxtrot",
            "Golf",
            "Hotel",
            "India",
            "Juliet",
            "Kilo",
        ];
        ShellView::Menu(MenuView {
            items: names[..n].to_vec(),
            focus,
            motion,
            hold_charge: None,
            line_style: LineStyle::WideDash,
            side: Side::Right,
        })
    }

    #[test]
    fn tall_menu_row_count_follows_the_screen_height() {
        // 128x200: (200 - 9) / 11 = 17 rows (odd), a band of 187 starting at 9 + 2 = 11.
        // Twelve items and both bumpers fit in 14 rows, so the list sits one row down, in the
        // middle of the band: the top bumper on row 1 (line at 22 + 7 = 29), item k on row k + 2
        // (y 33 + 11k), the needle on row 8 (y 99), the bottom bumper on row 14 (line at 165 + 2).
        assert_eq!(tall_list_window(Layout::for_height(200)), Some((11, 17)));
        assert_eq!(tall_list_window(Layout::for_height(64)), Some((9, 5)));
        assert_eq!(tall_list_window(Layout::for_height(32)), None);
        let m = shell_sized(&long_menu(12, 6, ListMotion::default()), 128, 200);
        for k in 0..12 {
            let y = 33 + 11 * k;
            assert!(m.count(8, y, 128, y + 10) > 0, "item {k} at y {y}");
        }
        assert!(needle_at(&m, 99));
        assert_eq!(m.count(0, 9, 128, 29), 0, "nothing above it");
        assert!(m.count(8, 29, 128, 30) > 0, "top bumper");
        assert!(m.count(8, 167, 128, 168) > 0, "bottom bumper");
        assert_eq!(m.count(0, 171, 128, 200), 0, "nothing below it");
    }

    // ---- the two 128x64 calculator layouts, CADR-0048 ----

    const NO_PITCH: DisplayCaps = DisplayCaps {
        pixel_pitch_um: None,
    };
    const FINE: DisplayCaps = DisplayCaps {
        pixel_pitch_um: Some(360),
    };
    const COARSE: DisplayCaps = DisplayCaps {
        pixel_pitch_um: Some(500),
    };

    fn draw_caps(v: &View<'_>, w: u32, h: u32, caps: DisplayCaps) -> Mem {
        let mut m = Mem::new(w, h);
        render_caps(v, &DeviceStatus::default(), caps, &mut m).unwrap();
        m
    }

    fn draw_text_size(v: &View<'_>, w: u32, h: u32, size: TextSize) -> Mem {
        let mut m = Mem::new(w, h);
        render_sized(v, &DeviceStatus::default(), FINE, size, &mut m).unwrap();
        m
    }

    fn shell_text_size(v: &ShellView<'_>, size: TextSize) -> Mem {
        let mut m = Mem::new(128, 64);
        let sv = StatusView {
            text_size: size,
            ..StatusView::default()
        };
        render_shell_status_caps(v, &sv, FINE, &mut m).unwrap();
        m
    }

    fn shell_caps(v: &ShellView<'_>, w: u32, h: u32, caps: DisplayCaps) -> Mem {
        let mut m = Mem::new(w, h);
        render_shell_status_caps(v, &StatusView::default(), caps, &mut m).unwrap();
        m
    }

    fn five() -> std::vec::Vec<Entry> {
        std::vec![
            entry("(+ 1 1)", Ok("2")),
            entry("(+ 2 2)", Ok("4")),
            entry("(* 3 3)", Ok("9")),
            entry("(- 9 1)", Ok("8")),
            entry("(+ 5 5)", Ok("10")),
        ]
    }

    /// The 128x32 render of one entry on its own (input on line 1, output on line 2).
    fn entry_ref(e: &Entry) -> Mem {
        let mut v = mk_view(core::slice::from_ref(e), "");
        v.shown = Shown::Result(e);
        draw_sized(&v, 128, 32)
    }

    /// Row `y` of `m` equals the OR of the reference's line 1 and line 2 rows (input left,
    /// output right, the two never overlap for short entries), with the text 1 row apart.
    fn is_history_row(m: &Mem, y: u32, e: &Entry) -> bool {
        let r = entry_ref(e);
        (0..10)
            .all(|dy| (0..128).all(|x| m.at(x, y + dy) == (r.at(x, 11 + dy) || r.at(x, 22 + dy))))
    }

    fn lit_cols(m: &Mem, y0: u32, y1: u32) -> (u32, u32) {
        let mut lo = u32::MAX;
        let mut hi = 0;
        for y in y0..y1 {
            for x in 0..m.w {
                if m.at(x, y) {
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
            }
        }
        (lo, hi)
    }

    #[test]
    fn calc_layout_rule() {
        let some = |p| DisplayCaps {
            pixel_pitch_um: Some(p),
        };
        for caps in [NO_PITCH, some(0), some(360), some(500), some(u32::MAX)] {
            assert_eq!(calc_layout(32, caps), CalcLayout::Short);
            assert_eq!(calc_layout(63, caps), CalcLayout::Short);
            assert_eq!(calc_layout(0, caps), CalcLayout::Short);
        }
        assert_eq!(calc_layout(64, NO_PITCH), CalcLayout::DoubleHeight);
        assert_eq!(calc_layout(64, some(u32::MAX)), CalcLayout::HistoryAbove);
        assert_eq!(calc_layout(1000, NO_PITCH), CalcLayout::DoubleHeight);
        assert_eq!(calc_layout(64, some(429)), CalcLayout::DoubleHeight);
        assert_eq!(calc_layout(64, some(430)), CalcLayout::HistoryAbove);
        assert_eq!(calc_layout(64, some(360)), CalcLayout::DoubleHeight);
        assert_eq!(calc_layout(64, some(500)), CalcLayout::HistoryAbove);
        assert_eq!(calc_layout(64, some(0)), CalcLayout::DoubleHeight);
        assert_eq!(calc_layout(200, some(360)), CalcLayout::DoubleHeight);
        assert_eq!(DisplayCaps::default(), NO_PITCH);
    }

    #[test]
    fn short_ignores_caps() {
        let h = five();
        let mut v = mk_view(&h, "(+ 1 2)");
        v.shown = Shown::Result(&h[4]);
        let plain = draw_sized(&v, 128, 32);
        for caps in [FINE, COARSE, NO_PITCH] {
            assert_eq!(draw_caps(&v, 128, 32, caps).px, plain.px);
        }
        let calc = calc_shell(&h);
        let menu_v = menu(1, ListMotion::default());
        for sv in [&calc, &menu_v] {
            let plain = shell_sized(sv, 128, 32);
            for caps in [FINE, COARSE, NO_PITCH] {
                assert_eq!(shell_caps(sv, 128, 32, caps).px, plain.px);
            }
        }
    }

    #[test]
    fn history_above_rows() {
        let h = five();
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[4]);
        let m = draw_caps(&v, 128, 64, COARSE);
        let short = draw_sized(&v, 128, 32);
        assert!(is_history_row(&m, 10, &h[1]), "row 10 is entry 1");
        assert!(is_history_row(&m, 21, &h[2]), "row 21 is entry 2");
        assert!(is_history_row(&m, 32, &h[3]), "row 32 is entry 3");
        assert!(
            !is_history_row(&m, 10, &h[2]),
            "the check tells entries apart"
        );
        assert_eq!(m.count(0, 9, 128, 10), 0);
        assert_eq!(m.count(0, 20, 128, 21), 0);
        assert_eq!(m.count(0, 31, 128, 32), 0);
        assert_eq!(m.count(0, 42, 128, 43), 0);
        assert!(rows_equal(&m, 43, &short, 11, 10), "line 1");
        assert!(rows_equal(&m, 54, &short, 22, 10), "line 2");
        assert!(rows_equal(&m, 0, &short, 0, 9), "status strip");
        // input left, result right
        let (lo, hi) = lit_cols(&m, 10, 20);
        assert!(lo < 6, "input starts at the left edge, got {lo}");
        assert!(hi >= 122, "output ends at the right edge, got {hi}");
        // the input is on the left half and the output on the right half only
        assert_eq!(m.count(60, 10, 100, 20), 0, "blank between");
    }

    #[test]
    fn history_while_typing() {
        let h = five();
        let v = mk_view(&h, "(+ 1");
        let m = draw_caps(&v, 128, 64, COARSE);
        assert!(is_history_row(&m, 10, &h[2]));
        assert!(is_history_row(&m, 21, &h[3]));
        assert!(is_history_row(&m, 32, &h[4]));
        // browsing: history_pos = Some(2), empty buffer: entries 0 and 1 in the two lowest rows
        let mut v = mk_view(&h, "");
        v.history_pos = Some(2);
        let m = draw_caps(&v, 128, 64, COARSE);
        assert_eq!(m.count(0, 9, 128, 21), 0, "top history row empty");
        assert!(is_history_row(&m, 21, &h[0]));
        assert!(is_history_row(&m, 32, &h[1]));
        assert!(m.count(0, 43, 128, 53) > 0, "line 1 shows entry 2");
    }

    #[test]
    fn history_fewer_than_three() {
        let h = five();
        let mut v = mk_view(&h[..1], "");
        v.shown = Shown::Result(&h[0]);
        let m = draw_caps(&v, 128, 64, COARSE);
        assert_eq!(m.count(0, 9, 128, 43), 0);
        assert!(m.count(0, 43, 128, 53) > 0);
        let mut v = mk_view(&h[..2], "");
        v.shown = Shown::Result(&h[1]);
        let m = draw_caps(&v, 128, 64, COARSE);
        assert_eq!(m.count(0, 9, 128, 32), 0);
        assert!(m.count(0, 32, 128, 42) > 0);
        assert_eq!(m.count(0, 42, 128, 43), 0);
        assert!(is_history_row(&m, 32, &h[0]));
    }

    #[test]
    fn history_row_fit() {
        let s = |r: &[char]| r.iter().collect::<String>();
        let e = entry("1", Ok("2"));
        let r = history_row(&e, ViewMode::Exact, 21);
        assert_eq!(r.len(), 21);
        assert_eq!(r[0], '1');
        assert_eq!(r[20], '2');
        assert!(r[1..20].iter().all(|&c| c == ' '));
        // long input: ends with an ellipsis, one blank before the output
        let long_in = "(+ 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20)";
        let e = entry(long_in, Ok("3"));
        let r = history_row(&e, ViewMode::Exact, 21);
        assert_eq!(r.len(), 21);
        assert_eq!(r[20], '3');
        assert_eq!(r[19], ' ');
        assert_eq!(r[18], '…');
        // long output: cut to cols - 4 chars ending in an ellipsis
        let long_out = "123456789012345678901234567890";
        let e = entry("a", Ok(long_out));
        let r = history_row(&e, ViewMode::Exact, 21);
        assert_eq!(r.len(), 21);
        assert_eq!(r[0], 'a');
        assert_eq!(r[20], '…');
        assert_eq!(s(&r[4..20]), "1234567890123456");
        assert_eq!(r[3], ' ');
        // tiny widths
        for cols in [0usize, 1, 4, 5] {
            for e in [
                entry("1", Ok("2")),
                entry(long_in, Ok(long_out)),
                entry(long_in, Ok("3")),
                entry("a", Ok(long_out)),
                entry("", Err("boom")),
            ] {
                assert_eq!(history_row(&e, ViewMode::Exact, cols).len(), cols);
            }
        }
    }

    #[test]
    fn double_height_rows() {
        let h = five();
        let mut v = mk_view(&h, "ab");
        v.cursor = 1;
        v.shown = Shown::Result(&h[4]);
        let m = draw_text_size(&v, 128, 64, TextSize::Large);
        let s = draw_sized(&v, 128, 32);
        assert!(rows_equal(&m, 0, &s, 0, 9), "status strip");
        assert_eq!(m.count(0, 9, 128, 22), 0, "rows 9..22 empty");
        assert!(m.count(0, 22, 128, 42) > 0);
        for y in 22..42 {
            assert!(
                rows_equal(&m, y, &s, 11 + (y - 22) / 2, 1),
                "line 1 row {y}"
            );
        }
        for y in 42..44 {
            assert!(rows_equal(&m, y, &s, 21, 1), "underline row {y}");
        }
        assert!(s.count(0, 21, 128, 22) > 0, "the underline exists");
        for y in 44..64 {
            assert!(
                rows_equal(&m, y, &s, 22 + (y - 44) / 2, 1),
                "line 2 row {y}"
            );
        }
    }

    #[test]
    fn double_height_ignores_history() {
        let h = five();
        let mut v = mk_view(&h, "");
        v.shown = Shown::Result(&h[4]);
        let m = draw_text_size(&v, 128, 64, TextSize::Large);
        assert_eq!(m.count(0, 9, 128, 22), 0);
        let v = mk_view(&h, "(+ 1");
        let m = draw_text_size(&v, 128, 64, TextSize::Large);
        assert_eq!(m.count(0, 9, 128, 22), 0);
    }

    #[test]
    fn hold_charge_rows_by_layout() {
        let h = five();
        let mk = |hc: Option<u8>| {
            let mut v = mk_view(&h, "");
            v.shown = Shown::Result(&h[4]);
            ShellView::App {
                view: AppView::Calculator(v),
                hold_charge: hc,
                press_sink: 0,
            }
        };
        let fine = |size| {
            (
                shell_text_size(&mk(Some(2)), size),
                shell_text_size(&mk(None), size),
            )
        };
        let coarse = (
            shell_caps(&mk(Some(2)), 128, 64, COARSE),
            shell_caps(&mk(None), 128, 64, COARSE),
        );
        for ((with, without), lo, hi) in [
            (fine(TextSize::Large), 27u32, 37u32),
            (fine(TextSize::Default), 37, 47),
            (fine(TextSize::Small), 48, 58),
            (fine(TextSize::Mixed), 41, 51),
            (coarse, 43, 53),
        ] {
            let mut n = 0;
            for y in 0..64 {
                for x in 0..128 {
                    if with.at(x, y) != without.at(x, y) {
                        n += 1;
                        assert!((lo..hi).contains(&y), "paren pixel at {x},{y}");
                    }
                }
            }
            assert!(n > 0, "the parens draw something");
        }
    }

    #[test]
    fn caps_reach_the_calculator_through_the_shell() {
        let h = five();
        let mk = || {
            let mut v = mk_view(&h, "");
            v.shown = Shown::Result(&h[4]);
            v
        };
        let sv = ShellView::App {
            view: AppView::Calculator(mk()),
            hold_charge: None,
            press_sink: 0,
        };
        let via_shell = shell_caps(&sv, 128, 64, FINE);
        let direct = draw_caps(&mk(), 128, 64, FINE);
        assert_eq!(via_shell.px, direct.px);
        assert_ne!(via_shell.px, shell_caps(&sv, 128, 64, COARSE).px);
        assert_eq!(
            shell_caps(&sv, 128, 64, COARSE).px,
            draw_caps(&mk(), 128, 64, COARSE).px
        );
    }

    #[test]
    fn tall_sizes_with_caps_do_not_panic() {
        let h = five();
        let calc = calc_shell(&h);
        let to = calc_shell(&h);
        let trans = ShellView::Transition {
            kind: calc_core::view::TransitionKind::Launch,
            frame: 4,
            frames: 8,
            from: alloc::boxed::Box::new(menu(0, ListMotion::default())),
            to: alloc::boxed::Box::new(calc_shell(&h)),
        };
        let mut typing = mk_view(&h, "(+ 1 2");
        typing.match_pos = Some(0);
        typing.hint = Some(Hint::ExtraClose(500));
        for ht in [64u32, 65, 100, 200, 1000] {
            for w in [0u32, 6, 128, 300] {
                for caps in [FINE, COARSE, NO_PITCH] {
                    let _ = draw_caps(&typing, w, ht, caps);
                    let _ = shell_caps(&calc, w, ht, caps);
                    let _ = shell_caps(&menu(1, ListMotion::default()), w, ht, caps);
                    let _ = shell_caps(&trans, w, ht, caps);
                    for f in [0u8, 11, 40, 255] {
                        let _ = shell_caps(&boot_view(f, &to), w, ht, caps);
                    }
                    let _ = shell_caps(
                        &ShellView::App {
                            view: AppView::Calculator(mk_view(&h, "(+ 1 2)")),
                            hold_charge: Some(5),
                            press_sink: fx(1),
                        },
                        w,
                        ht,
                        caps,
                    );
                }
            }
        }
    }

    // ---- review fixes: kept buffer, bounded rows, caps through every shell path ----

    #[test]
    fn history_excludes_a_kept_error_entry() {
        let mut h = five();
        h.truncate(3);
        h.push(entry("(/ 1 0)", Err("eval error: division by zero")));
        // an error keeps the buffer and shows the error entry
        let mut v = mk_view(&h, "(/ 1 0)");
        v.shown = Shown::Error(&h[3]);
        let m = draw_caps(&v, 128, 64, COARSE);
        assert!(is_history_row(&m, 10, &h[0]));
        assert!(is_history_row(&m, 21, &h[1]));
        assert!(is_history_row(&m, 32, &h[2]));
        // SHIFT+MR: a Result over a kept buffer
        let mut h2 = five();
        h2.truncate(4);
        let mut v = mk_view(&h2, "(+ 1");
        v.shown = Shown::Result(&h2[3]);
        let m = draw_caps(&v, 128, 64, COARSE);
        assert!(is_history_row(&m, 10, &h2[0]));
        assert!(is_history_row(&m, 21, &h2[1]));
        assert!(is_history_row(&m, 32, &h2[2]));
        assert!(!is_history_row(&m, 32, &h2[3]));
        // typing with nothing shown: the newest three
        let v = mk_view(&h2, "(+ 1");
        let m = draw_caps(&v, 128, 64, COARSE);
        assert!(is_history_row(&m, 10, &h2[1]));
        assert!(is_history_row(&m, 32, &h2[3]));
    }

    #[test]
    fn history_row_long_output_is_bounded() {
        let big: String = core::iter::repeat_n('7', 5000).collect();
        let t = std::time::Instant::now();
        for cols in [0usize, 1, 4, 5, 21, 50] {
            let r = history_row(&entry("1", Ok(&big)), ViewMode::Exact, cols);
            assert_eq!(r.len(), cols);
            if cols >= 5 {
                assert_eq!(r[cols - 1], '…');
                assert!(cols < 8 || r[cols - 4..cols - 1].iter().all(|&c| c == '7'));
            }
            let r = history_row(&entry(&big, Ok(&big)), ViewMode::Decimal, cols);
            assert_eq!(r.len(), cols);
            let r = history_row(&entry(&big, Ok("3")), ViewMode::Exact, cols);
            assert_eq!(r.len(), cols);
            if cols >= 5 {
                assert_eq!(r[cols - 1], '3');
                assert_eq!(r[cols - 3], '…');
            }
            let r = history_row(&entry("1", Err(&big)), ViewMode::Exact, cols);
            assert_eq!(r.len(), cols);
        }
        assert!(t.elapsed().as_secs() < 5, "took {:?}", t.elapsed());
    }

    #[test]
    fn history_row_long_output_skips_view_mode() {
        // over 64 bytes: the printed text's first chars, whatever the mode
        let long = "1".repeat(70);
        for mode in [ViewMode::Exact, ViewMode::Decimal, ViewMode::Scientific] {
            let r = history_row(&entry("a", Ok(&long)), mode, 21);
            assert_eq!(r[20], '…');
            assert!(r[4..20].iter().all(|&c| c == '1'), "{mode:?}");
        }
        // under 64 bytes: view-moded like line 2
        for (val, mode) in [
            ("1/3", ViewMode::Decimal),
            ("1204400000000000000000000", ViewMode::Scientific),
            ("1/3", ViewMode::Exact),
        ] {
            let want: String = calc_core::views::line2(val, mode);
            let r = history_row(&entry("a", Ok(val)), mode, 40);
            let got: String = r[40 - want.chars().count()..].iter().collect();
            assert_eq!(got, want, "{val} {mode:?}");
        }
        assert_ne!(
            calc_core::views::line2("1/3", ViewMode::Decimal),
            "1/3",
            "the decimal mode really reformats"
        );
    }

    #[test]
    fn caps_reach_every_calculator_path_of_the_shell() {
        let h = five();
        let mk = || {
            let mut v = mk_view(&h, "(+ 1");
            v.shown = Shown::Nothing;
            v
        };
        // (a) transition at frame 0 is the `from` calculator under the same caps
        let tr = ShellView::Transition {
            kind: calc_core::view::TransitionKind::Launch,
            frame: 0,
            frames: 8,
            from: alloc::boxed::Box::new(ShellView::App {
                view: AppView::Calculator(mk()),
                hold_charge: None,
                press_sink: 0,
            }),
            to: alloc::boxed::Box::new(menu(0, ListMotion::default())),
        };
        let a_fine = shell_caps(&tr, 128, 64, FINE);
        let a_coarse = shell_caps(&tr, 128, 64, COARSE);
        assert_eq!(a_fine.px, draw_caps(&mk(), 128, 64, FINE).px);
        assert_eq!(a_coarse.px, draw_caps(&mk(), 128, 64, COARSE).px);
        assert_ne!(a_fine.px, a_coarse.px);
        // (b) press sink: the render shifted down by the sink, and caps still matter
        let sunk = ShellView::App {
            view: AppView::Calculator(mk()),
            hold_charge: None,
            press_sink: fx(1),
        };
        let b_fine = shell_caps(&sunk, 128, 64, FINE);
        let b_coarse = shell_caps(&sunk, 128, 64, COARSE);
        assert_ne!(b_fine.px, b_coarse.px);
        for (caps, b) in [(FINE, &b_fine), (COARSE, &b_coarse)] {
            let plain = draw_caps(&mk(), 128, 64, caps);
            assert!(rows_equal(b, 1, &plain, 0, 63), "{caps:?} shifted by 1");
        }
        // (c) a boot frame that dithers the next view in
        let to = ShellView::App {
            view: AppView::Calculator(mk()),
            hold_charge: None,
            press_sink: 0,
        };
        let f = (0..=255u8)
            .rev()
            .find(|&f| motion::boot_dither_level(f) > 0)
            .expect("some boot frame dithers");
        let c_fine = shell_caps(&boot_view(f, &to), 128, 64, FINE);
        let c_coarse = shell_caps(&boot_view(f, &to), 128, 64, COARSE);
        assert_ne!(c_fine.px, c_coarse.px);
    }

    #[test]
    fn no_caps_is_the_fine_pitch_layout() {
        let h = five();
        let mut v = mk_view(&h, "(+ 1");
        v.shown = Shown::Nothing;
        let none = draw_sized(&v, 128, 64);
        assert_eq!(none.px, draw_caps(&v, 128, 64, FINE).px);
        assert_ne!(none.px, draw_caps(&v, 128, 64, COARSE).px);
        let sv = calc_shell(&h);
        let none = shell_sized(&sv, 128, 64);
        assert_eq!(none.px, shell_caps(&sv, 128, 64, FINE).px);
        assert_ne!(none.px, shell_caps(&sv, 128, 64, COARSE).px);
    }
    /// The long expression of the maintainer's mock-ups: built up, run and refined.
    fn mortgage() -> (Vec<Entry>, String) {
        let f = |r: &str| format!("(/ (* 320000 (/ {r} 12)) (- 1 (expt (+ 1 (/ {r} 12)) -360)))");
        let h = vec![
            entry(&f("0.07"), Ok("2128.967983453")),
            entry(&f("0.065"), Ok("2022.617675177")),
            entry(&f("0.0625"), Ok("1970.295041364453020394799801")),
        ];
        (h, f("0.0625"))
    }

    #[test]
    fn text_size_goldens() {
        let (h, buf) = mortgage();
        for (name, size) in [
            ("default", TextSize::Default),
            ("large", TextSize::Large),
            ("small", TextSize::Small),
            ("mixed", TextSize::Mixed),
        ] {
            let mut v = mk_view(&h, &buf);
            v.cursor = 24;
            v.shown = Shown::Result(&h[2]);
            golden(
                &format!("text-size-{name}"),
                &draw_text_size(&v, 128, 64, size),
            );
        }
    }

    #[test]
    fn a_short_display_ignores_the_text_size() {
        let (h, buf) = mortgage();
        let v = mk_view(&h, &buf);
        let plain = draw_sized(&v, 128, 32);
        for size in TextSize::ALL {
            assert_eq!(draw_text_size(&v, 128, 32, size).px, plain.px, "{size:?}");
        }
    }

    #[test]
    fn small_text_shows_the_whole_expression_and_follows_the_cursor() {
        let (h, buf) = mortgage();
        let n = buf.chars().count();
        // The underline is drawn for every cursor position, in both small layouts.
        for size in [TextSize::Small, TextSize::Mixed] {
            for long in [buf.clone(), buf.repeat(9)] {
                for cursor in 0..=long.chars().count() {
                    let mut v = mk_view(&h, &long);
                    v.shown = Shown::Nothing;
                    v.cursor = cursor;
                    let here = draw_text_size(&v, 128, 64, size);
                    v.cursor = (cursor + 1) % (long.chars().count() + 1);
                    let next = draw_text_size(&v, 128, 64, size);
                    assert_ne!(here.px, next.px, "{size:?} cursor {cursor}");
                }
            }
        }
        assert!(n > 2 * 32, "the expression takes three rows");
        // No panic on odd sizes.
        let v = mk_view(&h, &buf);
        for (w, hh) in [(1, 64), (3, 64), (4, 64), (5, 70), (128, 64), (400, 240)] {
            for size in TextSize::ALL {
                draw_text_size(&v, w, hh, size);
            }
        }
    }

    #[test]
    fn the_small_zero_has_no_cross() {
        let mut m = Mem::new(4, 6);
        draw_cell(&mut m, Point::zero(), '0', false, FACE_SMALL).unwrap();
        assert!(!m.at(1, 2) && m.count(0, 0, 4, 6) == 8);
        let mut o = Mem::new(4, 6);
        draw_cell(&mut o, Point::zero(), '0', true, FACE_SMALL).unwrap();
        assert_eq!(o.count(0, 0, 4, 6), 24 - 8);
    }

    // ---- the Sharp panel's screens, 200x120 and 160x120 (SCR1-T2, CADR-0197) ----

    /// The calc's screens from the panel file: its own logical size and the least one apps
    /// must work on (`hw/screen/panel.json` `logical`, `logical_min`).
    const PANEL_SIZES: [(u32, u32); 2] = [
        calc_board::panel_data::LOGICAL,
        calc_board::panel_data::LOGICAL_MIN,
    ];

    /// The Sharp's caps: one logical pixel is `SCALE` panel dots.
    fn sharp_caps() -> DisplayCaps {
        use calc_board::panel_data::ls027b7dh01a as p;
        DisplayCaps::with_pitch_um((p::PITCH_UM.1 as f32 * p::SCALE).round() as u32)
    }

    fn panel_shot(v: &ShellView<'_>, (w, h): (u32, u32), st: StatusView) -> Mem {
        let mut m = Mem::new(w, h);
        render_shell_status_caps(v, &st, sharp_caps(), &mut m).unwrap();
        m
    }

    fn seven_entries() -> [Entry; 7] {
        [
            entry("(+ 1 2)", Ok("3")),
            entry("(* 6 7)", Ok("42")),
            entry("(/ 1 3)", Ok("1/3")),
            entry("(sqrt 2)", Ok("1.4142135623730951")),
            entry("(+ 10 20 30)", Ok("60")),
            entry("(- 5 8)", Ok("-3")),
            entry("(* 2 2)", Ok("4")),
        ]
    }

    fn typing(h: &[Entry]) -> ShellView<'_> {
        let mut v = mk_view(h, "(+ (* 3 4) 5");
        v.depth = 1;
        ShellView::App {
            view: AppView::Calculator(v),
            hold_charge: None,
            press_sink: 0,
        }
    }

    // Its Sharp boot-picture goldens are the brand; the unbranded build has its own test above.
    #[test]
    #[cfg(not(feature = "unbranded"))]
    fn panel_goldens() {
        let h = seven_entries();
        let one = [entry("(+ 1 2)", Ok("3"))];
        let to = calc_shell(&one);
        let rest = ListMotion::default();
        let plain = StatusView::default;
        // The battery shows only when low (or animating): the glyph keeps to the right edge.
        let low = StatusView {
            battery: bat(BatteryStep::Low, false, true, true),
            ..StatusView::default()
        };
        for size in PANEL_SIZES {
            let tag = std::format!("{}x{}", size.0, size.1);
            let shots: [(&str, ShellView<'_>, StatusView); 9] = [
                ("calc-typing", typing(&h), plain()),
                ("calc-result-low", calc_shell(&one), low),
                ("menu", menu(1, rest), plain()),
                ("left-menu", left(menu(1, rest)), plain()),
                ("long-menu", long_menu(12, 5, rest), plain()),
                (
                    "about",
                    about(0, "Pocket Calculator", "SN 00001234"),
                    plain(),
                ),
                (
                    "prefs-settings",
                    prefs(PrefsLevel::Settings, 1, LineStyle::WideDash),
                    plain(),
                ),
                (
                    "prefs-options",
                    prefs(PrefsLevel::Options, 1, LineStyle::WideDash),
                    plain(),
                ),
                ("boot", boot_view(11, &to), plain()),
            ];
            for (name, v, st) in shots {
                golden(
                    &std::format!("panel-{name}-{tag}"),
                    &panel_shot(&v, size, st),
                );
            }
        }
    }

    /// More history on the taller screens, in the same 6x13 glyphs: the input line is the same
    /// pixels as on 128x64, and every earlier entry that fits shows.
    #[test]
    fn the_calculator_shows_more_history_in_the_same_glyphs() {
        let h = seven_entries();
        let v = typing(&h);
        let small = panel_shot(&v, (128, 64), StatusView::default());
        let fh = FACE_13.h;
        for size in PANEL_SIZES {
            let m = panel_shot(&v, size, StatusView::default());
            // The input line sits just above the answer's row and its underline rows.
            let (y0, y1) = (64 - 2 * fh - 2, size.1 - 2 * fh - 2);
            for r in 0..fh {
                for x in 0..13 * CHAR_W {
                    assert_eq!(
                        small.at(x, y0 + r),
                        m.at(x, y1 + r),
                        "{size:?} x {x} row {r}"
                    );
                }
            }
            // Earlier entries fill the rows up to the status strip: (120 - 9) / 13 - 2 = 6 of
            // them, against 2 on 128x64.
            let shown = |m: &Mem, y_in: u32| {
                (1..=h.len() as u32)
                    .filter(|k| y_in >= k * fh + STATUS_STRIP_H as u32)
                    .filter(|k| m.count(0, y_in - k * fh, 6, y_in - k * fh + fh) > 0)
                    .count()
            };
            assert_eq!(shown(&small, y0), 2);
            assert_eq!(shown(&m, y1), 6, "{size:?}");
        }
    }

    /// A short list (three apps) sits in the middle of a tall screen, the focus on its middle row.
    #[test]
    fn a_short_list_sits_in_the_middle_of_a_tall_screen() {
        for size in PANEL_SIZES {
            let m = panel_shot(&menu(1, ListMotion::default()), size, StatusView::default());
            let (top, rows) = tall_list_window(Layout::for_height(size.1)).unwrap();
            let mid = top + rows / 2 * TALL_LIST_PITCH;
            assert!(
                needle_at(&m, mid),
                "{size:?}: the needle on the middle row, y {mid}"
            );
            let lit: Vec<i32> = (0..size.1)
                .filter(|&y| m.count(0, y, size.0, y + 1) > 0)
                .map(|y| y as i32)
                .collect();
            let above = lit[0] - STATUS_STRIP_H;
            let below = size.1 as i32 - 1 - lit[lit.len() - 1];
            assert!(
                (above - below).abs() <= TALL_LIST_PITCH,
                "{size:?}: {lit:?}"
            );
        }
    }
}
