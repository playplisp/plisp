// plisp: p'lisp as a sandboxed wasm runtime. MIT. https://playplisp.com

/** A p'lisp value as JS: nil is null, keywords are strings, vectors and lists are arrays, sets are Sets, maps are
 * objects (or a Map when a key is not a keyword or string), and big integers are BigInt. */
export type Value = null | boolean | number | bigint | string | Value[] | Set<Value> | Map<Value, Value>
  | { [key: string]: Value } | Exact | Sym | Keyword;

export interface Options {
  /** Evaluation steps per call; 0 or absent means no limit. */
  steps?: number;
  /** Heap cap in KB, up to 256 in 0.1; 0 or absent means no cap. Capped instances in one module share that 256 KB. */
  heapKb?: number;
  /** What println and friends print. Default: console.log. */
  print?: (text: string) => void;
  /** Integers always come out as BigInt. */
  bigint?: boolean;
  /** A module instance of its own, so another instance's internal fault cannot end this one. */
  isolate?: boolean;
}

export interface Plisp {
  /** Evaluate every form in src; the last value as JS. Throws PlispError. */
  eval(src: string): Value;
  /** Evaluate every form in src; the last value as EDN text. Throws PlispError. */
  evalEdn(src: string): string;
  /** Call a p'lisp function by name, such as 'my.ns/f', with JS arguments. */
  call(name: string, ...args: unknown[]): Value;
  /** Make fn callable from p'lisp as (ns/name ...). A throw becomes a p'lisp error. */
  register(ns: string, name: string, fn: (...args: Value[]) => unknown): void;
  /** Steps the last call used, counted every 256 steps. */
  readonly stepsUsed: number;
  readonly heapBytes: number;
  readonly profile: 'full' | 'tiny';
  close(): void;
}

export class PlispError extends Error {
  constructor(status: string, message: string);
  readonly status: 'error' | 'steps' | 'nomem' | 'interrupted' | 'bad-handle' | 'panic';
}
/** A ratio, decimal or other value with no exact JS type, as its EDN text. */
export class Exact {
  constructor(edn: string);
  readonly edn: string;
  toNumber(): number;
  toString(): string;
  toJSON(): string;
}
export class Sym {
  constructor(name: string);
  readonly name: string;
}
export class Keyword {
  constructor(name: string);
  readonly name: string;
}

export function load(source?: string | URL | ArrayBuffer | Uint8Array | Response | WebAssembly.Module): Promise<WebAssembly.Module>;
export function open(options?: Options): Promise<Plisp>;
export function readEdn(text: string, options?: { bigint?: boolean }): Value;
export function writeEdn(value: unknown): string;
