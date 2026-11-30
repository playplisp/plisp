// The factory rig's station in a page (CADR-0206 decision 5, WS-CL-27). Load it only when the rig is in view: the
// wasm is about 3 MB (about 820 KB gzipped).
//
//   const rig = await loadRig('/wasm/rig.wasm');
//   rig.step(16);                     // station time, in ms; call once a frame
//   rig.press(rig.BUTTONS.start);     // the rig's buttons; rig.BUTTONS.hands toggles both side buttons held
//   rig.plantFault(rig.FAULTS.flash); // a fault in the unit or the fixture; rig.FAULTS.none clears it
//   ctx.putImageData(rig.frame(), 0, 0); // the screen (240 x 160) and the lamp strip at its right (24 px)
//
// The page never shows the line's cheers: the wasm leaves them out of the frame.

export const BUTTONS = Object.freeze({ start: 0, retry: 1, call: 2, language: 3, hands: 4 });
export const FAULTS = Object.freeze({ none: 0, noChip: 1, flash: 2, wrongAnswer: 3, pogo: 4, unseated: 5 });

export async function loadRig(url) {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(url), {});
  const x = instance.exports;
  const started = x.rig_new();
  if (started !== 0) throw new Error(started === 1 ? 'rig: its store could not be made' : 'rig: the station app did not start');
  return {
    BUTTONS,
    FAULTS,
    step: (ms) => x.rig_step(Math.max(0, Math.round(ms))),
    press: (button) => x.rig_press(button),
    plantFault: (code) => x.rig_plant_fault(code),
    restart: () => x.rig_new(),
    frame() {
      const ptr = x.rig_frame();
      const w = x.rig_frame_w();
      const h = x.rig_frame_h();
      return new ImageData(new Uint8ClampedArray(x.memory.buffer, ptr, w * h * 4).slice(), w, h);
    },
  };
}
