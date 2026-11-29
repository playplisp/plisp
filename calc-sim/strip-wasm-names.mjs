// Trunk post_build hook (Trunk.toml): drop the wasm's `name` custom section from the staged build.
// The section holds function names for debuggers; the browser never needs it, and it was 0.75 MB of
// the 4.9 MB embed (GRW1 embed size, 2026-11-22). Panics still report their message.
// Reads TRUNK_STAGING_DIR (trunk sets it), or a path given as the first argument.
import { readFileSync, writeFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.argv[2] ?? process.env.TRUNK_STAGING_DIR;
if (!dir) { console.error('strip-wasm-names: no TRUNK_STAGING_DIR'); process.exit(1); }

export function stripNames(buf) {
  if (buf.readUInt32LE(0) !== 0x6d736100) throw new Error('not a wasm file');
  const out = [buf.subarray(0, 8)];
  let i = 8;
  const leb = () => { let r = 0, s = 0, b; do { b = buf[i++]; r += (b & 0x7f) * 2 ** s; s += 7; } while (b & 0x80); return r; };
  while (i < buf.length) {
    const start = i;
    const id = buf[i++];
    const size = leb();
    const body = i;
    let drop = false;
    if (id === 0) {
      const n = leb();
      drop = buf.subarray(i, i + n).toString() === 'name';
    }
    i = body + size;
    if (!drop) out.push(buf.subarray(start, i));
  }
  return Buffer.concat(out);
}

for (const f of readdirSync(dir).filter((x) => x.endsWith('.wasm'))) {
  const p = join(dir, f);
  const before = readFileSync(p);
  const after = stripNames(before);
  writeFileSync(p, after);
  console.log(`strip-wasm-names: ${f} ${before.length} -> ${after.length} bytes`);
}
