// Build the npm package's plisp.wasm: cargo for wasm32, then wasm-opt -Oz when it is installed.
//   node plisp-wasm/build.mjs            build into plisp-wasm/npm/plisp.wasm
//   node plisp-wasm/build.mjs --check    also fail when wasm-opt is missing (the release does this)
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
execFileSync('cargo', ['build', '--release', '--target', 'wasm32-unknown-unknown', '-p', 'plisp-wasm'], {
  cwd: root,
  stdio: 'inherit',
  // As web/scripts/build-wasm.mjs: the workspace profile keeps debug info for the firmware; drop it here.
  env: { ...process.env, CARGO_PROFILE_RELEASE_DEBUG: '0', CARGO_PROFILE_RELEASE_STRIP: 'symbols' },
});
const built = join(root, 'target/wasm32-unknown-unknown/release/plisp_wasm.wasm');
const out = join(here, 'npm/plisp.wasm');
const wasmOpt = process.env.WASM_OPT || 'wasm-opt';
const flags = ['-Oz', '--enable-bulk-memory', '--enable-nontrapping-float-to-int', '--enable-sign-ext', '--enable-mutable-globals'];
const r = spawnSync(wasmOpt, [...flags, built, '-o', out], { stdio: 'inherit' });
if (r.error || r.status !== 0) {
  if (process.argv.includes('--check')) { console.error('build: wasm-opt is required for a release'); process.exit(1); }
  console.warn('build: wasm-opt not found; copying the unoptimised module');
  copyFileSync(built, out);
}
console.log(`build: ${out} ${statSync(out).size} bytes`);
