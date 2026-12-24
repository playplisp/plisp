//! The station end to end, on fakes: the throwaway S3 app (`fixtures/s3_double.clj`, the double
//! for WS-FK's real one) runs a unit from seat to PASS through the rig's Linux capabilities
//! (CADR-0215), keeps its own chained log, yield sheet and signed head, fuses only with both hands,
//! and a failed unit goes red with its code. The OTP guard (Rust) is also driven directly, as a
//! buggy or forged app would. Run: `cargo test -p calc-linux --test station`.
use calc_core::app::App;
use calc_core::services::{HostDone, HostError, HostOp, Services};
use calc_linux::edn::{self, Edn};
use calc_linux::fake::{FakeUnit, Unit};
use calc_linux::frame::{self, INK};
use calc_linux::host::{Station, source};
use calc_linux::hosted::{Host, ToolAction};
use calc_linux::log::{GENESIS, verify_chain};
use calc_linux::pins::{FakeLines, RigPins};
use calc_linux::services::LinuxServices;
use ed25519_dalek::{Signature, SigningKey};
use std::path::PathBuf;

const APP: &str = include_str!("fixtures/s3_double.clj");
/// WS-FK's codes, the one source (the image ships it as /etc/plisp-rig/codes.toml).
const CODES: &str = include_str!("../../hw/factory/codes.toml");
const CHIP: &str = "0xe48bff57bb2b6a2f";
const START: u32 = 5;
const RETRY: u32 = 6;
const STOP: u32 = 25;
/// 2026-11-29 10:00 in China (02:00 UTC).
const NOV_29: i64 = 1_795_917_600_000;

type St = Station<FakeLines>;

fn key() -> SigningKey {
    SigningKey::from_bytes(&[3; 32])
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("calc-linux-e2e-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    d
}

/// A station on `d` with a unit seated, the arm closed and every pogo pin touching.
fn station_in(d: &std::path::Path, unit: Unit) -> St {
    station_with(d, unit, false)
}

/// As `station_in`; `public` as in the website's rig simulator.
fn station_with(d: &std::path::Path, unit: Unit, public: bool) -> St {
    let pins = RigPins::default();
    let mut lines = FakeLines::default();
    for l in [pins.seated, pins.arm].iter().chain(&pins.pogo) {
        lines.set(*l, true);
    }
    let mut svc = LinuxServices::new(d, lines, pins).unwrap();
    svc.fake_now = Some(0);
    svc.fake_unix_ms = Some(NOV_29);
    let mut host = Host::new(
        Box::new(unit.clone()),
        Box::new(unit),
        d.to_path_buf(),
        key(),
    );
    host.serve_codes(CODES, "S3").unwrap();
    host.serve_host("S3", public);
    svc.host = Some(host);
    let mut st = Station::start(
        source("rig/s3", "S3", vec![APP.to_string()], "rig.s3-double/app"),
        svc,
    );
    assert_eq!(st.error(), "", "the app loads");
    run(&mut st, 3);
    st
}

fn station(tag: &str, unit: FakeUnit) -> (St, Unit, PathBuf) {
    let d = dir(tag);
    let unit = Unit(std::rc::Rc::new(std::cell::RefCell::new(unit)));
    (station_in(&d, unit.clone()), unit, d)
}

fn run(st: &mut St, ticks: u64) {
    for _ in 0..ticks {
        let t = st.svc.fake_now.unwrap() + 20;
        st.svc.fake_now = Some(t);
        st.step();
        assert_eq!(st.error(), "");
    }
}

/// Press and let go of a button line.
fn press(st: &mut St, line: u32) {
    st.svc.lines.set(line, true);
    run(st, 2);
    st.svc.lines.set(line, false);
    run(st, 6);
}

fn model(st: &St, k: &str) -> String {
    st.app
        .model()
        .and_then(|m| calc_core::clojure_app::ClojureApp::get(m, k))
        .map(|v| calc_core::print(&v))
        .unwrap_or_default()
}

fn lamp(st: &St, name: &str) -> bool {
    st.svc.lines.level(st.svc.pins().lamps[name])
}

fn hands(st: &mut St, down: bool) {
    let [h1, h2] = st.svc.pins().otp_hold;
    st.svc.lines.set(h1, down);
    st.svc.lines.set(h2, down);
}

fn flashes(unit: &Unit) -> usize {
    unit.0
        .borrow()
        .ran
        .iter()
        .filter(|a| matches!(a, ToolAction::Flash { .. }))
        .count()
}

/// The app's own file, as the host keeps it.
fn file(d: &std::path::Path, name: &str) -> String {
    std::fs::read_to_string(d.join("apps/rig_s3").join(name)).unwrap_or_default()
}

/// Ask for the OTP tool directly, as a forged app would.
fn forged_otp(st: &mut St) -> Result<HostDone, HostError> {
    st.svc.host(HostOp::ToolRun {
        app: "rig/s3",
        tool: "otp",
        args: &[("chip", CHIP)],
    })
}

#[test]
fn a_good_unit_runs_to_pass_logs_itself_and_is_fused_only_with_both_hands() {
    let (mut st, unit, d) = station("pass", FakeUnit::default());
    assert_eq!(model(&st, "step"), ":idle");
    assert!(lamp(&st, "green") && !lamp(&st, "amber") && !lamp(&st, "red"));
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    assert!(lamp(&st, "green") && !lamp(&st, "amber") && !lamp(&st, "red"));
    assert_eq!(flashes(&unit), 1);
    assert!(matches!(
        &unit.0.borrow().ran[0],
        ToolAction::Flash { image_path } if image_path.ends_with("images/F.uf2")
    ));

    // The app wrote the chained log itself, and its yield row.
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 1);
    assert!(
        lines[0].contains(":result :pass") && lines[0].contains(CHIP),
        "{}",
        lines[0]
    );
    verify_chain(&lines, GENESIS).unwrap();
    assert_eq!(
        file(&d, "cha_siu_bao-2026-11-29.csv"),
        format!("1,{CHIP},pass,\n")
    );

    // START alone does not fuse: the guard wants both hold buttons.
    press(&mut st, START);
    assert!(unit.0.borrow().fused.is_empty());
    assert_eq!(model(&st, "step"), ":pass");
    assert_eq!(model(&st, "code"), "\"F3-10\"");

    hands(&mut st, true);
    press(&mut st, START);
    assert_eq!(unit.0.borrow().fused, vec![CHIP.to_string()]);
    assert_eq!(model(&st, "step"), ":fused");
    // The guard is used up: no second write without a new flash and test.
    assert_eq!(forged_otp(&mut st), Err(HostError::Refused));
    assert_eq!(unit.0.borrow().fused.len(), 1);

    // Two records now, chained; the signed head matches the last one, and it is exported.
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    let head = verify_chain(&lines, GENESIS).unwrap();
    let sigs = file(&d, "cha_siu_bao-2026-11-29.sig");
    let last = edn::read(sigs.lines().last().unwrap()).unwrap();
    assert_eq!(last.get("head").and_then(Edn::as_str), Some(head.as_str()));
    let sig = hex(last.get("sig").and_then(Edn::as_str).unwrap());
    let mut msg = b"rig/s3\0".to_vec();
    msg.extend_from_slice(head.as_bytes());
    key()
        .verifying_key()
        .verify_strict(&msg, &Signature::from_slice(&sig).unwrap())
        .unwrap();
    for f in [
        "cha_siu_bao-2026-11-29.log",
        "cha_siu_bao-2026-11-29.csv",
        "cha_siu_bao-2026-11-29.sig",
    ] {
        assert_eq!(
            std::fs::read_to_string(d.join("export").join(f)).unwrap(),
            file(&d, f),
            "{f}"
        );
    }

    // The screen says so; a picture for the PR.
    assert!(st.frame().px.contains(&INK));
    std::fs::write(d.join("fused.ppm"), st.picture().to_ppm(frame::SCALE)).unwrap();
}

#[test]
fn the_log_chain_carries_on_after_a_restart() {
    let d = dir("restart");
    let unit = Unit::default();
    let mut st = station_in(&d, unit.clone());
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    drop(st);
    let mut st = station_in(&d, unit);
    assert_eq!(model(&st, "step"), ":idle");
    press(&mut st, START);
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 2);
    verify_chain(&lines, GENESIS).unwrap();
    assert!(
        lines[1].starts_with("{") && lines[1].contains(":n 2"),
        "{}",
        lines[1]
    );

    // A day's log too big to read back (over 16 KB) still carries on: the head is in the store.
    let path = d.join("apps/rig_s3/cha_siu_bao-2026-11-29.log");
    let before = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    drop(st);
    let mut st = station_in(&d, Unit::default());
    assert_eq!(model(&st, "step"), ":idle");
    press(&mut st, START);
    let all = before + &std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = all.lines().collect();
    assert_eq!(lines.len(), 3);
    verify_chain(&lines, GENESIS).unwrap();
}

#[test]
fn a_unit_with_a_lifted_pogo_pin_fails_red_with_its_code_and_is_never_flashed() {
    let (mut st, unit, d) = station("pogo", FakeUnit::default());
    let pogo = st.svc.pins().pogo[1];
    st.svc.lines.set(pogo, false);
    press(&mut st, START);
    // U3-03 is a retry code (codes.toml): reseat and run once more.
    assert_eq!(model(&st, "step"), ":retry");
    assert!(lamp(&st, "red") && !lamp(&st, "green"));
    assert_eq!(flashes(&unit), 0);
    assert_eq!(model(&st, "code"), "\"U3-03\"");
    // The second fail goes to the NG tray.
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":ng");
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    assert!(
        log.contains(":result :retry") && log.contains(":result :ng") && log.contains("\"U3-03\"")
    );
    // RETRY goes back to idle: ready, green.
    press(&mut st, RETRY);
    assert_eq!(model(&st, "step"), ":idle");
    assert!(lamp(&st, "green") && !lamp(&st, "red"));
}

#[test]
fn a_unit_that_answers_wrong_on_serial_fails_and_the_app_never_offers_the_otp() {
    let unit = FakeUnit {
        answer: |_| Some("3".into()),
        ..FakeUnit::default()
    };
    let (mut st, unit, _) = station("serial", unit);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":retry");
    assert_eq!(model(&st, "code"), "\"U3-02\"");
    hands(&mut st, true);
    press(&mut st, START);
    assert!(unit.0.borrow().fused.is_empty());
}

#[test]
fn the_otp_guard_refuses_a_chip_not_flashed_and_heard_in_this_seating() {
    let (mut st, unit, _) = station("forged", FakeUnit::default());
    hands(&mut st, true);
    // Never flashed here: refused, even with both hands.
    assert_eq!(forged_otp(&mut st), Err(HostError::Refused));
    // Flashed and tested, then lifted out and put back: refused until it is tested again.
    hands(&mut st, false);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    let seated = st.svc.pins().seated;
    st.svc.lines.set(seated, false);
    run(&mut st, 2);
    st.svc.lines.set(seated, true);
    hands(&mut st, true);
    assert_eq!(forged_otp(&mut st), Err(HostError::Refused));
    press(&mut st, START);
    assert!(unit.0.borrow().fused.is_empty());
    // Another chip in the cradle than the one flashed: refused.
    press(&mut st, RETRY);
    hands(&mut st, false);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    unit.0.borrow_mut().chip = Some("0x1111111111111111".into());
    hands(&mut st, true);
    assert_eq!(forged_otp(&mut st), Err(HostError::Refused));
    assert!(unit.0.borrow().fused.is_empty());
}

#[test]
fn a_tool_is_only_what_its_table_allows() {
    let (mut st, _, _) = station("tools", FakeUnit::default());
    let run = |st: &mut St, tool: &str, args: &[(&str, &str)]| {
        st.svc.host(HostOp::ToolRun {
            app: "rig/s3",
            tool,
            args,
        })
    };
    assert_eq!(run(&mut st, "sh", &[]), Err(HostError::NoSuch));
    assert_eq!(
        run(&mut st, "flash", &[("image", "../../etc/passwd")]),
        Err(HostError::BadArg)
    );
    assert_eq!(
        run(&mut st, "flash", &[("image", "G")]),
        Err(HostError::BadArg)
    );
    assert_eq!(
        run(&mut st, "flash", &[("speed", "9")]),
        Err(HostError::BadArg)
    );
    assert!(matches!(
        run(&mut st, "flash", &[("image", "T1")]),
        Ok(HostDone::Started(_))
    ));
}

#[test]
fn a_huge_serial_line_is_cut_and_the_station_goes_on() {
    let unit = FakeUnit {
        answer: |_| Some("x".repeat(40_000)),
        ..FakeUnit::default()
    };
    let (mut st, _, _) = station("huge", unit);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":retry");
    assert_eq!(model(&st, "code"), "\"U3-02\"");
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn a_pass_gets_a_cheer_and_every_hundredth_a_thank_you() {
    let (mut st, _, d) = station("cheer", FakeUnit::default());
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    assert_eq!(cheer_of(&st), "加油!");
    std::fs::write(d.join("cheer.ppm"), st.picture().to_ppm(frame::SCALE)).unwrap();
    for _ in 0..98 {
        press(&mut st, RETRY);
        press(&mut st, START);
    }
    assert_eq!(model(&st, "passes"), "99");
    press(&mut st, RETRY);
    press(&mut st, START);
    assert_eq!(cheer_of(&st), "第100台 · 辛苦了!");
}

/// The cheer line the app draws under PASS.
fn cheer_of(st: &St) -> String {
    let calc_core::view::AppView::Draw(cmds) = st.app.view() else {
        return String::new();
    };
    cmds.iter()
        .find_map(|c| match c {
            calc_core::view::DrawCmd::Text { y: 80, text, .. } => Some(text.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn a_new_day_starts_new_files_each_its_own_chain() {
    let (mut st, _, d) = station("days", FakeUnit::default());
    press(&mut st, START);
    // Past midnight in China (16:00 UTC is 00:00 the next day).
    st.svc.fake_unix_ms = Some(NOV_29 + 14 * 3_600_000);
    press(&mut st, RETRY);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    for day in ["2026-11-29", "2026-11-30"] {
        let log = file(&d, &format!("cha_siu_bao-{day}.log"));
        let lines: Vec<&str> = log.lines().collect();
        assert_eq!(lines.len(), 1, "{day}");
        verify_chain(&lines, GENESIS).unwrap();
        assert!(
            d.join("export")
                .join(format!("cha_siu_bao-{day}.sig"))
                .exists()
        );
    }
}

#[test]
fn stop_mid_flash_cuts_power_lets_go_of_the_arm_and_logs_not_tested() {
    let (mut st, unit, d) = station(
        "stop",
        FakeUnit {
            hold_flash: true,
            ..FakeUnit::default()
        },
    );
    let pins = st.svc.pins().clone();
    assert!(
        st.svc.lines.level(pins.power),
        "a seated unit with the arm closed has power"
    );
    assert!(!st.svc.lines.level(pins.release));
    st.svc.lines.set(START, true);
    run(&mut st, 2);
    st.svc.lines.set(START, false);
    run(&mut st, 6);
    assert_eq!(model(&st, "step"), ":flash");

    st.svc.lines.set(STOP, true);
    run(&mut st, 1);
    assert!(
        !st.svc.lines.level(pins.power),
        "STOP cuts the unit's power"
    );
    assert!(
        st.svc.lines.level(pins.release),
        "STOP pulses the arm release"
    );
    st.svc.lines.set(STOP, false);
    run(&mut st, 10); // 200 ms
    assert!(!st.svc.lines.level(pins.release), "a pulse, never held");
    st.svc.lines.set(pins.arm, false); // the latch let go
    assert_eq!(unit.0.borrow().killed, 1, "the running flash is killed");
    assert_eq!(model(&st, "step"), ":stopped");
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    assert!(
        log.contains(":result :not-tested") && !log.contains(":ng"),
        "{log}"
    );
    assert!(
        matches!(model(&st, "passes").as_str(), "" | "0"),
        "a stop is not a pass"
    );
    // While the unit stays in, no flash and no OTP write.
    assert_eq!(forged_otp(&mut st), Err(HostError::Refused));
    let flash = st.svc.host(HostOp::ToolRun {
        app: "rig/s3",
        tool: "flash",
        args: &[("image", "F")],
    });
    assert_eq!(flash, Err(HostError::Refused));

    // The arm open, no fault after the check time.
    run(&mut st, 140);
    assert_eq!(
        model(&st, "step"),
        ":stopped",
        "code {}",
        model(&st, "code")
    );
    // The unit out; a new unit in, the arm closed, gets power and runs to PASS.
    st.svc.lines.set(pins.seated, false);
    run(&mut st, 2);
    assert!(!st.svc.lines.level(pins.release) && !st.svc.lines.level(pins.power));
    unit.0.borrow_mut().hold_flash = false;
    st.svc.lines.set(pins.seated, true);
    st.svc.lines.set(pins.arm, true);
    run(&mut st, 2);
    assert!(st.svc.lines.level(pins.power));
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    assert_eq!(model(&st, "passes"), "1");
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    let lines: Vec<&str> = log.lines().collect();
    verify_chain(&lines, GENESIS).unwrap();
}

#[test]
fn an_arm_that_stays_shut_after_stop_gets_one_more_pulse_then_a_station_fault() {
    let (mut st, _unit, d) = station(
        "stuck",
        FakeUnit {
            hold_flash: true,
            ..FakeUnit::default()
        },
    );
    let pins = st.svc.pins().clone();
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":flash");
    // Each tick is 20 ms. Record when the release is high.
    st.svc.lines.set(STOP, true);
    let mut high = Vec::new();
    for t in 0..150 {
        if t == 2 {
            st.svc.lines.set(STOP, false);
        }
        run(&mut st, 1);
        high.push(st.svc.lines.level(pins.release));
    }
    let ons = high.iter().filter(|h| **h).count();
    let rises = high.windows(2).filter(|w| !w[0] && w[1]).count() + usize::from(high[0]);
    assert_eq!(rises, 2, "two pulses, no more: {high:?}");
    assert!((18..=22).contains(&ons), "each about 200 ms: {ons} ticks");
    assert_eq!(model(&st, "step"), ":call", "X0-11 calls the line lead");
    assert_eq!(model(&st, "code"), "\"X0-11\"");
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    assert!(
        log.contains(":result :not-tested") && log.contains(":result :station-fault"),
        "{log}"
    );
}

#[test]
fn a_station_fault_is_again_never_ng_and_the_third_time_calls() {
    let (mut st, _unit, d) = station("again", FakeUnit::default());
    let arm = st.svc.pins().arm;
    st.svc.lines.set(arm, false);
    for _ in 0..2 {
        press(&mut st, START);
        assert_eq!(model(&st, "step"), ":again");
        assert_eq!(model(&st, "code"), "\"X0-02\"");
        assert!(lamp(&st, "amber") && !lamp(&st, "red"), "no red tag");
    }
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":call");
    let log = file(&d, "cha_siu_bao-2026-11-29.log");
    assert!(!log.contains(":result :ng"), "never the NG tray: {log}");
    // The arm closed again: back to a normal run.
    st.svc.lines.set(arm, true);
    press(&mut st, RETRY);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
}

#[test]
fn the_same_code_on_three_units_in_a_row_calls_the_line_lead() {
    let unit = FakeUnit {
        answer: |_| Some("3".into()),
        ..FakeUnit::default()
    };
    let (mut st, _, _) = station("streak", unit);
    for i in 0..3 {
        press(&mut st, START); // retry
        press(&mut st, START); // NG
        if i < 2 {
            assert_eq!(model(&st, "step"), ":ng");
            press(&mut st, RETRY);
        }
    }
    assert_eq!(model(&st, "step"), ":call");
    assert_eq!(model(&st, "code"), "\"X0-06\"");
}

#[test]
fn with_no_code_table_the_station_fails_closed() {
    let d = dir("nocodes");
    let unit = Unit(std::rc::Rc::new(std::cell::RefCell::new(
        FakeUnit::default(),
    )));
    let pins = RigPins::default();
    let mut lines = FakeLines::default();
    for l in [pins.seated, pins.arm].iter().chain(&pins.pogo) {
        lines.set(*l, true);
    }
    let mut svc = LinuxServices::new(&d, lines, pins).unwrap();
    svc.fake_now = Some(0);
    svc.fake_unix_ms = Some(NOV_29);
    let mut host = Host::new(
        Box::new(unit.clone()),
        Box::new(unit.clone()),
        d.clone(),
        key(),
    );
    assert!(host.serve_codes("[code.X0-01]\nbroken", "S3").is_err());
    svc.host = Some(host);
    let mut st = Station::start(
        source("rig/s3", "S3", vec![APP.to_string()], "rig.s3-double/app"),
        svc,
    );
    run(&mut st, 3);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":idle");
    assert_eq!(flashes(&unit), 0, "no START without the codes");
    assert!(lamp(&st, "red"));
}

#[test]
fn the_codes_are_the_hosts_and_read_only() {
    let (mut st, _, _) = station("ro", FakeUnit::default());
    let r = st.svc.host(HostOp::FileAppend {
        app: "rig/s3",
        name: "codes",
        line: "x",
    });
    assert_eq!(r, Err(HostError::Refused));
    let r = st.svc.host(HostOp::FileExport {
        app: "rig/s3",
        name: "codes",
    });
    assert_eq!(r, Err(HostError::Refused));
    let Ok(HostDone::Data(b)) = st.svc.host(HostOp::FileRead {
        app: "rig/s3",
        name: "host",
    }) else {
        panic!("host file")
    };
    assert_eq!(
        String::from_utf8(b).unwrap(),
        "{:station \"S3\" :public false}"
    );
}

#[test]
fn a_public_build_shows_plain_pass_without_the_cheer() {
    let d = dir("public");
    let unit = Unit(std::rc::Rc::new(std::cell::RefCell::new(
        FakeUnit::default(),
    )));
    let mut st = station_with(&d, unit, true);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    assert_eq!(
        cheer_of(&st),
        "",
        "the line's cheers stay off the public site"
    );
}

/// The lamp's level at each tick for `ms`, from now.
fn trace(st: &mut St, name: &str, ms: u64) -> Vec<bool> {
    (0..ms / 20)
        .map(|_| {
            run(st, 1);
            lamp(st, name)
        })
        .collect()
}

/// How many times a trace turns on or off.
fn turns(t: &[bool]) -> usize {
    t.windows(2).filter(|w| w[0] != w[1]).count()
}

#[test]
fn the_tower_light_says_what_the_rig_manual_says() {
    // Ready: green, slow blink; nothing else lit (50-rig-manual.md, "The rig at a glance").
    let (mut st, _unit, _d) = station("lamps", FakeUnit::default());
    assert_eq!(model(&st, "step"), ":idle");
    let g = trace(&mut st, "green", 4000);
    assert!((3..=5).contains(&turns(&g)), "slow blink: {}", turns(&g));
    assert!(g.iter().any(|on| *on) && g.iter().any(|on| !*on));
    assert!(!lamp(&st, "amber") && !lamp(&st, "red"));
    // Waiting for the operator (a station fault to clear): amber, blinking, never red.
    let arm = st.svc.pins().arm;
    st.svc.lines.set(arm, false);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":again");
    let a = trace(&mut st, "amber", 2000);
    assert!(turns(&a) >= 3, "amber blinks: {}", turns(&a));
    assert!(!lamp(&st, "red") && !lamp(&st, "green"));
    // The third time it calls the line lead: an X code, the rig's own fault, red and amber flash.
    press(&mut st, START);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":call");
    let r = trace(&mut st, "red", 2000);
    assert!(turns(&r) >= 5, "red flashes: {}", turns(&r));
    assert!(!lamp(&st, "green"));
    let both = (0..20).any(|_| {
        run(&mut st, 1);
        lamp(&st, "red") && lamp(&st, "amber")
    });
    assert!(both, "red and amber together");
}

#[test]
fn a_start_soon_after_stop_does_not_freeze_the_light() {
    // STOP leaves a 2.5 s arm check; START before it is due must not stop the blinking later.
    let (mut st, _unit, _d) = station(
        "stale",
        FakeUnit {
            hold_flash: true,
            ..FakeUnit::default()
        },
    );
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":flash");
    press(&mut st, STOP);
    assert_eq!(model(&st, "step"), ":stopped");
    let arm = st.svc.pins().arm;
    st.svc.lines.set(arm, false);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":again");
    let a = trace(&mut st, "amber", 5000);
    assert!(
        turns(&a) >= 8,
        "amber still blinks after the stale arm check: {}",
        turns(&a)
    );
}
