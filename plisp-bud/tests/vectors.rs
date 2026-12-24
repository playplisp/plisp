//! Shared BYO1-T0 firmware manifest & UF2 conformance suite.
//!
//! Reads `../web/test/fixtures/firmware/vectors.json` directly (single source of truth
//! shared with `web/public/js/bud/manifest.js`) and asserts exact `"ok"` or
//! [`BudErrorCode`] match for every vector case (`index`, `manifest`, `pick`, `file`, `uf2`).

#![cfg(has_bud_fixtures)]

use std::fs;
use std::path::{Path, PathBuf};

use plisp_bud::error::{BudError, BudErrorCode};
use plisp_bud::manifest::{
    Manifest, PickQuery, pick_image, read_index, read_manifest, verify_manifest_image,
};
use plisp_bud::minisign::{PublicKey, parse_public_key};
use plisp_bud::types::{ImageKind, VerifiedPayload};
use plisp_bud::uf2::check_uf2_chip_str;
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/test/fixtures/firmware")
}

fn read_bytes(root: &Path, rel: &str) -> Vec<u8> {
    let p = root.join(rel);
    fs::read(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()))
}

fn read_text(root: &Path, rel: &str) -> String {
    let p = root.join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("failed to read {}: {e}", p.display()))
}

fn assert_expect<T: std::fmt::Debug>(name: &str, expect: &str, res: Result<T, BudError>) {
    if expect == "ok" {
        if let Err(err) = res {
            panic!("vector {name:?}: expected ok, got error {err:?}");
        }
    } else {
        let want_code: BudErrorCode = expect
            .parse()
            .unwrap_or_else(|_| panic!("vector {name:?}: unknown expected error code {expect:?}"));
        match res {
            Ok(v) => panic!("vector {name:?}: expected error {expect:?}, got Ok({v:?})"),
            Err(err) => assert_eq!(
                err.code, want_code,
                "vector {name:?}: expected {want_code}, got {:?} ({})",
                err.code, err.detail
            ),
        }
    }
}

fn load_test_manifest(root: &Path, keys: &[PublicKey]) -> Manifest {
    let bytes = read_bytes(root, "0.0.1-test/manifest.json");
    let sig = read_text(root, "0.0.1-test/manifest.json.sig");
    read_manifest(&bytes, &sig, keys, "0.0.1-test").expect("0.0.1-test/manifest.json must verify")
}

#[test]
fn shared_firmware_vectors_conform_1_to_1() {
    let root = fixtures_dir();
    let vectors_text = read_text(&root, "vectors.json");
    let root_val: Value =
        serde_json::from_str(&vectors_text).expect("vectors.json must be valid JSON");

    let key_paths = root_val["keys"]
        .as_array()
        .expect("vectors.json must have keys array");
    let keys: Vec<PublicKey> = key_paths
        .iter()
        .map(|k| {
            let rel = k.as_str().expect("key path must be string");
            parse_public_key(&read_text(&root, rel)).expect("fixture public key must parse")
        })
        .collect();

    let manifest = load_test_manifest(&root, &keys);
    let cases = root_val["cases"]
        .as_array()
        .expect("vectors.json must have cases array");
    assert!(!cases.is_empty(), "vectors.json must not be empty");

    for case in cases {
        let name = case["name"].as_str().expect("case.name");
        let kind = case["kind"].as_str().expect("case.kind");
        let expect = case["expect"].as_str().expect("case.expect");

        match kind {
            "index" => {
                let bytes = read_bytes(&root, case["file"].as_str().unwrap());
                let sig = read_text(&root, case["sig"].as_str().unwrap());
                let highest = case["highest"].as_u64().unwrap();
                assert_expect(name, expect, read_index(&bytes, &sig, &keys, highest));
            }
            "manifest" => {
                let bytes = read_bytes(&root, case["file"].as_str().unwrap());
                let sig = read_text(&root, case["sig"].as_str().unwrap());
                let version = case["version"].as_str().unwrap();
                assert_expect(name, expect, read_manifest(&bytes, &sig, &keys, version));
            }
            "pick" => {
                let q = &case["query"];
                let query = PickQuery {
                    board: q["board"].as_str().unwrap(),
                    chip: q["chip"].as_str().unwrap(),
                    flash: q.get("flash").and_then(Value::as_u64),
                    psram: q.get("psram").and_then(Value::as_u64).unwrap_or(0),
                };
                let kinds: Vec<ImageKind> = case
                    .get("kinds")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .map(|v| {
                                v.as_str()
                                    .unwrap()
                                    .parse::<ImageKind>()
                                    .expect("valid ImageKind in vectors.json")
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                assert_expect(name, expect, pick_image(&manifest, &query, &kinds));
            }
            "file" => {
                let board = case["board"].as_str().unwrap();
                let entry = manifest
                    .images
                    .iter()
                    .find(|im| im.board == board)
                    .unwrap_or_else(|| panic!("vector {name:?}: board {board:?} not in manifest"));
                let bytes = read_bytes(&root, case["file"].as_str().unwrap());
                assert_expect(name, expect, entry.check_bytes(&bytes));
            }
            "uf2" => {
                let bytes = read_bytes(&root, case["file"].as_str().unwrap());
                let chip = case["chip"].as_str().unwrap();
                assert_expect(name, expect, check_uf2_chip_str(&bytes, chip));
            }
            other => panic!("vector {name:?}: unknown kind {other:?}"),
        }
    }
}

#[test]
fn verifies_all_test_release_payloads_from_manifest() {
    let root = fixtures_dir();
    let key = parse_public_key(&read_text(&root, "test-key.pub")).unwrap();
    let manifest = load_test_manifest(&root, &[key]);
    let rel_dir = root.join("0.0.1-test");

    let loader = |rel: &str| {
        let p = rel_dir.join(rel);
        fs::read(&p).map_err(|e| BudError::new(BudErrorCode::Io, format!("{}: {e}", p.display())))
    };

    // esp32s3-feather (esp-parts)
    let feather_parts = pick_image(
        &manifest,
        &PickQuery {
            board: "esp32s3-feather",
            chip: "esp32s3",
            flash: Some(4 << 20),
            psram: 2 << 20,
        },
        &[ImageKind::EspParts],
    )
    .unwrap();
    let verified_parts = verify_manifest_image(&manifest, feather_parts, loader).unwrap();
    assert!(verified_parts.signed);
    assert_eq!(verified_parts.kind(), ImageKind::EspParts);
    match &verified_parts.payload {
        VerifiedPayload::EspParts(segs) => assert_eq!(segs.len(), 5),
        other => panic!("expected EspParts, got {other:?}"),
    }

    // pico2 (uf2 with E10 block)
    let pico2 = pick_image(
        &manifest,
        &PickQuery {
            board: "pico2",
            chip: "rp2350",
            flash: Some(4 << 20),
            psram: 0,
        },
        &[],
    )
    .unwrap();
    let verified_pico2 = verify_manifest_image(&manifest, pico2, loader).unwrap();
    assert!(verified_pico2.signed);
    assert_eq!(verified_pico2.kind(), ImageKind::Uf2);
}
