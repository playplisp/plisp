//! The heap a library costs an app at load (CADR-0183: games are meant to be built on these). Before
//! their code images (2026-11-27): plisp.turns 36.9 KB, plisp.live 26.3 KB; after: 13.6 KB and 8.8 KB.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::mem::{self, Metered};

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

fn heap_of(require: &str, call: &str, uses: &str) -> usize {
    let text = format!(
        "(ns t {require})
         (defn init [cx] [{call} []])
         (defn upd [m e cx] {uses})
         (defn view [m screen] [])
         (defapp app {{:id :user/t :name \"T\" :uses #{{:link}}}} :init init :update upd :view view)"
    );
    mem::scoped(|| {
        let before = mem::in_use();
        let mut a = ClojureApp::installed(Rc::new(AppSource {
            id: AppId::from_static("user/t"),
            name: Cow::Borrowed("T"),
            files: vec![Cow::Owned(text)].into(),
            app_var: Cow::Borrowed("t/app"),
            screen: (128, 64),
            check_manifest: true,
        }));
        a.on_resume(&mut MemoryServices::default());
        assert_eq!(a.error_text(), "");
        let used = mem::in_use() - before;
        drop(a);
        used
    })
}

#[test]
fn the_multiplayer_libraries_cost_little_heap() {
    let empty = heap_of("", "{}", "[m []]");
    // Every public function named, so the whole library loads.
    let turns = heap_of(
        "(:require [plisp.turns :as t])",
        "(t/start {} {:first :a})",
        "(or (t/handle m e {}) (t/move m 1 {}) [(t/cancel m) [t/side t/up? t/turn t/status t/premove          t/last-move t/dropped? t/both t/mine?]])",
    );
    let live = heap_of(
        "(:require [plisp.live :as l])",
        "(l/start {})",
        "(or (l/handle m e {}) (l/share m [] 0) (l/input m 1) [m [l/side l/up? l/host? l/lag]])",
    );
    eprintln!("empty {empty} B, turns {turns} B, live {live} B");
    assert!(
        turns - empty < 16 * 1024,
        "plisp.turns costs {} B",
        turns - empty
    );
    assert!(
        live - empty < 12 * 1024,
        "plisp.live costs {} B",
        live - empty
    );
}
