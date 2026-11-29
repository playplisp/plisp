//! WS-PL-27: the factory stations' screens in 16 colours. Each `tests/rig16/*.edn` is a station
//! screen's draw list at the rig's logical 240 × 160 (the 480 × 320 TFT at 2×), Chinese first.
//! The test renders each through the real reader, `flatten` and `render_draw16`, and checks the
//! role colours and that the 1-bit fall still separates text from background.
//!
//! `PLISP_RIG16_PNG=<dir> cargo test -p calc-device --test rig16` also writes each screen as a PNG
//! at the panel's 480 × 320, in colour and as a 1-bit calc would show it.
use calc_core::clojure_app::flatten;
use calc_core::env::Env;
use calc_core::eval::eval;
use calc_core::palette16::{self, PALETTE16};
use calc_core::reader::read;
use calc_device::screen::{Frame16, render_draw16};

const W: u32 = 240;
const H: u32 = 160;

fn screen(name: &str) -> Frame16 {
    let path = format!("{}/tests/rig16/{name}.edn", env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(&path).unwrap();
    let env = Env::with_prelude();
    let v = eval(&read(&src).unwrap(), &env).unwrap();
    let cmds = flatten(&v).unwrap_or_else(|e| panic!("{name}: {e}"));
    let f = render_draw16(&cmds, W, H);
    if let Ok(dir) = std::env::var("PLISP_RIG16_PNG") {
        write_png(&f, &format!("{dir}/{name}.png"), false);
        write_png(&f, &format!("{dir}/{name}-1bit.png"), true);
    }
    f
}

/// At 2× by nearest neighbour, as the panel shows it.
fn write_png(f: &Frame16, path: &str, one_bit: bool) {
    let rgb = f.to_rgb888();
    let mut img = image::RgbImage::new(f.w * 2, f.h * 2);
    for y in 0..f.h * 2 {
        for x in 0..f.w * 2 {
            let i = ((y / 2) * f.w + x / 2) as usize;
            let px = if one_bit {
                let c = PALETTE16[if palette16::lit(f.px[i]) { 0 } else { 1 }].rgb;
                [(c >> 16) as u8, (c >> 8) as u8, c as u8]
            } else {
                [rgb[i * 3], rgb[i * 3 + 1], rgb[i * 3 + 2]]
            };
            img.put_pixel(x, y, image::Rgb(px));
        }
    }
    img.save(path).unwrap();
}

fn idx(name: &str) -> u8 {
    palette16::index_of(name).unwrap()
}

/// The screen's background (a corner below the header) is its role's colour, and some pixels
/// are its text colour.
fn check(name: &str, bg: &str, fg: &str) {
    let f = screen(name);
    assert_eq!(f.get(2, H as i32 - 2), Some(idx(bg)), "{name}: background");
    assert_eq!(f.get(2, 2), Some(idx("slate")), "{name}: header");
    let text = f.px[(22 * W) as usize..].iter().filter(|&&p| p == idx(fg)).count();
    assert!(text > 200, "{name}: only {text} text pixels");
    assert_ne!(palette16::lit(idx(bg)), palette16::lit(idx(fg)), "{name}: 1-bit fall");
}

#[test]
fn rig16_station_screens_draw_in_their_role_colours() {
    check("idle", "black", "snow");
    check("run", "yellow", "black");
    check("ok", "green", "black");
    check("ng", "red", "snow");
    check("fault", "orange", "black");
}

#[test]
fn rig16_frame_starts_as_paper_and_converts() {
    let f = render_draw16(&[], 3, 2);
    assert_eq!(f.px, vec![palette16::PAPER; 6]);
    assert_eq!(f.to_rgb888()[..3], [0xae, 0xb0, 0xac]);
    assert_eq!(f.to_rgb565()[0], palette16::rgb565(palette16::PAPER));
    assert_eq!(f.get(3, 0), None);
}

#[test]
fn rig16_xor_flips_each_colour_by_its_bit() {
    use calc_core::view::{DrawCmd, Ink};
    let cmds = [
        DrawCmd::Fill { x: 1, y: 0, w: 1, h: 1, ink: Ink::Color(idx("red")) },
        DrawCmd::Fill { x: 0, y: 0, w: 3, h: 1, ink: Ink::Xor },
    ];
    let f = render_draw16(&cmds, 3, 1);
    assert_eq!(f.px, vec![palette16::INK, palette16::PAPER, palette16::INK]);
}

/// Black text on green (the OK screen), inverted, still reads: green falls to paper, so it
/// becomes ink, and black becomes paper, as on a 1-bit host.
#[test]
fn rig16_invert_keeps_text_on_a_light_colour() {
    use calc_core::view::{DrawCmd, Ink};
    let cmds = [
        DrawCmd::Fill { x: 0, y: 0, w: 2, h: 1, ink: Ink::Color(idx("green")) },
        DrawCmd::Fill { x: 1, y: 0, w: 1, h: 1, ink: Ink::Black },
        DrawCmd::Invert { x: 0, y: 0, w: 2, h: 1 },
    ];
    let f = render_draw16(&cmds, 2, 1);
    assert_eq!(f.px, vec![palette16::INK, palette16::PAPER]);
}
