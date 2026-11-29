//! CADR-0182: two apps link through `calc_core::link` in one process, the double of two simulators.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::link::Link;

fn app(id: &'static str, uses: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:seen [] :caps (:link (:caps cx))}} []])
         (defn upd [m e cx]
           [(update-in m [:seen] conj e)
            (cond
              (= (first e) :link/up) [[:link/send {{:hi (second e)}}]]
              (= e [:key :k/d1]) [[:link/send [1 \"x\" :k nil true]]]
              (= e [:key :k/d2]) [[:link/send (fn [] 1)]]
              (= e [:key :k/d3]) [[:link/send (apply str (repeat 600 \"a\"))]]
              :else [])])
         (defn view [m screen] [])
         (defapp app {{:id :{id} :name \"T\" :uses {uses} :input #{{:raw}}}}
           :init init :update upd :view view)"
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

fn seen(a: &ClojureApp) -> String {
    assert_eq!(a.error_text(), "");
    calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), "seen").unwrap())
}

fn step(a: &mut ClojureApp, b: &mut ClojureApp, la: &Link, lb: &Link, svc: &mut MemoryServices) {
    for _ in 0..3 {
        Link::carry(la, lb);
        a.tick(svc);
        b.tick(svc);
    }
}

#[test]
fn two_apps_link_and_values_cross_in_order() {
    let mut svc = MemoryServices::default();
    let (la, lb) = Link::pair();
    let (mut a, mut b) = (app("user/t", "#{:link}"), app("user/t", "#{:link}"));
    a.on_resume(&mut svc);
    b.on_resume(&mut svc);
    a.set_link(Some(la.clone()));
    b.set_link(Some(lb.clone()));
    step(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(seen(&a), "[[:link/up :a] [:link/recv {:hi :b}]]");
    assert_eq!(seen(&b), "[[:link/up :b] [:link/recv {:hi :a}]]");
    a.on_key(Input::Key(Key::Digit(1)), &mut svc);
    step(&mut a, &mut b, &la, &lb, &mut svc);
    assert!(
        seen(&b).ends_with("[:link/recv [1 \"x\" :k nil true]]]"),
        "{}",
        seen(&b)
    );
    // A value outside the wire form, or over 512 bytes printed, does not go.
    a.on_key(Input::Key(Key::Digit(2)), &mut svc);
    a.on_key(Input::Key(Key::Digit(3)), &mut svc);
    step(&mut a, &mut b, &la, &lb, &mut svc);
    let sa = seen(&a);
    assert!(sa.contains(":too-big]"), "{sa}");
    assert_eq!(sa.matches(":link/refused").count(), 2, "{sa}");
    // Leaving takes it down on both sides.
    a.set_link(None);
    step(&mut a, &mut b, &la, &lb, &mut svc);
    assert!(seen(&b).ends_with("[:link/down]]"), "{}", seen(&b));
}

#[test]
fn different_apps_or_no_uses_never_link() {
    let mut svc = MemoryServices::default();
    let (la, lb) = Link::pair();
    let (mut a, mut b) = (app("user/t", "#{:link}"), app("user/u", "#{:link}"));
    a.on_resume(&mut svc);
    b.on_resume(&mut svc);
    a.set_link(Some(la.clone()));
    b.set_link(Some(lb.clone()));
    step(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(seen(&a), "[]");
    let (la, lb) = Link::pair();
    let (mut a, mut b) = (app("user/t", "#{}"), app("user/t", "#{:link}"));
    a.on_resume(&mut svc);
    b.on_resume(&mut svc);
    a.set_link(Some(la.clone()));
    b.set_link(Some(lb.clone()));
    step(&mut a, &mut b, &la, &lb, &mut svc);
    assert_eq!(seen(&b), "[]");
    a.on_key(Input::Key(Key::Digit(1)), &mut svc);
    assert_eq!(a.store_log(), ":link/send: no :uses #{:link}");
    let caps = |a: &ClojureApp| {
        calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), "caps").unwrap())
    };
    assert_eq!(caps(&a), "false", "no link when init ran");
}
