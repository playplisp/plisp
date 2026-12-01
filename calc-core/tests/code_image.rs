//! The code image generator and its freshness check (runtime roadmap 4.1, `calc_core::image`).
//!
//! `cargo test -p calc-core --test code_image` fails when `src/image_libs.rs` is not what the
//! generator makes from today's prelude and plisp.game. `UPDATE_IMAGES=1` writes it instead.

use calc_core::clojure_app::{GAME, LIVE, PRELUDE, TURNS, VIEW, top_level_forms};
use calc_core::reader::read;
use calc_core::value::Form;
use std::collections::HashMap;
use std::fmt::Write;

/// One image being built: every container's children go, side by side, into one node array
/// (`{name}_N`) and every map's pairs into one pair array (`{name}_M`), so a run of children
/// (a `fn` body, a tail) is a range of one array, and `image::share` can tell image code from
/// heap code by its address.
struct Gen {
    out: String,
    name: String,
    nodes: Vec<String>,
    pairs: Vec<String>,
    clears: Vec<String>,
    /// Where the copies of each run of children are, so that a form and the cleared body made
    /// from it share their equal parts. Inside one tree (`tree`) every run has its own address:
    /// the k-th equal run uses the k-th copy. Locals clearing marks a form by its address
    /// (`fnarity`), so one address at two places of a function would be cleared at the wrong one.
    runs: HashMap<String, Vec<usize>>,
    /// How many copies of each run the tree being written has used.
    used: HashMap<String, usize>,
}

impl Gen {
    fn new(name: &str) -> Gen {
        Gen {
            out: String::new(),
            name: name.to_string(),
            nodes: Vec::new(),
            pairs: Vec::new(),
            clears: Vec::new(),
            runs: HashMap::new(),
            used: HashMap::new(),
        }
    }

    /// Where the next copy of run `key` for this tree is: an older one, or `end` for a new one.
    fn copy_of(&mut self, key: String, end: usize) -> usize {
        let k = self.used.entry(key.clone()).or_default();
        let copies = self.runs.entry(key).or_default();
        if *k == copies.len() {
            copies.push(end);
        }
        *k += 1;
        copies[*k - 1]
    }

    /// Rust source for the whole tree `f` (`form`).
    fn tree(&mut self, f: &Form) -> Option<String> {
        self.used.clear();
        self.form(f)
    }

    /// Rust source for `f`, or `None` if it holds a literal that cannot be static.
    fn form(&mut self, f: &Form) -> Option<String> {
        let text = |t: &str| format!("T::from_static({t:?})");
        Some(match f {
            Form::Nil => "F::Nil".to_string(),
            Form::Bool(b) => format!("F::Bool({b})"),
            Form::Int(i) => format!("F::Int({i})"),
            Form::Char(c) => format!("F::Char({c:?})"),
            Form::Double(b) => format!("F::Double({b})"),
            Form::Symbol(t) => format!("F::Symbol({})", text(t)),
            Form::Keyword(t) => format!("F::Keyword({})", text(t)),
            Form::Str(t) => format!("F::Str({})", text(t)),
            Form::List(v) | Form::Vector(v) | Form::Set(v) => {
                let items = v.iter().map(|x| self.form(x)).collect::<Option<Vec<_>>>()?;
                let tag = match f {
                    Form::List(_) => "List",
                    Form::Vector(_) => "Vector",
                    _ => "Set",
                };
                if items.is_empty() {
                    return Some(format!("F::{tag}(S::from_static(&[]))"));
                }
                let at = self.copy_of(items.join(","), self.nodes.len());
                if at == self.nodes.len() {
                    self.nodes.extend(items);
                }
                format!("F::{tag}(sub(&raw const {}_N, {at}, {}))", self.name, v.len())
            }
            Form::Map(kv) => {
                let items = kv
                    .iter()
                    .map(|(k, v)| Some(format!("({}, {})", self.form(k)?, self.form(v)?)))
                    .collect::<Option<Vec<_>>>()?;
                if items.is_empty() {
                    return Some("F::Map(S::from_static(&[]))".to_string());
                }
                let at = self.copy_of(format!("map {}", items.join(",")), self.pairs.len());
                if at == self.pairs.len() {
                    self.pairs.extend(items);
                }
                format!("F::Map(sub(&raw const {}_M, {at}, {}))", self.name, kv.len())
            }
            Form::BigInt(_) | Form::Ratio(..) | Form::Decimal(..) => return None,
        })
    }

    /// For a top-level `defn`, each arity's body with its locals cleared as `make_fn` would
    /// clear it at load (no captured scope, CADR-0065), keyed by its parameters and body: the
    /// rewrite then costs no heap at load either.
    fn clear(&mut self, f: &Form) {
        let Form::List(items) = f else { return };
        let [Form::Symbol(head), Form::Symbol(_), rest @ ..] = &items[..] else { return };
        if !matches!(head.as_str(), "defn" | "defn-") {
            return;
        }
        let rest = match rest {
            [Form::Str(_), more @ ..] if !more.is_empty() => more,
            _ => rest,
        };
        let arities: Vec<(&[Form], &[Form])> = match rest {
            [Form::Vector(ps), body @ ..] => vec![(&ps[..], body)],
            _ => rest
                .iter()
                .filter_map(|a| match a {
                    Form::List(v) => match &v[..] {
                        [Form::Vector(ps), body @ ..] => Some((&ps[..], body)),
                        _ => None,
                    },
                    _ => None,
                })
                .collect(),
        };
        for (ps, body) in arities {
            let Ok(cleared) = calc_core::forms::fnarity::clear_body_here(None, ps, body, &None) else {
                continue;
            };
            if cleared[..] == *body {
                continue;
            }
            // A run of forms as a static `Slice` (the generator writes it as a vector's items).
            let mut part = |forms: &[Form]| -> Option<String> {
                let s = self.tree(&Form::Vector(forms.to_vec().into()))?;
                Some(s.strip_prefix("F::Vector(")?.strip_suffix(')')?.to_string())
            };
            let (Some(a), Some(b), Some(c)) = (part(ps), part(body), part(&cleared)) else {
                continue;
            };
            self.clears.push(format!("({a}, {b}, {c})"));
        }
    }

    /// The image of `text` as `static {name}: Image` (`pub` with `public`).
    fn image(mut self, text: &str, public: bool) -> String {
        let mut entries = Vec::new();
        for part in top_level_forms(text) {
            let f = read(part).expect("a baked form reads");
            // A form with a literal that cannot be static is read at load time, as before.
            let (n, m) = (self.nodes.len(), self.pairs.len());
            match self.tree(&f) {
                Some(s) => {
                    entries.push(format!("Some({s})"));
                    self.clear(&f);
                }
                None => {
                    self.nodes.truncate(n);
                    self.pairs.truncate(m);
                    // a dropped run must not be reused
                    for (k, at) in &mut self.runs {
                        let end = if k.starts_with("map ") { m } else { n };
                        at.retain(|&a| a < end);
                    }
                    entries.push("None".to_string());
                }
            }
        }
        let name = &self.name;
        let array = |out: &mut String, suffix: &str, ty: &str, items: &[String]| {
            let _ = writeln!(
                out,
                "static {name}_{suffix}: Img<[{ty}; {}]> = Img([{}]);",
                items.len(),
                items.join(", ")
            );
        };
        array(&mut self.out, "N", "F", &self.nodes);
        array(&mut self.out, "M", "(F, F)", &self.pairs);
        array(&mut self.out, "FORMS", "Option<F>", &entries);
        array(&mut self.out, "C", "(S<F>, S<F>, S<F>)", &self.clears);
        let vis = if public { "pub " } else { "" };
        let _ = writeln!(
            self.out,
            "{vis}static {name}: Image = Image {{ forms: &{name}_FORMS.0, nodes: &{name}_N.0, \
             pairs: &{name}_M.0, clears: &{name}_C.0 }};"
        );
        self.out
    }
}

fn generate() -> String {
    let mut out = String::from(
        "// @generated by `UPDATE_IMAGES=1 cargo test -p calc-core --test code_image`.\n\
         // Do not edit: change the prelude, plisp.game or a baked app and run that again.\n",
    );
    out += &Gen::new("PRELUDE_IMAGE").image(PRELUDE, true);
    out += &Gen::new("GAME_IMAGE").image(GAME, true);
    out += &Gen::new("TURNS_IMAGE").image(TURNS, true);
    out += &Gen::new("LIVE_IMAGE").image(LIVE, true);
    out += &Gen::new("VIEW_IMAGE").image(VIEW, true);
    // The baked apps, by a hash of the text the app host loads (after the host-side macro
    // expansion, CADR-0074), so any copy of the same text finds its image.
    let mut apps = Vec::new();
    for (i, path) in baked_app_files().iter().enumerate() {
        // Line ends as LF, so the file is the same on every checkout (`image::hash` skips CR).
        let raw = std::fs::read_to_string(path).expect("read a baked app").replace("\r\n", "\n");
        let text = if calc_core::expand::mentions_macros(&raw) {
            calc_core::expand::expand_source(&raw).expect("a baked app expands")
        } else {
            raw
        };
        let name = format!("APP{i}");
        out += &Gen::new(&name).image(&text.replace("^:private", ""), false);
        apps.push(format!("({:#x}, &{name})", calc_core::image::hash(&text)));
    }
    let _ = writeln!(
        out,
        "pub static APPS: [(u64, &Image); {}] = [{}];",
        apps.len(),
        apps.join(", ")
    );
    out
}

/// Every app source file that calc-sim or the benchmark bakes in (their `include_str!` paths),
/// sorted, each once.
fn baked_app_files() -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = std::collections::BTreeSet::new();
    for (src, base) in [("calc-sim/src/builtin_apps.rs", "calc-sim/src"), ("calc-sim/build.rs", "calc-sim"), ("calc-bench/src/lib.rs", "calc-bench/src"), ("calc-device/src/calc_app.rs", "calc-device/src")] {
        let text = std::fs::read_to_string(root.join(src)).expect("read a baking file");
        for piece in text.split('"').filter(|p| p.contains("apps/") && p.ends_with(".clj")) {
            let path = root.join(base).join(piece);
            if let Ok(p) = path.canonicalize() {
                files.insert(p);
            }
        }
    }
    files.into_iter().collect()
}

#[test]
fn the_library_images_are_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/image_libs.rs");
    let want = generate();
    if std::env::var_os("UPDATE_IMAGES").is_some() {
        std::fs::write(path, &want).expect("write image_libs.rs");
        return;
    }
    let have = std::fs::read_to_string(path).unwrap_or_default().replace("\r\n", "\n");
    assert!(
        have == want,
        "src/image_libs.rs is stale: run `UPDATE_IMAGES=1 cargo test -p calc-core --test code_image`"
    );
}

#[test]
fn every_library_form_has_an_image_entry_that_equals_its_read() {
    for (img, text) in calc_core::image::libs().iter().zip([PRELUDE, GAME, TURNS, LIVE, VIEW]) {
        let parts = top_level_forms(text);
        assert_eq!(img.forms.len(), parts.len());
        for (f, part) in img.forms.iter().zip(parts) {
            if let Some(f) = f {
                assert_eq!(*f, read(part).unwrap(), "{part}");
            }
        }
    }
}

/// A private function's body is made on the host too: a `defn-` is a `defn` at load, and the
/// rewrite it skipped until 2026-11-23 cost 70 KB of heap over the nine baked games.
#[test]
fn every_top_level_function_of_an_image_has_its_cleared_body_there() {
    let apps = calc_core::image::APPS.iter().map(|(_, i)| *i);
    let (mut seen, mut private) = (0, 0);
    for img in calc_core::image::libs().into_iter().chain(apps) {
        for f in img.forms.iter().flatten() {
            let Form::List(items) = f else { continue };
            let [Form::Symbol(head), Form::Symbol(name), rest @ ..] = &items[..] else { continue };
            let rest = match rest {
                [Form::Str(_), more @ ..] if !more.is_empty() => more,
                _ => rest,
            };
            let [Form::Vector(ps), body @ ..] = rest else { continue };
            if !matches!(head.as_str(), "defn" | "defn-") {
                continue;
            }
            let here = calc_core::forms::fnarity::clear_body_here(None, ps, body, &None).unwrap();
            if here[..] == *body {
                continue;
            }
            let found = calc_core::image::cleared(ps, body)
                .unwrap_or_else(|| panic!("{name}: its cleared body is made at load"));
            assert!(found.is_static(), "{name}");
            assert_eq!(found[..], here[..], "{name}");
            seen += 1;
            private += usize::from(head == "defn-");
        }
    }
    assert!(seen > 0 && private > 0, "{seen} {private}");
}

/// Inside one tree of an image no two places share an address (`Gen::runs`): locals clearing
/// marks forms by address, and a shared run made Paddle fail with "nil cannot be cast to Number".
#[test]
fn no_tree_of_an_image_uses_a_run_twice() {
    fn walk(f: &Form, seen: &mut std::collections::HashSet<usize>) {
        match f {
            Form::List(v) | Form::Vector(v) | Form::Set(v) if !v.is_empty() => {
                assert!(seen.insert(v.as_ptr() as usize), "a run is used twice");
                v.iter().for_each(|x| walk(x, seen));
            }
            Form::Map(kv) if !kv.is_empty() => {
                assert!(seen.insert(kv.as_ptr() as usize), "a run is used twice");
                for (k, v) in kv.iter() {
                    walk(k, seen);
                    walk(v, seen);
                }
            }
            _ => {}
        }
    }
    let apps = calc_core::image::APPS.iter().map(|(_, i)| *i);
    for img in calc_core::image::libs().into_iter().chain(apps) {
        for f in img.forms.iter().flatten() {
            walk(f, &mut Default::default());
        }
        for (p, b, c) in img.clears {
            for run in [p, b, c] {
                let mut seen = Default::default();
                run.iter().for_each(|f| walk(f, &mut seen));
            }
        }
    }
}
