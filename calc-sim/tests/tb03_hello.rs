//! TB-03 (IP-1, `docs/plans/tracers/TB-03-hello-defapp.md`), the calc-sim leg: install `lab/tb03/hello.clj`
//! through the embed API as the browser host does, open it, and compare the 200 x 120 frame with
//! `lab/tb03/hello.frame`. The QEMU leg (`calc-qemu`, `arg=tb03=1`) and the browser leg
//! (`lab/tb03/browser.mjs`) compare with the same file. Owned by WS-INT.
//!
//! `TB03_BLESS=1 cargo test -p calc-sim --test tb03_hello` rewrites the golden file.
use calc_sim::CalcSimApp;
use calc_sim::embed::{SimMsg, Val, parse};

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn send(app: &mut CalcSimApp, t: f64, body: &str) -> Vec<SimMsg> {
    let text = format!(r#"{{"plisp":"embed","v":1,{body}}}"#);
    let env = parse(&Val::parse_json(&text).expect("json"))
        .expect("parse")
        .expect("envelope");
    app.embed_apply(env, t)
}

#[test]
fn hello_defapp_draws_in_calc_sim() {
    let src = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../lab/tb03/hello.clj"
    ))
    .unwrap();
    let mut app = CalcSimApp::new_embed(true);
    let mut t = 0.0;
    while t < 3.0 {
        t += 0.05;
        app.sync_clock(t);
        let _ = app.embed_poll(t);
    }
    app.embed_attach();
    send(&mut app, t, r#""type":"config","id":1,"frames":true"#);
    let got = send(
        &mut app,
        t,
        &format!(
            r#""type":"install","id":2,"app":"user/hello","name":"Hello","main":"tb03.hello/app","solo":true,"instant":true,"files":[{}]"#,
            json_str(&src)
        ),
    );
    assert!(got.is_empty(), "{got:?}");
    let mut last = None;
    for _ in 0..20 {
        t += 0.05;
        app.sync_clock(t);
        app.redraw();
        for m in app.embed_poll(t) {
            if let SimMsg::Frame { w, h, bits } = m {
                last = Some((w, h, bits));
            }
        }
    }
    println!(
        "TB03 panel pitch_um={} res={:?}",
        app.panel().pitch_um(),
        app.panel().res
    );
    let (w, h, bits) = last.expect("a frame");
    let line = format!("{w}x{h} {bits}");
    println!("TB03 sim {line}");
    let golden = concat!(env!("CARGO_MANIFEST_DIR"), "/../lab/tb03/hello.frame");
    if std::env::var("TB03_BLESS").as_deref() == Ok("1") {
        std::fs::write(golden, format!("{line}\n")).unwrap();
    }
    assert_eq!(std::fs::read_to_string(golden).unwrap().trim(), line);
}

// ---- the IP-1 probes that are not the picture: capability lint and the sim doubles -----------------

use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::services::PinMode;
use calc_device::sim::SharedServices;
use std::borrow::Cow;
use std::rc::Rc;

fn app_with(uses: &str, extra_effects: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:keys 0 :frames 0}} [{extra_effects}]])
         (defn upd [m e cx]
           [(case (first e) :frame (update m :frames inc) :key (update m :keys inc) m) []])
         (defn view [m s] [[:text 0 0 (str \"K\" (:keys m) \"F\" (:frames m)) {{:font :lcd5x7}}]])
         (defapp app {{:id :user/t :name \"T\" {uses} :input #{{:raw}}}}
           :init init :update upd :view view :subs (fn [m] {{:frames 20}}))"
    );
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: false,
    }))
}

const PIN: &str = "[:io/pin 35 :out] [:io/write 35 1]";

/// IP-1 `capability-lint`: an effect the manifest does not declare reaches no service, and says why;
/// the same effect with the capability declared does (the control). This is the host's runtime
/// refusal; the static lint of `clojure-apps.md` section 3.6 is not built (TB-03 finding F2).
#[test]
fn an_undeclared_effect_reaches_no_service() {
    let mut svc = SharedServices::default();
    let mut a = app_with(":uses #{}", PIN);
    a.on_resume(&mut svc);
    a.tick(&mut svc);
    assert_eq!(a.error_text(), "");
    let idle = svc.io_pad(35).map(|p| (p.mode, p.high));
    assert!(
        matches!(idle, None | Some((None, false))),
        "no pad was touched: {idle:?}"
    );
    assert!(
        a.store_log().contains("no :uses #{:io}"),
        "{}",
        a.store_log()
    );

    let mut b = app_with(":uses #{:io}", PIN);
    b.on_resume(&mut svc);
    b.tick(&mut svc);
    let pad = svc.io_pad(35).expect("the declared effect ran");
    assert_eq!((pad.mode, pad.high), (Some(PinMode::Out), true));
}

/// IP-1 `plat1-sim-doubles`: the four PLAT-1 services each have a double in the sim. gfx: the draw
/// list comes back as commands; input: a key reaches `update`; frames: a `:frames` subscription ticks
/// `update` as the clock moves; host: an `:io` effect reaches the sim's pad double.
#[test]
fn the_sim_has_doubles_for_gfx_input_frames_and_host() {
    use calc_core::view::{AppView, DrawCmd};
    let mut svc = SharedServices::default();
    let mut a = app_with(":uses #{:io}", PIN);
    a.on_resume(&mut svc);
    a.tick(&mut svc);
    a.on_key(Input::Key(Key::Digit(1)), &mut svc);
    a.tick(&mut svc);
    let AppView::Draw(cmds) = a.view() else {
        panic!("not a canvas")
    };
    let text = cmds.iter().find_map(|c| {
        if let DrawCmd::Text { text, .. } = c {
            Some(text.to_string())
        } else {
            None
        }
    });
    assert_eq!(
        text.as_deref(),
        Some("K1F0"),
        "gfx draws, and input reached update"
    );
    assert!(svc.io_pad(35).is_some(), "host: the pad double answered");

    let mut mem = calc_core::MemoryServices::default();
    let mut b = app_with(":uses #{}", "");
    b.on_resume(&mut mem);
    for _ in 0..6 {
        mem.now += 50;
        b.tick(&mut mem);
    }
    let AppView::Draw(cmds) = b.view() else {
        panic!("not a canvas")
    };
    let text = cmds
        .iter()
        .find_map(|c| {
            if let DrawCmd::Text { text, .. } = c {
                Some(text.to_string())
            } else {
                None
            }
        })
        .unwrap();
    assert!(
        text.starts_with("K0F") && text != "K0F0",
        "frames ticked update: {text}"
    );
}
