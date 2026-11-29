# FW-1: first silicon checklist

Plan: `docs/plans/fw1-prep.md` (PPL1-T1). Milestone: FW-1 (IP-2). Machine: the a build machine.
Done when `calc-fw-rp2350` runs on the Pico 2 with UART output, the watchdog resets the core,
and 20 power pulls in the middle of a save leave the saved state correct.

Steps marked **(the maintainer)** need your hands or `sudo`. Nothing here is proven until you run it.
Each step has the result to expect. If the result differs, stop and go to section 8.

Do this file first. Then do `HARDWARE-DAY-1.md` (the memory checks, MS5) in the same session.

## 0. Before the day

Parts (from `docs/workstreams/WS-HW/parts/perfboard-calc.md`):

- [ ] A Raspberry Pi Pico 2 with a 3-pin SWD header soldered on (PB1-01 or PB1-17).
- [ ] A Raspberry Pi Debug Probe with its USB cable and its JST-SH to 0.1 inch female cables
      (PB1-14). Check that the kit has both cables.
- [ ] A second micro-USB data cable, for the Pico's own power.
- [ ] Optional: a USB hub with a switch per port, to pull power with a switch.

Wire the Debug Probe to the Pico 2:

- [ ] SWD cable (the probe port marked D): probe SWCLK to Pico SWCLK pad, probe SWDIO to Pico
      SWDIO pad, probe GND to Pico GND pad.
- [ ] UART cable (the probe port marked U): probe RX to Pico **GP0** (the Pico's TX), probe TX to
      Pico **GP1** (the Pico's RX), probe GND to a Pico GND pin.
      Expect: the two wires cross. GP0 and GP1 are the pins in `docs/CONTRACTS.md` §12.4.
- [ ] Do not connect the probe's 3.3 V to the Pico. The Pico gets its power from its own cable.

Power:

- [ ] Plug the Debug Probe into a laptop USB port. This cable stays plugged in for the whole day.
- [ ] Plug the Pico's own USB cable into the laptop or the hub. You pull and restore this cable
      in section 5.

Expect: the probe LED is on. The Pico is on.

Check the laptop:

- [ ] Run `groups`. Expect: `dialout` in the list.
- [ ] If `dialout` is missing, run `sudo usermod -aG dialout $USER`, then log out and log in
      again. **(the maintainer)**
- [ ] Optional, a nicer terminal: `sudo dnf install picocom`. **(the maintainer)** You do not need it.
      The steps below use only `stty` and `cat`.

## 1. Build

Run in the repo root (the worktree `calculator-ppl1`, or `main` after the merge).

**Which board?** Every build in this checklist depends on the board you have:
- the Pico with the SSD1306 OLED: the commands as written;
- the perfboard handheld (the ST7565R panel, `hw/perfboard-calc/`): add `--features board-pb1`
  to the release build (step 1 here, and the rebuilds in section 4), and use the `board-pb1`
  save-storm command in step 3.

A build for the wrong board does no harm, but on the perfboard the SSD1306 build leaves the
screen blank while every UART test still passes. So if the screen stays blank, check the build
first.

Both builds write the same ELF path, so each build is copied at once. Do the four steps in this
order:

- [ ] 1. Release build with keys over UART: `cargo build --release -p calc-fw-rp2350 --target thumbv8m.main-none-eabihf --features uart-keys`
      (perfboard: `--features uart-keys,board-pb1`). Without `uart-keys` nothing sent over UART is read, and
      sections 3, 4 and 4a cannot pass.
      Expect: the build ends with no error. If the link fails, read the traps in
      `docs/workstreams/WS-FW/README.md` (flip-link; `FLIP_LINK_LINKER` does nothing).
- [ ] 2. Run `cp target/thumbv8m.main-none-eabihf/release/calc-fw-rp2350 target/calc-fw-rp2350.release.elf`
- [ ] 3. Save-storm build (it exists after PPL1-T2; if the feature is missing, stop and ask the
      WS-FW worker): `cargo build --release -p calc-fw-rp2350 --target thumbv8m.main-none-eabihf --features fw1-savestorm`
      Expect: no error. This build is for section 5 only. It overwrites the release ELF path.
      That command is for the SSD1306 Pico setup. For the perfboard handheld (ST7565R panel) use
      `cargo build --release -p calc-fw-rp2350 --target thumbv8m.main-none-eabihf --features fw1-savestorm,board-pb1`
      Build the one that matches the board you have.
- [ ] 4. Run `cp target/thumbv8m.main-none-eabihf/release/calc-fw-rp2350 target/calc-fw-rp2350.savestorm.elf`
      This is the copy name for both boards: it holds whichever save-storm build you made.

Note: `.cargo/config.toml` sets the `runner` to QEMU. So `cargo run` does not flash the board.
Use `probe-rs` as below.

## 2. Flash and run with probe-rs

- [ ] Run `probe-rs --version`. Write the version in your notes (the plan expects 0.32.0).
- [ ] Run `probe-rs list`. Expect: one line for the Debug Probe (CMSIS-DAP).
      If it shows no probe: check the USB cable, then `dmesg | tail`.
- [ ] Run `probe-rs info --chip RP235x`. Expect: it prints the ARM chip information and no error.
      If it fails: check the SWD wires and that the Pico has power. Try `--connect-under-reset`
      (it is listed in `probe-rs info --help`).
- [ ] Flash the release ELF and reset:
      `probe-rs download --chip RP235x --reset target/calc-fw-rp2350.release.elf`
      Expect: a progress bar, then "Finished". The chip name `RP235x` is the one in
      `probe-rs chip list` on the a build machine (the list also has `RP235x_riscv`; do not use it).
      Add `--verify` if you want a read-back check.
- [ ] The release ELF is the copy `target/calc-fw-rp2350.release.elf` (section 1). The path
      `target/thumbv8m.main-none-eabihf/release/calc-fw-rp2350` holds the build made last.
- [ ] To reset the chip later: `probe-rs reset --chip RP235x`.
- [ ] Do not use `probe-rs run` for the tests. It keeps the debug session open, and the watchdog
      pauses while a debugger halts the core (`src/main.rs`, `pause_on_debug`).

## 3. UART smoke test

Find the probe's serial port:

- [ ] Run `ls -l /dev/serial/by-id/`. Expect: a name with `Debug_Probe` that points to
      `../../ttyACM<n>`. Write down `<n>`. Below, `/dev/ttyACM0` stands for your port.
- [ ] Set the port: `stty -F /dev/ttyACM0 115200 raw -echo`

Capture. Use a second terminal window for this step and keep it open:

- [ ] Run `cat /dev/ttyACM0 | tee fw1-smoke.log`
- [ ] In the first terminal run `probe-rs reset --chip RP235x`. Or unplug and replug the Pico's
      own USB cable.
      Expect: the line `BOOT` appears. No `CRASH` line follows. (A `CRASH` line after a power-on
      is a defect: send it back.)
- [ ] The display shows the calculator. (Skip this step if the display is not wired.)

Keys over UART. The build of section 1 step 1 has the feature `uart-keys`: it reads bytes from UART RX as
key presses (`src/main.rs`, a test-only injector). A real release does not have it:

- [ ] In the first terminal run `printf '1+2' > /dev/ttyACM0`
      Expect: `BUF 1`, `BUF 1+`, `BUF 1+2` appear in the capture (`docs/CONTRACTS.md` §8).
- [ ] Run `printf '\r' > /dev/ttyACM0`
      Expect: the line `=> 3`.
- [ ] If a keypad is wired: press a few keys. Expect: `BUF ...` lines. If no keypad is wired,
      skip this step and the four key-matrix steps below.

Key matrix with no diodes (WS-FW-4, `src/rowpin.rs`). Only on a unit with the keys fitted. A row
is driven only while it is scanned; the other rows are inputs. These steps show that is true on
the board.

- [ ] Hold SHIFT for 3 s, then release it.
      Expect: one `BUF` line for SHIFT itself, and no `BUF` line for any other key while SHIFT is
      down (no false `7`).
- [ ] Hold `7`, then press `4` while `7` is still down (two keys in one column). Release both.
      Expect: both keys appear in the `BUF` lines. If a USB power meter is in line: the supply
      current does not rise while both keys are down.
- [ ] Type `1+2` fast, so each key is still down when the next goes down.
      Expect: `BUF 1`, `BUF 1+`, `BUF 1+2`, with no extra keys.
- [ ] Optional, with a scope: probe the column of a held key at the end of a row's scan.
      Expect: the column is back above 2.6 V before the next row goes LOW (the 500 ns HIGH pulse,
      `HIGH_PULSE_NS`). Write down the rise time.
- [ ] Optional, with a scope (two channels): probe a row and the column of a held key on that
      row. Trigger on the row's falling edge.
      Expect: the column is below 0.8 V less than about 100 ns after the row goes LOW. The scan
      reads the columns at once after `drive_low`, with no settle delay (the WS-FW-4 review,
      MINOR). Write down the fall time. If it is longer than about 100 ns, or if a key is
      sometimes missed, send the numbers back: WS-FW then adds a settle delay after `drive_low`.

The cancel key (C) during a long evaluation is checked in section 4a.
- [ ] Stop the capture (Ctrl-C). Keep `fw1-smoke.log`.

If `printf` to the port hangs or fails: check `stty` ran, and that you are in `dialout`.

## 4. Watchdog test

The firmware starts a 1 s watchdog (`WATCHDOG_TIMEOUT` in `src/fwsvc.rs`). The main loop feeds it
(`feed_watchdog`). If the loop hangs, the watchdog resets the core. The release build has no way
to hang on purpose, so this test uses a scratch change. Never commit it. The same scratch method
is in `HARDWARE-DAY-1.md` section 1 (the panic path); here we test the plain timeout.

- [ ] In `calc-fw-rp2350/src/main.rs`, in the UART RX `match` (`match rx.read()`), add
      the arm `Ok(b'~') => loop {},` **before** the arm `Ok(b) if (0x20..0x7f).contains(&b) =>`. `~` is 0x7E, so that arm would catch it first and the new arm would never
      run. Check the lines in the file: they move if someone edits `main.rs`.
      Expect: the arm stops the main loop, so nothing feeds the watchdog.
- [ ] Build (section 1, step 1, the same command and features). Flash the fresh build directly, not the
      `.release.elf` copy (the copy has no scratch arm):
      `probe-rs download --chip RP235x --reset target/thumbv8m.main-none-eabihf/release/calc-fw-rp2350`
- [ ] Start the capture: `cat /dev/ttyACM0 | tee fw1-watchdog.log` (second terminal).
- [ ] Reset the chip. Expect: `BOOT`.
- [ ] Run `printf '~' > /dev/ttyACM0`
      Expect: no output for about 1 s. Then `BOOT` again. The display restarts. No `CRASH` line
      (a hang writes no crash note). This proves the watchdog resets the core.
- [ ] The 3-resets guard. First wait 6 s after a `BOOT` with no `~` (the count is then clear).
      Then send `~` within 5 s after each `BOOT`, three times in a row. If you send the first
      `~` less than 5 s after the previous `BOOT`, that boot may count as the second reset, and
      the message then comes after the second `~`, not the third.
      Expect: after the third reset, `BOOT` and then the line
      `!! 3 watchdog resets in a row: starting without the saved state`.
- [ ] Wait 6 s after a `BOOT` with no `~`. This clears the count (`HEALTHY_AFTER_MS` = 5 s).
- [ ] Remove the scratch arm. Expect: `git diff calc-fw-rp2350/src/main.rs` shows no change.
- [ ] Build the release again (section 1, step 1; `--features board-pb1` on the perfboard), run the `cp` of step 2 again, and flash
      `target/calc-fw-rp2350.release.elf` (section 2). The save-storm copy of step 4 is not
      affected.

The crash path (panic, stack, MPU) is in `HARDWARE-DAY-1.md` and waits for section 7.

## 4a. The cancel key during an evaluation

Only on a unit with the keys fitted. The cancel scan runs from a 1 ms interrupt while an
evaluation runs (`CScan` in `src/fwsvc.rs`). With the WS-FW-4 change it drives the C row only for
its own sample.

- [ ] Start the capture (second terminal) if it is not running.
- [ ] Send a long evaluation over UART (`docs/CONTRACTS.md` §17 names this one as the cancel
      example): `printf '(reduce + (range 100000000))\r' > /dev/ttyACM0`
      While it runs (the busy cue shows), press the C key on the keypad.
      Expect: the evaluation stops within about 0.1 s, the result line in the capture is exactly
      `!! eval error: cancelled` (`Error::Eval("cancelled")` through `Entry::output_line`), the
      display shows the same error, and no `CRASH` line comes.
- [ ] Press `1`. Expect: `BUF 1`. The next key after the cancel reads normally.

## 5. 20 power pulls in the middle of a save

How it works (`docs/plans/fw1-prep.md` section 2): the save-storm build saves all the time, about
every 200 ms, and prints a line before and after each save. You pull the Pico's power at random.
After each boot the build prints what it restored. The script `powerpull.bb` checks every pull.
Only the Pico loses power. The Debug Probe stays on, so the capture keeps running.

Serial lines of the `fw1-savestorm` build: `BOOT`, `CRASH <kind>`, `LOAD none`, `LOAD <n> <crc>`,
`WEAK <k> <m> <len>` (after `LOAD <n> <crc>` only; section 6), `SAVE+ <n>`, `SAVE <n> <crc>`,
`SAVE! <n>`.

Prepare:

Do these steps in this order. The first boot in `fw1-powerpull.log` must be the first boot after
the erase.

- [ ] a. Stop the capture of section 4 or 4a (Ctrl-C in the second terminal). Keep
      `fw1-watchdog.log` and the other logs.
- [ ] b. Start one capture for the whole run (second terminal):
      `cat /dev/ttyACM0 | tee fw1-powerpull.log`
      Do not stop it until the very end (after the check below). If the capture stops, the next
      boot is not in the log.
- [ ] c. Erase the whole flash. `probe-rs download` does not erase the store region, so a
      save-storm boot could restore the saved state of an older build, and the first `SAVE+`
      would not be 1: `probe-rs erase --chip RP235x`
      (the `erase` subcommand is in `probe-rs erase --help`: "Erase all nonvolatile memory of
      attached target"). This wipes the saved state of the board, which is fine on a first-silicon
      board.
- [ ] d. Flash the save-storm ELF, **without** `--reset`:
      `probe-rs download --chip RP235x target/calc-fw-rp2350.savestorm.elf`
      (`probe-rs download --help` does not say if the core is left halted or running after a
      download with no `--reset`. Step f clears both cases, because it cuts the power.)
      Expect: the capture shows nothing during steps c and d. If a `BOOT` line shows now, the
      core ran: stop the capture, delete `fw1-powerpull.log`, and start again at step b.
- [ ] e. Unplug the SWD cable from the Pico, if the Pico stays lit after you pull its USB cable
      (the probe can feed the Pico through the SWD wires). Keep the GND wire of the UART cable.
- [ ] f. Pull the Pico's own USB cable, wait 2 s, and plug it in again. This is the first boot.
      Expect: `BOOT`, then `LOAD none`, then lines `SAVE+ 1`, `SAVE 1 <crc>`, `SAVE+ 2`, ...
      about five per second. No `CRASH` line follows `BOOT` (after the erase and re-plug it cannot be
      stale, so the parser fails the run on a `CRASH` in boot 1). The display shows the counter `n`
      going up. If the first lines are
      not `LOAD none` and `SAVE+ 1`, the erase did not work: stop and go to section 8.

Pull (repeat about 25 times):

- [ ] Pull the Pico's own USB cable (or switch off its hub port). Wait about 1 s.
- [ ] Restore the power at once, with no pattern. Vary the time you wait, from 0.3 s to 3 s.
      A pull is useful when it lands in a save. You cannot see this, so pull often.
- [ ] Wait until the display and the capture show the saves again (`SAVE+` lines). Expect:
      `BOOT`, `LOAD ...`, then `SAVE+` lines.
- [ ] Count the pulls: each `BOOT` after the first is one pull. Pull until you have 25 or more
      `BOOT` lines after the first. (The parser needs 20 or more; extra pulls are a spare.)
- [ ] If the display stays dark and the capture shows no `BOOT` for 10 s after you restore power:
      note the time and the pull number. Then re-plug the Pico. Do not re-flash.

Check (the capture keeps running; use a third terminal):

- [ ] Wait until the display counts and the capture shows `SAVE+` lines, at least 1 s after the
      last `BOOT`. Copy or stop only then: a copy taken between a `BOOT` and its `LOAD` line shows
      that last pull as `FAIL: missing LOAD`, which is not a real FAIL. If the last row of a copy
      says `missing LOAD`, wait 1 s and copy again.
- [ ] Run `cp fw1-powerpull.log fw1-check.log`, then
      `bb calc-fw-rp2350/scripts/powerpull.bb fw1-check.log`. Run it on the copy, so the capture
      is not touched. Do it again on a new copy after more pulls.
      Expect: one row per boot (pull number, acked, in flight, loaded, verdict, mid-save), then a
      summary. Expect: 20 or more pulls, **all PASS**, exit code 0. Write down how many pulls were
      mid-save. If the count of mid-save pulls is 0 or very low, pull more (the capture is still
      running) and check again on a new copy: add about 10 pulls.
- [ ] Run `echo $?`. Expect: `0`. Exit code 1 means a FAIL, or fewer than 20 pulls. A FAIL
      `missed BOOT` means a `BOOT` line was garbled at power-up; `SAVE+ <n> out of order` means a
      `SAVE+` line is missing or the count jumped. Both count as a FAIL: send the log back.
- [ ] When you have decided you have enough pulls, and `SAVE+` lines show (at least 1 s after the
      last `BOOT`), stop the capture (Ctrl-C), as the last act.
      Run the parser once more on `fw1-powerpull.log` itself. This is the output you send back.

On a FAIL:

- [ ] Keep `fw1-powerpull.log`. Do not edit it. Do not re-flash the Pico. Do not erase the flash
      (not even the erase "Afterwards" below) until the WS-FW worker has the log and says so.
- [ ] Write down the failing pull number from the parser output.
- [ ] Send the log back (section 8). The WS-FW worker will read it.

Afterwards (only after the log is sent back, section 8, and on a FAIL only after the WS-FW worker
says so), restore the release firmware. First plug the SWD cable back in, if you unplugged it.
Erase the whole flash first (`probe-rs erase --chip
RP235x`): the store now holds a save-storm state, and the release build, and the memory checks
(section 7) that follow, must not boot from it. This wipes the saved state, which is fine on a
first-silicon board. Then flash `target/calc-fw-rp2350.release.elf` (section 2).

## 6. Weak bits

CADR-0059 decision 4 (the maintainer's answer to ASK-0028). There is nothing more to do on the day:
the save-storm build of section 5 checks for weak bits after every boot. After each `LOAD <n>
<crc>` line it reads the restored record 8 more times and prints `WEAK <k> 8 <len>`, where `k` is
how many of those reads differ from the bytes it loaded (`docs/plans/fw1-prep.md` §2).

- [ ] In the parser output of section 5, read the weak-bit summary line (and the `weak` column,
      which shows `k/m` for each pull).
      Expect: most likely `weak bits: no weak bits seen` (WEAK lines read, every `k` is 0). If
      `k` > 0 anywhere, the line reads `weak bits: <N> boot(s) with k > 0, largest k <K>`. If the
      log has no valid WEAK line, it reads `weak bits: not measured (no WEAK lines: an older
      build?)`: the Pico runs the wrong build. Flash `target/calc-fw-rp2350.savestorm.elf`
      again and do section 5 again, with a new log file.
      Any `k` > 0 is not a FAIL. It is the first real weak bit: write down the pull number and
      `k`, and send the log back (section 8).

## 7. Then: the memory checks (MS5)

- [ ] Do `HARDWARE-DAY-1.md` in the same session. Start at its "Before you start" list. The UART
      smoke test there is the same as section 3 here, so you may skip it.

## 8. What to send back

Send these files and notes to the WS-FW worker:

- [ ] `fw1-smoke.log`, `fw1-watchdog.log`, `fw1-powerpull.log`.
- [ ] The output of `bb calc-fw-rp2350/scripts/powerpull.bb fw1-powerpull.log` (the full table,
      the summary, and how many pulls were mid-save).
- [ ] `probe-rs --version`, the output of `probe-rs list`, the Debug Probe firmware version if
      `probe-rs list` or `dmesg` shows it, and your `/dev/ttyACM<n>`.
- [ ] Anything odd: a Pico that stays lit after a pull, a probe that drops, a missing `BOOT`, a
      `CRASH` line, a step that did not give the expected result.
- [ ] Photos of the wiring, if you changed it.

The WS-FW worker records the result in `docs/workstreams/WS-FW/tracer-bullet.md`, in the notes
under "Hardware day 1: the device answers over USB". The MS5 results go to
`docs/design/memory-spike-test-matrix.md` §9 (see `HARDWARE-DAY-1.md` section 5).

## True sleep (added 2026-11-24; `src/sleep.rs`)

A probe cannot attach to a sleeping chip. If a board with sleep on does not answer, hold BOOTSEL and power it again.

- [ ] a. Build with `--features true-sleep`. Type `12+`, hold C for 2 s, let go. The panel goes blank. Wait 2 s.
- [ ] b. Note the current (mA) at the battery input: ______
- [ ] c. Press each key in turn, and the wheel switch, each from sleep: each, also with a
  quick tap, wakes the panel with `12+` still there and the picture correct. Turning the wheel does not wake it.
- [ ] d. Type `=`: the line works, and the UART line prints at the right speed (clocks restored).
- [ ] e. Change the display contrast or a preference, hold C off, pull the power, power on: the
  preference is kept.
- [ ] f. Leave it asleep for 5 minutes, then wake it: no watchdog reset (no second `BOOT` line).
- [ ] g. If a to f pass: make `true-sleep` the default.

## Save times (added 2026-11-25, WS-FW-7; `src/lstore/apps.rs`)

Needs the Clojure Calculator on the board (CLC1-T9). CADR-0117 decision 4 limits the return to 0.3 s.

- [ ] a. The return: from Snake, with a score to save, press C: ______ ms to the Calculator's first frame.
- [ ] b. The menu after a large result: fill the history, type one more result, and open the menu within 2 s of it.
  Time to the first menu frame: 8 KB history ______ ms; largest history and session (24 + 20 KB) ______ ms. The
  estimates are 200 ms and 800 ms. Over 300 ms: tell WS-PL (the menu then opens before the save).
- [ ] c. The time of one 32 KB commit: ______ ms (estimate 600).
- [ ] d. The Calculator's load, from power on to its first frame, and again on a return from About: ______ ms. The
  watchdog is fed every 256 evaluation steps, so no reset is expected.
