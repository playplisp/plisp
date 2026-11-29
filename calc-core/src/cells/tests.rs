//! Tests and measurements for the code-cell spike (`docs/design/code-cells-memo.md`).
use super::*;
use crate::app::{App, AppId};
use crate::clojure_app::{AppSource, ClojureApp, GAME, PRELUDE};
use crate::expand::print_form;
use crate::reader::read;
use crate::view::AppView;
use crate::wheel::Wheel;
use crate::{Input, Key, MemoryServices};
use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use std::println;

/// (id, files in load order, app var): the baked games, as `calc-bench` lists them.
type Game = (&'static str, &'static [&'static str], &'static str);

const GAMES: &[Game] = &[
    (
        "plisp/snake",
        &[
            include_str!("../../../apps/snake/src/plisp/snake/art.clj"),
            include_str!("../../../apps/snake/src/plisp/snake/input.clj"),
            include_str!("../../../apps/snake/src/plisp/snake/rules.clj"),
            include_str!("../../../apps/snake/src/plisp/snake/view.clj"),
            include_str!("../../../apps/snake/src/plisp/snake/app.clj"),
        ],
        "plisp.snake.app/snake",
    ),
    (
        "plisp/paddle",
        &[include_str!("../../../apps/paddle/src/plisp/paddle.clj")],
        "plisp.paddle/paddle",
    ),
    (
        "plisp/snake-mini",
        &[include_str!(
            "../../../apps/snake-mini/src/plisp/snake_mini.clj"
        )],
        "plisp.snake-mini/snake",
    ),
    (
        "plisp/flap",
        &[include_str!("../../../apps/flap/src/plisp/flap.clj")],
        "plisp.flap/flap-app",
    ),
    (
        "plisp/runner",
        &[include_str!(
            "../../../apps/runner-mini/src/plisp/runner_mini.clj"
        )],
        "plisp.runner-mini/runner-app",
    ),
    (
        "plisp/flameball",
        &[include_str!(
            "../../../apps/flameball/src/plisp/flameball.clj"
        )],
        "plisp.flameball/flameball",
    ),
    (
        "plisp/deepdive",
        &[include_str!(
            "../../../apps/deepdive/src/plisp/deepdive.clj"
        )],
        "plisp.deepdive/deepdive",
    ),
    (
        "plisp/slipstream",
        &[
            include_str!("../../../apps/slipstream/src/plisp/slipstream/view3d.clj"),
            include_str!("../../../apps/slipstream/src/plisp/slipstream/world.clj"),
            include_str!("../../../apps/slipstream/src/plisp/slipstream/view.clj"),
            include_str!("../../../apps/slipstream/src/plisp/slipstream.clj"),
        ],
        "plisp.slipstream/slipstream",
    ),
    (
        "plisp/rps",
        &[include_str!(
            "../../../apps/rps-mini/src/plisp/rps_mini.clj"
        )],
        "plisp.rps-mini/rps",
    ),
];

/// A file as the app host reads it: macros expanded (as the package build does, CADR-0074),
/// `^:private` dropped (as `eval_file` does).
fn prepared(text: &str) -> String {
    let t = if crate::expand::mentions_macros(text) {
        crate::expand::expand_source(text).unwrap_or_else(|_| text.into())
    } else {
        text.into()
    };
    t.replace("^:private", "")
}

/// The top-level forms of a file.
fn forms_of(text: &str) -> Vec<Form> {
    match read(&format!("(do {}\n)", prepared(text))).expect("file reads") {
        Form::List(v) => v.into_vec().into_iter().skip(1).collect(),
        _ => unreachable!(),
    }
}

fn round_trip(forms: &[Form]) -> ImageBuf {
    let b = encode(forms).expect("encodes");
    let img = b.image();
    assert_eq!(img.roots.len(), forms.len());
    for (i, (c, f)) in img.roots().zip(forms).enumerate() {
        assert_eq!(&c.to_form().expect("decodes"), f);
        // one step skips the whole form: it ends where the next one starts
        let next = img
            .roots
            .get(i + 1)
            .copied()
            .unwrap_or(img.cells.len() as u32);
        assert_eq!(c.end(), next);
    }
    b
}

#[test]
fn every_form_kind_round_trips() {
    let src = r#"(defn f [a & {:keys [b]}] #{1 -1 134217727 -134217728 134217728 -134217729
        9223372036854775807 99999999999999999999999 3/4 -0.25 6.022E23 nil true false \a \newline
        "a\"b" :ns/k sym ns/sym [] () {} #{} {:a [1 {:b (2)}]}})"#;
    round_trip(&[read(src).unwrap()]);
}

#[test]
fn long_collections_widen_their_header() {
    // 5000 items is over the short count; 70 000 cells is over the short span.
    let many: Vec<Form> = (0..5000).map(Form::Int).collect();
    let deep: Vec<Form> = (0..70)
        .map(|_| Form::Vector((0..1000).map(Form::Int).collect::<Vec<_>>().into()))
        .collect();
    // a LONG set inside a LONG list, and a LONG map
    let set: Vec<Form> = (0..5000).map(Form::Int).collect();
    let nested = Form::List(vec![Form::Set(set.into()), Form::Nil].into());
    let kv: Vec<(Form, Form)> = (0..5000)
        .map(|i| (Form::Int(i), Form::Bool(i % 2 == 0)))
        .collect();
    let b = round_trip(&[
        Form::Vector(many.into()),
        Form::List(deep.into()),
        Form::Nil,
        nested,
        Form::Map(kv.into()),
    ]);
    let img = b.image();
    for r in [0, 1, 4] {
        assert_eq!(tag(img.cells[img.roots[r] as usize]), LONG, "root {r}");
    }
    // the nested list is short; its first item, the set, is LONG
    assert_eq!(tag(img.cells[img.roots[3] as usize]), LIST);
    assert_eq!(tag(img.cells[img.roots[3] as usize + 1]), LONG);
    // the third root starts right after the second one ends
    let second = img.roots().nth(1).unwrap();
    assert_eq!(second.end(), img.roots[2]);
}

#[test]
fn too_deep_is_a_stack_error() {
    let mut f = Form::Nil;
    for _ in 0..200 {
        f = Form::List(vec![f].into());
    }
    assert!(matches!(encode([&f]), Err(Error::StackOverflow)));
}

#[test]
fn prelude_game_and_every_baked_app_round_trip() {
    round_trip(&forms_of(PRELUDE));
    round_trip(&forms_of(GAME));
    for g in GAMES {
        for f in g.1 {
            round_trip(&forms_of(f));
        }
    }
}

/// Heap bytes of `forms` as loaded `Form` trees on a 32-bit target (the device), by the
/// layout CADR-0088's correction measured: a node is 16 bytes; a non-empty `Slice` is one
/// allocation of 16 bytes an item (32 a map entry); a `Text` is an `Rc<str>`, 8 bytes of
/// counts and the bytes, rounded to 4. Symbol and keyword names are shared (`share_names`), so
/// each distinct name counts once; strings count every time. Allocator overhead is left out.
fn form_bytes_32(forms: &[Form]) -> usize {
    fn text(s: &str) -> usize {
        (8 + s.len()).div_ceil(4) * 4
    }
    fn walk(f: &Form, names: &mut alloc::collections::BTreeSet<String>) -> usize {
        match f {
            Form::Symbol(s) | Form::Keyword(s) => {
                if names.insert(String::from(s.as_str())) {
                    text(s)
                } else {
                    0
                }
            }
            Form::Str(s) => text(s),
            Form::BigInt(_) | Form::Ratio(..) | Form::Decimal(..) => 16,
            Form::List(v) | Form::Vector(v) | Form::Set(v) => {
                16 * v.len() + v.iter().map(|x| walk(x, names)).sum::<usize>()
            }
            Form::Map(kv) => {
                32 * kv.len()
                    + kv.iter()
                        .map(|(k, v)| walk(k, names) + walk(v, names))
                        .sum::<usize>()
            }
            _ => 0,
        }
    }
    let mut names = alloc::collections::BTreeSet::new();
    // each top-level form is one node held by the loader
    forms.iter().map(|f| 16 + walk(f, &mut names)).sum()
}

/// Measurement, not a check: prints the table that `docs/design/code-cells-memo.md` §3 quotes.
/// Run with `cargo test -p calc-core cells::tests::sizes -- --nocapture`.
#[test]
fn sizes() {
    let mut rows: Vec<(String, Vec<Form>)> = vec![
        (String::from("prelude"), forms_of(PRELUDE)),
        (String::from("plisp.game"), forms_of(GAME)),
    ];
    for g in GAMES {
        rows.push((
            String::from(g.0),
            g.1.iter().flat_map(|f| forms_of(f)).collect(),
        ));
    }
    println!("| code | forms | Form tree, 32-bit | cells | text | words | image | image / tree |");
    println!("|---|---|---|---|---|---|---|---|");
    let (mut tree_sum, mut img_sum) = (0, 0);
    for (name, forms) in &rows {
        let tree = form_bytes_32(forms);
        let b = encode(forms).unwrap();
        let img = b.image();
        let bytes = img.bytes();
        tree_sum += tree;
        img_sum += bytes;
        println!(
            "| {name} | {} | {tree} | {} | {} | {} | {bytes} | {:.2} |",
            forms.len(),
            4 * img.cells.len(),
            img.text.len() + 4 * img.text_at.len(),
            4 * img.words.len(),
            bytes as f64 / tree as f64
        );
        assert!(
            bytes < tree,
            "{name}: an image must be smaller than its Form trees"
        );
    }
    println!(
        "| all | | {tree_sum} | | | | {img_sum} | {:.2} |",
        img_sum as f64 / tree_sum as f64
    );
}

/// What `docs/design/code-cells-memo.md` §8 counts for source positions: lists (a position each)
/// and cells. Run like `sizes`.
#[test]
fn list_counts() {
    fn lists(f: &Form) -> usize {
        match f {
            Form::List(v) => 1 + v.iter().map(lists).sum::<usize>(),
            Form::Vector(v) | Form::Set(v) => v.iter().map(lists).sum(),
            Form::Map(kv) => kv.iter().map(|(k, v)| lists(k) + lists(v)).sum(),
            _ => 0,
        }
    }
    let mut all = 0;
    let mut row = |name: &str, forms: &[Form]| {
        let n: usize = forms.iter().map(lists).sum();
        all += n;
        println!(
            "{name}: {n} lists, {} cells",
            encode(forms).unwrap().image().cells.len()
        );
    };
    row("prelude", &forms_of(PRELUDE));
    row("plisp.game", &forms_of(GAME));
    for g in GAMES {
        row(
            g.0,
            &g.1.iter().flat_map(|f| forms_of(f)).collect::<Vec<_>>(),
        );
    }
    println!("all: {all} lists");
}

#[test]
fn a_code_handle_is_two_words() {
    assert_eq!(
        core::mem::size_of::<Code>(),
        2 * core::mem::size_of::<usize>()
    );
}

/// The text `forms` print to, one top-level form a line: what the reader reads back to them.
fn source_of(img: &Image<'_>) -> String {
    let mut out = String::new();
    for c in img.roots() {
        print_form(&c.to_form().unwrap(), &mut out);
        out.push('\n');
    }
    out
}

fn app(id: &'static str, files: Vec<String>, app_var: &'static str) -> ClojureApp {
    let src: &'static AppSource = Box::leak(Box::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Borrowed("Snake"),
        files: Cow::Owned(files.into_iter().map(Cow::Owned).collect()),
        app_var: Cow::Borrowed(app_var),
        screen: (128, 64),
        check_manifest: true,
    }));
    ClojureApp::new(src)
}

/// Play `app` for `frames` frames with `calc-bench`'s key script; the screen after each.
fn play(app: &mut ClojureApp, frames: u32) -> Vec<String> {
    let mut svc = MemoryServices::default();
    app.on_resume(&mut svc);
    app.on_wheel(Wheel::Click, crate::wheel::Side::Right, &mut svc);
    let mut shots = Vec::new();
    for f in 0..frames {
        match f % 16 {
            0 => app.on_key(Input::Key(Key::Digit(8)), &mut svc),
            4 => app.on_key(Input::KeyUp(Key::Digit(8)), &mut svc),
            8 => app.on_key(Input::Key(Key::Digit(2)), &mut svc),
            12 => app.on_key(Input::KeyUp(Key::Digit(2)), &mut svc),
            _ => {}
        }
        svc.tick(50);
        app.tick(&mut svc);
        shots.push(format!("{:?}", app.view()));
    }
    shots
}

/// Snake's code goes through a cell image and back, and plays the same 200 frames as Snake
/// from its source. This proves the encoding loses nothing a game needs. It runs through
/// `to_form`, so it is the decode path, not yet the evaluator walking cells (memo §4, step B2).
#[test]
fn snake_plays_the_same_from_a_cell_image() {
    let (id, files, var) = GAMES[0];
    let direct: Vec<String> = files.iter().map(|f| prepared(f)).collect();
    let via_cells: Vec<String> = files
        .iter()
        .map(|f| source_of(&encode(&forms_of(f)).unwrap().image()))
        .collect();
    let mut a = app(id, direct, var);
    let mut b = app(id, via_cells, var);
    assert!(!a.failed(), "{}", a.error_text());
    assert!(!b.failed(), "{}", b.error_text());
    let (sa, sb) = (play(&mut a, 200), play(&mut b, 200));
    assert!(matches!(a.view(), AppView::Draw(_)));
    assert!(!sa.iter().any(|s| s.contains("APP ERROR")));
    // the game moves: the frames are not all one screen
    assert!(sa.iter().any(|s| *s != sa[0]), "Snake did not move");
    assert_eq!(sa, sb);
}

/// The target of lane B (memo §4, B2 and B3): Snake loads from a cell image with no `Form`
/// code on the heap, so its live heap is its state, its vars and its closures only. Red until
/// the evaluator walks cells and the app host loads cell images at the CADR-0090 load points.
#[test]
#[ignore = "runtime roadmap 4.1 (option B): red until eval walks cells (code-cells-memo.md §4)"]
fn snake_runs_from_cells_with_no_form_code_on_the_heap() {
    panic!("not built: eval over Code, and a cell-image branch at load_libs and eval_file");
}
