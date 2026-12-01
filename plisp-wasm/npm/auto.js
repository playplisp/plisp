// plisp/auto: run <script type="application/x-plisp"> tags. MIT. https://playplisp.com
//
//   <script type="module" src="https://cdn.jsdelivr.net/npm/@playplisp/plisp@0.1/auto.js"></script>
//   <script type="application/x-plisp">(println "hello")</script>
//
// Every tag runs in order in one shared instance. A tag with src fetches its code. To give scripts powers,
// queue a setup function before the tags run: (window.plispSetup ||= []).push((p) => p.register('page', 'f', f)).
// When the tags have run, document gets a 'plisp-ready' event whose detail is the instance.
import { open } from './plisp.js';

async function run() {
  const p = await open({ steps: 10_000_000 });
  const setup = (globalThis.plispSetup ||= []);
  for (const f of setup.splice(0)) await f(p);
  setup.push = (f) => { f(p); return 0; }; // a setup queued later runs at once
  for (const tag of document.querySelectorAll('script[type="application/x-plisp"]')) {
    try {
      const src = tag.src ? await (await fetch(tag.src)).text() : tag.textContent;
      p.evalEdn(src);
    } catch (e) {
      console.error(`p'lisp: ${e.message}`);
    }
  }
  globalThis.plisp = p;
  document.dispatchEvent(new CustomEvent('plisp-ready', { detail: p }));
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', run, { once: true });
else run();
