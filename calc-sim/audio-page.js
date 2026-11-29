// Web sound, the page side (SND1-T10). The AudioContext is made and resumed inside the first
// pointer, touch or key event: browsers block audio before one, and Safari needs resume() in the
// handler itself. Rust (audio_web.rs) calls window.calcAudio.send(Uint8Array) with
// calc_audio::wire batches; they wait here until the worklet says "ready", then go to it.
// A separate file, not an inline script: the embed runs under script-src 'self'. Nothing is
// fetched before the first input, so the page's load does not change.
(function () {
  var ctx = null, node = null, ready = false, started = false, failed = false, queue = [];
  // Off until Rust turns the sound on (the embed starts muted). `touched`: an input came while off.
  var enabled = !calcSimEmbed(), touched = false;
  function post(bytes) { node.port.postMessage({ type: 'cmds', bytes: bytes }); }
  function fail(e) {
    failed = true;
    queue = [];
    console.warn('calc-sim audio unavailable:', e);
  }
  function load() {
    var wasm = fetch('./calc_audio_web.wasm').then(function (r) {
      if (!r.ok) throw new Error('calc_audio_web.wasm: HTTP ' + r.status);
      return r.arrayBuffer();
    });
    return Promise.all([wasm, ctx.audioWorklet.addModule('./audio-worklet.js')]).then(function (v) {
      node = new AudioWorkletNode(ctx, 'calc-audio', { numberOfInputs: 0, numberOfOutputs: 1, outputChannelCount: [2] });
      node.port.onmessage = function (e) {
        var m = e.data || {};
        if (m.type === 'ready') {
          ready = true;
          window.calcAudio.ready = true; // Rust starts the music it kept
          queue.forEach(post);
          queue = [];
        } else if (m.type === 'error') {
          fail(m.message);
        }
      };
      node.connect(ctx.destination);
      // The bytes, not a compiled module: Safari may drop a WebAssembly.Module posted to a worklet.
      node.port.postMessage({ type: 'wasm', module: v[0] });
    });
  }
  function resume() {
    if (ctx && enabled && ctx.state !== 'running' && !document.hidden) ctx.resume().catch(function () {});
  }
  function gesture() {
    touched = true;
    start();
  }
  function start() {
    if (!enabled || document.hidden) return;
    if (!started) {
      started = true;
      var AC = window.AudioContext || window.webkitAudioContext;
      if (!AC || typeof AudioWorkletNode === 'undefined') return fail('no AudioWorklet');
      try {
        try { ctx = new AC({ sampleRate: 48000, latencyHint: 'interactive' }); } catch (e) { ctx = new AC(); }
        load().catch(fail);
      } catch (e) { return fail(e); }
    }
    resume();
  }
  ['pointerdown', 'pointerup', 'mousedown', 'touchend', 'keydown'].forEach(function (t) {
    window.addEventListener(t, gesture, true);
  });
  // A page in the background is silent and costs nothing.
  document.addEventListener('visibilitychange', function () {
    if (!ctx) return;
    if (document.hidden) ctx.suspend().catch(function () {});
    else resume();
  });
  window.calcAudio = {
    ready: false,
    // The sound goes on or off. The host page's toggle is not an input in this frame, so a browser
    // may hold the sound until the next tap or key here (iframe allow="autoplay" lifts that). An
    // embed's host that says "on" again vouches for a press on its own page: the audio starts now,
    // if the browser lets it. The first "on" loads nothing.
    enable: function (on) {
      var again = on && enabled && calcSimEmbed();
      enabled = on;
      if (on && (again || touched || (navigator.userActivation && navigator.userActivation.hasBeenActive))) start();
      else if (!on && ctx) setTimeout(function () { if (!enabled) ctx.suspend().catch(function () {}); }, 100);
    },
    // Before the first input a sound is dropped; a failed start stays silent.
    send: function (bytes) {
      if (ready) post(bytes);
      else if (started && !failed && queue.length < 64) queue.push(bytes);
    }
  };
})();
