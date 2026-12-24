//! The About app (`system/about`). Ruling A9; contract CONTRACTS.md §15.3/§15.6.
//!
//! Six pages (Model, Firmware, Storage, Power, Credits, Find out more), two lines of at most 21
//! columns each. Navigation: a turn moves between pages (positive = toward the top of the device =
//! the previous page, like the menu list; clamped, no wrap, so the ends feel like ends); a click
//! goes to the next page and wraps from the last page to the first (so one button reaches
//! everything). Exam and Regulatory pages are omitted until there is content (A9).
use crate::app::{App, AppId};
use crate::keys::Input;
use crate::services::{DeviceInfo, Services};
use crate::view::{AboutView, AppView};
use crate::wheel::{Side, Wheel, WheelUse};
use alloc::format;
use alloc::string::{String, ToString};

/// Display width in columns (128 px / FONT_6X10).
pub const COLS: usize = 21;
/// Number of pages.
pub const PAGES: u8 = 6;
/// The handbook address shown on the last page.
// TODO(the maintainer): placeholder, replace with the real handbook address.
pub const HANDBOOK_URL: &str = "handbook.invalid/calc";

/// While open, the device info is re-read this often so Power stays current.
pub const REFRESH_MS: u64 = 1000;

pub struct About {
    page: u8,
    info: DeviceInfo,
    loaded: bool,
    refreshed_ms: u64,
}

impl About {
    pub fn new() -> About {
        About {
            page: 0,
            info: DeviceInfo::default(),
            loaded: false,
            refreshed_ms: 0,
        }
    }

    pub fn page(&self) -> u8 {
        self.page
    }

    fn refresh(&mut self, svc: &mut dyn Services) {
        self.info = svc.device_info();
        self.refreshed_ms = svc.now_ms();
        self.loaded = true;
    }

    fn lines(&self) -> [String; 2] {
        let i = &self.info;
        let dash = "-";
        let hash: String = i.build_hash.chars().take(7).collect();
        let (a, b) = match self.page {
            0 => (
                format!("Model {}", i.model),
                format!("Serial {}", i.serial.as_deref().unwrap_or(dash)),
            ),
            1 => (
                format!("Firmware {}", i.firmware_version),
                format!("#{} rt {}", hash, i.runtime_version),
            ),
            2 => (
                format!("Flash used {}", kb(i.flash_used)),
                format!("free {} apps {}", kb(i.flash_free), i.installed_apps),
            ),
            3 => (
                "Power".to_string(),
                i.power.clone().unwrap_or_else(|| dash.to_string()),
            ),
            4 => (
                "num-bigint/traits/int".to_string(),
                "MIT or Apache-2.0".to_string(),
            ),
            // The unbranded build (PLI-75) has no handbook to point to; it points to the licence file
            // that ships next to the image instead.
            #[cfg(feature = "unbranded")]
            _ => ("Licences".to_string(), "see LICENSES.txt".to_string()),
            #[cfg(not(feature = "unbranded"))]
            _ => ("Find out more".to_string(), HANDBOOK_URL.to_string()),
        };
        [fit(a), fit(b)]
    }
}

impl Default for About {
    fn default() -> Self {
        About::new()
    }
}

/// `"123K"` (rounded down to KiB) or `-` when unknown (the display font is ISO-8859-1).
fn kb(v: Option<u32>) -> String {
    match v {
        Some(b) => format!("{}K", b / 1024),
        None => "-".to_string(),
    }
}

/// Clip to the display width by characters.
fn fit(s: String) -> String {
    if s.chars().count() <= COLS {
        s
    } else {
        s.chars().take(COLS).collect()
    }
}

impl App for About {
    fn id(&self) -> AppId {
        AppId::ABOUT
    }
    fn name(&self) -> &str {
        "About"
    }
    fn wheel_use(&self) -> WheelUse {
        WheelUse {
            turn: true,
            click: true,
            double_click: false,
        }
    }
    fn on_wheel(&mut self, ev: Wheel, _side: Side, svc: &mut dyn Services) {
        if !self.loaded {
            self.refresh(svc);
        }
        let last = i32::from(PAGES) - 1;
        match ev {
            Wheel::Turn(n) => {
                self.page = (i32::from(self.page) - i32::from(n)).clamp(0, last) as u8;
            }
            Wheel::Click => {
                self.page = if i32::from(self.page) >= last {
                    0
                } else {
                    self.page + 1
                };
            }
            Wheel::DoubleClick => {}
        }
    }
    fn on_key(&mut self, _input: Input, _svc: &mut dyn Services) {}
    fn tick(&mut self, svc: &mut dyn Services) {
        let now = svc.now_ms();
        if !self.loaded || now.saturating_sub(self.refreshed_ms) >= REFRESH_MS {
            self.refresh(svc);
        }
    }
    /// About has a single level: C always goes to the Calculator (§15.9 rule 12).
    fn at_root(&self) -> bool {
        true
    }
    fn on_resume(&mut self, svc: &mut dyn Services) {
        self.refresh(svc);
    }
    fn view(&self) -> AppView<'_> {
        AppView::About(AboutView {
            title: "(about)",
            page: self.page,
            pages: PAGES,
            lines: self.lines(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::MemoryServices;

    fn view(a: &About) -> AboutView {
        match a.view() {
            AppView::About(v) => v,
            _ => panic!("not about"),
        }
    }

    #[test]
    fn identity() {
        let a = About::new();
        assert_eq!(a.id(), AppId::ABOUT);
        assert_eq!(a.name(), "About");
        assert_eq!(
            a.wheel_use(),
            WheelUse {
                turn: true,
                click: true,
                double_click: false
            }
        );
        let v = view(&a);
        assert_eq!((v.title, v.page, v.pages), ("(about)", 0, 6));
    }

    #[test]
    fn model_page_default_serial_dash() {
        let mut svc = MemoryServices::default();
        let mut a = About::new();
        a.tick(&mut svc);
        let v = view(&a);
        assert_eq!(
            v.lines,
            [
                format!("Model {}", crate::services::MODEL_NAME),
                "Serial -".to_string()
            ]
        );
    }

    struct Dev;
    impl Services for Dev {
        fn load_state(&mut self) -> Option<alloc::vec::Vec<u8>> {
            None
        }
        fn save_state(&mut self, _: &[u8]) {}
        fn now_ms(&mut self) -> u64 {
            0
        }
        fn device_info(&mut self) -> DeviceInfo {
            DeviceInfo {
                model: "Scientific-E".to_string(),
                serial: Some("SN0001".to_string()),
                firmware_version: "1.2.3".to_string(),
                build_hash: "abc1234".to_string(),
                runtime_version: "0.9".to_string(),
                flash_used: Some(300 * 1024),
                flash_free: Some(1700 * 1024 + 5),
                installed_apps: 2,
                power: Some("Battery 87%".to_string()),
            }
        }
    }

    #[test]
    fn all_pages_with_data() {
        let mut svc = Dev;
        let mut a = About::new();
        a.on_resume(&mut svc);
        let mut got = alloc::vec::Vec::new();
        for _ in 0..PAGES {
            let v = view(&a);
            for l in &v.lines {
                assert!(l.chars().count() <= COLS, "{l}");
            }
            got.push(v.lines.clone());
            a.on_wheel(Wheel::Click, Side::Right, &mut svc);
        }
        assert_eq!(got[0], ["Model Scientific-E", "Serial SN0001"]);
        assert_eq!(got[1], ["Firmware 1.2.3", "#abc1234 rt 0.9"]);
        assert_eq!(got[2], ["Flash used 300K", "free 1700K apps 2"]);
        assert_eq!(got[3], ["Power", "Battery 87%"]);
        assert_eq!(got[4], ["num-bigint/traits/int", "MIT or Apache-2.0"]);
        #[cfg(not(feature = "unbranded"))]
        assert_eq!(got[5], ["Find out more", HANDBOOK_URL]);
        #[cfg(feature = "unbranded")]
        assert_eq!(got[5], ["Licences", "see LICENSES.txt"]);
        assert_eq!(a.page(), 0); // wrapped
    }

    #[test]
    fn turn_clamps_click_wraps() {
        let mut svc = MemoryServices::default();
        let mut a = About::new();
        a.on_wheel(Wheel::Turn(1), Side::Right, &mut svc); // up from page 0: stays
        assert_eq!(a.page(), 0);
        a.on_wheel(Wheel::Turn(-2), Side::Right, &mut svc);
        assert_eq!(a.page(), 2);
        a.on_wheel(Wheel::Turn(-99), Side::Right, &mut svc);
        assert_eq!(a.page(), 5);
        a.on_wheel(Wheel::Click, Side::Right, &mut svc);
        assert_eq!(a.page(), 0);
        a.on_wheel(Wheel::DoubleClick, Side::Right, &mut svc);
        assert_eq!(a.page(), 0);
    }

    #[test]
    fn long_text_is_clipped() {
        let mut svc = MemoryServices::default();
        let mut a = About::new();
        a.info.model = "A very long model name indeed".to_string();
        a.loaded = true;
        a.on_wheel(Wheel::Turn(1), Side::Right, &mut svc);
        assert_eq!(view(&a).lines[0].chars().count(), COLS);
    }

    #[test]
    fn all_text_is_latin_1_and_firmware_page_clips() {
        struct Long;
        impl Services for Long {
            fn load_state(&mut self) -> Option<alloc::vec::Vec<u8>> {
                None
            }
            fn save_state(&mut self, _: &[u8]) {}
            fn now_ms(&mut self) -> u64 {
                0
            }
            fn device_info(&mut self) -> DeviceInfo {
                DeviceInfo {
                    firmware_version: "10.20.30-beta.40+long.build".to_string(),
                    build_hash: "0123456789abcdef0123456789abcdef01234567".to_string(),
                    runtime_version: "99.98.97-rc.1-very-long".to_string(),
                    ..DeviceInfo::default()
                }
            }
        }
        let mut a = About::new();
        a.on_resume(&mut Long);
        a.on_wheel(Wheel::Click, Side::Right, &mut Long);
        let v = view(&a);
        assert_eq!(v.lines[1], "#0123456 rt 99.98.97-");
        assert_eq!(v.lines[0].chars().count(), COLS);
        // Every page, with unknown values, stays within 21 Latin-1 chars.
        let mut b = About::new();
        b.on_resume(&mut MemoryServices::default());
        for _ in 0..PAGES {
            for l in &view(&b).lines {
                assert!(l.chars().count() <= COLS);
                assert!(l.chars().all(|c| (c as u32) < 0x100), "{l}");
            }
            b.on_wheel(Wheel::Click, Side::Right, &mut MemoryServices::default());
        }
        assert!(b.at_root());
    }

    #[test]
    fn device_info_refreshes_once_a_second() {
        struct Counter {
            now: u64,
            reads: u32,
        }
        impl Services for Counter {
            fn load_state(&mut self) -> Option<alloc::vec::Vec<u8>> {
                None
            }
            fn save_state(&mut self, _: &[u8]) {}
            fn now_ms(&mut self) -> u64 {
                self.now
            }
            fn device_info(&mut self) -> DeviceInfo {
                self.reads += 1;
                DeviceInfo::default()
            }
        }
        let mut c = Counter {
            now: 5000,
            reads: 0,
        };
        let mut a = About::new();
        a.tick(&mut c);
        assert_eq!(c.reads, 1);
        c.now += 999;
        a.tick(&mut c);
        assert_eq!(c.reads, 1);
        c.now += 1;
        a.tick(&mut c);
        assert_eq!(c.reads, 2);
    }

    #[test]
    fn resume_refreshes_and_page_is_kept() {
        let mut a = About::new();
        let mut svc = MemoryServices::default();
        a.on_wheel(Wheel::Click, Side::Right, &mut svc);
        a.on_resume(&mut Dev);
        assert_eq!(a.page(), 1);
        assert_eq!(view(&a).lines[0], "Firmware 1.2.3");
    }
}
