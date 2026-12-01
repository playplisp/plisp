// Browser test: node plisp-wasm/browser/run.cjs (after node plisp-wasm/build.mjs). Serves this folder and ../npm
// under a strict CSP (no unsafe-eval, no inline script) and runs index.html in Chromium.
const { chromium } = require('playwright');
const http = require('http'), fs = require('fs'), path = require('path');
const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const srv = http.createServer((q, s) => {
  const u = q.url.split('?')[0];
  const f = u.startsWith('/npm/') ? path.join(__dirname, '..', u) : path.join(__dirname, u === '/' ? 'index.html' : u);
  if (!fs.existsSync(f)) { s.writeHead(404); return s.end(); }
  s.writeHead(200, { 'content-type': types[path.extname(f)] || 'text/plain',
    'content-security-policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'" });
  s.end(fs.readFileSync(f));
}).listen(0, async () => {
  const b = await chromium.launch();
  const pg = await b.newPage();
  const logs = [], errs = [];
  pg.on('console', (m) => (m.type() === 'error' ? errs : logs).push(m.text()));
  pg.on('pageerror', (e) => errs.push(e.message));
  await pg.goto(`http://127.0.0.1:${srv.address().port}/`);
  const r = await pg.waitForFunction(() => window.done, null, { timeout: 20000 }).then(() => pg.evaluate(() => window.done), () => ({ timeout: true }));
  console.log(JSON.stringify({ ...r, logs, errs }));
  const ok = r.three === 3 && r.title === 'on plisp browser test' && r.stop === 'steps' && r.after === 42 &&
    r.printed === 'hello\n' && r.no_js === ':no-js' && r.auto_answer === 42 && logs.includes('auto ran 42') && !r.error && !errs.length;
  console.log(ok ? 'plisp browser: all green' : 'plisp browser: RED');
  await b.close(); srv.close(); process.exit(ok ? 0 : 1);
});
