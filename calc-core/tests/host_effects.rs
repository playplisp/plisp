//! WS-PL-27 part 2: an app's `:serial/`, `:file/`, `:tool/`, `:sign` and `:sha256` effects become
//! `Services::host` calls, and their results and the host's later events its events (CADR-0215,
//! `docs/CONTRACTS.md` §20.12).

use std::borrow::Cow;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::services::{Date, HostDone, HostError, HostEvent};

fn app(uses: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:seen []}} [[:serial/open :u :unit]]])
         (defn upd [m e cx]
           [(update-in m [:seen] conj e)
            (get {{:k/d1 [[:serial/send :u \"(+ 1 1)\"]]
                  :k/d2 [[:file/append :log \"s3.edn\" \"{{:chip 1}}\"] [:file/read :log \"s3.edn\"]]
                  :k/d3 [[:tool/run :fl :flash {{:image \"F\"}}]]
                  :k/d4 [[:sign :sg \"abc\"] [:sha256 :h \"abc\"]]
                  :k/d5 [[:file/read :bad \"../etc/passwd\"] [:file/export :x \"s3.edn\"]]
                  :k/d6 [[:serial/close :u] [:serial/send :u \"x\"]]}}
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

/// The events after the last key press (the key itself first).
fn last(a: &ClojureApp, n: usize) -> String {
    let all = ClojureApp::get(a.model().unwrap(), "seen").unwrap();
    let s = calc_core::printer::print(&all);
    let v: Vec<&str> = s.trim_matches(['[', ']']).split("] [").collect();
    v[v.len() - n..].join("] [")
}

fn ev(e: HostEvent) -> (String, HostEvent) {
    ("user/t".to_string(), e)
}

/// A host that takes the load's release and `:init`'s open.
fn started() -> MemoryServices {
    let mut svc = MemoryServices::default();
    svc.host_replies.push_back(Ok(HostDone::Done)); // Release
    svc.host_replies.push_back(Ok(HostDone::Done)); // :serial/open
    svc
}

/// The calls after the load's release.
fn calls(svc: &MemoryServices) -> &[String] {
    assert_eq!(svc.host_log[0], "Release { app: \"user/t\" }");
    &svc.host_log[1..]
}

#[test]
fn serial_opens_by_name_sends_and_hears_lines_by_tag() {
    let mut svc = started();
    let mut a = app("#{:serial}");
    a.on_resume(&mut svc);
    assert_eq!(calls(&svc), ["SerialOpen { app: \"user/t\", port: \"unit\" }"]);
    svc.host_replies.push_back(Ok(HostDone::Done));
    key(&mut a, 1, &mut svc);
    assert_eq!(calls(&svc)[1], "SerialSend { app: \"user/t\", port: \"unit\", line: \"(+ 1 1)\" }");
    svc.host_events.push_back(ev(HostEvent::SerialLine { port: "unit".into(), line: "2".into() }));
    // A line from a port the app did not open is not its business; another app's stays with the host.
    svc.host_events.push_back(("user/other".into(), HostEvent::SerialLine { port: "unit".into(), line: "o".into() }));
    svc.host_events.push_back(ev(HostEvent::SerialLine { port: "head".into(), line: "x".into() }));
    a.tick(&mut svc);
    assert!(seen(&a).ends_with("[:serial/line :u \"2\"]]"), "{}", seen(&a));
    assert!(!seen(&a).contains("\"x\"") && !seen(&a).contains("\"o\""));
    assert_eq!(svc.host_events.len(), 1, "the other app's line waits for it");
    // Closed: a send on the tag is :no-such, with no call.
    svc.host_replies.push_back(Ok(HostDone::Done));
    key(&mut a, 6, &mut svc);
    assert_eq!(svc.host_log.last().unwrap(), "SerialClose { app: \"user/t\", port: \"unit\" }");
    a.tick(&mut svc);
    assert!(seen(&a).ends_with("[:serial/error :u :no-such]]"), "{}", seen(&a));
}

#[test]
fn files_live_in_the_apps_own_folder_and_names_are_plain() {
    let mut svc = started();
    let mut a = app("#{:serial :file}");
    a.on_resume(&mut svc);
    svc.host_replies.push_back(Ok(HostDone::Done));
    svc.host_replies.push_back(Ok(HostDone::Data(b"{:chip 1}\n".to_vec())));
    key(&mut a, 2, &mut svc);
    assert_eq!(
        calls(&svc)[1..],
        [
            "FileAppend { app: \"user/t\", name: \"s3.edn\", line: \"{:chip 1}\" }",
            "FileRead { app: \"user/t\", name: \"s3.edn\" }"
        ]
    );
    a.tick(&mut svc);
    assert!(seen(&a).ends_with("[:file/data :log \"{:chip 1}\\n\"]]"), "{}", seen(&a));
    // A path is malformed: no call. An export says it is done.
    svc.host_replies.push_back(Ok(HostDone::Done));
    key(&mut a, 5, &mut svc);
    assert_eq!(svc.host_log.len(), 5);
    assert_eq!(svc.host_log[4], "FileExport { app: \"user/t\", name: \"s3.edn\" }");
    a.tick(&mut svc);
    assert!(seen(&a).ends_with("[:key :k/d5] [:file/done :x]]"), "{}", seen(&a));
}

#[test]
fn a_tool_runs_by_name_and_its_end_comes_back_with_its_tag() {
    let mut svc = started();
    let mut a = app("#{:serial :tool}");
    a.on_resume(&mut svc);
    svc.host_replies.push_back(Ok(HostDone::Started(7)));
    key(&mut a, 3, &mut svc);
    assert_eq!(calls(&svc)[1], "ToolRun { app: \"user/t\", tool: \"flash\", args: [(\"image\", \"F\")] }");
    svc.host_events.push_back(ev(HostEvent::ToolDone {
        job: 7,
        ok: false,
        out: "no device".into(),
        code: Some("F3-01".into()),
    }));
    a.tick(&mut svc);
    assert_eq!(
        last(&a, 1),
        ":tool/done :fl {:ok false, :out \"no device\", :code \"F3-01\"}"
    );
}

#[test]
fn sign_and_sha256_come_back_as_hex() {
    let mut svc = started();
    let mut a = app("#{:serial :sign}");
    a.on_resume(&mut svc);
    svc.host_replies.push_back(Ok(HostDone::Data(vec![0xab, 0x01])));
    svc.host_replies.push_back(Err(HostError::Refused));
    key(&mut a, 4, &mut svc);
    assert_eq!(calls(&svc)[1], "Sign { app: \"user/t\", bytes: [97, 98, 99] }");
    a.tick(&mut svc);
    assert_eq!(last(&a, 2), ":sign/done :sg \"ab01\"] [:sign/error :h :refused");
}

#[test]
fn undeclared_effects_make_no_call_and_other_targets_say_unsupported() {
    // :uses lacks :serial: the open from :init is dropped.
    let mut svc = MemoryServices::default();
    let mut a = app("#{:file}");
    a.on_resume(&mut svc);
    assert_eq!(svc.host_log, ["Release { app: \"user/t\" }"], "the load's release, no open");
    svc.host_log.clear();
    // A target with no host answers Unsupported (the trait's default and MemoryServices').
    let mut a = app("#{:serial}");
    a.on_resume(&mut svc);
    a.tick(&mut svc);
    assert_eq!(seen(&a), "[[:serial/error :u :unsupported]]");
}

#[test]
fn a_tools_end_survives_suspend_and_a_path_never_reaches_a_tool() {
    let mut svc = started();
    let mut a = app("#{:serial :tool}");
    a.on_resume(&mut svc);
    svc.host_replies.push_back(Ok(HostDone::Started(1)));
    key(&mut a, 3, &mut svc);
    // The tool ends while the app is behind another one: the end waits with the host.
    a.on_suspend(&mut svc);
    svc.host_events.push_back(ev(HostEvent::ToolDone { job: 1, ok: true, out: String::new(), code: None }));
    a.tick(&mut svc);
    assert_eq!(svc.host_events.len(), 1);
    a.on_resume(&mut svc);
    a.tick(&mut svc);
    assert_eq!(last(&a, 1), ":tool/done :fl {:ok true, :out \"\"}");
}

#[test]
fn tool_options_are_tokens_and_running_tools_are_capped() {
    use calc_core::clojure_app::ClojureApp as A;
    let text = "(ns t)
         (defn init [cx] [{:seen []} []])
         (defn upd [m e cx]
           [(update-in m [:seen] conj e)
            (get {:k/d1 [[:tool/run :a :bundle {:file \"../x.zip\"}] [:tool/run :b :bundle {:file \"a b\"}]]
                  :k/d2 (vec (for [i (range 9)] [:tool/run i :flash]))}
                 (second e) [])])
         (defn view [m screen] [])
         (defapp app {:id :user/t :name \"T\" :uses #{:tool} :input #{:raw}}
           :init init :update upd :view view)";
    let mut a = A::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text.to_string())].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }));
    let mut svc = MemoryServices::default();
    svc.host_replies.push_back(Ok(HostDone::Done)); // Release
    a.on_resume(&mut svc);
    key(&mut a, 1, &mut svc);
    assert_eq!(svc.host_log.len(), 1, "no call with a path or a space: {:?}", svc.host_log);
    for j in 0..8 {
        svc.host_replies.push_back(Ok(HostDone::Started(j)));
    }
    key(&mut a, 2, &mut svc);
    assert_eq!(svc.host_log.len(), 9, "eight run, the ninth is busy");
    a.tick(&mut svc);
    assert_eq!(last(&a, 1), ":tool/error 8 :busy");
}

#[test]
fn a_failed_app_releases_its_ports_and_tools() {
    let text = "(ns t)
         (defn init [cx] [{} [[:serial/open :u :unit]]])
         (defn upd [m e cx] (throw (ex-info \"boom\" {})))
         (defn view [m screen] [])
         (defapp app {:id :user/t :name \"T\" :uses #{:serial} :input #{:raw}}
           :init init :update upd :view view)";
    let mut a = ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text.to_string())].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }));
    let mut svc = started();
    a.on_resume(&mut svc);
    key(&mut a, 1, &mut svc);
    assert_ne!(a.error_text(), "");
    assert_eq!(svc.host_log.last().unwrap(), "Release { app: \"user/t\" }");
    assert_eq!(svc.host_log.len(), 3, "release, open, release: {:?}", svc.host_log);
}

/// WS-PL-28: a host that knows the time gives `:today` in `cx`; others give none.
fn today_app() -> ClojureApp {
    let text = "(ns d)
         (defn init [cx] [{:today (get cx :today :none)} []])
         (defn upd [m e cx] [(assoc m :today (get cx :today :none)) []])
         (defn view [m screen] [])
         (defapp app {:id :user/d :name \"D\" :input #{:raw}} :init init :update upd :view view)";
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/d"),
        name: Cow::Borrowed("D"),
        files: vec![Cow::Owned(text.to_string())].into(),
        app_var: Cow::Borrowed("d/app"),
        screen: (128, 64),
        check_manifest: true,
    }))
}

#[test]
fn today_is_in_cx_only_where_the_host_knows_the_date() {
    let today = |a: &ClojureApp| {
        assert_eq!(a.error_text(), "");
        calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), "today").unwrap())
    };
    let mut svc = MemoryServices::default();
    let mut a = today_app();
    a.on_resume(&mut svc);
    assert_eq!(today(&a), ":none");
    svc.today = Some(Date { year: 2026, month: 11, day: 29 });
    let mut a = today_app();
    a.on_resume(&mut svc);
    assert_eq!(today(&a), "\"2026-11-29\"");
    svc.today = Some(Date { year: 2026, month: 12, day: 1 });
    key(&mut a, 1, &mut svc);
    assert_eq!(today(&a), "\"2026-12-01\"");
    // A date that is not one is not given.
    svc.today = Some(Date { year: 2026, month: 2, day: 29 });
    key(&mut a, 1, &mut svc);
    assert_eq!(today(&a), ":none");
}
