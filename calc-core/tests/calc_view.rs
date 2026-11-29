//! CLC1-T3: the Calculator view of an app (`docs/CONTRACTS.md` §20.4). The renderer is a function of
//! `editor::View` and did not change, so an equal view is equal pixels.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::editor::{Editor, Hint, Shown, View};
use calc_core::keys::{Input, Key};
use calc_core::view::AppView;

/// The app: `[:key k]` sets the model to what `steps` has for it; `:view` merges it over a base.
fn app(id: &'static str, steps: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (def base {{:calc/buffer \"\" :calc/cursor 0 :calc/depth 0 :calc/hint nil :calc/shift? false
           :calc/shown :nothing :calc/view-mode :exact :calc/result-scroll 0 :calc/history []
           :calc/history-pos nil :calc/ans nil :calc/memory-nonzero? false :calc/approx? false
           :calc/cue? false :calc/result-text nil}})
         (defn init [cx] [{{}} []])
         (defn upd [m e cx] [(get {steps} (second e) m) []])
         (defn view [m screen] (dissoc (merge base m) (:drop m) :drop))
         (defapp app {{:id :{id} :name \"T\" :input #{{:raw}}}} :init init :update upd :view view)"
    );
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static(id),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }))
}

const ENTRY: &str = "{:input \"(+ 1 2)\" :ok? true :text \"3\" :approx? false}";

fn start(steps: &str) -> (ClojureApp, MemoryServices) {
    let mut svc = MemoryServices::default();
    let mut a = app("system/calculator", steps);
    a.on_resume(&mut svc);
    (a, svc)
}

fn view(a: &ClojureApp) -> View<'_> {
    match a.view() {
        AppView::Calculator(v) => v,
        v => panic!("{v:?}"),
    }
}

fn press(a: &mut ClojureApp, n: u8, svc: &mut MemoryServices) {
    a.on_key(Input::Key(Key::Digit(n)), svc);
}

#[test]
fn it_is_the_rust_calculators_view() {
    let steps = format!(
        "{{:k/d1 {{:calc/buffer \"(+ 1 2\" :calc/cursor 6 :calc/depth 1 :calc/memory-nonzero? false}}
          :k/d2 {{:calc/shown :result :calc/history [{ENTRY}] :calc/ans \"3\" :calc/result-text \"3\"}}
          :k/d3 {{:calc/shown :error :calc/history [{ENTRY}
                   {{:input \"(/ 1 0)\" :ok? false :text \"eval error: ÷ by zero\" :approx? false}}]
                 :calc/buffer \"(/ 1 0)\" :calc/cursor 7 :calc/match 0 :calc/ans \"3\"}}}}"
    );
    let (mut a, mut svc) = start(&steps);
    let mut ed = Editor::with_services(Box::new(MemoryServices::default()));
    assert_eq!(view(&a), ed.view());
    let keys = |ed: &mut Editor, s: &str| s.chars().for_each(|c| ed.input(Input::Text(c)));
    keys(&mut ed, "(+ 1 2");
    press(&mut a, 1, &mut svc);
    assert_eq!(view(&a), ed.view());
    keys(&mut ed, ")");
    ed.input(Input::Key(Key::Eq));
    press(&mut a, 2, &mut svc);
    assert_eq!(view(&a), ed.view());
    keys(&mut ed, "(/ 1 0)");
    ed.input(Input::Key(Key::Eq));
    press(&mut a, 3, &mut svc);
    assert_eq!(view(&a), ed.view());
}

#[test]
fn hints_modes_and_clamps() {
    let (mut a, mut svc) = start(
        "{:k/d1 {:calc/shown :hint :calc/hint [:extra-close 4] :calc/view-mode :sci :calc/cue? true
                 :calc/buffer \"é1\" :calc/cursor 9 :calc/shift? true :calc/memory-nonzero? nil}
          :k/d3 {:calc/shown :result :calc/history-pos 7}
          :k/d2 {:calc/cursor -3 :calc/hint [:fraction-needs-denominator] :calc/shown :hint}}",
    );
    press(&mut a, 1, &mut svc);
    let v = view(&a);
    assert_eq!((v.shown, v.cursor), (Shown::Hint(Hint::ExtraClose(4)), 2));
    assert!(a.shift_latched());
    assert!(v.cue && v.shift && v.memory_nonzero.is_none() && !v.off);
    press(&mut a, 2, &mut svc);
    let v = view(&a);
    assert_eq!((v.hint, v.cursor), (Some(Hint::FractionNeedsDenominator), 0));
    // What is not there is not shown.
    press(&mut a, 3, &mut svc);
    let v = view(&a);
    assert_eq!((v.shown, v.history_pos, a.failed()), (Shown::Nothing, None, false));
}

#[test]
fn a_bad_view_is_the_apps_error_and_its_screen_shows() {
    for (bad, why) in [
        ("{:drop :calc/buffer}", ":calc/buffer"),
        ("{:calc/depth \"1\"}", ":calc/depth"),
        ("{:calc/shown :pie}", ":calc/shown"),
        ("{:calc/hint [:what]}", ":calc/hint"),
        ("{:calc/hint []}", ":calc/hint"),
        ("{:calc/history [{:input \"1\"}]}", ":calc/history"),
        ("{:calc/history (vec (range 51))}", ":calc/history"),
        ("{:calc/history-pos -1}", ":calc/history-pos"),
        ("{:calc/result-scroll -1}", ":calc/result-scroll"),
        ("{:calc/view-mode :pie}", ":calc/view-mode"),
    ] {
        let (mut a, mut svc) =
            start(&format!("{{:k/d1 {{:calc/buffer \"good\"}} :k/d2 {bad}}}"));
        press(&mut a, 1, &mut svc);
        press(&mut a, 2, &mut svc);
        assert_eq!((a.failed(), a.error_text()), (true, why), "{bad}");
        // The shell loads a failed Calculator again (§20.5); one that stays failed says so.
        assert!(matches!(a.view(), AppView::Draw(_)), "{bad}");
    }
}

#[test]
fn only_the_calculator_may_and_it_gets_shift_c() {
    let mut svc = MemoryServices::default();
    let mut a = app("user/t", "{}");
    a.on_resume(&mut svc);
    assert_eq!(a.error_text(), "draw list must be a vector");
    let (mut a, mut svc) = start("{:k/c {:calc/buffer \"c\"}}");
    a.on_key(Input::Key(Key::Shift), &mut svc);
    a.on_key(Input::Key(Key::C), &mut svc);
    assert!(!a.help_open());
    assert_eq!(view(&a).buffer, "c");
}
