//! The S2 bench station (hw/factory/station/s2_bench.clj: Pi 4B + touch screen, the frankenp'lisp as
//! the unit) end to end on a simulated board. Run: `cargo test -p calc-linux --test s2_bench`.
use calc_linux::fake::{FakeUnit, Unit};
use calc_linux::host::{Station, source};
use calc_linux::hosted::{Host, Pending, Runner, ToolAction};
use calc_linux::log::{GENESIS, verify_chain};
use calc_linux::pins::{FakeLines, RigPins};
use calc_linux::services::LinuxServices;
use ed25519_dalek::SigningKey;
use std::path::PathBuf;

const APP: &str = include_str!("../../hw/factory/station/s2_bench.clj");
/// WS-FK's codes, the one source (the image ships it as /etc/plisp-rig/codes.toml).
const CODES: &str = include_str!("../../hw/factory/codes.toml");
const START: u32 = 5; // :k/eq: PASS
const RETRY: u32 = 6; // :k/del: FAIL
const STOP: u32 = 25;
/// 2026-11-29 10:00 in China (02:00 UTC).
const NOV_29: i64 = 1_795_917_600_000;

type St = Station<FakeLines>;

thread_local! {
    /// The chip argument of every bench flash command, in order.
    static FLASH_CHIPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The bench tool table's two scripts, played by the fake unit: `bench-chip-id.sh` is a read (no
/// load), `bench-flash-uf2.sh <chip> <file>` is a load that names its chip. Any other
/// command is a test failure: the bench table must not run picotool.
struct BenchRunner(Unit);

impl BenchRunner {
    /// The fake unit's action for one bench script: the id read is a chip-id, the flash is a load.
    fn map(&self, action: ToolAction) -> ToolAction {
        let ToolAction::Command(argv) = action else {
            panic!("the bench table ran a non-script action: {action:?}");
        };
        let name = argv[0].rsplit('/').next().unwrap_or("");
        match name {
            "bench-chip-id.sh" => ToolAction::ChipId,
            "bench-flash-uf2.sh" => {
                assert_eq!(argv.len(), 3, "chip and file: {argv:?}");
                FLASH_CHIPS.with(|c| c.borrow_mut().push(argv[1].clone()));
                ToolAction::Flash {
                    image_path: PathBuf::from(&argv[2]),
                }
            }
            other => panic!("the bench table ran {other}: {argv:?}"),
        }
    }
}

impl Runner for BenchRunner {
    fn start(&mut self, action: ToolAction) -> Box<dyn Pending> {
        let m = self.map(action);
        self.0.clone().start(m)
    }
    fn run_now(&mut self, action: ToolAction) -> (bool, String) {
        let m = self.map(action);
        self.0.clone().run_now(m)
    }
}

fn key() -> SigningKey {
    SigningKey::from_bytes(&[3; 32])
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("calc-linux-e2e-{tag}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    d
}

/// A station on `d`; the bench has no cradle, arm or pogo lines.
fn station_in(d: &std::path::Path, unit: Unit) -> St {
    station_with(d, unit, false, true)
}

/// As `station_in`; `public` as in the website's rig simulator.
fn station_with(d: &std::path::Path, unit: Unit, public: bool, bench: bool) -> St {
    let pins = RigPins::default();
    let mut lines = FakeLines::default();
    for l in [pins.seated, pins.arm].iter().chain(&pins.pogo) {
        lines.set(*l, true);
    }
    let mut svc = LinuxServices::new(d, lines, pins).unwrap();
    svc.fake_now = Some(0);
    svc.fake_unix_ms = Some(NOV_29);
    let runner: Box<dyn Runner> = if bench {
        Box::new(BenchRunner(unit.clone()))
    } else {
        Box::new(unit.clone())
    };
    let mut host = Host::new(Box::new(unit), runner, d.to_path_buf(), key());
    host.serve_codes(CODES, "S2").unwrap();
    if bench {
        host.use_bench_tools();
    }
    host.serve_host("S2", public);
    svc.host = Some(host);
    let mut st = Station::start(
        source("rig/s2", "S2", vec![APP.to_string()], "rig.s2-bench/app"),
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
    std::fs::read_to_string(d.join("apps/rig_s2").join(name)).unwrap_or_default()
}

/// Ask for the OTP tool directly, as a forged app would.
use std::cell::Cell;

// Per test thread: the tests run in parallel, each on its own thread, so each gets its own count.
thread_local! {
    static POLLS: Cell<usize> = const { Cell::new(0) };
}

/// The bench firmware as the app expects it: (+ 1 2) is 3, and the key poll lists the keys pressed
/// since the last poll, ten at a time (31 keys in all).
fn good(l: &str) -> Option<String> {
    match l {
        "(+ 1 2)" => Some("3".into()),
        "(wheel/next)" => {
            let n = POLLS.with(|c| {
                let n = c.get();
                c.set(n + 1);
                n
            });
            Some(
                ["none", ":cw", ":none", ":ccw", ":press"]
                    .get(n)
                    .copied()
                    .unwrap_or(":none")
                    .into(),
            )
        }
        _ => Some(":ok".into()),
    }
}

fn unit_with(chip: Option<&str>, answer: fn(&str) -> Option<String>) -> FakeUnit {
    FakeUnit {
        chip: chip.map(str::to_string),
        answer,
        ..FakeUnit::default()
    }
}

fn loads(unit: &Unit) -> usize {
    flashes(unit)
}

fn seconds(st: &mut St, s: u64) {
    run(st, s * 50);
}

#[test]
fn a_unit_that_reads_clean_is_flashed_asked_looked_at_and_logged() {
    POLLS.with(|c| c.set(0));
    let (mut st, unit, d) = station("good", unit_with(Some("0xe48bff57bb2b6a2f"), good));
    seconds(&mut st, 2); // the poll finds the id: no button was pressed
    assert_eq!(loads(&unit), 1, "flashed once, on detection");
    assert_eq!(
        FLASH_CHIPS.with(|c| c.borrow().clone()),
        vec!["0xe48bff57bb2b6a2f".to_string()],
        "the flash names the chip it read"
    );
    seconds(&mut st, 1);
    assert_eq!(model(&st, "step"), ":screen", "the serial answered 3");
    press(&mut st, START); // PASS on the screen look
    assert_eq!(
        model(&st, "step"),
        ":wheel",
        "the key step is off: no key read on the firmware yet"
    );
    seconds(&mut st, 3);
    assert_eq!(
        model(&st, "step"),
        ":speaker",
        "wheel up, down and push seen"
    );
    press(&mut st, START); // PASS on the speaker
    assert_eq!(model(&st, "step"), ":pass");
    assert!(lamp(&st, "green"));
    let log = file(&d, "siu_mai-2026-11-29.log");
    assert!(log.contains(":result :pass"), "{log}");
    assert!(log.contains(":station \"S2\""), "{log}");
    let lines: Vec<&str> = log.lines().collect();
    assert!(verify_chain(&lines, GENESIS).is_ok());
}

#[test]
fn an_id_that_cannot_be_read_writes_nothing() {
    let (mut st, unit, _d) = station("noid", unit_with(None, good));
    seconds(&mut st, 5);
    assert_eq!(loads(&unit), 0, "never flashed");
    assert_eq!(model(&st, "step"), ":idle");
}

#[test]
fn a_board_on_the_leave_alone_list_is_never_flashed() {
    let (mut st, unit, _d) = station("leave", unit_with(Some("0x1CDAB5496D1FE657"), good));
    seconds(&mut st, 5);
    assert_eq!(loads(&unit), 0);
    assert_eq!(model(&st, "refuse"), ":leave");
}

#[test]
fn a_wheel_that_never_turns_fails_after_sixty_seconds_with_its_code() {
    fn still(l: &str) -> Option<String> {
        match l {
            "(+ 1 2)" => Some("3".into()),
            "(wheel/next)" => Some(":none".into()),
            _ => Some(":ok".into()),
        }
    }
    let (mut st, _unit, _d) = station("still", unit_with(Some("0xe48bff57bb2b6a2f"), still));
    seconds(&mut st, 3);
    press(&mut st, START);
    seconds(&mut st, 62);
    assert_eq!(model(&st, "code"), "\"W2-08\"");
}

#[test]
fn a_dark_screen_marked_fail_gets_its_code_and_stop_logs_not_tested() {
    let (mut st, _unit, d) = station("screen", unit_with(Some("0xe48bff57bb2b6a2f"), good));
    seconds(&mut st, 3);
    press(&mut st, RETRY); // FAIL
    assert_eq!(model(&st, "code"), "\"D2-06\"");
    let (mut st2, _u2, d2) = station("stop", unit_with(Some("0xe48bff57bb2b6a2f"), good));
    seconds(&mut st2, 3);
    press(&mut st2, STOP);
    assert_eq!(model(&st2, "step"), ":stopped");
    assert!(file(&d2, "siu_mai-2026-11-29.log").contains(":not-tested"));
    let _ = d;
}

#[test]
fn an_id_that_reads_but_is_not_16_hex_digits_is_never_flashed() {
    for bad in ["", "unknown", "0x1234"] {
        let (mut st, unit, _d) = station("badid", unit_with(Some(bad), good));
        seconds(&mut st, 5);
        assert_eq!(loads(&unit), 0, "id {bad:?} flashed");
        assert_eq!(model(&st, "refuse"), ":idrefuse", "id {bad:?}");
    }
}

#[test]
fn the_leave_alone_id_is_caught_with_or_without_0x_and_in_any_case() {
    for id in ["1cdab5496d1fe657", "0X1CDAB5496D1FE657", "1CDAB5496D1FE657"] {
        let (mut st, unit, _d) = station("leave2", unit_with(Some(id), good));
        seconds(&mut st, 5);
        assert_eq!(loads(&unit), 0, "id {id} flashed");
    }
}

#[test]
fn a_finished_unit_still_plugged_in_is_not_flashed_again() {
    POLLS.with(|c| c.set(0));
    let (mut st, unit, _d) = station("again", unit_with(Some("0xe48bff57bb2b6a2f"), good));
    seconds(&mut st, 3);
    press(&mut st, START);
    seconds(&mut st, 3);
    press(&mut st, START);
    assert_eq!(model(&st, "step"), ":pass");
    press(&mut st, START); // next unit please
    seconds(&mut st, 5);
    assert_eq!(loads(&unit), 1, "the same unit is not run twice");
}

#[test]
fn a_unit_that_never_answers_the_serial_check_fails_after_ten_seconds() {
    fn mute(_: &str) -> Option<String> {
        None
    }
    let (mut st, _unit, _d) = station("mute", unit_with(Some("0xe48bff57bb2b6a2f"), mute));
    seconds(&mut st, 14);
    assert_eq!(model(&st, "code"), "\"U2-02\"");
}

#[test]
fn without_the_bench_tool_table_the_app_never_reads_or_flashes_a_unit() {
    let d = dir("default-tools");
    let unit = Unit(std::rc::Rc::new(std::cell::RefCell::new(unit_with(
        Some("0xe48bff57bb2b6a2f"),
        good,
    ))));
    let mut st = station_with(&d, unit.clone(), false, false);
    seconds(&mut st, 10);
    press(&mut st, START);
    seconds(&mut st, 5);
    assert!(
        unit.0.borrow().ran.is_empty(),
        "no command ran: {:?}",
        unit.0.borrow().ran
    );
    assert_eq!(model(&st, "step"), ":idle");
}

#[test]
fn a_missing_host_file_or_a_restart_never_starts_a_unit_without_the_bench_gate() {
    let d = dir("nohost");
    let unit = Unit(std::rc::Rc::new(std::cell::RefCell::new(unit_with(
        Some("0xe48bff57bb2b6a2f"),
        good,
    ))));
    let mut st = station_with(&d, unit.clone(), false, false);
    st.svc.host.as_mut().unwrap().data.remove("host");
    seconds(&mut st, 10);
    assert!(unit.0.borrow().ran.is_empty(), "{:?}", unit.0.borrow().ran);
}

#[test]
fn the_bench_pins_file_reads_and_has_no_buttons() {
    let p = RigPins::from_edn(include_str!("../../hw/factory/station/bench/pins.edn")).unwrap();
    assert!(p.buttons.is_empty(), "touch zones send the keys");
    assert!(p.pogo.is_empty(), "the bench has no pogo bed (:bench true)");
    assert_eq!(p.chip, "/dev/gpiochip0");
}
