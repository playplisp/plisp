//! The site's themes in calc-sim (GRW1-T2; `docs/design/web-growth-1.md` §1). The tokens come
//! from WS-WEB's `web/public/themes.css`: `theme_tokens.rs` is generated from it and checked in,
//! and the test `the_tokens_match_the_site_css` fails when the two drift. To regenerate:
//! `UPDATE_THEME_TOKENS=1 cargo test -p calc-sim the_tokens_match_the_site_css`.
//!
//! Fonts: the sim draws with egui's built-in fonts (they ship inside the binary). It never
//! fetches a theme's web font: the embed loads no foreign resource.

/// An sRGB colour from the CSS (`#RRGGBB`).
pub type Rgb = [u8; 3];

/// The tokens of one theme that the sim's face uses. The names are the CSS custom properties
/// without the `--` and with `_` for `-`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The id in `theme-<id>` (and in `web/public/js/data.js` `THEME_NAMES`).
    pub id: &'static str,
    pub bg: Rgb,
    pub shadow: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub text_faint: Rgb,
    pub accent: Rgb,
    pub accent_ink: Rgb,
    pub link: Rgb,
    pub gold: Rgb,
    pub device: Rgb,
    pub device_shadow: Rgb,
    pub device_text: Rgb,
    pub device_sub: Rgb,
    pub device_pad: Rgb,
    pub bezel: Rgb,
    pub key_num: Rgb,
    pub key_op: Rgb,
    pub key_paren: Rgb,
    pub key_fn: Rgb,
    pub key_clear: Rgb,
    pub key_shift: Rgb,
    pub key_down: Rgb,
    /// Corner radii in CSS px (the sim draws them in points).
    pub r_xs: f32,
    pub r_sm: f32,
    pub r_device: f32,
}

include!("theme_tokens.rs");

impl Theme {
    /// The page behind the device is dark.
    pub fn is_dark(&self) -> bool {
        let [r, g, b] = self.bg.map(u32::from);
        r * 299 + g * 587 + b * 114 < 96_000
    }
}

/// The site's default (`web/public/js/theme-boot.js`), and the sim's: "Vaporwave: Neon Arcade".
pub const DEFAULT_THEME: &str = "vapor-arcade";

/// The theme with this id, if the site has it.
pub fn by_id(id: &str) -> Option<&'static Theme> {
    THEMES.iter().find(|t| t.id == id)
}

/// The default theme.
pub fn default_theme() -> &'static Theme {
    by_id(DEFAULT_THEME).expect("the default theme is in themes.css")
}

/// The theme for a `?theme=` value or a `--theme` flag: a missing or unknown id is the default
/// (`docs/design/web-growth-1.md` §1).
pub fn from_param(id: Option<&str>) -> &'static Theme {
    id.and_then(by_id).unwrap_or_else(default_theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSS: &str = include_str!("../../web/public/themes.css");
    const GENERATED: &str = include_str!("theme_tokens.rs");
    const COLOURS: [&str; 22] = [
        "bg",
        "shadow",
        "text",
        "text-muted",
        "text-faint",
        "accent",
        "accent-ink",
        "link",
        "gold",
        "device",
        "device-shadow",
        "device-text",
        "device-sub",
        "device-pad",
        "bezel",
        "key-num",
        "key-op",
        "key-paren",
        "key-fn",
        "key-clear",
        "key-shift",
        "key-down",
    ];
    const RADII: [&str; 3] = ["r-xs", "r-sm", "r-device"];

    /// Each `.theme-<id>{…}` block of the CSS, as (id, [(token, value)]).
    fn parse(css: &str) -> Vec<(String, Vec<(String, String)>)> {
        let mut out = Vec::new();
        let mut rest = css;
        while let Some(i) = rest.find(".theme-") {
            rest = &rest[i + ".theme-".len()..];
            let Some(open) = rest.find('{') else { break };
            let id = &rest[..open];
            let Some(close) = rest.find('}') else { break };
            let body = &rest[open + 1..close];
            rest = &rest[close + 1..];
            // Only a plain block (the selectors after the themes name elements: `.theme-x h1`).
            if id.contains([' ', ',', ':', '[']) {
                continue;
            }
            let decls = body
                .split(';')
                .filter_map(|d| d.trim().strip_prefix("--"))
                .filter_map(|d| d.split_once(':'))
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                .collect();
            out.push((id.to_string(), decls));
        }
        out
    }

    fn hex(v: &str) -> Rgb {
        let h = v
            .strip_prefix('#')
            .unwrap_or_else(|| panic!("{v}: not #RRGGBB"));
        assert_eq!(h.len(), 6, "{v}: not #RRGGBB");
        let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap();
        [b(0), b(2), b(4)]
    }

    fn px(v: &str) -> f32 {
        v.strip_suffix("px")
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{v}: not Npx"))
    }

    /// The text of `theme_tokens.rs` for this CSS.
    fn render(css: &str) -> String {
        let themes = parse(css);
        assert!(!themes.is_empty(), "no .theme-<id> block in themes.css");
        let mut s = String::from(
            "// Generated from web/public/themes.css by calc-sim/src/theme.rs (the test\n\
             // `the_tokens_match_the_site_css`). Do not edit: change the CSS, then run\n\
             // `UPDATE_THEME_TOKENS=1 cargo test -p calc-sim the_tokens_match_the_site_css`.\n\n",
        );
        s += &format!(
            "/// Every theme of the site, in the CSS's order.\npub const THEMES: [Theme; {}] = [\n",
            themes.len()
        );
        for (id, decls) in &themes {
            let get = |k: &str| {
                decls
                    .iter()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.as_str())
                    .unwrap_or_else(|| panic!("theme-{id} has no --{k}"))
            };
            s += "    Theme {\n";
            s += &format!("        id: {id:?},\n");
            for k in COLOURS {
                let [r, g, b] = hex(get(k));
                s += &format!("        {}: [{r}, {g}, {b}],\n", k.replace('-', "_"));
            }
            for k in RADII {
                s += &format!("        {}: {:?},\n", k.replace('-', "_"), px(get(k)));
            }
            s += "    },\n";
        }
        s += "];\n";
        s
    }

    #[test]
    fn the_tokens_match_the_site_css() {
        let want = render(CSS);
        if want.replace("\r\n", "\n") != GENERATED.replace("\r\n", "\n") {
            if std::env::var_os("UPDATE_THEME_TOKENS").is_some() {
                let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/theme_tokens.rs");
                std::fs::write(path, &want).unwrap();
                panic!("theme_tokens.rs rewritten from themes.css: build and test again");
            }
            panic!(
                "calc-sim/src/theme_tokens.rs has drifted from web/public/themes.css; run \
                 UPDATE_THEME_TOKENS=1 cargo test -p calc-sim the_tokens_match_the_site_css"
            );
        }
    }

    #[test]
    fn the_embed_page_is_transparent() {
        // The embed page shows the host page round the device and while the wasm loads (the
        // the maintainer, 2026-11-22): no background in embed.css or embed-start.js. The desktop page
        // (index.html) keeps the default theme's `--bg`.
        assert!(include_str!("../embed.css").contains("background: transparent;"));
        assert!(!include_str!("../embed-start.js").contains("background"));
        let [r, g, b] = default_theme().bg;
        let bg = format!("background: #{r:02x}{g:02x}{b:02x};");
        assert!(
            include_str!("../index.html").contains(&bg),
            "index.html: {bg}"
        );
    }

    #[test]
    fn the_site_ids_are_all_here_and_the_default_is_neon_arcade() {
        // The ids the site's picker offers (data.js THEME_NAMES); each must be a theme here.
        let data = include_str!("../../web/public/js/data.js");
        let names = &data[data.find("THEME_NAMES").expect("THEME_NAMES in data.js")..];
        let names = &names[..names.find("];").expect("THEME_NAMES ends with ];")];
        for t in THEMES.iter() {
            assert!(
                names.contains(&format!("id: '{}'", t.id)),
                "{} not in THEME_NAMES",
                t.id
            );
        }
        assert_eq!(
            names.matches("id: '").count(),
            THEMES.len(),
            "THEME_NAMES and themes.css differ"
        );
        assert_eq!(default_theme().id, "vapor-arcade");
        assert_eq!(from_param(None).id, "vapor-arcade");
        assert_eq!(from_param(Some("nope")).id, "vapor-arcade");
        assert_eq!(from_param(Some("coal")).id, "coal");
        assert_eq!(by_id("vapor-arcade").unwrap().accent, [0x00, 0xE5, 0xFF]);
    }
}
