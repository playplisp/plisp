// The rig's wasm build end to end in node (WS-CL-27): a good unit passes (the green lamp lights in the frame), a
// planted flash fault goes red. Build first (README); run: node calc-linux-wasm/test-wasm.mjs <path to .wasm>
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';

const path = process.argv[2] ?? 'target/wasm32-unknown-unknown/release/calc_linux_wasm.wasm';
const { instance } = await WebAssembly.instantiate(readFileSync(path), {});
const x = instance.exports;
const lamp = (name) => {
  // The lamp strip: 24 px right of the 240 px screen; red, amber, green from the top (8, 32, 56), 16 x 18 each.
  const ptr = x.rig_frame(); // first: it draws the frame and sets its size
  const w = x.rig_frame_w();
  const px = new Uint8Array(x.memory.buffer, ptr, w * x.rig_frame_h() * 4);
  const y = { red: 8, amber: 32, green: 56 }[name] + 9;
  const i = 4 * (y * w + 240 + 12);
  return [px[i], px[i + 1], px[i + 2]];
};
const run = (ms) => { for (let t = 0; t < ms; t += 20) x.rig_step(20); };

assert.equal(x.rig_new(), 0, 'the rig starts in wasm');
const dim = lamp('red'); // an unlit lamp (idle is a green blink, so green may be lit)
x.rig_press(0);
run(2000);
assert.notDeepEqual(lamp('green'), dim, 'a good unit passes: green lit');
assert.equal(x.rig_new(), 0, 'a restart');
x.rig_plant_fault(2);
x.rig_press(0);
run(3000);
assert.deepEqual(lamp('green'), dim, 'a flash fault does not pass');
assert.notDeepEqual(lamp('red'), dim, 'it goes red');
// Another station's app through the buffer: the S3 double as S1 starts; a bad station is refused.
const startApp = (text) => {
  const b = new TextEncoder().encode(text);
  new Uint8Array(x.memory.buffer, x.rig_alloc(b.length), b.length).set(b);
  return x.rig_new_app(b.length);
};
const s3 = readFileSync(new URL('../calc-linux/tests/fixtures/s3_double.clj', import.meta.url), 'utf8');
assert.equal(startApp(`S1\nrig.s3-double/app\n${s3}`), 0, 'an app as S1 starts');
assert.equal(startApp(`S7\nrig.s3-double/app\n${s3}`), 3, 'an unknown station is refused');
console.log('rig wasm: pass, fault and another station ok');
