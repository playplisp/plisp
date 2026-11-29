//! WS-PL-21: an app's `:io/` effects become `Services::io` calls, and their results its events
//! (CADR-0137, `docs/CONTRACTS.md` §20.7).

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::services::{IoCall, IoError, PinMode};

fn app(uses: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:seen []}} [[:io/pin 35 :out] [:io/read :r 42]]])
         (defn upd [m e cx]
           [(update-in m [:seen] conj e)
            (get {{:k/d1 [[:io/write 35 1] [:io/pwm 43 50 75]]
                  :k/d2 [[:io/i2c :t 72 [1 2] 2]]
                  :k/d3 [[:io/spi :s [9 8] {{:hz 2000}}] [:io/uart [65]]]
                  :k/d4 [[:io/write 35 7] [:io/i2c :big 72 [] 300]]}}
                 (second e) [])])
         (defn view [m screen] [])
         (defapp app {{:id :user/t :name \"T\" :uses {uses} :input #{{:raw}}}}
           :init init :update upd :view view)"
    );
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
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

fn key(a: &mut ClojureApp, n: u8, svc: &mut MemoryServices) {
    a.on_key(Input::Key(Key::Digit(n)), svc);
}

#[test]
fn each_effect_is_one_call_and_its_result_comes_back() {
    let mut svc = MemoryServices::default();
    // :io/pin, then :io/read, from :init.
    svc.io_replies.push_back(Ok(vec![]));
    svc.io_replies.push_back(Ok(vec![0xff, 0x0f]));
    let mut a = app("#{:io}");
    a.on_resume(&mut svc);
    assert_eq!(
        svc.io_log,
        [
            IoCall::Pin {
                pin: 35,
                mode: PinMode::Out
            },
            IoCall::Read { pin: 42 }
        ]
    );
    a.tick(&mut svc);
    assert_eq!(
        seen(&a),
        "[[:io/data :r 4095]]",
        "init's results at the next tick"
    );
    svc.io_log.clear();
    svc.io_replies.push_back(Ok(vec![]));
    svc.io_replies.push_back(Err(IoError::Busy));
    key(&mut a, 1, &mut svc);
    assert_eq!(
        svc.io_log,
        [
            IoCall::Write {
                pin: 35,
                high: true
            },
            IoCall::Pwm {
                pin: 43,
                hz: 50,
                permille: 75
            }
        ]
    );
    assert!(
        seen(&a).ends_with("[:key :k/d1] [:io/error 43 :busy]]"),
        "{}",
        seen(&a)
    );
    svc.io_log.clear();
    svc.io_replies.push_back(Ok(vec![7, 9]));
    key(&mut a, 2, &mut svc);
    assert_eq!(
        svc.io_log,
        [IoCall::I2c {
            addr: 72,
            out: vec![1, 2],
            read: 2
        }]
    );
    assert!(
        seen(&a).ends_with("[:key :k/d2] [:io/data :t [7 9]]]"),
        "{}",
        seen(&a)
    );
    svc.io_log.clear();
    svc.io_replies.push_back(Ok(vec![1, 2]));
    svc.io_replies.push_back(Err(IoError::Unsupported));
    key(&mut a, 3, &mut svc);
    assert_eq!(
        svc.io_log,
        [
            IoCall::Spi {
                out: vec![9, 8],
                hz: 2000,
                mode: 0
            },
            IoCall::Uart { out: vec![65] }
        ]
    );
    assert!(
        seen(&a).ends_with("[:key :k/d3] [:io/data :s [1 2]] [:io/error :io/uart :unsupported]]"),
        "{}",
        seen(&a)
    );
    // A malformed effect makes no call; a transfer over 256 bytes is :bad-arg, with no call.
    svc.io_log.clear();
    key(&mut a, 4, &mut svc);
    assert_eq!(svc.io_log, []);
    assert_eq!(a.store_log(), ":io/write: wrong arguments");
    assert!(
        seen(&a).ends_with("[:key :k/d4] [:io/error :big :bad-arg]]"),
        "{}",
        seen(&a)
    );
}

#[test]
fn an_app_that_does_not_declare_io_reaches_no_pin() {
    let mut svc = MemoryServices::default();
    let mut a = app("#{}");
    a.on_resume(&mut svc);
    key(&mut a, 1, &mut svc);
    assert_eq!(svc.io_log, []);
    assert_eq!(a.store_log(), ":io/pwm: no :uses #{:io}");
    assert_eq!(seen(&a), "[[:key :k/d1]]");
}
