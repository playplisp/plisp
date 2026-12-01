# calc-linux-wasm: the factory rig in a page (WS-CL-27)

The S3 station (calc-linux's `Station`, the same p'lisp station app the rig runs) on calc-linux's fakes, behind a
plain C-ABI wasm module (CADR-0206 decision 5). `rig.js` is the page's API: `step(ms)`, `press(button)`,
`plantFault(code)`, `frame()` (ImageData, 264 x 160: the 240 x 160 screen and the lamp strip).

Build (about 3 MB, about 820 KB gzipped; load it only when the rig is in view):

    CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=symbols cargo build -p calc-linux-wasm --release --target wasm32-unknown-unknown

Test: `cargo test -p calc-linux-wasm` (a good unit passes with no cheer drawn; four planted faults go red; the C calls).

- **Public build:** the host tells the app it is public (`serve_host("S3", true)`), and the app shows plain PASS, without the line's cheers.
- **Files:** in memory (`calc_linux::vfs`, WS-RT-20), on every target; a reload starts a fresh line.
- **Other stations (WS-CL-30):** `loadRig(url, { station, appVar, source })` runs another app as S1, S2 or
  S3, with that station's codes (`serve_codes(BUILT_IN, station)`); `rig.start(app)` switches the same
  instance, `rig.start()` goes back to the built-in S3 double, and `restart()` repeats the last start.
  `STATIONS` lists the stations. Underneath: `rig_alloc(len)` and `rig_new_app(len)` with
  `station\napp-var\nsource`; 3 means not that shape or another station.
- **Test the wasm build:** `node calc-linux-wasm/test-wasm.mjs <the .wasm>` (a pass lights green, a flash fault red).
- **The app** is calc-linux's S3 double until WS-FK's own S3 app lands.
