//! Several events in one tick (`:timer`, `[:frame]`, the demo's keys) cost one `:view`: on the
//! RP2350B each one takes milliseconds, and only the last is ever seen.
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::view::{AppView, DrawCmd};
use std::borrow::Cow;

fn app(view: &'static str) -> ClojureApp {
    let text = format!(
        "(ns k)
         (def views (atom 0))
         (defn init [cx] [{{:n 0 :at (+ 20 (:now cx))}} []])
         (defn update-fn [m ev cx]
           [(cond-> (update m :n inc) (= :timer (first ev)) (assoc :at nil)) []])
         (defn view [m scr] (swap! views inc) {view})
         (defapp app {{:id :user/k :name \"K\"}} :init init :update update-fn :view view
           :subs (fn [m] {{:frames 20 :timer (:at m)}}))"
    );
    ClojureApp::installed(std::rc::Rc::new(AppSource {
        id: AppId::from_static("user/k"),
        name: Cow::Borrowed("K"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("k/app"),
        screen: (128, 64),
        check_manifest: false,
    }))
}

fn text(app: &ClojureApp) -> String {
    let AppView::Draw(cmds) = app.view() else { panic!("not a canvas") };
    cmds.iter()
        .find_map(|c| if let DrawCmd::Text { text, .. } = c { Some(text.to_string()) } else { None })
        .expect("a text")
}

#[test]
fn a_timer_and_a_frame_in_one_tick_draw_once() {
    let mut app = app("[[:text 0 0 (str (:n m) \" \" @views)]]");
    let mut svc = MemoryServices::default();
    app.on_resume(&mut svc);
    let (n, views) = read(&text(&app));
    svc.tick(60); // both the timer and the frame are due
    app.tick(&mut svc);
    assert!(!app.failed(), "{}", app.error_text());
    assert_eq!(read(&text(&app)), (n + 2, views + 1), "two updates, one drawing, of the last model");
    app.tick(&mut svc); // nothing is due
    assert_eq!(read(&text(&app)), (n + 2, views + 1));
}

#[test]
fn a_view_that_fails_in_a_tick_still_fails_the_app() {
    let mut app = app("(if (< (:n m) 2) [[:text 0 0 \"ok\"]] (throw (ex-info \"no\" {})))");
    let mut svc = MemoryServices::default();
    app.on_resume(&mut svc);
    assert!(!app.failed(), "{}", app.error_text());
    svc.tick(60);
    app.tick(&mut svc);
    assert!(app.failed());
}

fn read(s: &str) -> (i64, i64) {
    let (a, b) = s.split_once(' ').unwrap();
    (a.parse().unwrap(), b.parse().unwrap())
}
