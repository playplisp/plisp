// plisp: p'lisp, a small Clojure, as a sandboxed wasm runtime. MIT. https://playplisp.com
// The API and its rules: docs/design/plisp-wasm.md §6 (in the p'lisp repository).
const enc = new TextEncoder();
const dec = new TextDecoder();
const STATUS = ['ok', 'error', 'steps', 'interrupted', 'nomem', 'bad-handle', 'panic'];

/** Why a call failed: status is 'error', 'steps', 'nomem' or 'panic'. */
export class PlispError extends Error {
  constructor(status, message) {
    super(message);
    this.name = 'PlispError';
    this.status = status;
  }
}

/** A value JS has no exact type for (a ratio, a decimal, a function, ...), kept as its EDN text. */
export class Exact {
  constructor(edn) { this.edn = edn; }
  toString() { return this.edn; }
  toJSON() { return this.edn; }
  valueOf() { return this.toNumber(); }
  /** The nearest JS number, or NaN when it is not a number. */
  toNumber() {
    const m = /^(-?\d+)\/(\d+)$/.exec(this.edn);
    if (m) return Number(m[1]) / Number(m[2]);
    return /^-?\d+(\.\d+)?(e-?\d+)?M?$/i.test(this.edn) ? Number(this.edn.replace(/M$/, '')) : NaN;
  }
}

/** A p'lisp symbol. */
export class Sym {
  constructor(name) { this.name = name; }
  toString() { return this.name; }
}

/** A keyword, for a Map key or when a string must go in as a keyword. Keywords come out as plain strings. */
export class Keyword {
  constructor(name) { this.name = name; }
  toString() { return ':' + this.name; }
}

// ---- EDN, both ways ---------------------------------------------------------------------------------------------

const WS = /[\s,]/;
const DELIM = /[\s,()[\]{}"]/;
const CHARS = { newline: '\n', space: ' ', tab: '\t', return: '\r', backspace: '\b', formfeed: '\f' };

// A plain object that takes any key, `__proto__` included, as an own property.
function plainObject(entries) {
  const o = {};
  for (const [k, v] of entries) Object.defineProperty(o, k, { value: v, enumerable: true, writable: true, configurable: true });
  return o;
}

/** Read one EDN value from text (what p'lisp prints) into JS (§6.3). */
export function readEdn(text, opts = {}) {
  let i = 0;
  const bigint = !!opts.bigint;
  const fail = (why) => { throw new PlispError('error', `EDN: ${why} at ${i}`); };
  const skip = () => {
    for (;;) {
      while (i < text.length && WS.test(text[i])) i++;
      if (text[i] === ';') { while (i < text.length && text[i] !== '\n') i++; continue; }
      return;
    }
  };
  const token = () => { const s = i; while (i < text.length && !DELIM.test(text[i])) i++; return text.slice(s, i); };
  // Inside these, keywords stay Keyword objects; out() turns them into strings where no clash can happen.
  const seq = (close) => {
    const items = [];
    for (;;) {
      skip();
      if (i >= text.length) fail('unexpected end');
      if (text[i] === close) { i++; return items; }
      items.push(value());
    }
  };
  const out = (v) => (v instanceof Keyword ? v.name : v);
  const name = (k) => (k instanceof Keyword ? k.name : k);
  const map = (pairs) => {
    if (pairs.length % 2) fail('a map needs pairs');
    const keys = new Set();
    let plain = true;
    for (let k = 0; k < pairs.length; k += 2) {
      const key = pairs[k];
      if (!(typeof key === 'string' || key instanceof Keyword) || keys.has(name(key))) plain = false;
      keys.add(name(key));
    }
    if (plain) {
      const entries = [];
      for (let k = 0; k < pairs.length; k += 2) entries.push([name(pairs[k]), out(pairs[k + 1])]);
      return plainObject(entries);
    }
    const m = new Map(); // a key that would clash keeps its Keyword
    for (let k = 0; k < pairs.length; k += 2) m.set(pairs[k], out(pairs[k + 1]));
    return m;
  };
  const set = (items) => {
    const names = new Set(items.map(name));
    return new Set(names.size === items.length ? items.map(out) : items);
  };
  const atom = (t) => {
    if (t === '') fail('unexpected character');
    if (t === 'nil') return null;
    if (t === 'true') return true;
    if (t === 'false') return false;
    if (/^[-+]?\d+N?$/.test(t)) {
      const n = BigInt(t.replace(/N$/, '').replace(/^\+/, ''));
      if (bigint) return n;
      return n >= BigInt(Number.MIN_SAFE_INTEGER) && n <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(n) : n;
    }
    if (/^[-+]?\d/.test(t)) return new Exact(t); // ratios and decimals stay exact
    if (t[0] === ':') return new Keyword(t.slice(1));
    return new Sym(t);
  };
  const str = () => {
    let s = '';
    i++;
    while (i < text.length && text[i] !== '"') {
      if (text[i] === '\\') {
        const c = text[++i];
        if (c === 'u') { s += String.fromCharCode(parseInt(text.slice(i + 1, i + 5), 16)); i += 5; continue; }
        s += { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f' }[c] ?? c;
        i++;
      } else s += text[i++];
    }
    if (i >= text.length) fail('unterminated string');
    i++;
    return s;
  };
  const char = () => {
    i++; // the backslash
    if (i >= text.length) fail('unexpected end');
    const first = text[i++];
    if (!/[a-z]/i.test(first)) return first; // \( \) \" \, \space-as-char and the like
    const rest = token();
    if (!rest) return first;
    const n = first + rest;
    if (n in CHARS) return CHARS[n];
    if (/^u[0-9a-f]{4}$/i.test(n)) return String.fromCharCode(parseInt(n.slice(1), 16));
    fail(`unknown character \\${n}`);
  };
  function value() {
    skip();
    if (i >= text.length) fail('unexpected end');
    const c = text[i];
    if (c === '(' || c === '[') { i++; return seq(c === '(' ? ')' : ']').map(out); }
    if (c === '{') { i++; return map(seq('}')); }
    if (c === '"') return str();
    if (c === '\\') return char();
    if (c === '#') {
      if (text[i + 1] === '{') { i += 2; return set(seq('}')); }
      if (text[i + 1] === '#') { i += 2; const t = token(); return t === 'Inf' ? Infinity : t === '-Inf' ? -Infinity : NaN; }
      // #function[inc], #atom[1], #inst "...": kept as text
      const s = i;
      i++;
      token();
      skip();
      if (i < text.length && !')]}'.includes(text[i])) value();
      return new Exact(text.slice(s, i).trim());
    }
    if (c === "'") { i++; return value(); }
    if (')]}'.includes(c)) fail(`unexpected ${c}`);
    return atom(token());
  }
  return out(value());
}

const KW = /^[A-Za-z*+!_?<>=$%&][A-Za-z0-9*+!_?<>=$%&\-.#/]*$/;
const NAME = /^[A-Za-z*+!_?<>=$%&-][A-Za-z0-9*+!_?<>=$%&\-.#'/]*$/;
const NUMBER = /^[-+]?\d+(N|\/\d+|(\.\d+)?(M)?)$/;
const ednStr = (s) => '"' + s.replace(/[\\"\n\t\r]/g, (c) => ({ '\\': '\\\\', '"': '\\"', '\n': '\\n', '\t': '\\t', '\r': '\\r' })[c]) + '"';

// A finite JS number with a fraction as exact decimal text, with no exponent (p'lisp reads none).
function decimal(v) {
  const t = String(v);
  if (!/e/i.test(t)) return t;
  const [m, e] = t.toLowerCase().split('e');
  const neg = m.startsWith('-');
  const [ip, fp = ''] = m.replace('-', '').split('.');
  const exp = Number(e);
  const digits = ip + fp;
  let point = ip.length + exp;
  let r;
  if (point <= 0) r = '0.' + '0'.repeat(-point) + digits;
  else if (point >= digits.length) r = digits + '0'.repeat(point - digits.length);
  else r = digits.slice(0, point) + '.' + digits.slice(point);
  return (neg ? '-' : '') + r;
}

/** Write a JS value as EDN text that p'lisp reads (§6.3). */
export function writeEdn(v) {
  if (v === null || v === undefined) return 'nil';
  if (v === true || v === false) return String(v);
  if (typeof v === 'bigint') return v.toString();
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new PlispError('error', `p'lisp has no ${v} yet`);
    if (Number.isInteger(v)) return Number.isSafeInteger(v) ? String(v) : BigInt(v).toString();
    return decimal(v); // an exact decimal
  }
  if (typeof v === 'string') return ednStr(v);
  if (v instanceof Exact) {
    if (!NUMBER.test(v.edn)) throw new PlispError('error', `cannot pass ${v.edn} back to p'lisp`);
    return v.edn;
  }
  if (v instanceof Sym) {
    if (!NAME.test(v.name)) throw new PlispError('error', `not a symbol: ${v.name}`);
    return v.name;
  }
  if (v instanceof Keyword) {
    if (!KW.test(v.name)) throw new PlispError('error', `not a keyword: ${v.name}`);
    return ':' + v.name;
  }
  if (Array.isArray(v)) return '[' + v.map(writeEdn).join(' ') + ']';
  if (v instanceof Set) return '#{' + [...v].map(writeEdn).join(' ') + '}';
  if (v instanceof Map) return '{' + [...v].map(([k, x]) => writeEdn(k) + ' ' + writeEdn(x)).join(', ') + '}';
  const proto = typeof v === 'object' ? Object.getPrototypeOf(v) : undefined;
  if (proto === Object.prototype || proto === null) {
    return '{' + Object.entries(v).map(([k, x]) => (KW.test(k) ? ':' + k : ednStr(k)) + ' ' + writeEdn(x)).join(', ') + '}';
  }
  throw new PlispError('error', `cannot pass a ${proto?.constructor?.name ?? typeof v} to p'lisp; pass plain data`);
}

// ---- the module ------------------------------------------------------------------------------------------------

let compiled = null;
let current = null; // the shared module instance; a fault ends it and the next open() makes a new one

const isNode = typeof process === 'object' && process.versions?.node;
const HOST_MAX = 0xffff; // the native codec's string length: a host function's arguments and answer, as EDN

/**
 * Compile the wasm once. `source`: a URL, bytes, a Response or a WebAssembly.Module. With none, the
 * plisp.wasm next to this file. open() calls it for you.
 */
export async function load(source) {
  if (compiled && source === undefined) return compiled;
  if (source instanceof WebAssembly.Module) return (compiled = source);
  if (source === undefined) source = new URL('./plisp.wasm', import.meta.url);
  if (isNode && (source instanceof URL || typeof source === 'string') && !/^https?:/.test(String(source))) {
    const { readFile } = await import('node:fs/promises');
    source = await readFile(source instanceof URL ? source : new URL(source, import.meta.url));
  }
  if (source instanceof URL || typeof source === 'string') source = fetch(source);
  if (source instanceof Promise || (typeof Response !== 'undefined' && source instanceof Response)) {
    const res = await source;
    if (!res.ok) throw new PlispError('error', `cannot load plisp.wasm: HTTP ${res.status}`);
    if (WebAssembly.compileStreaming && res.headers?.get('content-type')?.startsWith('application/wasm')) {
      return (compiled = await WebAssembly.compileStreaming(res));
    }
    source = await res.arrayBuffer();
  }
  return (compiled = await WebAssembly.compile(source));
}

// One module instance. Instance ids restart at 1 in each, so its host functions live on it, not in a global.
function fresh() {
  const m = { dead: false, hosts: new Map() }; // instance id -> { fns, print, opts }
  const mem = () => new Uint8Array(m.x.exports.memory.buffer); // a new view every time: memory can grow
  m.mem = mem;
  const answer = (text) => {
    const s = enc.encode(text);
    const out = new Uint8Array(3 + s.length);
    out[0] = 5; out[1] = s.length & 255; out[2] = s.length >> 8; // codec v1: a string
    out.set(s, 3);
    const at = m.x.exports.plisp_wasm_host_buf(out.length); // may grow memory, so take the view after it
    mem().set(out, at);
    return out.length;
  };
  m.x = new WebAssembly.Instance(compiled, {
    plisp_host: {
      // No JS exception may unwind through wasm frames (§5): every answer is [:ok v] or [:error "msg"].
      call(inst, index, ptr, len) {
        let text;
        try {
          const b = mem().slice(ptr, ptr + len); // codec v1: a vector of one string
          if (b[0] !== 7 || b[3] !== 5) throw new Error('bad call');
          const h = m.hosts.get(inst);
          const fn = h?.fns[index];
          if (typeof fn !== 'function') throw new Error('no such host function');
          text = '[:ok ' + writeEdn(fn(...readEdn(dec.decode(b.subarray(6)), h.opts))) + ']';
          if (enc.encode(text).length > HOST_MAX) throw new Error('the answer is larger than 64 KB of EDN');
        } catch (e) {
          text = '[:error ' + ednStr(String(e?.message ?? e).slice(0, 1000)) + ']';
        }
        try { return answer(text); } catch { return -1; }
      },
      print(inst, ptr, len) {
        try {
          const text = dec.decode(mem().slice(ptr, ptr + len));
          const h = m.hosts.get(inst);
          if (h?.print) h.print(text);
          else console.log(text.replace(/\n$/, ''));
        } catch (e) {
          console.error(`p'lisp: the print callback threw: ${e?.message ?? e}`);
        }
      },
    },
  });
  m.x.exports.plisp_wasm_init();
  return m;
}

/**
 * A new p'lisp instance.
 * @param {object} [options]
 * @param {number} [options.steps] evaluation steps per call (0 or absent: no limit)
 * @param {number} [options.heapKb] heap cap in KB, up to 256 (0 or absent: no cap)
 * @param {(text: string) => void} [options.print] what println and friends print (default console.log)
 * @param {boolean} [options.bigint] integers always come out as BigInt
 * @param {boolean} [options.isolate] a module instance of its own, so another instance's crash cannot end it
 */
export async function open(options = {}) {
  const { steps = 0, heapKb = 0, print, bigint = false, isolate = false } = options;
  if (!Number.isInteger(steps) || steps < 0 || steps > 0xffffffff) throw new PlispError('error', 'steps must be a whole number below 2^32');
  // calc-core's meter holds every capped instance in a module to the calculator's own 256 KB budget, so a larger
  // cap would promise memory it cannot give (docs/design/plisp-wasm.md §16).
  if (typeof heapKb !== 'number' || !(heapKb >= 0) || heapKb > 256) throw new PlispError('error', 'heapKb must be a number from 0 (no cap) to 256');
  await load();
  let m;
  if (isolate) m = fresh();
  else {
    if (!current || current.dead) current = fresh();
    m = current;
  }
  let id;
  try {
    id = m.x.exports.plisp_wasm_open(steps, Math.floor(heapKb * 1024));
  } catch (e) {
    m.dead = true;
    throw new PlispError('panic', String(e?.message ?? e));
  }
  if (id === 0) throw new PlispError('nomem', 'too many open instances (about 60 at once)');
  const opts = { bigint };
  m.hosts.set(id, { fns: [], print, opts });

  const guard = (f) => {
    if (m.dead) throw new PlispError('panic', 'this instance stopped after an internal fault; open a new one');
    try {
      return f();
    } catch (e) {
      if (e instanceof PlispError) throw e;
      // A trap, or anything else that stopped wasm half way (a native stack overflow): the module's state is unknown.
      m.dead = true;
      throw new PlispError('panic', String(e?.message ?? e));
    }
  };

  const run = (src) => guard(() => {
    const s = enc.encode(src);
    const p = m.x.exports.plisp_wasm_alloc(s.length);
    m.mem().set(s, p);
    const st = m.x.exports.plisp_wasm_eval(id, p, s.length);
    m.x.exports.plisp_wasm_free(p, s.length);
    const at = m.x.exports.plisp_wasm_out_ptr();
    const out = dec.decode(m.mem().slice(at, at + m.x.exports.plisp_wasm_out_len()));
    if (st !== 0) throw new PlispError(STATUS[st] ?? 'error', out);
    return out;
  });

  let closed = false;
  const live = () => { if (closed) throw new PlispError('bad-handle', 'this instance is closed'); };

  return {
    /** Evaluate every form in src; the last value as JS. */
    eval(src) { live(); return readEdn(run(String(src)), opts); },
    /** Evaluate every form in src; the last value as EDN text, exact for every kind. */
    evalEdn(src) { live(); return run(String(src)); },
    /** Call a p'lisp function by name with JS arguments. */
    call(name, ...args) {
      live();
      if (!KW.test(name)) throw new PlispError('error', `not a function name: ${name}`);
      return readEdn(run(`(${name} ${args.map(writeEdn).join(' ')})`), opts);
    },
    /** Make fn callable from p'lisp as (ns/name ...). Arguments arrive as JS; a throw becomes a p'lisp error. */
    register(ns, name, fn) {
      live();
      if (!KW.test(ns) || !KW.test(name) || ns.includes('/') || name.includes('/')) throw new PlispError('error', `not a usable name: ${ns}/${name}`);
      if (typeof fn !== 'function') throw new PlispError('error', 'register needs a function');
      const h = m.hosts.get(id);
      const i = h.fns.push(fn) - 1;
      const prev = run('(ns-name *ns*)');
      run(`(ns ${ns}) (defn ${name} [& args] (let [[t v] (read-string (plisp.native/call :host ${i} '${ns}/${name} [(pr-str (vec args))]))] (if (= t :ok) v (throw (ex-info v {:host '${ns}/${name}}))))) (in-ns '${prev})`);
    },
    /** Steps the last call used. */
    get stepsUsed() { return m.dead ? 0 : m.x.exports.plisp_wasm_steps_used(id); },
    /** Heap bytes this instance holds now. */
    get heapBytes() { return m.dead ? 0 : m.x.exports.plisp_wasm_heap_in_use(id); },
    /** 'full' (the whole library) or, later, 'tiny'. */
    get profile() { return m.dead ? 'full' : m.x.exports.plisp_wasm_profile() === 1 ? 'full' : 'tiny'; },
    /** Free the instance. */
    close() {
      if (closed) return;
      closed = true;
      if (!m.dead) m.x.exports.plisp_wasm_close(id);
      m.hosts.delete(id);
    },
    /** @internal the trap test */
    _trap() { guard(() => m.x.exports.plisp_wasm_test_trap()); },
  };
}
