// made by hw/screen/panel.py from hw/screen/panel.json; do not edit.
// Lengths in micrometres from the outline's top-left corner, seen from the front.

/// The calc's logical screen: its panel's (CADR-0197).
pub const LOGICAL: (u32, u32) = (200, 120);
/// The least logical screen every app must work on (CADR-0194, CADR-0197).
pub const LOGICAL_MIN: (u32, u32) = (160, 120);
pub const CALC: &str = "ls027b7dh01a";
/// The frame the code draws until SCR1-T9 (panel.json `frame`), else the calc's logical screen.
pub const FRAME: (u32, u32) = (200, 120);

/// Sharp LS027B7DH01A 2.7" memory LCD.
pub mod ls027b7dh01a {
    pub const ID: &str = "ls027b7dh01a";
    pub const PIXELS: (u32, u32) = (400, 240);
    pub const LOGICAL: (u32, u32) = (200, 120);
    /// The default scale and whether it blends (a fractional scale), then every other (scale, blend).
    pub const SCALE: f32 = 2.0;
    pub const BLEND: bool = false;
    pub const SCALES: &[(f32, bool)] = &[(2.0, false)];
    pub const EMISSIVE: bool = false;
    pub const OUTLINE_UM: (u32, u32, u32) = (62800, 42820, 1640);
    pub const WINDOW_UM: (u32, u32) = (58800, 35280);
    pub const WINDOW_POS_UM: (u32, u32) = (2000, 2000);
    pub const ACTIVE_UM: (u32, u32) = (58800, 35280);
    pub const ACTIVE_POS_UM: (u32, u32) = (2000, 2000);
    pub const PITCH_UM: (u32, u32) = (147, 147);
    pub const DOT_UM: (u32, u32) = (147, 147);
    pub const BACKGROUND: [u8; 3] = [215, 217, 214];
    pub const INK: [u8; 3] = [25, 27, 29];
    /// The glass round the pixels (tones.edge; the background when the panel gives none).
    pub const EDGE: [u8; 3] = [181, 183, 180];
    pub const RESPONSE_MS: Option<(u16, u16)> = Some((10, 20));
    pub const ESTIMATED: bool = true;
    /// The case-study unit's panel (CADR-0210): the sims offer it with its lag on and the blur.
    pub const CASE_STUDY: bool = false;
    /// The share of a dot's darkness the sims spread into its four neighbours (0: none).
    pub const BLUR: f32 = 0.0;
}

/// BuyDisplay ERC12864FSF-6 2.7" FSTN.
pub mod erc12864fsf_6 {
    pub const ID: &str = "erc12864fsf-6";
    pub const PIXELS: (u32, u32) = (128, 64);
    pub const LOGICAL: (u32, u32) = (128, 64);
    /// The default scale and whether it blends (a fractional scale), then every other (scale, blend).
    pub const SCALE: f32 = 1.0;
    pub const BLEND: bool = false;
    pub const SCALES: &[(f32, bool)] = &[(1.0, false)];
    pub const EMISSIVE: bool = false;
    pub const OUTLINE_UM: (u32, u32, u32) = (65000, 36000, 2000);
    pub const WINDOW_UM: (u32, u32) = (61000, 31000);
    pub const WINDOW_POS_UM: (u32, u32) = (2000, 2500);
    pub const ACTIVE_UM: (u32, u32) = (61410, 30690);
    pub const ACTIVE_POS_UM: (u32, u32) = (1795, 2655);
    pub const PITCH_UM: (u32, u32) = (480, 480);
    pub const DOT_UM: (u32, u32) = (450, 450);
    pub const BACKGROUND: [u8; 3] = [174, 176, 172];
    pub const INK: [u8; 3] = [28, 30, 30];
    /// The glass round the pixels (tones.edge; the background when the panel gives none).
    pub const EDGE: [u8; 3] = [174, 176, 172];
    pub const RESPONSE_MS: Option<(u16, u16)> = Some((170, 280));
    pub const ESTIMATED: bool = true;
    /// The case-study unit's panel (CADR-0210): the sims offer it with its lag on and the blur.
    pub const CASE_STUDY: bool = true;
    /// The share of a dot's darkness the sims spread into its four neighbours (0: none).
    pub const BLUR: f32 = 0.12;
}

/// Newhaven NHD-C12864FA-RN-FTW-3V.
pub mod nhd_c12864fa {
    pub const ID: &str = "nhd-c12864fa";
    pub const PIXELS: (u32, u32) = (128, 64);
    pub const LOGICAL: (u32, u32) = (128, 64);
    /// The default scale and whether it blends (a fractional scale), then every other (scale, blend).
    pub const SCALE: f32 = 1.0;
    pub const BLEND: bool = false;
    pub const SCALES: &[(f32, bool)] = &[(1.0, false)];
    pub const EMISSIVE: bool = false;
    pub const OUTLINE_UM: (u32, u32, u32) = (56000, 39000, 2000);
    pub const WINDOW_UM: (u32, u32) = (50000, 25000);
    pub const WINDOW_POS_UM: (u32, u32) = (3000, 2000);
    pub const ACTIVE_UM: (u32, u32) = (46050, 23010);
    pub const ACTIVE_POS_UM: (u32, u32) = (4970, 3000);
    pub const PITCH_UM: (u32, u32) = (360, 360);
    pub const DOT_UM: (u32, u32) = (330, 330);
    pub const BACKGROUND: [u8; 3] = [174, 176, 172];
    pub const INK: [u8; 3] = [28, 30, 30];
    /// The glass round the pixels (tones.edge; the background when the panel gives none).
    pub const EDGE: [u8; 3] = [174, 176, 172];
    pub const RESPONSE_MS: Option<(u16, u16)> = Some((170, 280));
    pub const ESTIMATED: bool = false;
    /// The case-study unit's panel (CADR-0210): the sims offer it with its lag on and the blur.
    pub const CASE_STUDY: bool = false;
    /// The share of a dot's darkness the sims spread into its four neighbours (0: none).
    pub const BLUR: f32 = 0.0;
}

/// Crystalfontz CFAF240320J0-028TN 2.8" IPS TFT.
pub mod cfaf240320j0_028tn {
    pub const ID: &str = "cfaf240320j0-028tn";
    pub const PIXELS: (u32, u32) = (320, 240);
    pub const LOGICAL: (u32, u32) = (160, 120);
    /// The default scale and whether it blends (a fractional scale), then every other (scale, blend).
    pub const SCALE: f32 = 2.0;
    pub const BLEND: bool = false;
    pub const SCALES: &[(f32, bool)] = &[(2.0, false)];
    pub const EMISSIVE: bool = true;
    pub const OUTLINE_UM: (u32, u32, u32) = (69200, 50000, 4550);
    pub const WINDOW_UM: (u32, u32) = (57600, 43200);
    pub const WINDOW_POS_UM: (u32, u32) = (3050, 3400);
    pub const ACTIVE_UM: (u32, u32) = (57600, 43200);
    pub const ACTIVE_POS_UM: (u32, u32) = (3050, 3400);
    pub const PITCH_UM: (u32, u32) = (180, 180);
    pub const DOT_UM: (u32, u32) = (180, 180);
    pub const BACKGROUND: [u8; 3] = [174, 176, 172];
    pub const INK: [u8; 3] = [28, 30, 30];
    /// The glass round the pixels (tones.edge; the background when the panel gives none).
    pub const EDGE: [u8; 3] = [174, 176, 172];
    pub const RESPONSE_MS: Option<(u16, u16)> = None;
    pub const ESTIMATED: bool = true;
    /// The case-study unit's panel (CADR-0210): the sims offer it with its lag on and the blur.
    pub const CASE_STUDY: bool = false;
    /// The share of a dot's darkness the sims spread into its four neighbours (0: none).
    pub const BLUR: f32 = 0.0;
}
