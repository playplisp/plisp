//! CLC1-T1: an app's saves (`docs/CONTRACTS.md` §20.1, `docs/design/clojure-apps.md` §3.9).

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::{MemoryServices, SaveError};

/// The app: a digit key runs one step, `:seen` collects what it is told.
fn source(store: &str, steps: &str) -> Rc<AppSource> {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:saved (:saved cx) :seen []}} []])
         (def steps {steps})
         (defn update [m e cx]
           [(update-in m [:seen] conj e)
            (if (= :key (first e)) (get steps (second e) []) (get steps (first e) []))])
         (defn want [] (get steps :v))
         (defn view [m screen] [])
         (defapp app {{:id :user/t :name \"T\" :store {store} :input #{{:raw}}}}
           :init init :update update :view view)"
    )
    .replace("defn update [", "defn step [")
    .replace(":update update", ":update step");
    Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    })
}

const STEPS: &str = "{:k/d1 [[:store/put :t/a {:n 1 :s \"x\\\"\\n\" :l (map inc [1 2])}]]
  :k/d2 [[:store/put :t/a 2] [:store/put :t/b [3]]]
  :k/d3 [[:store/delete :t/a]]
  :k/d4 [[:store/put :t/a 4] [:store/put :t/zzz 4]]
  :k/d5 [[:store/put :t/b (range 1000)]]
  :k/d6 [[:store/put :t/a inc]]
  :k/d7 [[:store/put :t/a (map (fn [x] (/ x 0)) [1])]]
  :k/d8 [[:store/put :t/a (range 1000)]]
  :k/d9 [[:store/put :t/b 9]]}";

fn app(svc: &mut MemoryServices) -> ClojureApp {
    let mut a = ClojureApp::installed(source("{:t/a 4096 :t/b 64}", STEPS));
    a.on_resume(svc);
    assert_eq!(a.error_text(), "");
    a
}

fn press(a: &mut ClojureApp, n: u8, svc: &mut MemoryServices) {
    a.on_key(Input::Key(Key::Digit(n)), svc);
}

fn stored(svc: &MemoryServices, key: &str) -> Option<String> {
    let k = ("user/t".to_string(), key.to_string());
    svc.store.get(&k).map(|v| String::from_utf8(v.clone()).unwrap())
}

fn model(a: &ClojureApp, key: &str) -> String {
    calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), key).unwrap())
}

#[test]
fn a_save_comes_back_after_an_eviction_and_a_power_cycle() {
    let mut svc = MemoryServices::default();
    let mut a = app(&mut svc);
    press(&mut a, 1, &mut svc);
    let text = "{:n 1, :s \"x\\\"\\n\", :l (2 3)}";
    assert_eq!(stored(&svc, "t/a").as_deref(), Some(text));
    drop(a);
    // Another boot has the store and nothing else.
    let mut svc = MemoryServices { store: svc.store, ..MemoryServices::default() };
    let a = app(&mut svc);
    assert_eq!(model(&a, "saved"), format!("{{:t/a {text}}}"));
}

#[test]
fn one_call_is_one_save_and_a_delete_deletes() {
    let mut svc = MemoryServices::default();
    let mut a = app(&mut svc);
    press(&mut a, 2, &mut svc);
    assert_eq!(stored(&svc, "t/b").as_deref(), Some("[3]"));
    press(&mut a, 3, &mut svc);
    assert_eq!(stored(&svc, "t/a"), None);
    assert_eq!(stored(&svc, "t/b").as_deref(), Some("[3]"));
}

#[test]
fn an_error_saves_nothing_of_its_call() {
    let mut svc = MemoryServices::default();
    let mut a = app(&mut svc);
    for (n, log) in [
        (4, ":t/zzz is not in :store"),
        (5, ":t/b is 3891 bytes, over 64"),
        (6, ":t/a: not data, or nested too deep"),
    ] {
        press(&mut a, n, &mut svc);
        assert_eq!(a.store_log(), log);
        assert!(svc.store.is_empty() && !a.failed());
    }
    // Over the printer's 1024 characters it is whole.
    press(&mut a, 8, &mut svc);
    let all = stored(&svc, "t/a").unwrap();
    assert_eq!((all.len(), all.ends_with("998 999)")), (3891, true));
    // A lazy seq that fails is the app's own error.
    press(&mut a, 7, &mut svc);
    assert!(a.failed());
}

#[test]
fn a_refused_save_is_told_and_carried() {
    let mut svc = MemoryServices::default();
    let mut a = app(&mut svc);
    svc.refuse = Some(SaveError::LowPower);
    press(&mut a, 9, &mut svc);
    svc.refuse = Some(SaveError::Failed);
    press(&mut a, 2, &mut svc);
    svc.refuse = None;
    press(&mut a, 3, &mut svc);
    assert_eq!(
        model(&a, "seen"),
        "[[:key :k/d9] [:store/refused [:t/b] :low-power] [:key :k/d2] \
         [:store/refused [:t/b :t/a] :failed] [:key :k/d3]]"
    );
    // The carried :t/b came with the good save; the delete won over the carried :t/a.
    assert_eq!(stored(&svc, "t/b").as_deref(), Some("[3]"));
    assert_eq!(stored(&svc, "t/a"), None);
}

#[test]
fn a_refusal_waits_for_the_next_tick_or_the_return() {
    let mut svc = MemoryServices { refuse: Some(SaveError::NoSpace), ..Default::default() };
    let mut a = app(&mut svc);
    press(&mut a, 9, &mut svc);
    a.tick(&mut svc);
    assert_eq!(model(&a, "seen"), "[[:key :k/d9] [:store/refused [:t/b] :no-space]]");
    // A refused retry at suspend tells the app nothing; a good one saves.
    a.on_suspend(&mut svc);
    a.on_resume(&mut svc);
    assert_eq!(
        model(&a, "seen"),
        "[[:key :k/d9] [:store/refused [:t/b] :no-space] [:app/suspend] [:app/resume]]"
    );
    let notice = Some((vec!["t/b".to_string()], SaveError::NoSpace));
    assert_eq!((a.take_refused(), a.take_refused()), (notice, None));
    svc.refuse = None;
    a.retry_saves(&mut svc);
    assert_eq!(stored(&svc, "t/b").as_deref(), Some("9"));
    assert_eq!(a.take_refused(), None);
}

#[test]
fn a_save_refused_at_suspend_is_told_at_the_return() {
    let mut svc = MemoryServices { refuse: Some(SaveError::NoSpace), ..Default::default() };
    let steps = "{:app/suspend [[:store/put :t/a 1]]}";
    let mut a = ClojureApp::installed(source("{:t/a 64}", steps));
    a.on_resume(&mut svc);
    a.on_suspend(&mut svc);
    a.on_resume(&mut svc);
    assert_eq!(
        model(&a, "seen"),
        "[[:app/suspend] [:store/refused [:t/a] :no-space] [:app/resume]]"
    );
}

#[test]
fn a_value_reads_back_equal_or_is_refused() {
    for (v, ok) in [
        ("(*' 9999999999 9999999999 9999999999)", true),
        ("(- (*' 9999999999 9999999999 9999999999))", true),
        ("[2.0 0.0 (* 1.5 2) 1/3 (* 1.5 100000000000000000000000000000000000000) -2.50]", true),
        ("{:a/b-c? 'x/y :+ \"N\" nil \\N #{1 2} \\space}", true),
        ("(keyword \"a b\")", false),
        ("(keyword \"\")", false),
        ("(keyword \"a/b/c\")", false),
        ("{:k [(symbol \"nil\")]}", false),
        ("(symbol \"+1\")", false),
        ("(symbol \"a b\")", false),
        ("(nth (iterate vector 1) 32)", true),
        ("(nth (iterate vector 1) 33)", false),
    ] {
        let mut svc = MemoryServices::default();
        let steps = format!("{{:k/d1 [[:store/put :t/a {v}]] :v {v}}}");
        let start = |svc: &mut MemoryServices| {
            let mut a = ClojureApp::installed(source("{:t/a 4096}", &steps));
            a.on_resume(svc);
            assert_eq!(a.error_text(), "", "{v}");
            a
        };
        let mut a = start(&mut svc);
        press(&mut a, 1, &mut svc);
        assert_eq!((a.failed(), a.store_log().is_empty()), (false, ok), "{v} {}", a.store_log());
        if ok {
            let a = start(&mut svc);
            let saved = ClojureApp::get(a.model().unwrap(), "saved").unwrap();
            let got = ClojureApp::get(&saved, "t/a").unwrap_or_else(|| panic!("{v}"));
            let want = a.call_var("t/want", Vec::new()).unwrap();
            assert!(got.try_equiv(&want).unwrap(), "{v}");
        }
    }
}

#[test]
fn off_saves_and_wake_resumes() {
    let mut svc = MemoryServices { refuse: Some(SaveError::LowPower), ..Default::default() };
    let mut a = ClojureApp::installed(source("{:t/a 64}", "{:power/sleeping [[:store/put :t/a 1]]}"));
    a.on_resume(&mut svc);
    a.on_sleep(&mut svc);
    svc.refuse = None;
    a.on_wake(&mut svc);
    assert_eq!(
        model(&a, "seen"),
        "[[:power/sleeping] [:store/refused [:t/a] :low-power] [:app/resume]]"
    );
    a.on_sleep(&mut svc);
    assert_eq!(stored(&svc, "t/a").as_deref(), Some("1"));
    // Behind another app it hears of neither.
    a.on_wake(&mut svc);
    a.on_suspend(&mut svc);
    let seen = model(&a, "seen");
    a.on_sleep(&mut svc);
    a.on_wake(&mut svc);
    assert_eq!(model(&a, "seen"), seen);
}

#[test]
fn a_crash_tries_the_carried_writes_once_more() {
    let mut svc = MemoryServices { refuse: Some(SaveError::NoSpace), ..Default::default() };
    let mut a = app(&mut svc);
    press(&mut a, 9, &mut svc);
    press(&mut a, 7, &mut svc);
    assert!(a.failed() && a.take_refused().is_some());
    a.retry_saves(&mut svc);
    assert_eq!(a.take_refused(), None); // dropped with the model
    // Again, with a store that takes the save at the crash.
    let mut a = app(&mut svc);
    press(&mut a, 9, &mut svc);
    svc.refuse = None;
    press(&mut a, 7, &mut svc);
    assert!(a.failed());
    assert_eq!(stored(&svc, "t/b").as_deref(), Some("9"));
}

#[test]
fn a_bad_declaration_is_refused() {
    for (store, why) in [
        ("[]", ":store: not a map"),
        ("{:a 1}", ":store: :a needs a namespace"),
        ("{:t/a 0}", ":store: :t/a is 1 to 32768 bytes"),
        ("{:t/a 32769}", ":store: :t/a is 1 to 32768 bytes"),
        ("{\"t/a\" 1}", ":store: a key is not a keyword"),
        (
            "(into {} (map (fn [n] [(keyword \"t\" (str \"k\" n)) 32768]) (range 9)))",
            ":store: over 262144 bytes in all",
        ),
    ] {
        assert_eq!(ClojureApp::check(&source(store, "{}")).err().as_deref(), Some(why));
    }
    assert!(ClojureApp::check(&source("{:t/a 32768}", "{}")).is_ok());
}

#[test]
fn a_value_that_does_not_read_is_left_out_and_stays() {
    let mut svc = MemoryServices::default();
    let key = |k: &str| ("user/t".to_string(), k.to_string());
    svc.store.insert(key("t/a"), b"{:broken".to_vec());
    svc.store.insert(key("t/b"), b"7".to_vec());
    let a = app(&mut svc);
    assert_eq!(model(&a, "saved"), "{:t/b 7}");
    assert_eq!(stored(&svc, "t/a").as_deref(), Some("{:broken"));
}
