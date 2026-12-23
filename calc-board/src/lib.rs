//! Board profiles: the facts of each board and its parts, as data (CADR-0010, CADR-0053).
//!
//! `no_std`, no dependencies, no logic: only types and constants. The firmware reads it, and
//! calc-sim reads it when WS-CL chooses, so a panel's numbers exist in one place. Owner: WS-FW.
//!
//! The display fields arrive with contract request WS-FW-1 (`DisplayProfile`, one constant per
//! ordered panel, names from `docs/design/capabilities.md` §4.3, CADR-0049). The function from
//! a `DisplayProfile` to capability entries is contract request WS-PL-16, not here.
#![no_std]

/// The panels' numbers, written from `hw/screen/panel.json` by `hw/screen/panel.py` (WS-FW-13).
pub mod panel_data;

/// The version of the profile data's shape. It goes up when a field is added or changes meaning.
/// 1: the display fields (`DisplayProfile`) are the first shape. 2: the pins (`BoardPins`).
/// 3: `BoardPins::power`. 4: `clock` and `pads`. 5: `usb`; no volume slider (CADR-0157); the power
/// part's charge and cradle signals, and `usb_present` is active low (WS-FW-11). 6: `DisplayPins::Sharp`
/// (`SharpPanelPins`): the calc board's Sharp memory LCD and its on/off circuit (CADR-0197, CADR-0200, WS-HW-11).
/// 7: the `FRANKENPLISP` board (WS-FW-24): `SharpPanelPins::control` (`SharpControl`, a latch or one DISP pin),
/// `WheelPins::buttons` and `BoardPins::key_c`.
pub const PROFILE_FORMAT: u32 = 7;

/// The panel technology: the word for `:display/tech`. A closed list. The name is WS-CL's
/// proposal; WS-PL decides whether it joins the registry.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayTech {
    /// Film-compensated STN: reflective, dark pixels on a light gray background, no backlight.
    Fstn,
}

/// The display facts of one panel (CADR-0053 decision 4). Whole numbers with the unit in the
/// name. Data only: every field is `pub`.
///
/// How "estimated" and "unknown" differ: `estimated` is true when a value is an estimate (a
/// number is there, but no datasheet gave it). `None` means there is no value at all. The
/// registry fields are plain integers and are always present; the geometry fields that WS-CL
/// proposed are `Option` so that a value no datasheet gives yet is never invented.
///
/// `#[non_exhaustive]`: every profile is a constant in this crate, and other crates only read
/// them. So a new field (the outline size, for example) never breaks a reader.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisplayProfile {
    /// Width in pixels. Registry: `:display/w`.
    pub w_px: u16,
    /// Height in pixels. Registry: `:display/h`.
    pub h_px: u16,
    /// Bits per pixel. Registry: `:display/depth`.
    pub depth_bits: u8,
    /// Pixel pitch in micrometres. Registry: `:display/pitch-um`.
    pub pitch_um: u32,
    /// Active area width in micrometres. Registry: `:display/active-w-um`.
    pub active_w_um: u32,
    /// Active area height in micrometres. Registry: `:display/active-h-um`.
    pub active_h_um: u32,
    /// The panel emits light. Registry: `:display/emissive` (present or absent).
    pub emissive: bool,
    /// Panel technology. Proposed (WS-FW-1): `:display/tech`.
    pub tech: DisplayTech,
    /// Viewing window width in micrometres. Proposed (WS-FW-1): `:display/window-w-um`.
    pub window_w_um: Option<u32>,
    /// Viewing window height in micrometres. Proposed (WS-FW-1): `:display/window-h-um`.
    pub window_h_um: Option<u32>,
    /// Window left edge, from the outline's top-left corner, in micrometres.
    /// Proposed (WS-FW-1): `:display/window-x-um`.
    pub window_x_um: Option<u32>,
    /// Window top edge, from the outline's top-left corner, in micrometres.
    /// Proposed (WS-FW-1): `:display/window-y-um`.
    pub window_y_um: Option<u32>,
    /// Active area left edge, from the outline's top-left corner, in micrometres.
    /// Proposed (WS-FW-1): `:display/active-x-um`.
    pub active_x_um: Option<u32>,
    /// Active area top edge, from the outline's top-left corner, in micrometres.
    /// Proposed (WS-FW-1): `:display/active-y-um`.
    pub active_y_um: Option<u32>,
    /// Dot size in micrometres. Proposed (WS-FW-1): `:display/dot-um`.
    pub dot_um: Option<u32>,
    /// Rise time in milliseconds, typical at 25 C. Proposed (WS-FW-1): `:display/rise-ms`.
    pub rise_ms: Option<u16>,
    /// Fall time in milliseconds, typical at 25 C. Proposed (WS-FW-1): `:display/fall-ms`.
    pub fall_ms: Option<u16>,
    /// True when some value in this profile is an estimate, not a datasheet value.
    /// Proposed (WS-FW-1).
    pub estimated: bool,
}

/// Newhaven NHD-C12864FA-RN-FTW-3V (PB1-02). Source: `docs/workstreams/WS-HW/parts/perfboard-calc.md`
/// §7, datasheet mechanical drawing rev 1A (2025-03-06). Origin: top-left of the outline.
pub const NHD_C12864FA: DisplayProfile = profile(
    panel_data::nhd_c12864fa::PIXELS,
    panel_data::nhd_c12864fa::PITCH_UM,
    panel_data::nhd_c12864fa::DOT_UM,
    panel_data::nhd_c12864fa::ACTIVE_UM,
    panel_data::nhd_c12864fa::ACTIVE_POS_UM,
    panel_data::nhd_c12864fa::WINDOW_UM,
    panel_data::nhd_c12864fa::WINDOW_POS_UM,
    panel_data::nhd_c12864fa::EMISSIVE,
    panel_data::nhd_c12864fa::RESPONSE_MS,
    panel_data::nhd_c12864fa::ESTIMATED,
);

/// BuyDisplay ERC12864FSF-6 (PB1-15), the calc board's panel. No datasheet was read (BuyDisplay refuses automated
/// reads): `hw/screen/panel.json` names the estimated fields, and `estimated` is true.
pub const ERC12864FSF_6: DisplayProfile = profile(
    panel_data::erc12864fsf_6::PIXELS,
    panel_data::erc12864fsf_6::PITCH_UM,
    panel_data::erc12864fsf_6::DOT_UM,
    panel_data::erc12864fsf_6::ACTIVE_UM,
    panel_data::erc12864fsf_6::ACTIVE_POS_UM,
    panel_data::erc12864fsf_6::WINDOW_UM,
    panel_data::erc12864fsf_6::WINDOW_POS_UM,
    panel_data::erc12864fsf_6::EMISSIVE,
    panel_data::erc12864fsf_6::RESPONSE_MS,
    panel_data::erc12864fsf_6::ESTIMATED,
);

/// A profile from the one panel file (`hw/screen/panel.json`, written into `panel_data` by `hw/screen/panel.py`,
/// WS-FW-13). Both panels are FSTN, square pixels, 1 bit.
#[allow(clippy::too_many_arguments)]
const fn profile(
    pixels: (u32, u32),
    pitch: (u32, u32),
    dot: (u32, u32),
    active: (u32, u32),
    active_pos: (u32, u32),
    window: (u32, u32),
    window_pos: (u32, u32),
    emissive: bool,
    response: Option<(u16, u16)>,
    estimated: bool,
) -> DisplayProfile {
    assert!(pitch.0 == pitch.1 && dot.0 == dot.1, "square pixels");
    DisplayProfile {
        w_px: pixels.0 as u16,
        h_px: pixels.1 as u16,
        depth_bits: 1,
        pitch_um: pitch.0,
        active_w_um: active.0,
        active_h_um: active.1,
        emissive,
        tech: DisplayTech::Fstn,
        window_w_um: Some(window.0),
        window_h_um: Some(window.1),
        window_x_um: Some(window_pos.0),
        window_y_um: Some(window_pos.1),
        active_x_um: Some(active_pos.0),
        active_y_um: Some(active_pos.1),
        dot_um: Some(dot.0),
        rise_ms: match response {
            Some(r) => Some(r.0),
            None => None,
        },
        fall_ms: match response {
            Some(r) => Some(r.1),
            None => None,
        },
        estimated,
    }
}

/// One scroll wheel's GPIOs: phases A and B and the push switch (inputs, pull-up, switch active
/// low). With `buttons` there is no quadrature: the three are push buttons to ground (inputs,
/// pull-up, active low), `a` is UP, `b` is DOWN and `sw` is PUSH. `swap` is the wheel's direction (CADR-0106 decision 2): true = exchange A and B before the
/// recognizer, so that `+` is the rim rolled toward the top. `None` = the real part was never wired,
/// so nobody knows.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct WheelPins {
    pub a: u8,
    pub b: u8,
    pub sw: u8,
    pub swap: Option<bool>,
    /// True: three buttons, not a quadrature wheel (WS-FW-24).
    pub buttons: bool,
}

/// How the keys reach the MCU. Rows and columns are `KEYMAP`'s (CONTRACTS §12.4).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Keys {
    /// The MCU scans the matrix: rows driven, columns with pull-ups.
    Matrix { rows: [u8; 5], cols: [u8; 6] },
    /// The TI TCA8418 scans it, on its own I2C bus: KEYMAP rows on ROW0..4, columns on COL0..5.
    Tca8418 { sda: u8, scl: u8, int: u8, reset: u8 },
}

/// The pins of a Sharp LS027B7DH01A memory LCD. `control` is how the board turns the panel on and keeps VCOM moving.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SharpPanelPins {
    /// SPI clock, write only (SPI0 SCK).
    pub sclk: u8,
    /// SPI data to the panel (SPI0 TX).
    pub si: u8,
    /// Chip select, active HIGH.
    pub scs: u8,
    pub control: SharpControl,
}

/// The panel's on/off wiring.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SharpControl {
    /// The calc board's circuit that keeps the panel on while the RP2350 has no power (`hw/calc-board/calc_board.py`,
    /// "Display"; CADR-0197, CADR-0200, WS-HW-11). The MCU has no DISP pin and no EXTCOMIN pin here: one bit on the
    /// cell's rail turns the panel's 5 V, DISP and EXTCOMIN on and off, and EXTCOMIN is the clock chip's CLKOUT
    /// (EXTMODE is high). The bit is off after the cell was out or under 3.08 V.
    Latch {
        /// Output, low at rest: a HIGH pulse turns the panel on, at the pulse's END. Only after the clock chip's
        /// CLKOUT is 1 Hz (it starts at 32.768 kHz, and EXTCOMIN takes 20 Hz at most). The 5 V is up about 1 ms later
        /// and DISP about 10 ms later: then send the panel's memory clear (M2). The pulse does nothing while the cell
        /// is under 3.08 V.
        set: u8,
        /// Output, low at rest: a HIGH pulse turns the panel off. Send the memory clear and wait one frame before it.
        clr: u8,
        /// Input, MCU pull-up: LOW while the panel is on. A dip of the cell under 3.08 V turns the panel off and it
        /// stays off: read this. Hold `sclk`, `si` and `scs` low while the panel is off.
        sense_n: u8,
    },
    /// The panel's own DISP pin on this GPIO (output, HIGH = on). EXTMODE is tied low, so the firmware moves VCOM
    /// with the M1 bit of its commands, at least once a second. No latch and no sense line.
    Disp(u8),
}

/// The display's bus and pins.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DisplayPins {
    /// 4-wire SPI, write only.
    Spi { sck: u8, tx: u8, a0: u8, cs: u8, res: u8 },
    I2c { sda: u8, scl: u8 },
    Sharp(SharpPanelPins),
}

/// Sound's four pins (CONTRACTS §19.13): I2S and the amp's shutdown. There is no volume slider
/// (CADR-0157): firmware holds `amp_sd` low while the `sound` preference is off.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SoundPins {
    pub bclk: u8,
    pub lrclk: u8,
    pub din: u8,
    pub amp_sd: u8,
}

/// The power circuit of a board that can cut its own power (CADR-0112).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PowerPins {
    /// The C key on its own pin (active low, MCU pull-up); it also sets the latch.
    pub key_c: u8,
    /// Held HIGH to keep the power on; LOW lets the latch drop about 240 ms later.
    pub hold: u8,
    /// LOW while USB or the cradle gives 5 V (the charger's PGOOD; MCU pull-up). HIGH while the port
    /// gives 5 V itself (CADR-0151).
    pub usb_present: u8,
    /// LOW while charging; it blinks at 2 Hz on a charge timer fault (MCU pull-up).
    pub charging: u8,
    /// HIGH while the cradle gives 5 V: the cradle then has the USB port, so the port gives no 5 V.
    pub cradle: u8,
}

/// The BM8563 clock chip (CADR-0132), on I2C0.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClockPins {
    pub sda: u8,
    pub scl: u8,
    /// Active low, open drain.
    pub int: u8,
}

/// The dual-role USB-C port (CADR-0151). Its CC chip is on the clock's I2C0, at 0x60. No firmware drives
/// them yet (WS-FW-9).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct UsbPins {
    /// Input, active low: the CC chip's interrupt and the 5 V switch's fault.
    pub alert: u8,
    /// Output: high starts the 5 V boost. Low at reset.
    pub boost_en: u8,
}

/// The solder pads for people who change the board (ASK-0105). No firmware drives them: they are
/// here so that nothing else takes them. The UART's two pads are `uart_tx` and `uart_rx`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PadPins {
    /// I2C1, with the unfitted Qwiic connector.
    pub sda: u8,
    pub scl: u8,
    pub gpio: [u8; 3],
    pub adc: [u8; 2],
}

/// The GPIO of one board's user interface, sound and power (CADR-0053, CADR-0106 decision 2). The
/// PSRAM chip select is not here: no firmware uses it yet. On the calc board it is GPIO 0 (XIP_CS1n), so GPIO 0 is taken.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BoardPins {
    pub uart_tx: u8,
    pub uart_rx: u8,
    pub display: DisplayPins,
    pub keys: Keys,
    /// The left wheel; `None` on a board with one wheel.
    pub left: Option<WheelPins>,
    pub right: WheelPins,
    pub sound: SoundPins,
    /// `None` on a board with no power latch (CADR-0112 decision 5): C is then `key_c`, or else one of `keys`.
    pub power: Option<PowerPins>,
    /// The C key on its own pin to ground (active low, MCU pull-up), on a board with no power latch. A board with
    /// the latch has `None` here: its C key is `PowerPins::key_c`.
    pub key_c: Option<u8>,
    /// `None`: the board has no clock, so it has no time of day.
    pub clock: Option<ClockPins>,
    pub pads: Option<PadPins>,
    /// `None`: the port can only take power.
    pub usb: Option<UsbPins>,
}

const SPI_DISPLAY: DisplayPins = DisplayPins::Spi { sck: 2, tx: 3, a0: 4, cs: 5, res: 28 };
const MATRIX: Keys = Keys::Matrix { rows: [6, 7, 8, 9, 10], cols: [11, 12, 13, 14, 15, 16] };
const SOUND: SoundPins = SoundPins { bclk: 20, lrclk: 21, din: 22, amp_sd: 27 };
const RIGHT: WheelPins = WheelPins { a: 17, b: 18, sw: 19, swap: None, buttons: false };

/// The SSD1306 development board (128x32 OLED on I2C0).
pub const SSD1306_DEV: BoardPins = BoardPins {
    uart_tx: 0,
    uart_rx: 1,
    display: DisplayPins::I2c { sda: 4, scl: 5 },
    keys: MATRIX,
    left: None,
    right: RIGHT,
    sound: SOUND,
    power: None,
    key_c: None,
    clock: None,
    pads: None,
    usb: None,
};

/// The perfboard handheld P-CALC-PB1 as drawn (`hw/perfboard-calc/pinmap.toml`): one wheel.
pub const PB1: BoardPins = BoardPins { display: SPI_DISPLAY, ..SSD1306_DEV };

/// The perfboard handheld with two wheels and the key-scan chip (ASK-0090; Adafruit 4918).
/// WS-HW's proposal, 2026-11-24: not drawn yet. GP13..GP16 are spare.
pub const PB1_TWO_WHEELS: BoardPins = BoardPins {
    keys: Keys::Tca8418 { sda: 6, scl: 7, int: 8, reset: 9 },
    left: Some(WheelPins { a: 10, b: 11, sw: 12, swap: None, buttons: false }),
    ..PB1
};

/// The calc board, RP2350B, revision 2 (`hw/calc-board/check.py`, a draft). The order follows the board's floor plan
/// (`hw/calc-board/route2/pins_rev2.py`): each net is on the side of the chip that looks at its parts, so the key
/// matrix's pins are not in a row. UART0 is on GPIO 28 and 29, the panel on SPI0 (SCK 22, TX 23).
#[rustfmt::skip] // `hw/calc-board/check.py` reads this block: one top field a line.
pub const CALC_RP2350B: BoardPins = BoardPins {
    uart_tx: 28,
    uart_rx: 29,
    display: DisplayPins::Sharp(SharpPanelPins { sclk: 22, si: 23, scs: 21, control: SharpControl::Latch { set: 9, clr: 10, sense_n: 8 } }),
    keys: Keys::Matrix { rows: [20, 25, 19, 24, 26], cols: [30, 18, 27, 17, 16, 15] },
    left: Some(WheelPins { a: 44, b: 45, sw: 46, swap: None, buttons: false }),
    right: WheelPins { a: 5, b: 6, sw: 7, swap: None, buttons: false },
    sound: SoundPins { bclk: 13, lrclk: 14, din: 12, amp_sd: 11 },
    power: Some(PowerPins { key_c: 31, hold: 3, usb_present: 34, charging: 1, cradle: 4 }),
    key_c: None,
    clock: Some(ClockPins { sda: 32, scl: 33, int: 47 }),
    pads: Some(PadPins { sda: 38, scl: 39, gpio: [35, 36, 37], adc: [42, 43] }),
    usb: Some(UsbPins { alert: 40, boost_en: 2 }),
};

/// FRANKENPLISP: a hand-wired RP2350B board (WeAct) with the Sharp panel on SPI0, a key matrix, the C key on its own
/// pin, three buttons where the right wheel is, and an I2S amp (WS-FW-24). No left wheel, power latch, clock, pads or
/// USB chip.
pub const FRANKENPLISP: BoardPins = BoardPins {
    uart_tx: 28,
    uart_rx: 29,
    display: DisplayPins::Sharp(SharpPanelPins { sclk: 22, si: 23, scs: 21, control: SharpControl::Disp(9) }),
    keys: Keys::Matrix { rows: [0, 1, 2, 3, 4], cols: [5, 6, 7, 8, 10, 15] },
    left: None,
    right: WheelPins { a: 17, b: 19, sw: 18, swap: None, buttons: true },
    sound: SoundPins { bclk: 13, lrclk: 14, din: 12, amp_sd: 11 },
    power: None,
    key_c: Some(16),
    clock: None,
    pads: None,
    usb: None,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Every GPIO of a board, once per use.
    fn gpios(b: &BoardPins) -> ([u8; 48], usize) {
        let mut out = [0; 48];
        let mut n = 0;
        let mut add = |pins: &[u8]| {
            for &p in pins {
                out[n] = p;
                n += 1;
            }
        };
        add(&[b.uart_tx, b.uart_rx]);
        match b.display {
            DisplayPins::Spi { sck, tx, a0, cs, res } => add(&[sck, tx, a0, cs, res]),
            DisplayPins::I2c { sda, scl } => add(&[sda, scl]),
            DisplayPins::Sharp(p) => {
                add(&[p.sclk, p.si, p.scs]);
                match p.control {
                    SharpControl::Latch { set, clr, sense_n } => add(&[set, clr, sense_n]),
                    SharpControl::Disp(disp) => add(&[disp]),
                }
            }
        }
        match b.keys {
            Keys::Matrix { rows, cols } => {
                add(&rows);
                add(&cols);
            }
            Keys::Tca8418 { sda, scl, int, reset } => add(&[sda, scl, int, reset]),
        }
        for w in b.left.iter().chain([&b.right]) {
            add(&[w.a, w.b, w.sw]);
        }
        let s = b.sound;
        add(&[s.bclk, s.lrclk, s.din, s.amp_sd]);
        if let Some(p) = b.power {
            add(&[p.key_c, p.hold, p.usb_present, p.charging, p.cradle]);
        }
        if let Some(k) = b.key_c {
            add(&[k]);
        }
        if let Some(c) = b.clock {
            add(&[c.sda, c.scl, c.int]);
        }
        if let Some(p) = b.pads {
            add(&[p.sda, p.scl]);
            add(&p.gpio);
            add(&p.adc);
        }
        if let Some(u) = b.usb {
            add(&[u.alert, u.boost_en]);
        }
        (out, n)
    }

    #[test]
    fn no_gpio_is_used_twice_and_each_exists() {
        for (b, want, pins) in [
            (SSD1306_DEV, 22, 30),
            (PB1, 25, 30),
            (PB1_TWO_WHEELS, 21, 30),
            (CALC_RP2350B, 46, 48),
            (FRANKENPLISP, 25, 48),
        ] {
            let (g, n) = gpios(&b);
            assert_eq!(n, want, "{b:?}");
            for (i, p) in g[..n].iter().enumerate() {
                assert!(!g[i + 1..n].contains(p), "GP{p} twice: {b:?}");
                assert!(*p < pins, "GP{p}: {b:?}");
            }
            // GP23..GP25 and GP29 are the Pico 2 module's own.
            if pins == 30 {
                assert!(g[..n].iter().all(|p| !matches!(p, 23..=25 | 29)), "{b:?}");
            }
        }
    }

    /// CADR-0112 decision 5: only a board with the latch has C on its own pin.
    #[test]
    fn only_the_calc_board_cuts_its_own_power() {
        for b in [SSD1306_DEV, PB1, PB1_TWO_WHEELS, FRANKENPLISP] {
            assert_eq!(b.power, None);
        }
        assert!(CALC_RP2350B.power.is_some());
        for b in [SSD1306_DEV, PB1, PB1_TWO_WHEELS, CALC_RP2350B] {
            assert_eq!(b.key_c, None, "{b:?}");
        }
    }

    /// I2S on PIO with side-set: LRCLK is the pin after BCLK (CONTRACTS §19.13).
    #[test]
    fn the_i2s_clocks_are_neighbours() {
        for b in [SSD1306_DEV, PB1, PB1_TWO_WHEELS, CALC_RP2350B, FRANKENPLISP] {
            assert_eq!(b.sound.lrclk, b.sound.bclk + 1, "{b:?}");
        }
    }

    /// I2C1 SDA and SCL are on GPIO 4n+2 and 4n+3, I2C0 on 4n and 4n+1.
    #[test]
    fn the_i2c_pins_are_a_pair_of_one_bus() {
        let Keys::Tca8418 { sda, scl, .. } = PB1_TWO_WHEELS.keys else { panic!() };
        assert_eq!((sda % 4, scl % 4), (2, 3), "I2C1");
        let DisplayPins::I2c { sda, scl } = SSD1306_DEV.display else { panic!() };
        assert_eq!((sda % 4, scl % 4), (0, 1), "I2C0");
        let (c, p) = (CALC_RP2350B.clock.unwrap(), CALC_RP2350B.pads.unwrap());
        assert_eq!((c.sda % 4, c.scl % 4), (0, 1), "the clock: I2C0");
        assert_eq!((p.sda % 4, p.scl % 4), (2, 3), "the pads: I2C1");
        assert!(p.adc.iter().all(|a| (40..48).contains(a)), "the RP2350B's ADC inputs");
    }

    #[test]
    fn profile_format_is_seven() {
        assert_eq!(PROFILE_FORMAT, 7);
    }

    /// SPI0: SCK on GPIO 4n+2 and TX on 4n+3 (the RP2350's function table), as the perfboard's display.
    #[test]
    fn the_sharp_panel_is_on_spi0() {
        for b in [CALC_RP2350B, FRANKENPLISP] {
            let DisplayPins::Sharp(p) = b.display else { panic!() };
            assert_eq!((p.sclk % 4, p.si % 4), (2, 3));
            assert_eq!((p.sclk, p.si), (22, 23));
        }
    }

    #[test]
    fn frankenplisp_profile_matches_wiring() {
        let b = FRANKENPLISP;
        assert_eq!((b.uart_tx, b.uart_rx), (28, 29));
        let DisplayPins::Sharp(p) = b.display else { panic!() };
        assert_eq!((p.sclk, p.si, p.scs), (22, 23, 21));
        assert_eq!(p.control, SharpControl::Disp(9));
        assert_eq!(b.keys, Keys::Matrix { rows: [0, 1, 2, 3, 4], cols: [5, 6, 7, 8, 10, 15] });
        assert_eq!(b.key_c, Some(16));
        assert_eq!(b.left, None);
        assert_eq!((b.right.a, b.right.b, b.right.sw), (17, 19, 18));
        assert!(b.right.buttons);
        assert_eq!(b.right.swap, None);
        let s = b.sound;
        assert_eq!((s.amp_sd, s.din, s.bclk, s.lrclk), (11, 12, 13, 14));
        assert_eq!((b.power, b.clock, b.pads, b.usb), (None, None, None, None));
    }

    #[test]
    fn nhd_fields_equal_section_7() {
        let p = NHD_C12864FA;
        assert_eq!((p.w_px, p.h_px, p.depth_bits), (128, 64, 1));
        assert_eq!(p.pitch_um, 360);
        assert_eq!((p.active_w_um, p.active_h_um), (46_050, 23_010));
        assert!(!p.emissive);
        assert_eq!(p.tech, DisplayTech::Fstn);
        assert_eq!((p.window_w_um, p.window_h_um), (Some(50_000), Some(25_000)));
        assert_eq!((p.window_x_um, p.window_y_um), (Some(3_000), Some(2_000)));
        assert_eq!((p.active_x_um, p.active_y_um), (Some(4_970), Some(3_000)));
        assert_eq!(p.dot_um, Some(330));
        assert_eq!((p.rise_ms, p.fall_ms), (Some(170), Some(280)));
        assert!(!p.estimated);
    }

    #[test]
    fn nhd_active_area_matches_pitch_and_dot() {
        let p = NHD_C12864FA;
        let dot = p.dot_um.unwrap();
        assert_eq!(p.w_px as u32 * p.pitch_um - (p.pitch_um - dot), p.active_w_um);
        assert_eq!(p.h_px as u32 * p.pitch_um - (p.pitch_um - dot), p.active_h_um);
    }

    #[test]
    fn erc_is_estimated_from_the_panel_file() {
        let p = ERC12864FSF_6;
        assert!(p.estimated);
        assert_eq!(p.pitch_um, 480);
        let dot = p.dot_um.unwrap();
        // n dots and n - 1 gaps (the Newhaven drawing's rule), WS-FW-13.
        assert_eq!(p.w_px as u32 * p.pitch_um - (p.pitch_um - dot), p.active_w_um);
        assert_eq!(p.h_px as u32 * p.pitch_um - (p.pitch_um - dot), p.active_h_um);
        // The Newhaven's class times, an estimate for the case study (CADR-0210, panel.json).
        assert_eq!((p.rise_ms, p.fall_ms), (Some(170), Some(280)));
        assert!(p.window_w_um.is_some() && p.active_x_um.is_some());
    }

    #[test]
    fn both_are_128_by_64_one_bit_not_emissive() {
        for p in [NHD_C12864FA, ERC12864FSF_6] {
            assert_eq!((p.w_px, p.h_px, p.depth_bits), (128, 64, 1));
            assert!(!p.emissive);
        }
    }
}
