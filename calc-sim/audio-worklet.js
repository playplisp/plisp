// calc-sim web sound: the AudioWorklet processor (docs/CONTRACTS.md §19.3, §19.11; S-203..S-205).
//
// Runs `calc-audio-web` (the calc-audio Engine) on the audio rendering thread at the context's
// `sampleRate`. The page posts, main -> worklet:
//   {type: "wasm", module}         calc_audio_web.wasm: its bytes, or a WebAssembly.Module
//   {type: "cmds", bytes}          a Uint8Array wire batch (<= 4096 bytes)
// and the worklet posts back {type: "ready"}, then {type: "stats", frame, rejected, pending_full,
// dropped} about once a second (`dropped` = batches refused for a full queue, QUEUE_MAX).
// Plain script (no import/export): it loads with audioWorklet.addModule and, for
// tests/worklet_smoke.mjs, under Node with stub globals.
//
// Latency: the worklet renders in the browser's 128-frame render quantum (2.7 ms at 48 kHz). A
// batch is decoded at the start of the next quantum, so a command sounds within one quantum of
// arriving, on top of the context's own output latency. Nothing is buffered ahead, so there is no
// extra queueing delay; an underrun can only come from the main thread being late to send.

const WIRE_BATCH_MAX = 4096; // calc_audio::WIRE_BATCH_MAX
const RENDER_MAX = 256; // calc-audio-web RENDER_MAX
const STATS_EVERY_S = 1;
// Most batches held at once (waiting for the wasm, or for the engine's ring). Past it the whole
// queue is dropped and counted in the stats message, and one AllOff batch is queued in its place,
// so a stalled worklet cannot grow without bound or leave a voice stuck on.
const QUEUE_MAX = 256;
// One wire record (§19.11): `at` Now (0x00), tag 0x0B AllOff (no payload).
const ALL_OFF = new Uint8Array([0x00, 0x0b]);

class CalcAudioProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.wasm = null; // the instance exports, once the module has arrived
    this.queue = []; // Uint8Array batches (or the unsent tail of one), oldest first
    this.sinceStats = 0; // frames since the last stats message
    this.dropped = 0; // batches dropped because the queue was full
    this.port.onmessage = (e) => this.onMessage(e.data);
  }

  onMessage(msg) {
    if (!msg) return;
    if (msg.type === "wasm") {
      try {
        const inst = new WebAssembly.Instance(
          msg.module instanceof WebAssembly.Module ? msg.module : new WebAssembly.Module(msg.module), {});
        inst.exports.cae_init(sampleRate);
        this.wasm = inst.exports;
        this.port.postMessage({ type: "ready" });
      } catch (err) {
        this.port.postMessage({ type: "error", message: String(err) });
      }
    } else if (msg.type === "cmds" && msg.bytes) {
      // Keep it even before the wasm is here; `drain` sends it in order.
      this.queue.push(msg.bytes);
      if (this.queue.length > QUEUE_MAX) {
        // Overflow: dropping one batch could cut a batch in half or lose a note-off, so drop
        // them all, count them, and queue one AllOff so no voice is left sounding.
        this.dropped += this.queue.length;
        this.queue = [ALL_OFF.slice()];
      }
    }
  }

  // Push queued batches into the engine. `cae_push` returns the bytes consumed; fewer than
  // offered means the engine's ring is full, so keep the rest and try again after rendering.
  drain() {
    const w = this.wasm;
    while (this.queue.length > 0) {
      const bytes = this.queue[0];
      // A batch over the limit is cut in two; the wire format only promises records back to back,
      // so the main side never sends one (see audio_web.rs). Guard anyway.
      const len = Math.min(bytes.length, WIRE_BATCH_MAX);
      if (len === 0) {
        this.queue.shift();
        continue;
      }
      new Uint8Array(w.memory.buffer, w.cae_input_ptr(), len).set(bytes.subarray(0, len));
      const used = w.cae_push(len);
      if (used >= bytes.length) {
        this.queue.shift();
      } else {
        this.queue[0] = bytes.subarray(used);
        if (used < len) return; // ring full: render first
      }
    }
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    if (!out || out.length === 0) return true;
    const left = out[0];
    const right = out.length > 1 ? out[1] : null;
    const w = this.wasm;
    if (!w) return true; // silence until the wasm arrives (the buffers start zeroed)

    this.drain();
    for (let done = 0; done < left.length; ) {
      const n = Math.min(RENDER_MAX, left.length - done);
      const ptr = w.cae_render(n);
      const pcm = new Int16Array(w.memory.buffer, ptr, n * 2); // fresh view: memory may grow
      for (let i = 0; i < n; i++) {
        left[done + i] = pcm[2 * i] / 32768;
        if (right) right[done + i] = pcm[2 * i + 1] / 32768;
      }
      done += n;
    }

    this.sinceStats += left.length;
    if (this.sinceStats >= sampleRate * STATS_EVERY_S) {
      this.sinceStats = 0;
      this.port.postMessage({
        type: "stats",
        frame: Number(w.cae_frame()),
        rejected: w.cae_rejected(),
        pending_full: w.cae_pending_full(),
        dropped: this.dropped,
      });
    }
    return true;
  }
}

registerProcessor("calc-audio", CalcAudioProcessor);
