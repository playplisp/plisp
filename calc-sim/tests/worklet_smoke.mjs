// SND1-T10 smoke test: the calc-audio-web wasm and the AudioWorklet module, in Node (no browser).
//
//   cargo build --release --target wasm32-unknown-unknown -p calc-audio-web
//   node calc-sim/tests/worklet_smoke.mjs
//
// Part 1 drives the raw exports (docs/CONTRACTS.md §19.11): one pulse 1 note through `cae_push`,
// one second at 48 000 Hz through `cae_render`, then non-silence and the period by zero crossings.
// Part 2 loads calc-sim/audio-worklet.js with stub worklet globals and plays the same note through
// the processor's message and `process()` path.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "../..");
const wasmPath = resolve(root, "target/wasm32-unknown-unknown/release/calc_audio_web.wasm");
// WORKLET_PATH lets a scratch (deliberately broken) copy of the worklet be tested.
const workletPath = process.env.WORKLET_PATH || resolve(here, "../audio-worklet.js");

const RATE = 48_000;
const WIRE_BATCH_MAX = 4096;
const RENDER_MAX = 256;

// ---- a tiny wire encoder (§19.11): every record here is `at` Now (0x00), tag 0x01 Reg, addr, value.
function reg(addr, value) {
  return [0x00, 0x01, addr, value];
}
// Pulse 1, 50 % duty, volume 15, period 0x6D6 -> 131072 / (2048 - 0x6D6) = 439.9 Hz.
const NOTE = [
  ...reg(0x26, 0x80), // APU on
  ...reg(0x24, 0x77), // master volume
  ...reg(0x25, 0xff), // route everything left and right
  ...reg(0x10, 0x00),
  ...reg(0x11, 0x80),
  ...reg(0x12, 0xf3),
  ...reg(0x13, 0xd6),
  ...reg(0x14, 0x86), // trigger
];
const EXPECT_HZ = 131072 / (2048 - 0x6d6);

// Rising zero crossings of the left channel, and the mean period in samples.
function analyse(left) {
  const ups = [];
  for (let i = 1; i < left.length; i++) {
    if (left[i - 1] <= 0 && left[i] > 0) ups.push(i);
  }
  const period = ups.length > 1 ? (ups[ups.length - 1] - ups[0]) / (ups.length - 1) : 0;
  return { ups: ups.length, period, hz: period ? RATE / period : 0 };
}
function assertNote(left, what) {
  const peak = left.reduce((m, s) => Math.max(m, Math.abs(s)), 0);
  assert.ok(peak > 0.02, `${what}: silent (peak ${peak})`);
  const a = analyse(left);
  assert.ok(
    Math.abs(a.hz - EXPECT_HZ) < EXPECT_HZ * 0.02,
    `${what}: expected about ${EXPECT_HZ.toFixed(1)} Hz, got ${a.hz.toFixed(1)} Hz (${a.ups} rising crossings)`,
  );
  console.log(`  ${what}: peak ${peak.toFixed(3)}, ${a.ups} cycles, ${a.hz.toFixed(1)} Hz`);
}

const bytes = readFileSync(wasmPath);
const module = await WebAssembly.compile(bytes);

// ---- Part 1: the raw exports ----------------------------------------------------------------
{
  console.log("part 1: raw calc-audio-web exports");
  const { exports: e } = await WebAssembly.instantiate(module, {});
  for (const n of [
    "cae_init", "cae_input_ptr", "cae_push", "cae_render", "cae_frame", "cae_rejected", "cae_pending_full",
  ]) {
    assert.equal(typeof e[n], "function", `missing export ${n}`);
  }
  e.cae_init(RATE);
  assert.equal(e.cae_frame(), 0n);

  new Uint8Array(e.memory.buffer, e.cae_input_ptr(), NOTE.length).set(NOTE);
  assert.equal(e.cae_push(NOTE.length), NOTE.length, "the whole batch is consumed");
  assert.equal(e.cae_rejected(), 0);

  const left = new Float32Array(RATE);
  for (let done = 0; done < RATE; done += RENDER_MAX) {
    const n = Math.min(RENDER_MAX, RATE - done);
    const p = e.cae_render(n);
    const pcm = new Int16Array(e.memory.buffer, p, n * 2); // fresh view: memory may grow
    for (let i = 0; i < n; i++) left[done + i] = pcm[2 * i] / 32768;
  }
  assert.equal(e.cae_frame(), BigInt(RATE));
  assertNote(left, "1 s at 48 kHz");

  // Over-long and corrupt batches are counted, never fatal.
  assert.equal(e.cae_push(WIRE_BATCH_MAX + 1), WIRE_BATCH_MAX + 1);
  assert.equal(e.cae_rejected(), 1);
}

// ---- Part 2: the worklet module ---------------------------------------------------------------
{
  console.log("part 2: audio-worklet.js through process()");
  let Processor = null;
  globalThis.sampleRate = RATE;
  globalThis.AudioWorkletProcessor = class {
    constructor() {
      this.sent = [];
      this.port = { postMessage: (m) => this.sent.push(m), onmessage: null };
    }
  };
  globalThis.registerProcessor = (name, cls) => {
    assert.equal(name, "calc-audio");
    Processor = cls;
  };
  await import(workletPath);
  assert.ok(Processor, "audio-worklet.js must call registerProcessor('calc-audio', ...)");

  const p = new Processor();
  const send = (data) => p.port.onmessage({ data });
  const block = () => [[new Float32Array(128), new Float32Array(128)]];
  const render = (blocks) => {
    const left = new Float32Array(blocks * 128);
    for (let b = 0; b < blocks; b++) {
      const out = block();
      assert.equal(p.process([], out, {}), true, "process keeps the node alive");
      left.set(out[0][0], b * 128);
    }
    return left;
  };

  // Before the wasm arrives: silence, and no crash.
  assert.ok(render(2).every((s) => s === 0));

  send({ type: "cmds", bytes: new Uint8Array(NOTE) }); // queued: the wasm is not here yet
  send({ type: "wasm", module });
  assert.ok(p.sent.some((m) => m.type === "ready"), "the worklet posts {type: 'ready'}");

  const left = render(Math.ceil(RATE / 128)); // 1 s
  assertNote(left, "1 s through process()");
  const stats = p.sent.filter((m) => m.type === "stats");
  assert.ok(stats.length >= 1, "stats about once a second");
  assert.equal(stats[0].rejected, 0);
  assert.ok(stats[0].frame > 0);

  assert.equal(stats[0].dropped, 0);

  // A batch bigger than the engine ring is kept and pushed again. Proof that the TAIL arrives:
  // 195 filler writes come first and the note setup is the last 8 records, so only a delivered
  // tail makes sound. The wrapper counts the partial pushes, so the retry path is really used.
  const p2 = new Processor();
  p2.port.onmessage({ data: { type: "wasm", module } });
  let partial = 0;
  const realPush = p2.wasm.cae_push;
  p2.wasm = { ...p2.wasm, cae_push: (n) => { const u = realPush(n); if (u < n) partial++; return u; } };
  const big = [];
  for (let i = 0; i < 195; i++) big.push(...reg(0x13, 0));
  big.push(...NOTE); // the last 8 records: power, routing, duty, volume, period, trigger
  p2.port.onmessage({ data: { type: "cmds", bytes: new Uint8Array(big) } });
  const left2 = new Float32Array(RATE);
  for (let b = 0; b < RATE / 128; b++) {
    const out = [[new Float32Array(128), new Float32Array(128)]];
    p2.process([], out, {});
    left2.set(out[0][0], b * 128);
  }
  assert.ok(partial > 0, "the batch was partly accepted at least once (the retry path ran)");
  assert.equal(p2.queue.length, 0, "the whole batch was delivered");
  assertNote(left2, "the tail of a 203-record batch");
  const last = p2.sent.filter((m) => m.type === "stats").pop();
  assert.equal(last.rejected, 0, "a long batch is retried, not rejected");
  console.log(`  retried ${partial} partial pushes`);

  // The queue is bounded. On overflow the whole queue is cleared (no half batch, no lost
  // note-off), the dropped batches are counted and one AllOff record ([at Now, tag 0x0B]) is
  // queued, so a sounding voice stops. A note plays first; 257 batches then overflow the queue.
  const p3 = new Processor();
  p3.port.onmessage({ data: { type: "wasm", module } });
  p3.port.onmessage({ data: { type: "cmds", bytes: new Uint8Array(NOTE) } });
  const run = (proc, blocks) => {
    const l = new Float32Array(blocks * 128);
    for (let b = 0; b < blocks; b++) {
      const out = [[new Float32Array(128), new Float32Array(128)]];
      proc.process([], out, {});
      l.set(out[0][0], b * 128);
    }
    return l;
  };
  assert.ok(run(p3, 40).some((s) => Math.abs(s) > 0.02), "the note sounds before the overflow");
  for (let i = 0; i < 257; i++) p3.port.onmessage({ data: { type: "cmds", bytes: new Uint8Array(reg(0x13, 0)) } });
  assert.equal(p3.queue.length, 1, "the overflow cleared the queue and left only AllOff");
  assert.deepEqual([...p3.queue[0]], [0x00, 0x0b], "the one batch is the AllOff record");
  assert.equal(p3.dropped, 257, "every cleared batch is counted");
  const after = run(p3, 40);
  assert.ok(after.subarray(128 * 8).every((s) => s === 0), "the engine is silent after AllOff");
}

// ---- Part 3: the main-side chunking limit (audio_web.rs `encode_batches`) ---------------------
// audio_web.rs is wasm32-only Rust, so it cannot run in Node; a `const` assert there checks
// BATCH_CMDS * 29 <= WIRE_BATCH_MAX. Here the same worst case goes through the real decoder:
// 128 records of `at` Frame + PcmData (29 bytes each) are 3 712 bytes and are fully consumed.
{
  console.log("part 3: worst-case chunk of 128 records");
  const { exports: e } = await WebAssembly.instantiate(module, {});
  e.cae_init(RATE);
  const rec = [0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0x03, 0, 0, 16, ...new Array(16).fill(0x55)];
  assert.equal(rec.length, 29);
  const chunk = [];
  for (let i = 0; i < 128; i++) chunk.push(...rec);
  assert.ok(chunk.length <= WIRE_BATCH_MAX, `${chunk.length} bytes exceed WIRE_BATCH_MAX`);
  const data = new Uint8Array(chunk);
  let off = 0;
  for (let guard = 0; off < data.length && guard < 100; guard++) {
    const tail = data.subarray(off);
    new Uint8Array(e.memory.buffer, e.cae_input_ptr(), tail.length).set(tail);
    off += e.cae_push(tail.length);
    e.cae_render(RENDER_MAX);
  }
  assert.equal(off, data.length, "all 128 worst-case records decode and are consumed");
  console.log(`  ${chunk.length} bytes, consumed`);
}

console.log("worklet_smoke: ok");
