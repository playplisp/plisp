//! The Clojure Calculator (`apps/calc`, CLC1-T8, CADR-0117), as the shell's `system/calculator`.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::editor::{Entry, MAX_ENTRY_CHARS, Session, Snapshot};
use calc_core::services::{Services, StoreWrite};

/// Its files, in any order: the loader puts each after the files it requires (CADR-0199).
static FILES: [Cow<'static, str>; 7] = [
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/keys.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/editor.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/result.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/session.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/clock.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/save.clj")),
    Cow::Borrowed(include_str!("../../apps/calc/src/plisp/calc/app.clj")),
];

/// Its manifest's id is the app's own (`:plisp/calc`), so it is not checked.
pub static CALC: AppSource = AppSource {
    id: AppId::CALCULATOR,
    name: Cow::Borrowed("Calculator"),
    files: Cow::Borrowed(&FILES),
    app_var: Cow::Borrowed("plisp.calc.app/calc"),
    screen: (128, 64),
    check_manifest: false,
};

/// The shell's factory for it.
pub fn make() -> Box<dyn App> {
    Box::new(ClojureApp::new(&CALC))
}

/// The app's save and its cap (`apps/calc/src/plisp/calc/save.clj`).
const KEY: &str = "calc/save";
const SAVE_MAX: usize = 24_576;
/// Characters of a saved entry, input and text, at most.
const ROW_MAX: usize = 6_000;

/// The first start with the Clojure Calculator: its save is made from the Rust one's snapshot (the
/// history and the typed line; CONTRACTS §20.1), which stays. A refused write tries again at the next
/// start. The shell does the same for the session (`Shell::set_evaluator`).
pub fn bring_over(svc: &mut dyn Services) {
    let app = AppId::CALCULATOR.as_str();
    if svc.store_get(app, KEY).is_some() {
        return;
    }
    let Some(bytes) = svc.load_state() else { return };
    let (Some(snap), Some(line)) = (Snapshot::restore(&bytes), Session::restore(&bytes)) else {
        return;
    };
    let mut rows: Vec<String> = snap.history.iter().filter_map(row).collect();
    let tail = format!(
        "], :text {}, :cursor {}, :view :exact, :shown nil, :continue? false}}",
        text(&line.line),
        line.cursor.min(line.line.chars().count())
    );
    let size = |rows: &[String]| rows.iter().map(|r| r.len() + 1).sum::<usize>() + tail.len() + 32;
    while size(&rows) > SAVE_MAX && !rows.is_empty() {
        rows.remove(0);
    }
    let value = format!("{{:v 1, :history [{}{tail}", rows.join(" "));
    let write = StoreWrite {
        key: KEY.to_string(),
        value: Some(value.into_bytes()),
    };
    let _ = svc.store_commit(app, &mut core::iter::once(Ok(write)));
}

fn row(e: &Entry) -> Option<String> {
    let (ok, t) = match &e.output {
        Ok(t) => (true, t),
        Err(t) => (false, t),
    };
    let (n, m) = (e.input.chars().count(), t.chars().count());
    (n <= MAX_ENTRY_CHARS && n + m <= ROW_MAX)
        .then(|| format!("[{} {ok} {} {}]", text(&e.input), text(t), e.approx))
}

/// A string as the reader reads it.
fn text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
