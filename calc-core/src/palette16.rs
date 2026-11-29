//! The 16-colour palette `rig16` (WS-PL-27, CADR-0206). Source: `calc-core/palette16.json`; this
//! table is derived from it and the test below fails, printing the table it expects, when the two
//! differ.
//!
//! A host that declares `:display/depth 4` (the factory stations' TFT) shows every index as its
//! colour. A 1-bit host (the calc) shows each index as its `bit`: 1 lit, 0 unlit. Index 0 is the
//! calc's ink (`:black`) and index 1 its paper (`:white`), so a 1-bit app looks the same on both.

/// One palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color16 {
    /// The `:ink` keyword, without the colon.
    pub name: &'static str,
    /// The Simplified Chinese name, for the station screens and the docs.
    pub zh: &'static str,
    /// 24-bit sRGB, `0xRRGGBB`.
    pub rgb: u32,
    /// What it falls to on a 1-bit host: `true` lit (ink), `false` unlit (paper).
    pub lit: bool,
}

/// Index of the ink colour (`:black`).
pub const INK: u8 = 0;
/// Index of the paper colour (`:white`), what `[:clear]` draws.
pub const PAPER: u8 = 1;

const fn c(name: &'static str, zh: &'static str, rgb: u32, lit: bool) -> Color16 {
    Color16 { name, zh, rgb, lit }
}

/// The palette, by index.
pub const PALETTE16: [Color16; 16] = [
    c("black", "墨", 0x1c1e1e, true),
    c("white", "纸", 0xaeb0ac, false),
    c("snow", "雪白", 0xf4f4ef, false),
    c("silver", "银灰", 0xd4d6d1, false),
    c("stone", "石灰", 0x7d817f, true),
    c("slate", "深灰", 0x3c4245, true),
    c("navy", "藏青", 0x1e3762, true),
    c("blue", "蓝", 0x2d6bd2, true),
    c("cyan", "青", 0x3fb4cc, false),
    c("green", "绿", 0x34a856, false),
    c("forest", "深绿", 0x1b5a31, true),
    c("yellow", "黄", 0xf2c12e, false),
    c("orange", "橙", 0xe8762b, false),
    c("red", "红", 0xc4302a, true),
    c("maroon", "暗红", 0x7a1f1e, true),
    c("violet", "紫", 0x8656c2, true),
];

/// A screen role: a background and the text drawn on it (the station's states, `factory-test.md`
/// §13.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Role16 {
    pub role: &'static str,
    pub bg: u8,
    pub fg: u8,
}

/// The roles, from the same file.
pub const ROLES16: [Role16; 7] = [
    Role16 { role: "idle", bg: 0, fg: 2 },
    Role16 { role: "run", bg: 11, fg: 0 },
    Role16 { role: "wait", bg: 11, fg: 0 },
    Role16 { role: "ok", bg: 9, fg: 0 },
    Role16 { role: "ng", bg: 13, fg: 2 },
    Role16 { role: "fault", bg: 12, fg: 0 },
    Role16 { role: "info", bg: 2, fg: 0 },
];

/// The index of a colour name (`"red"`), or `None`.
pub fn index_of(name: &str) -> Option<u8> {
    PALETTE16.iter().position(|c| c.name == name).map(|i| i as u8)
}

/// The colour of `index` as RGB565, as an SPI panel takes it (`index & 15`).
pub const fn rgb565(index: u8) -> u16 {
    let rgb = PALETTE16[(index & 15) as usize].rgb;
    let (r, g, b) = ((rgb >> 16) & 0xff, (rgb >> 8) & 0xff, rgb & 0xff);
    (((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)) as u16
}

/// Whether `index` is lit on a 1-bit host (`index & 15`).
pub const fn lit(index: u8) -> bool {
    PALETTE16[(index & 15) as usize].lit
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::String;
    use std::vec::Vec;

    const JSON: &str = include_str!("../palette16.json");

    /// The value of `"key": ...` in one line of the file (the file keeps one entry per line).
    fn field<'a>(line: &'a str, key: &str) -> &'a str {
        let at = line.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key} in {line}"));
        let rest = line[at + key.len() + 3..].trim_start();
        if let Some(s) = rest.strip_prefix('"') {
            &s[..s.find('"').unwrap()]
        } else {
            let end = rest.find([',', '}']).unwrap();
            rest[..end].trim()
        }
    }

    fn luminance(rgb: u32) -> f64 {
        let f = |c: u32| {
            let c = c as f64 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f((rgb >> 16) & 0xff) + 0.7152 * f((rgb >> 8) & 0xff) + 0.0722 * f(rgb & 0xff)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn palette16_matches_its_json() {
        let colors: Vec<String> = JSON
            .lines()
            .filter(|l| l.contains("\"index\""))
            .map(|l| {
                assert!(matches!(field(l, "bit"), "0" | "1"), "bit is 0 or 1: {l}");
                let hex = field(l, "hex").trim_start_matches('#');
                format!(
                    "    c(\"{}\", \"{}\", 0x{}, {}),",
                    field(l, "name"),
                    field(l, "zh"),
                    hex,
                    field(l, "bit") == "1"
                )
            })
            .collect();
        let roles: Vec<String> = JSON
            .lines()
            .filter(|l| l.contains("\"role\""))
            .map(|l| {
                let ix = |k| index_of(field(l, k)).unwrap_or_else(|| panic!("{k} in {l}"));
                format!(
                    "    Role16 {{ role: \"{}\", bg: {}, fg: {} }},",
                    field(l, "role"),
                    ix("bg"),
                    ix("fg")
                )
            })
            .collect();
        let have_colors: Vec<String> = PALETTE16
            .iter()
            .map(|c| format!("    c(\"{}\", \"{}\", 0x{:06x}, {}),", c.name, c.zh, c.rgb, c.lit))
            .collect();
        let have_roles: Vec<String> = ROLES16
            .iter()
            .map(|r| format!("    Role16 {{ role: \"{}\", bg: {}, fg: {} }},", r.role, r.bg, r.fg))
            .collect();
        assert_eq!(
            have_colors,
            colors,
            "PALETTE16 differs from palette16.json; it should be:\n{}",
            colors.join("\n")
        );
        assert_eq!(
            have_roles,
            roles,
            "ROLES16 differs from palette16.json; it should be:\n{}",
            roles.join("\n")
        );
        // The indices in the file are 0..15 in order.
        for (i, l) in JSON.lines().filter(|l| l.contains("\"index\"")).enumerate() {
            assert_eq!(field(l, "index"), format!("{i}"));
        }
    }

    #[test]
    fn palette16_ink_and_paper_are_the_calcs() {
        assert_eq!(PALETTE16[INK as usize].name, "black");
        assert_eq!(PALETTE16[PAPER as usize].name, "white");
        // CADR-0189's default pair, 7.66:1.
        assert_eq!(PALETTE16[INK as usize].rgb, 0x1c1e1e);
        assert_eq!(PALETTE16[PAPER as usize].rgb, 0xaeb0ac);
        assert!(lit(INK) && !lit(PAPER));
    }

    #[test]
    fn palette16_names_are_unique_and_found() {
        for (i, c) in PALETTE16.iter().enumerate() {
            assert_eq!(index_of(c.name), Some(i as u8));
        }
        assert_eq!(index_of("xor"), None);
    }

    #[test]
    fn palette16_roles_read_in_colour_and_in_1_bit() {
        for r in ROLES16 {
            let (bg, fg) = (PALETTE16[r.bg as usize], PALETTE16[r.fg as usize]);
            let k = contrast(bg.rgb, fg.rgb);
            assert!(k >= 4.5, "{}: {} on {} is {k:.2}:1, under 4.5", r.role, fg.name, bg.name);
            assert_ne!(bg.lit, fg.lit, "{}: fg and bg fall to the same bit", r.role);
        }
    }

    #[test]
    fn palette16_rgb565_rounds_down() {
        assert_eq!(rgb565(INK), (0x1c >> 3) << 11 | (0x1e >> 2) << 5 | (0x1e >> 3));
        assert_eq!(rgb565(16), rgb565(0));
    }
}
