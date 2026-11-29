//! WS-CL-21: a pad app runs in the simulator as on the calc board (CADR-0137 decision 4): an `:out`
//! pad reads back, the scripted sensor at 0x44 answers, any other address is `:no-ack`.

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::services::PinMode;
use calc_device::sim::SharedServices;

fn app() -> ClojureApp {
    let text = "(ns t)
         (defn init [cx] [{:seen []} [[:io/pin 35 :out] [:io/write 35 1] [:io/read :r 35]]])
         (defn upd [m e cx]
           [(update-in m [:seen] conj e)
            (get {:k/d1 [[:io/i2c :t 68 [253] 6]]
                  :k/d2 [[:io/i2c :x 69 [253] 6] [:io/read :bad 0]]}
                 (second e) [])])
         (defn view [m screen] [])
         (defapp app {:id :user/t :name \"T\" :uses #{:io} :input #{:raw}}
           :init init :update upd :view view)";
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Borrowed(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }))
}

fn seen(a: &ClojureApp) -> String {
    assert_eq!(a.error_text(), "");
    calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), "seen").unwrap())
}

#[test]
fn a_pad_app_runs_as_on_the_board() {
    let mut svc = SharedServices::default();
    let mut a = app();
    a.on_resume(&mut svc);
    a.tick(&mut svc);
    assert_eq!(
        seen(&a),
        "[[:io/data :r 1]]",
        "the :out pad reads back what was written"
    );
    let pad = svc.io_pad(35).unwrap();
    assert_eq!((pad.mode, pad.high), (Some(PinMode::Out), true));

    a.on_key(Input::Key(Key::Digit(1)), &mut svc);
    a.tick(&mut svc);
    // 22.5 °C and 45 %RH, each with its CRC.
    assert!(
        seen(&a).ends_with("[:io/data :t [98 190 173 104 114 121]]]"),
        "{}",
        seen(&a)
    );

    a.on_key(Input::Key(Key::Digit(2)), &mut svc);
    a.tick(&mut svc);
    let s = seen(&a);
    assert!(s.contains("[:io/error :x :no-ack]"), "{s}");
    assert!(s.contains("[:io/error :bad :bad-pin]"), "{s}");

    // Reset (the shell's, when the app leaves the front) puts every pad back.
    calc_core::Services::io(&mut svc, calc_core::services::IoOp::Reset, &mut []).unwrap();
    assert_eq!(svc.io_pad(35).unwrap().mode, None);
}
