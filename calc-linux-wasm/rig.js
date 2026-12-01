// The factory rig's station in a page (CADR-0206 decision 5, WS-CL-27). Load it only when the rig is in view: the
// wasm is about 3 MB (about 820 KB gzipped).
//
//   const rig = await loadRig('/wasm/rig.wasm');  // the built-in S3 double
//   const s1 = await loadRig('/wasm/rig.wasm', { station: 'S1', appVar: 'rig.s1/app', source }); // another app
//   rig.start({ station: 'S2', appVar: 'rig.s2/app', source }); // switch station, same wasm; rig.start() for S3
//   rig.step(16);                     // station time, in ms; call once a frame
//   rig.press(rig.BUTTONS.start);     // the rig's buttons; rig.BUTTONS.hands toggles both side buttons held
//   rig.plantFault(rig.FAULTS.flash); // a fault in the unit or the fixture; rig.FAULTS.none clears it
//   ctx.putImageData(rig.frame(), 0, 0); // the screen (240 x 160) and the lamp strip at its right (24 px)
//
// The page never shows the line's cheers: the wasm leaves them out of the frame.

export const BUTTONS = Object.freeze({ start: 0, retry: 1, call: 2, language: 3, hands: 4 });
// The stations a rig can run (rig.start); a page can test for this export to know rig.start exists.
export const STATIONS = Object.freeze(['S1', 'S2', 'S3']);
export const FAULTS = Object.freeze({ none: 0, noChip: 1, flash: 2, wrongAnswer: 3, pogo: 4, unseated: 5 });

const WHY = { 1: 'rig: its store could not be made', 2: 'rig: the station app did not start', 3: 'rig: the station must be S1, S2 or S3, with an app var and a source' };

// Start the built-in S3 double, or `app` ({station, appVar, source}) when given; 0 when it runs.
function start(x, app) {
  if (!app) return x.rig_new();
  const text = new TextEncoder().encode(`${app.station}\n${app.appVar}\n${app.source}`);
  const ptr = x.rig_alloc(text.length);
  new Uint8Array(x.memory.buffer, ptr, text.length).set(text);
  return x.rig_new_app(text.length);
}

export async function loadRig(url, app) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {});
  const x = instance.exports;
  let current = app;
  const run = (a) => {
    const started = start(x, a);
    if (started !== 0) throw new Error(WHY[started] ?? `rig: start failed (${started})`);
    current = a;
    return 0; // as rig_new's code on success; a failure throws
  };
  run(app);
  return {
    STATIONS,
    BUTTONS,
    FAULTS,
    step: (ms) => x.rig_step(Math.max(0, Math.round(ms))),
    press: (button) => x.rig_press(button),
    plantFault: (code) => x.rig_plant_fault(code),
    // (Re)start this rig on another app ({station, appVar, source}), or the built-in S3 double.
    start: (a) => run(a),
    // Start again with whatever start (or loadRig) last ran.
    restart: () => run(current),
    frame() {
      const ptr = x.rig_frame();
      const w = x.rig_frame_w();
      const h = x.rig_frame_h();
      return new ImageData(new Uint8ClampedArray(x.memory.buffer, ptr, w * h * 4).slice(), w, h);
    },
  };
}
