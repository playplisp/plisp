//! CADR-0199: an app lists its files, not their order. The loader puts each file after the files
//! it requires; a cycle is the load's error.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};

const MAIN: &str = "(ns t.app (:require [t.rules :as r] [t.view :as v]))
  (defn init [cx] [{:n (r/start)} []])
  (defn upd [m e cx] [m []])
  (defapp app {:id :user/t :name \"T\"} :init init :update upd :view v/view)";
const RULES: &str = "(ns t.rules (:require [t.base :as b])) (defn start [] (b/seven))";
const BASE: &str = "(ns t.base) (defn seven [] 7)";
const VIEW: &str = "(ns t.view) (defn view [m screen] [])";

fn app(files: &[&'static str], baked: bool) -> ClojureApp {
    let files: Vec<Cow<'static, str>> = files
        .iter()
        .map(|f| {
            if baked {
                Cow::Borrowed(*f)
            } else {
                Cow::Owned(f.to_string())
            }
        })
        .collect();
    let src = AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: files.into(),
        app_var: Cow::Borrowed("t.app/app"),
        screen: (128, 64),
        check_manifest: false,
    };
    let mut a = ClojureApp::installed(Rc::new(src));
    a.on_resume(&mut MemoryServices::default());
    a
}

#[test]
fn files_in_any_order_load_after_what_they_require() {
    for baked in [false, true] {
        for files in [
            [MAIN, RULES, VIEW, BASE],
            [BASE, RULES, VIEW, MAIN],
            [VIEW, MAIN, BASE, RULES],
        ] {
            let a = app(&files, baked);
            assert_eq!(a.error_text(), "", "{files:?}");
            let n = ClojureApp::get(a.model().unwrap(), "n").unwrap();
            assert_eq!(calc_core::printer::print(&n), "7");
        }
    }
}

#[test]
fn a_cycle_is_the_loads_error() {
    let a_ns = "(ns c.a (:require [c.b])) (defn f [] 1)";
    let b_ns = "(ns c.b (:require [c.a])) (defn g [] 2)";
    let a = app(&[MAIN, a_ns, b_ns], false);
    assert!(
        a.error_text()
            .contains("Cyclic load dependency: [ c.a ]->c.b->[ c.a ]"),
        "{}",
        a.error_text()
    );
}

#[test]
fn a_file_may_require_its_own_namespace() {
    let own = "(ns t.base (:require [t.base :as me])) (defn seven [] 7)";
    let a = app(&[MAIN, RULES, VIEW, own], false);
    assert_eq!(a.error_text(), "");
}
