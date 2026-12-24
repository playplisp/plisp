# `plisp-bud`

p'lisp board budding and flashing library (`docs/design/budding.md`, CADR-0298, CADR-0308).

## Layering & Feature Gates

`plisp-bud` is `#![no_std]` + `alloc` at its core so `calc-wasm`, `plisp-cli`, `plisp-sbc`, and `calc-linux` share the exact same signature, manifest, UF2, and ESP image verification logic:

| Feature | Default | Enables | Dependencies |
| --- | --- | --- | --- |
| *(none / `--no-default-features`)* | — | `error`, `types`, `flasher`, `minisign`, `manifest`, `uf2`, `esp_image` (`#![no_std]` + `alloc`) | `base64`, `ed25519-dalek`, `serde`, `serde_json`, `sha2` |
| `std` | yes | `std::error::Error` / `io::Error` conversion, `fakes` hardware test doubles | `std` |
| `esp` | no | `esp_rom`: Espressif ROM/stub flasher, watch-mode polling, blank-loop detection, safe-mode `--rebud` reset | `std`, `espflash` (no `libudev`), `serialport` (`default-features = false`) |
| `picoboot` | no | `rp_picoboot`: pure-Rust RP2040/RP2350 PICOBOOT v1/v2 + OTP over `nusb` (no `libusb`) | `std`, `nusb` |
| `drive` | no | `rp_drive`: RP2040/RP2350 BOOTSEL mass-storage `INFO_UF2.TXT` discovery & UF2 writer | `std` |
| `all-backends` | no | `esp`, `picoboot`, `drive` | all host backends |

## Modules

- **`error`** — `BudError` and `BudErrorCode` (29 stable kebab-case codes matching `web/public/js/bud/manifest.js` `BudError.code` 1:1).
- **`types`** — `Family`, `ChipInfo`, `ImageKind`, `WriteMode` (`EraseAll` vs `PartsOnly`), `Progress`, `VerifiedImage`, and `normalize_serial` (TB-24-F4).
- **`flasher`** — Frozen `Flasher` trait, `PicobootOps` trait (with `AtomicBool` cooperative cancellation), and `OtpRow` / `OtpRowSpec` (`picotool otp load` JSON schema).
- **`minisign`** — Legacy Ed25519 (`Ed`) minisign verification (`RELEASE_KEYS`, rejects prehashed `ED` with `BudErrorCode::Prehashed`).
- **`manifest`** — Signed `index.json` (with monotonic `serial` downgrade guard) and `manifest.json` verification, `pick_image`, `check_file`, and `verify_manifest_image`.
- **`uf2`** — 512-byte UF2 validation (`check_uf2`, `detect_and_check_uf2`, `validated_data_blocks`), including RP2350-E10 leading absolute-family block handling.
- **`esp_image`** — ESP-IDF `0xE9` header/chip-ID checks, 4 KiB alignment, non-overlap, `nvs` (`0x9000..0xD000`) preservation checks, and TB-24 `parts.json` parsing.
- **`esp_rom`** *(feature `esp`)* — `EspRomFlasher`: `ResetBeforeOperation::NoReset`, 250 ms watch-mode polling, blank-flash boot-loop detection (`invalid header: 0xffffffff`), immediate RTC WDT & SWD disarm after SYNC, single `write_bins_to_flash` with `ResetAfterOperation::WatchdogReset`, and `RebudSafeModeConsent`.
- **`rp_picoboot`** *(feature `picoboot`)* — `RpPicobootFlasher` & `PicobootClient` over `nusb` implementing `Flasher` and `PicobootOps` (`chip_id`, `flash_uf2`, `write_otp_rows` with read-back verification).
- **`rp_drive`** *(feature `drive`)* — `RpDriveFlasher`, `discover_drives`, and `INFO_UF2.TXT` parsing with expected vanish handling on final write/close.
- **`fakes`** *(feature `std`)* — `FakeEspRom`, `FakePicoboot`, and `FakeDrive` hardware test doubles for offline unit/integration testing.

## Build & Test

```sh
# 1. Core no_std + alloc check
cargo check -p plisp-bud --no-default-features -j 2

# 2. Full host test suite (shared conformance vectors, unit tests, integration tests)
cargo test -p plisp-bud --all-features -j 2

# 3. Static musl cross-compile (on a build machine)
cargo build --release -p plisp-bud --features all-backends --target aarch64-unknown-linux-musl -j 6
```
