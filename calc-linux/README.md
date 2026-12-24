# calc-linux — p'lisp on the factory rigs

p'lisp hosted on Linux (CADR-0206, WS-RT-19). A rig is a Raspberry Pi CM5 on eMMC (never an SD card) that boots
straight into one station app: a p'lisp app on a 16-colour TFT, with lamps, four buttons, and a Rust **rig
peer** that flashes the unit, checks its pogo contact, talks to it over serial, writes its OTP behind a guard,
and keeps the signed log. Per CADR-0215 the station logic is p'lisp: the app declares the Linux capabilities (`:serial`, `:file`, `:tool`,
`:sign`, Services v6, CONTRACTS §20.12), and `hosted.rs` serves them; Rust keeps the drivers, the tool table and
the OTP guard. Seam: [`docs/integration-contracts/lx-pl-contract.md`](../docs/integration-contracts/lx-pl-contract.md).

## Develop and test (no rig needed)

```sh
cargo test -p calc-linux                       # 22 tests; tests/station.rs runs a unit end to end on fakes
cargo run -p calc-linux --bin plisp-rig -- --fake \
  --app calc-linux/tests/fixtures/s3_double.clj --var rig.s3-double/app \
  --state /tmp/rig --ticks 40 --press 5:5 --ppm /tmp/rig.ppm   # START at tick 5; picture with the lamps
cargo check -p calc-linux --features hw         # the CM5's GPIO backend (gpiocdev)
python3 calc-linux/tools/font_stub.py --check   # the stub face matches the fixtures' text
```

`--press <tick>:<line>[:<ticks held>]` presses a button line in `--fake` mode (START is line 5, Retry 6, Call
13, 中文/EN 19 in the stub pin map).

| Part | File | On the rig | In the harness |
|---|---|---|---|
| Services (state, prefs, app store, clock, `io`) | `services.rs` | files on `/var/lib/plisp-rig` | a temp folder, a fake clock |
| GPIO | `pins.rs` | `CdevLines` (`--features hw`) | `FakeLines` |
| Screen | `frame.rs`, `font_stub.rs` | RGB565 to `/dev/fb0`, 240×160 at 2× | PPM pictures |
| Tools: flash, chip ID, OTP (guarded) | `hosted.rs` `ThreadRunner`, `default_tools` | built-in `plisp-bud` (`rp_picoboot`) over `nusb` | `fake::Unit` |
| The unit's serial (`:unit`) | `hosted.rs` `TtyPorts` | `/dev/serial/by-id/...` | `fake::Unit` |
| Files, export, sign | `hosted.rs` | `<state>/apps/<app>/`, `<state>/export/` | a temp folder |
| Log check | `log.rs` `verify_chain` | the app writes the chained log itself | the same |
| Daily bundle | `bundle.rs` | a signed `.zip` for WeChat; not wired until the app has a file per day | verified in tests |
| USB gadget | `gadget.rs`, `plisp-rig gadget` | configfs: read-only drive + serial | a temp configfs tree |

## The fast image (Buildroot)

The rigs' own Linux image, built with Buildroot for a boot of a few seconds to the station screen,
plus a QEMU boot test in CI: [`image/buildroot/README.md`](image/buildroot/README.md). It replaces the
Raspberry Pi OS install below, which still works but boots more slowly.

## The appliance image (FK-4, the maintainer's hands)

1. Put the CM5 in USB boot mode and expose its eMMC with `rpiboot`, then write Raspberry Pi OS Lite (arm64) with
   Raspberry Pi Imager. Never an SD card.
2. Add a third partition, ext4, labelled `PLISPLOGS` (the logs; it survives the read-only root).
3. Boot, plug in the kit's image USB stick, run `sudo sh /media/usb/plisp-rig/install.sh S3` (`image/install.sh`):
   it installs `dosfstools`, `mtools`, `zip`, the binary (with `plisp-bud` `rp_picoboot` built in), the station app and pin map, the two systemd
   units and the `config.txt` lines, then turns on the read-only root. Reboot: the station is on the panel.

- `image/plisp-rig.service` starts the station at boot and restarts it; `image/plisp-rig-gadget.service` shows the
  rig as a USB drive of the station app's exports plus a serial port on its second USB-C port.
- Ports: 20 W USB-C in (power only; it caps the CM5's USB at 600 mA in total), a second USB-C on the OTG for the
  gadget, and the USB stick port on the front, under the screen, on the right (the maintainer, 2026-11-29).
- Build: `cargo build --release -p calc-linux --features hw --target aarch64-unknown-linux-gnu` (needs an aarch64
  linker); `cargo check` for that target passes on any machine.

## Stubs and what is next

- `frame.rs` and `font_stub.rs` go when the 16-colour TFT work lands (`render_draw16`, its Unifont face; PR 741).
- `tests/fixtures/s3_double.clj` is a double. WS-FK writes the real station apps and `pins.edn` (WS-FK-1).
- Not yet: sound (ALSA), the aarch64 build in CI, the WASM rig peer for the site's simulator (WS-CL-27).
