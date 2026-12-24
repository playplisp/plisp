//! calc-wasm: the real calculator core for playplisp.com (brief §6).
//!
//! One input string in, line 2 of the device's screen out. The path is the device's own: one
//! persistent `Editor` (so `ans`, the `m` memory atom and `@m` carry over between calls, as on the
//! device), the input typed with `keys_for` (AC first, then the fewest keypad keys, then `=`), and
//! line 2 read with `calc_device::screen_text` — the same text the device renders: the printed
//! value through `views::line2` (BigInt `N` hidden), the device's short error text, or a hint
//! (`start with (`, `extra )`, `too long`, ...).
//!
//! What a form prints (`println`, `doc`, `pst` …) is kept too, up to `OUT_CAP` bytes an evaluation,
//! for the workbench REPL (WS-WEB-29); the device's screen still shows only the result.
//!
//! The wasm module is a plain C ABI (no wasm-bindgen): see `ffi` below and `web/public/js/core.js`.
#![forbid(unsafe_op_in_unsafe_fn)]

use calc_core::{EncoderEvent, Editor, Input, Key};
use calc_core::keys::ALL_KEYS;
use calc_core::keys_for;
use calc_core::mem::{self, Metered};
use calc_device::screen::{DeviceStatus, DisplayCaps, render_caps};
use embedded_graphics::pixelcolor::BinaryColor;
use embedded_graphics::prelude::*;

/// The calc's own screen, the Sharp panel's 200 x 120 dots (hw/screen/panel.json `logical`; the test
/// `screen_is_the_panels` checks these against `web/public/panel.json`), and the dot's pitch in micrometres
/// as the device draws it (pitch x scale).
pub const SCREEN_W: usize = 200;
pub const SCREEN_H: usize = 120;
pub const PITCH_UM: u32 = 294;
/// The device's screen, one bit a pixel: rows of `SCREEN_W / 8` bytes, the leftmost pixel the highest bit.
pub const SCREEN_BYTES: usize = SCREEN_W * SCREEN_H / 8;

struct Bits([u8; SCREEN_BYTES]);

impl OriginDimensions for Bits {
    fn size(&self) -> Size {
        Size::new(SCREEN_W as u32, SCREEN_H as u32)
    }
}

impl DrawTarget for Bits {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<BinaryColor>>>(&mut self, px: I) -> Result<(), Self::Error> {
        for Pixel(p, c) in px {
            if (0..SCREEN_W as i32).contains(&p.x) && (0..SCREEN_H as i32).contains(&p.y) {
                let (at, bit) = (p.y as usize * (SCREEN_W / 8) + p.x as usize / 8, 0x80 >> (p.x % 8));
                if c.is_on() { self.0[at] |= bit } else { self.0[at] &= !bit }
            }
        }
        Ok(())
    }
}

/// A key of a keyboard plugged in: a character, or one of these (`key` below).
pub const KEY_ENTER: u32 = 0x11_0000;
pub const KEY_BACKSPACE: u32 = 0x11_0001;
pub const KEY_ESCAPE: u32 = 0x11_0002;
pub const KEY_LEFT: u32 = 0x11_0003;
pub const KEY_RIGHT: u32 = 0x11_0004;
/// The wheel's own switch.
pub const KEY_WHEEL: u32 = 0x11_0005;
/// The calculator's own keys: this plus the index in `ALL_KEYS` (R§4's reading order).
pub const KEY_CAP: u32 = 0x11_0100;

/// The std meter, as calc-host and calc-sim install it (CONTRACTS §18.3): calc-core's blocks count
/// toward the device's 256 KB budget, so a form too big for the device is "out of memory" here too.
/// On wasm32 `System` is the target's dlmalloc.
#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// The most printed text one evaluation keeps (WS-WEB-29): `find-doc` with a short pattern prints
/// the most. Text past it is dropped, and `OUT_CUT` ends what was kept.
pub const OUT_CAP: usize = 8 * 1024;
/// The line that ends printed text cut at `OUT_CAP`.
pub const OUT_CUT: &str = "\n… (output cut at 8 KB)\n";

/// What one evaluation has printed so far, at most `OUT_CAP` bytes.
#[derive(Default)]
struct Printed {
    text: String,
    cut: bool,
}

impl Printed {
    fn push(&mut self, s: &str) {
        if self.cut {
            return;
        }
        let room = OUT_CAP - self.text.len();
        if s.len() <= room {
            self.text.push_str(s);
            return;
        }
        let mut end = room;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        self.text.push_str(&s[..end]);
        self.text.push_str(OUT_CUT);
        self.cut = true;
    }

    fn take(&mut self) -> String {
        self.cut = false;
        core::mem::take(&mut self.text)
    }
}

/// One calculator: one Editor (history, `ans`, memory) for the life of the page.
pub struct Calc {
    ed: Editor,
    /// What the running evaluation printed (the editor's out hook writes here).
    printed: std::rc::Rc<std::cell::RefCell<Printed>>,
    /// The session's user macros (CADR-0171 decision 3): a `defmacro` typed once works in later inputs.
    ex: calc_core::expand::Expander,
}

/// What one evaluation shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shown {
    /// `=` evaluated the input and it produced a value (not an error, not a hint).
    pub ok: bool,
    /// Line 2 of the device's screen: the result, the error text or the hint.
    pub text: String,
    /// What the form printed while it ran (`println`, `doc` …), at most `OUT_CAP` bytes plus `OUT_CUT`.
    pub out: String,
}

impl Default for Calc {
    fn default() -> Self {
        Self::new()
    }
}

impl Calc {
    pub fn new() -> Self {
        let printed = std::rc::Rc::new(std::cell::RefCell::new(Printed::default()));
        let ed = mem::scoped(Editor::new);
        let sink = std::rc::Rc::downgrade(&printed);
        // Printed text is the page's, not the program's: it does not count toward the device budget.
        ed.set_out(Some(std::rc::Rc::new(move |s: &str| {
            if let Some(p) = sink.upgrade() {
                mem::uncounted(|| p.borrow_mut().push(s));
            }
        })));
        Calc {
            ed,
            printed,
            ex: mem::scoped(calc_core::expand::Expander::new),
        }
    }

    /// Type `input` on a cleared entry, press `=`, and read line 2.
    ///
    /// `input` is the text the page's keypad built (`keyText`). Whitespace becomes a space and
    /// other control chars are dropped, as on the device. An empty input evaluates nothing:
    /// `{ok: false, text: ""}`.
    pub fn evaluate(&mut self, input: &str) -> Shown {
        self.printed.borrow_mut().take();
        let mut shown = self.evaluate_quiet(input);
        shown.out = self.printed.borrow_mut().take();
        shown
    }

    fn evaluate_quiet(&mut self, input: &str) -> Shown {
        let _scope = mem::Scope::enter();
        // User macros expand here, on the host, before the form is typed (CADR-0171): only once the
        // session has a macro or the input names one, so plain calculator input is typed as it is.
        let expanded;
        let input = if self.ex.knows_macros() || calc_core::expand::mentions_macros(input) {
            match calc_core::expand::expand_source_with(&mut self.ex, input) {
                Err(e) => return Shown { ok: false, text: e, out: String::new() },
                Ok(t) if t.trim().is_empty() && input.contains("(defmacro") => {
                    // Only definitions: the macro's name, as Clojure shows its var.
                    let name = input.split("(defmacro").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("macro");
                    return Shown { ok: true, text: format!("#'{name}"), out: String::new() };
                }
                Ok(t) if t.trim().is_empty() => input, // nothing to expand: as before (empty, a comment)
                Ok(t) => {
                    expanded = t;
                    expanded.as_str()
                }
            }
        } else {
            input
        };
        let before = self.ed.eval_count();
        for k in keys_for(input) {
            self.ed.input(k);
        }
        let evaluated = self.ed.eval_count() > before;
        let view = self.ed.view();
        let ok = evaluated && view.history.last().is_some_and(|e| e.output.is_ok());
        let (_, text) = calc_device::screen_text(&view);
        Shown { ok, text, out: String::new() }
    }

    /// One key of a keyboard plugged in (the home page's tour): a character types itself, as the
    /// editor's text does; Enter is `=`, Backspace DEL, Escape AC, and the arrows turn the wheel.
    /// `KEY_CAP` and up: a key of the calculator itself.
    /// Any other code does nothing.
    pub fn key(&mut self, code: u32) {
        let _scope = mem::Scope::enter();
        match code {
            KEY_ENTER => self.ed.input(Input::Key(Key::Eq)),
            KEY_BACKSPACE => self.ed.input(Input::Key(Key::Del)),
            KEY_ESCAPE => {
                self.ed.input(Input::Key(Key::Shift));
                self.ed.input(Input::Key(Key::C));
            }
            KEY_LEFT => self.ed.input(Input::Encoder(EncoderEvent::Ccw)),
            KEY_RIGHT => self.ed.input(Input::Encoder(EncoderEvent::Cw)),
            KEY_WHEEL => self.ed.input(Input::Encoder(EncoderEvent::Press)),
            c => {
                if let Some(k) = c.checked_sub(KEY_CAP).and_then(|i| ALL_KEYS.get(i as usize)) {
                    self.ed.input(Input::Key(*k));
                } else if let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) {
                    self.ed.input(Input::Text(c));
                }
            }
        }
    }

    /// The screen as the device draws it, and its line 2 as text.
    pub fn screen(&self) -> ([u8; SCREEN_BYTES], String) {
        let _scope = mem::Scope::enter();
        let view = self.ed.view();
        let mut bits = Bits([0; SCREEN_BYTES]);
        let Ok(()) = render_caps(&view, &DeviceStatus::default(), DisplayCaps::with_pitch_um(PITCH_UM), &mut bits);
        (bits.0, calc_device::screen_text(&view).1)
    }

    /// MC: SHIFT then MR, as on the device (`Action::MemClear`). Unlike an evaluation it leaves
    /// `ans` and the history alone.
    pub fn clear_memory(&mut self) {
        let _scope = mem::Scope::enter();
        self.ed.input(Input::Key(Key::Shift));
        self.ed.input(Input::Key(Key::Mr));
    }
}

/// The SNG1 bytes of a song's text (`calc_core::song_text`), or what is wrong with it.
pub fn song(text: &str) -> Result<Vec<u8>, String> {
    calc_core::song_text::bytes(text).map_err(str::to_string)
}

/// The SNG1 bytes of a sound of the bank (`calc_audio::sfx`); with no name, the bank's names, one a line.
pub fn sfx(id: &str) -> Option<Vec<u8>> {
    if id.is_empty() {
        return Some(calc_audio::sfx::ids().collect::<Vec<_>>().join("\n").into_bytes());
    }
    calc_audio::sfx::song(id).map(|s| s.bytes().to_vec())
}

/// The core names an app's files need (CADR-0153, CONTRACTS §20.6): `files` are the files' texts,
/// each after a NUL. The names come sorted, one a line; or the read or expansion error.
pub fn needs(files: &str) -> Result<Vec<u8>, String> {
    let list: Vec<&str> = files.split('\0').filter(|f| !f.is_empty()).collect();
    calc_core::needs::core_needs(&list).map(|v| v.join("\n").into_bytes())
}

/// The one refusal (`calc_core::install::refusal`) for a manifest's needs, against this build: `spec`
/// holds a line `core <names…>`, a line `heap <kb>`, and a line `store <key> <cap>` for each cap,
/// each line optional. `None`: it installs.
pub fn refusal(spec: &str) -> Option<String> {
    use calc_core::install::{APP_HEAP_KB, Device, Needs};
    let mut needs = Needs::default();
    for line in spec.lines() {
        let mut w = line.split_whitespace();
        match w.next() {
            Some("core") => needs.core = Some(w.map(str::to_string).collect()),
            Some("heap") => needs.heap_kb = w.next().and_then(|n| n.parse().ok()),
            Some("store") => {
                if let (Some(k), Some(c)) = (w.next(), w.next().and_then(|c| c.parse().ok())) {
                    needs.store.push((k.to_string(), c));
                }
            }
            _ => {}
        }
    }
    let names = calc_core::needs::registry_names();
    let fits = |_: &[(String, usize)]| None;
    calc_core::install::refusal(&needs, &Device { names: &names, app_heap_kb: APP_HEAP_KB, store_fits: &fits })
}

/// The C ABI the page calls (`web/public/js/core.js`). wasm32 only: native builds and tests use
/// `Calc` directly, and these names would clash with nothing there but have no use either.
///
/// - `alloc(len) -> ptr` / `dealloc(ptr, len)`: a byte buffer in linear memory for the input.
/// - `eval(ptr, len) -> i32`: evaluate the UTF-8 input; 1 = ok, 0 = error/hint/empty. Line 2 is
///   then at `result_ptr()`, `result_len()` bytes of UTF-8, valid until the next `eval`/`reset`.
/// - `out_ptr()` / `out_len()`: what the last `eval` printed (`Shown::out`), UTF-8, valid until the
///   next `eval`/`reset`. Empty when it printed nothing.
/// - `key(code)`: one key of a keyboard (`Calc::key`).
/// - `screen() -> ptr`: draws the screen; `SCREEN_BYTES` bytes, valid until the next `screen`. Its
///   line 2 is then at `result_ptr()`.
/// - `reset()`: a fresh calculator (clears history, `ans` and memory).
#[cfg(target_arch = "wasm32")]
mod ffi {
    use super::{Calc, SCREEN_BYTES};
    use std::cell::RefCell;

    thread_local! {
        static CALC: RefCell<Option<Calc>> = const { RefCell::new(None) };
        static BITS: RefCell<[u8; SCREEN_BYTES]> = const { RefCell::new([0; SCREEN_BYTES]) };
        static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        static PRINTED: RefCell<String> = const { RefCell::new(String::new()) };
    }

    #[unsafe(export_name = "alloc")]
    pub extern "C" fn calc_alloc(len: usize) -> *mut u8 {
        let mut v = Vec::<u8>::with_capacity(len);
        let p = v.as_mut_ptr();
        core::mem::forget(v);
        p
    }

    /// # Safety
    /// `ptr` and `len` come from one `alloc(len)` call, freed once.
    #[unsafe(export_name = "dealloc")]
    pub unsafe extern "C" fn calc_dealloc(ptr: *mut u8, len: usize) {
        drop(unsafe { Vec::from_raw_parts(ptr, 0, len) });
    }

    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    #[unsafe(export_name = "eval")]
    pub unsafe extern "C" fn calc_eval(ptr: *const u8, len: usize) -> i32 {
        let bytes = if len == 0 {
            &[][..]
        } else {
            unsafe { core::slice::from_raw_parts(ptr, len) }
        };
        let input = String::from_utf8_lossy(bytes);
        let shown = CALC.with(|c| {
            c.borrow_mut()
                .get_or_insert_with(Calc::new)
                .evaluate(&input)
        });
        OUT.with(|o| {
            let mut o = o.borrow_mut();
            o.clear();
            o.extend_from_slice(shown.text.as_bytes());
        });
        PRINTED.with(|p| *p.borrow_mut() = shown.out);
        shown.ok as i32
    }

    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    unsafe fn text<'a>(ptr: *const u8, len: usize) -> std::borrow::Cow<'a, str> {
        if len == 0 {
            return "".into();
        }
        String::from_utf8_lossy(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    /// Puts bytes where `result_ptr` points, with a 1 for a result and a 0 for none.
    fn give(r: Result<Vec<u8>, String>) -> i32 {
        let ok = r.is_ok();
        OUT.with(|o| *o.borrow_mut() = r.unwrap_or_else(String::into_bytes));
        ok as i32
    }

    /// A song's text to its SNG1 bytes (1), or to the text of what is wrong (0).
    ///
    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    #[unsafe(export_name = "song")]
    pub unsafe extern "C" fn calc_song(ptr: *const u8, len: usize) -> i32 {
        give(super::song(&unsafe { text(ptr, len) }))
    }

    /// An app's core needs: its files' texts, each after a NUL, to the names one a line (1), or the
    /// error (0).
    ///
    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    #[unsafe(export_name = "needs")]
    pub unsafe extern "C" fn calc_needs(ptr: *const u8, len: usize) -> i32 {
        give(super::needs(&unsafe { text(ptr, len) }))
    }

    /// A manifest's needs (`super::refusal`'s lines) to the refusal's message (1), or to nothing (0):
    /// it installs.
    ///
    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    #[unsafe(export_name = "refusal")]
    pub unsafe extern "C" fn calc_refusal(ptr: *const u8, len: usize) -> i32 {
        give(super::refusal(&unsafe { text(ptr, len) }).map(String::into_bytes).ok_or_else(String::new))
    }

    /// A bank sound's SNG1 bytes; with no name, the bank's names.
    ///
    /// # Safety
    /// `ptr` points to `len` readable bytes (from `alloc`).
    #[unsafe(export_name = "sfx")]
    pub unsafe extern "C" fn calc_sfx(ptr: *const u8, len: usize) -> i32 {
        give(super::sfx(&unsafe { text(ptr, len) }).ok_or_else(String::new))
    }

    #[unsafe(export_name = "result_ptr")]
    pub extern "C" fn calc_result_ptr() -> *const u8 {
        OUT.with(|o| o.borrow().as_ptr())
    }

    #[unsafe(export_name = "result_len")]
    pub extern "C" fn calc_result_len() -> usize {
        OUT.with(|o| o.borrow().len())
    }

    #[unsafe(export_name = "out_ptr")]
    pub extern "C" fn calc_out_ptr() -> *const u8 {
        PRINTED.with(|p| p.borrow().as_ptr())
    }

    #[unsafe(export_name = "out_len")]
    pub extern "C" fn calc_out_len() -> usize {
        PRINTED.with(|p| p.borrow().len())
    }

    #[unsafe(export_name = "key")]
    pub extern "C" fn calc_key(code: u32) {
        CALC.with(|c| c.borrow_mut().get_or_insert_with(Calc::new).key(code));
    }

    #[unsafe(export_name = "screen")]
    pub extern "C" fn calc_screen() -> *const u8 {
        let (bits, text) = CALC.with(|c| c.borrow_mut().get_or_insert_with(Calc::new).screen());
        OUT.with(|o| *o.borrow_mut() = text.into_bytes());
        BITS.with(|b| {
            *b.borrow_mut() = bits;
            b.borrow().as_ptr()
        })
    }

    /// The screen's size in dots, for `core.js` (it falls back to 128 x 64 on a module without these).
    #[unsafe(export_name = "screen_w")]
    pub extern "C" fn calc_screen_w() -> u32 {
        super::SCREEN_W as u32
    }

    #[unsafe(export_name = "screen_h")]
    pub extern "C" fn calc_screen_h() -> u32 {
        super::SCREEN_H as u32
    }

    #[unsafe(export_name = "clear_memory")]
    pub extern "C" fn calc_clear_memory() {
        CALC.with(|c| c.borrow_mut().get_or_insert_with(Calc::new).clear_memory());
    }

    #[unsafe(export_name = "reset")]
    pub extern "C" fn calc_reset() {
        CALC.with(|c| *c.borrow_mut() = Some(Calc::new()));
        PRINTED.with(|p| p.borrow_mut().clear());
    }
}

#[cfg(test)]
mod sound_tests {
    #[test]
    fn a_macro_typed_once_works_in_later_inputs() {
        let mut c = super::Calc::new();
        let d = c.evaluate("(defmacro unless [t & body] `(if ~t nil (do ~@body)))");
        assert!(d.ok, "{}", d.text);
        let r = c.evaluate("(unless false 42)");
        assert!(r.ok && r.text.contains("42"), "{}", r.text);
        let blank = c.evaluate("   ");
        assert!(!blank.ok && blank.text.is_empty(), "{}", blank.text);
        let plain = c.evaluate("(+ 1 2)");
        assert!(plain.ok && plain.text.contains('3'), "{}", plain.text);
    }

    #[test]
    fn what_a_form_prints_comes_back_with_its_result() {
        let mut c = super::Calc::new();
        let r = c.evaluate("(println \"hi\")");
        assert!(r.ok && r.text.contains("nil"), "{}", r.text);
        assert_eq!(r.out, "hi\n");
        let d = c.evaluate("(doc inc)");
        assert!(d.out.contains("clojure.core/inc"), "{}", d.out);
        assert_eq!(c.evaluate("(+ 1 2)").out, "", "nothing printed: nothing kept from before");
        let e = c.evaluate("(do (print \"a\") (/ 1 0))");
        assert!(!e.ok && e.out == "a", "printed before an error still shows: {:?}", e.out);
    }

    #[test]
    fn printed_text_is_cut_at_the_cap() {
        let mut c = super::Calc::new();
        let r = c.evaluate("(dotimes [_ 3000] (print \"abcd\"))");
        assert!(r.out.ends_with(super::OUT_CUT), "{}", &r.out[r.out.len() - 40..]);
        assert_eq!(r.out.len(), super::OUT_CAP + super::OUT_CUT.len());
        let mut p = super::Printed::default();
        p.push(&"x".repeat(super::OUT_CAP - 1));
        p.push("éé");
        assert!(p.text.is_char_boundary(super::OUT_CAP - 1) && p.cut, "a cut never splits a character");
    }

    #[test]
    fn an_apps_needs_and_the_one_refusal() {
        let names = String::from_utf8(super::needs(" (ns a) (defn f [x] (inc (count x)))").unwrap()).unwrap();
        assert!(names.lines().any(|n| n == "inc") && names.lines().any(|n| n == "count"), "{names}");
        assert!(super::needs(" (ns a) (defn f [x]").is_err());
        assert_eq!(super::refusal("core inc count"), None);
        let gone = super::refusal("core inc no-such-fn").unwrap();
        assert!(gone.contains("no-such-fn"), "{gone}");
        let big = super::refusal("heap 9999").unwrap();
        assert!(big.contains("9999 KB"), "{big}");
        assert_eq!(super::refusal(""), None, "a package without needs installs");
    }

    #[test]
    fn a_song_and_the_bank_give_sng1() {
        assert!(super::song("tempo=120 step=16 pulse1: C4 - E4").unwrap().starts_with(b"SNG1"));
        assert_eq!(super::song("pulse1: H9").unwrap_err(), "song: not a note from C2 to B7");
        let names = String::from_utf8(super::sfx("").unwrap()).unwrap();
        assert!(names.lines().all(|n| super::sfx(n).unwrap().starts_with(b"SNG1")));
        assert!(names.lines().any(|n| n == "point"));
        assert!(super::sfx("no-such").is_none());
    }
}
