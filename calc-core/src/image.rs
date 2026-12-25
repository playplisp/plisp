//! Code images (runtime roadmap 4.1, CADR-0088 F3): code read on the host at build time and kept
//! as `static` `Form` trees, so loading it costs no heap for the code itself. On the device a
//! `static` is in flash (XIP); elsewhere it is in `.rodata`.
//!
//! An image is built for a source text: one entry per top-level form of the text. The app host
//! takes the image form of each part it loads, and reads the part itself only where there is no
//! entry (a form the generator cannot make static: a BigInt, ratio or decimal literal).
//!
//! The generated images are `image_libs.rs` (the prelude, plisp.game and the baked apps), written
//! by `UPDATE_IMAGES=1 cargo test -p calc-core --test code_image`; the same test fails when the
//! file is stale. The seam is the same for a later cell image (CADR-0088 F2): `load_libs` and
//! `eval_file` in `clojure_app` are the places the host takes an image, and `share` the one
//! place the evaluator asks whether code is in one.
//!
//! The baked app images are behind calc-core's `apps` feature (default on, LIB1-T1): without it,
//! `app` finds nothing and `share` and `cleared` look in the libraries only, so the app images do
//! not link.

use crate::value::{Form, Slice, Text};

/// A `static` holder for image data. `Form` is not `Sync` (its heap kind holds an `Rc`), but an
/// image holds only the static kind of `Text` and `Slice`, which no clone or drop writes to.
#[repr(transparent)]
pub struct Img<T>(pub T);

// SAFETY: image data is built only of static-kind `Text` and `Slice` values and plain numbers;
// nothing in it is ever written, counted or freed.
unsafe impl<T> Sync for Img<T> {}

/// One source text's image: one entry per top-level form of the text, in the order
/// `clojure_app::top_level_forms` splits it (`None` where the generator could not make the form
/// static).
pub struct Image {
    pub forms: &'static [Option<Form>],
    /// Every container's children, side by side: each `List`, `Vector` and `Set` of the image is
    /// a range of this array.
    pub nodes: &'static [Form],
    /// Every map's pairs, side by side.
    pub pairs: &'static [(Form, Form)],
    /// For each top-level `defn` arity whose locals clearing rewrites its body (CADR-0065):
    /// its parameters, its body, and the cleared body, made on the host (`cleared`).
    pub clears: &'static [(Slice<Form>, Slice<Form>, Slice<Form>)],
}

// SAFETY: as for `Img`: the forms are image data.
unsafe impl Sync for Image {}

impl Image {
    /// True if `s` is a non-empty run inside `all`.
    fn holds<T>(all: &[T], s: &[T]) -> bool {
        let a = all.as_ptr() as usize;
        let x = s.as_ptr() as usize;
        !s.is_empty() && a <= x && x + core::mem::size_of_val(s) <= a + core::mem::size_of_val(all)
    }
}

/// The children `at..at + n` of an image's node or pair array, as a static `Slice`. The
/// generated file calls it with the address of the array they are part of.
pub const fn sub<T: 'static, const N: usize>(
    base: *const Img<[T; N]>,
    at: usize,
    n: usize,
) -> Slice<T> {
    // SAFETY: the generator only names ranges inside the array `base` points at, and image
    // arrays are `static`.
    Slice::from_static(unsafe { core::slice::from_raw_parts((base as *const T).add(at), n) })
}

// The generated file names these three short.
#[allow(unused_imports)]
use {Form as F, Slice as S, Text as T};

include!("image_libs.rs");

/// The built-in images, in the order of `clojure_app::LIBS`: the prelude, plisp.game, plisp.turns,
/// plisp.live, plisp.view.
pub fn libs() -> [&'static Image; 5] {
    // A library this build leaves out has an empty slot, so its image is never linked.
    #[cfg(not(feature = "omit-game"))]
    let game = &GAME_IMAGE;
    #[cfg(feature = "omit-game")]
    let game = &NO_IMAGE;
    #[cfg(not(feature = "omit-link-games"))]
    let (turns, live) = (&TURNS_IMAGE, &LIVE_IMAGE);
    #[cfg(feature = "omit-link-games")]
    let (turns, live) = (&NO_IMAGE, &NO_IMAGE);
    #[cfg(not(feature = "omit-view"))]
    let view = &VIEW_IMAGE;
    #[cfg(feature = "omit-view")]
    let view = &NO_IMAGE;
    [&PRELUDE_IMAGE, game, turns, live, view]
}

/// The image of a library this build leaves out (`omit-link-games`): no forms at all.
#[cfg(any(feature = "omit-link-games", feature = "omit-game", feature = "omit-view"))]
static NO_IMAGE: Image = Image { forms: &[], nodes: &[], pairs: &[], clears: &[] };

/// FNV-1a over `text` without its CR bytes, so a CRLF checkout finds the same image.
pub fn hash(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes().filter(|&b| b != b'\r') {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The image of a baked app file whose text (as the app host loads it) is `text`, if one was
/// built (the apps calc-sim and the benchmark bake). Its forms follow the split of `text` with
/// `^:private` removed, as `eval_file` splits it.
pub fn app(text: &str) -> Option<&'static Image> {
    let apps = app_images();
    if apps.is_empty() {
        return None;
    }
    let h = hash(text);
    apps.iter().find(|(k, _)| *k == h).map(|(_, i)| *i)
}

/// For the benchmark: the app images are not looked in, so a game loads as an app that is in no
/// image does (its functions are found by value, whatever its text). The libraries stay. Without
/// the `apps` feature there are no app images to look in, so it changes nothing.
#[doc(hidden)]
pub static APPS_OFF: portable_atomic::AtomicBool = portable_atomic::AtomicBool::new(false);

/// The baked app images the evaluator may look in: `APPS`, unless `APPS_OFF` is set.
///
/// This function is the only place that names `APPS`. Without the `apps` feature (LIB1-T1,
/// TB-16-F1) nothing names it, so the linker drops the table and the 31 app images it points at:
/// a program that embeds the language links the prelude and the libraries only. `APPS` itself is
/// still compiled (it is in the generated `image_libs.rs`, with the library images).
#[cfg(feature = "apps")]
fn app_images() -> &'static [(u64, &'static Image)] {
    if APPS_OFF.load(portable_atomic::Ordering::Relaxed) { &[] } else { &APPS }
}

/// Without the `apps` feature: no app images.
#[cfg(not(feature = "apps"))]
fn app_images() -> &'static [(u64, &'static Image)] {
    &[]
}

fn images() -> impl Iterator<Item = &'static Image> {
    libs().into_iter().chain(app_images().iter().map(|(_, i)| *i))
}

/// The number of baked app images this build looks in: 0 without the `apps` feature or while
/// `APPS_OFF` is set.
pub fn app_count() -> usize {
    app_images().len()
}

/// `s` as a `Slice` that shares it, if it is a run of children inside a code image (a `fn` body
/// from an image is): no copy, no heap. `None` for children on the heap.
pub fn share(s: &[Form]) -> Option<Slice<Form>> {
    images().any(|i| Image::holds(i.nodes, s)).then(|| {
        // SAFETY: `s` lies inside an image array, which is `static`.
        Slice::from_static(unsafe { &*(s as *const [Form]) })
    })
}

/// The cleared body an image made on the host for an arity with parameters `ps` and body `body`
/// and no captured scope (a top-level `defn`), if one did: the same forms `fnarity::clear_body`
/// would build, in flash. Found by value, so a copy of the image's forms finds it too.
pub fn cleared(ps: &[Form], body: &[Form]) -> Option<Slice<Form>> {
    images()
        .flat_map(|i| i.clears.iter())
        .find(|(p, b, _)| **p == *ps && **b == *body)
        .map(|(_, _, c)| c.clone())
}
