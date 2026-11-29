// Starts the wasm for embed.html: what trunk's inline loader does for index.html, as a file, so
// the page has no inline script (CSP script-src 'self' 'wasm-unsafe-eval'). The names are the
// unhashed ones of Trunk.toml (filehash = false).
//
// The embed page is transparent (embed.css, and the app clears to transparent): the host page
// shows round the device and while the wasm loads, so the embed feels part of the host page
// (the maintainer, 2026-11-22). calc-sim's test `the_embed_page_is_transparent` keeps it so.
import init from './calc-sim.js';
await init({ module_or_path: './calc-sim_bg.wasm' });
