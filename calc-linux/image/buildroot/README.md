# The rig image (Buildroot)

The rig's Linux, built for fast boot. A CM5 on eMMC powers on into the station app with no login and
no shell. The image has a kernel, BusyBox init, a few tools (`mkfs.vfat`, `mtools`, `zip`) and
`plisp-rig`, which runs as one static binary. Raspberry Pi OS Lite with `image/install.sh` still
works, but it boots more slowly.

| | |
|---|---|
| Recipe | this folder: a Buildroot external tree (`external.desc`) |
| Boards | `cm5` (over Buildroot's `raspberrypi5_defconfig`), `qemu` (over `qemu_aarch64_virt_defconfig`) |
| Our settings | `configs/common.fragment` for both boards, `configs/<board>.fragment`, `board/cm5/config.txt` and `cmdline.txt` |
| Root filesystem | `board/common/overlay`: `/etc/inittab` runs `/etc/plisp-rig/start` |
| Buildroot | pinned in `build.sh` (an LTS release, hash checked) |
| Download | GitHub release `rig-image/vN`: `plisp-rig-cm5-vN.img.xz` and `SHA256SUMS` |

## Build and test

```sh
calc-linux/image/buildroot/build.sh qemu out/qemu
calc-linux/image/buildroot/qemu-boot-test.sh out/qemu/build/images 10
calc-linux/image/buildroot/build.sh cm5 out/cm5      # out/cm5/build/images/sdcard.img
```

The boot test starts QEMU's generic aarch64 machine and boots the image with `plisp.test` on the
kernel command line. The station then runs one unit to PASS on the fakes and prints `plisp-rig:
first frame at <s> s`, which counts from the start of the kernel, and the test checks that time.
QEMU can't model the CM5's BCM2712, so this test proves the software, not the rig's boot time.
CI runs it on every PR that touches calc-linux (`.github/workflows/rig-image.yml`). Pushing a tag
`rig-image/vN` also builds the CM5 image and publishes it.

## On a CM5 (the maintainer's hands)

1. Put the CM5 in USB boot mode and expose its eMMC with `rpiboot`.
2. Check the image: `sha256sum -c SHA256SUMS`.
3. Write `plisp-rig-cm5-vN.img.xz` with Raspberry Pi Imager ("Use custom"). Never use an SD card.
4. Add a third partition, ext4, labelled `PLISPLOGS`. It holds the logs, the station key and the
   firmware images (`images/F.uf2`). The root partition is read-only and is never written. Without
   `PLISPLOGS` the station stops and says so, so that it never makes a new key at each boot.
   Write the station's role in it, once: a file `role` that holds `S1`, `S2`, `S3` or `parts`
   (for example `echo S1 > role` at the partition's root). Every rig runs the same image, so there
   is no default role. With no `role` file, or a wrong value, the station stops and says so on the
   screen. Later the test head will report its station at boot (see "Not yet"), so a spare CM5
   can go into any station; until then a CM5 moved to another station needs its `role` file changed.
5. For the fastest boot, set the CM5's bootloader to boot from eMMC only (`BOOT_ORDER=0xf1`) with
   no boot UART, using `rpi-eeprom-config` once.
6. Time it: a stopwatch from power-on to the station screen. `plisp-rig: first frame at <s> s`
   on the serial console gives the Linux part; the rest is the Pi's firmware.

Expected (estimates, not yet measured on a CM5): about 2 to 3 s of firmware, about 1 s of kernel and
under 0.5 s to the first frame.

## Not yet

- The TFT's device-tree overlay and its `/dev/fb0` (WS-FK names the panel's overlay).
- `picotool` in the image (a Buildroot package, or built by `build.sh` like `plisp-rig`).
- The USB gadget service (`plisp-rig gadget`) started from `inittab`.
- WS-FK's real station apps and `pins.edn`. The image carries the S3 double for now
  (`PLISP_RIG_APP` and `PLISP_RIG_VAR` choose another app).
- The station role from the test head: the head keeps its role in its own flash, set over USB at
  commissioning (so a head can move between S1 and S2, unlike a fitted resistor), and the rig reads
  it at boot. Then the `role` file on PLISPLOGS goes away.
- Updates without `rpiboot`: a new image on the USB stick, with its `SHA256SUMS` (and later a
  signature), checked and written by the start script, so the factory never runs `rpiboot` or swaps
  the spare CM5. Today an update is a full `rpiboot` reflash, or the spare CM5.
- A stand-in rig on a Pi 3 or a Pi Zero 2 W, the same image built for those boards, for the bench
  while the CM5s wait: `docs/workstreams/WS-RT/rig-image-pi3-zero2.md` (planned design, not built).
