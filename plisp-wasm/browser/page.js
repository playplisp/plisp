import { open } from './npm/plisp.js';
const r = {};
const auto = new Promise((ok) => document.addEventListener('plisp-ready', (e) => ok(e.detail), { once: true }));
try {
  const t0 = performance.now();
  const p = await open({ steps: 100000, heapKb: 256, print: (s) => (r.printed = s) });
  r.three = p.eval('(+ 1 2)');
  r.first_answer_ms = +(performance.now() - t0).toFixed(1);
  p.register('page', 'title', () => document.title);
  r.title = p.eval('(str "on " (page/title))');
  try { p.eval('(loop [] (recur))'); } catch (e) { r.stop = e.status; }
  r.after = p.eval('(* 6 7)');
  p.eval('(println "hello")');
  r.no_js = p.evalEdn('(try (js/alert 1) (catch :default e :no-js))');
  const shared = await auto;
  r.auto_answer = shared.eval('answer');
} catch (e) { r.error = String(e.stack || e); }
document.getElementById('out').textContent = JSON.stringify(r);
window.done = r;
