//! Integration tests for `plisp device bud` (CADR-0298, TB-24 F1–F6).
//!
//! Exercises the compiled `plisp` binary across CLI grammar validation, CADR-0298 §3 consent
//! and refusal paths, exit codes 0/1/2, signed cache verification, `--dry-run`, `--rebud`,
//! and local BOOTSEL drive flows.

#![cfg(has_bud_fixtures)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Out {
    stdout: String,
    stderr: String,
    code: i32,
}

fn plisp_device(dir: &Path, home: &Path, args: &[&str]) -> Out {
    let o = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .arg("device")
        .args(args)
        .current_dir(dir)
        .env("PLISP_HOME", home)
        .env_remove("PLISP_DEVICE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap().replace("\r\n", "\n");
    Out {
        stdout: s(o.stdout),
        stderr: s(o.stderr),
        code: o.status.code().unwrap(),
    }
}

fn plisp_raw(dir: &Path, home: &Path, args: &[&str]) -> Out {
    let o = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .args(args)
        .current_dir(dir)
        .env("PLISP_HOME", home)
        .env_remove("PLISP_DEVICE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap().replace("\r\n", "\n");
    Out {
        stdout: s(o.stdout),
        stderr: s(o.stderr),
        code: o.status.code().unwrap(),
    }
}

fn workdir(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("bud-cli-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/test/fixtures/firmware")
}

fn make_bootsel_drive(root: &Path, name: &str, board_id: &str) -> PathBuf {
    let d = root.join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("INFO_UF2.TXT"),
        format!("UF2 Bootloader v1.0\nModel: Raspberry Pi {board_id}\nBoard-ID: {board_id}\n"),
    )
    .unwrap();
    d
}

#[test]
fn help_and_arg_validation() {
    let d = workdir("args");
    let home = d.join("home");

    // `plisp help device` and `plisp device bud --help` document bud and its flags (exit 0).
    let o = plisp_raw(&d, &home, &["help", "device"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    for kw in [
        "bud",
        "--board",
        "--name",
        "--image",
        "--unsigned",
        "--rebud",
        "--dry-run",
        "--wait",
        "--offline",
        "--allow-downgrade",
    ] {
        assert!(o.stdout.contains(kw), "help missing {kw}:\n{}", o.stdout);
    }
    let o = plisp_device(&d, &home, &["bud", "--help"]);
    assert_eq!(o.code, 0);
    assert!(o.stdout.contains("bud"));

    // `--image` without `--unsigned` and vice versa exit 2.
    let o = plisp_device(&d, &home, &["bud", "--image", "foo.uf2"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("--unsigned"), "{}", o.stderr);

    let o = plisp_device(&d, &home, &["bud", "--unsigned"]);
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("--image"), "{}", o.stderr);

    // Invalid `--wait`, `--name`, `--board`, and extra positional args exit 2.
    for (args, needle) in [
        (&["bud", "--wait", "abc"][..], "--wait"),
        (&["bud", "--wait"][..], "--wait"),
        (&["bud", "--name", "Bad Name"][..], "can't be a board name"),
        (&["bud", "--board", "Bad_Board"][..], "valid board target"),
        (&["bud", "unexpected"][..], "takes nothing"),
    ] {
        let o = plisp_device(&d, &home, args);
        assert_eq!(o.code, 2, "{args:?}: stderr={}", o.stderr);
        assert!(o.stderr.contains(needle), "{args:?}: stderr={}", o.stderr);
    }

    // Bud-only flags rejected on other device verbs with exit 2.
    for args in [
        &["list", "--rebud"][..],
        &["list", "--dry-run"][..],
        &["list", "--offline"][..],
        &["list", "--allow-downgrade"][..],
        &["list", "--wait", "5"][..],
        &["list", "--board", "pico2"][..],
        &["list", "--name", "kitchen"][..],
        &["list", "--image", "a.uf2"][..],
        &["list", "--unsigned"][..],
        &["apps", "--rebud"][..],
        &["repl", "--dry-run"][..],
        &["name", "--offline"][..],
        &["startup", "--allow-downgrade"][..],
    ] {
        let o = plisp_device(&d, &home, args);
        assert_eq!(o.code, 2, "{args:?} must exit 2, stderr={}", o.stderr);
        assert!(o.stderr.contains("goes with bud"), "{args:?}: {}", o.stderr);
    }
}

#[test]
fn cadr_0298_cable_only_refuses_sim_and_network_targets() {
    let d = workdir("cable-only");
    let home = d.join("home");

    let o = plisp_device(&d, &home, &["bud", "-s", "sim"]);
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("simulator"), "{}", o.stderr);

    for target in [
        "10.0.0.31",
        "10.0.0.31:7888",
        "kitchen.local",
        "kitchen.local:7888",
        "wifi:kitchen",
        "tcp:10.0.0.31:7888",
        "http://10.0.0.31",
    ] {
        let o = plisp_device(&d, &home, &["bud", "-s", target]);
        assert_eq!(o.code, 2, "{target}: stderr={}", o.stderr);
        assert!(
            o.stderr.contains("USB cable only"),
            "{target}: stderr={}",
            o.stderr
        );
    }
}

#[test]
fn bootsel_drive_dry_run_consent_and_chip_checks() {
    let d = workdir("bootsel-drive");
    let home = d.join("home");
    let rp2350_drive = make_bootsel_drive(&d, "RP2350", "RP2350");
    let pico2_uf2 = fixtures_dir().join("0.0.1-test/pico2.uf2");
    let pico_uf2 = fixtures_dir().join("0.0.1-test/pico.uf2");

    // 1. `--dry-run` prints the full plan (drive path, chip, UNSIGNED IMAGE, erase warning) and exits 0.
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "-s",
            rp2350_drive.to_str().unwrap(),
            "--image",
            pico2_uf2.to_str().unwrap(),
            "--unsigned",
            "--dry-run",
        ],
    );
    assert_eq!(o.code, 0, "stderr={}", o.stderr);
    assert!(o.stdout.contains("RP2350"), "{}", o.stdout);
    assert!(o.stdout.contains("rp2350"), "{}", o.stdout);
    assert!(o.stdout.contains("UNSIGNED IMAGE"), "{}", o.stdout);
    assert!(
        o.stdout
            .contains("Everything on this board will be erased."),
        "{}",
        o.stdout
    );
    assert!(
        o.stdout.contains("Dry run: nothing written."),
        "{}",
        o.stdout
    );
    assert!(
        !rp2350_drive.join("plisp.uf2").exists(),
        "--dry-run must write nothing"
    );

    // 2. `--rebud --dry-run` prints the p'lisp re-bud notice and exits 0.
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "-s",
            rp2350_drive.to_str().unwrap(),
            "--image",
            pico2_uf2.to_str().unwrap(),
            "--unsigned",
            "--rebud",
            "--dry-run",
        ],
    );
    assert_eq!(o.code, 0, "stderr={}", o.stderr);
    assert!(
        o.stdout.contains("This board runs p'lisp now"),
        "{}",
        o.stdout
    );
    assert!(!rp2350_drive.join("plisp.uf2").exists());

    // 3. Non-terminal without `--yes` stops with exit 2 (via `device::ask`) and writes nothing!
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "-s",
            rp2350_drive.to_str().unwrap(),
            "--image",
            pico2_uf2.to_str().unwrap(),
            "--unsigned",
        ],
    );
    assert_eq!(o.code, 2, "stderr={}", o.stderr);
    assert!(o.stderr.contains("--yes"), "{}", o.stderr);
    assert!(
        !rp2350_drive.join("plisp.uf2").exists(),
        "refused confirmation must write nothing"
    );

    // 4. Wrong chip (`pico.uf2` for RP2040 onto RP2350 drive) fails before writing with exit 1.
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "-s",
            rp2350_drive.to_str().unwrap(),
            "--image",
            pico_uf2.to_str().unwrap(),
            "--unsigned",
            "--yes",
        ],
    );
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(o.stderr.contains("wrong-chip"), "{}", o.stderr);
    assert!(!rp2350_drive.join("plisp.uf2").exists());

    // 5. Directory without `INFO_UF2.TXT` fails cleanly with exit 1.
    let empty_dir = d.join("not-a-bootsel");
    fs::create_dir_all(&empty_dir).unwrap();
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "-s",
            empty_dir.to_str().unwrap(),
            "--image",
            pico2_uf2.to_str().unwrap(),
            "--unsigned",
            "--dry-run",
        ],
    );
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(
        o.stderr.contains("not an RP2040/RP2350 BOOTSEL drive"),
        "{}",
        o.stderr
    );
}

#[test]
fn signed_cache_and_corrupt_image_errors_exit_1() {
    let d = workdir("cache-errors");
    let home = d.join("home");

    // 1. Missing local cache (with and without --offline) -> exit 1.
    let o = plisp_device(&d, &home, &["bud", "--offline", "--wait", "0"]);
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(
        o.stderr.contains("no cached signed firmware"),
        "{}",
        o.stderr
    );

    // 2. Cache signed with test-key.pub (not in RELEASE_KEYS) -> rejected with `unknown-key`, exit 1.
    let fw_cache = home.join("firmware");
    fs::create_dir_all(&fw_cache).unwrap();
    fs::copy(
        fixtures_dir().join("index.json"),
        fw_cache.join("index.json"),
    )
    .unwrap();
    fs::copy(
        fixtures_dir().join("index.json.sig"),
        fw_cache.join("index.json.sig"),
    )
    .unwrap();
    let o = plisp_device(&d, &home, &["bud", "--wait", "0"]);
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(o.stderr.contains("unknown-key"), "{}", o.stderr);

    // 3. Missing `--image` file -> exit 1.
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "--image",
            "does-not-exist.uf2",
            "--unsigned",
            "--wait",
            "0",
        ],
    );
    assert_eq!(o.code, 1, "stderr={}", o.stderr);

    // 4. Corrupt `.uf2` file -> exit 1.
    let bad_uf2 = d.join("corrupt.uf2");
    fs::write(&bad_uf2, b"not a valid uf2").unwrap();
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "--image",
            bad_uf2.to_str().unwrap(),
            "--unsigned",
            "--wait",
            "0",
        ],
    );
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(o.stderr.contains("bad-uf2"), "{}", o.stderr);

    // 5. `parts.json` directory with hash mismatch -> exit 1.
    let bad_parts = d.join("bad-parts");
    fs::create_dir_all(&bad_parts).unwrap();
    fs::write(bad_parts.join("bootloader.bin"), vec![0xE9u8; 64]).unwrap();
    fs::write(
        bad_parts.join("parts.json"),
        format!(
            r#"{{"board":"esp32s3-feather","chip":"esp32s3","parts":[{{"file":"bootloader.bin","offset":"0x0","size":64,"sha256":"{}"}}]}}"#,
            "0".repeat(64)
        ),
    )
    .unwrap();
    let o = plisp_device(
        &d,
        &home,
        &[
            "bud",
            "--image",
            bad_parts.to_str().unwrap(),
            "--unsigned",
            "--wait",
            "0",
        ],
    );
    assert_eq!(o.code, 1, "stderr={}", o.stderr);
    assert!(o.stderr.contains("bad-hash"), "{}", o.stderr);
}
