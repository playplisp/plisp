// The package's tests: node --test plisp-wasm/npm/test.mjs (after node plisp-wasm/build.mjs). Not published.
// They grew out of TB-20 (docs/plans/tracers/TB-20-wasm-js.md).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { open, PlispError, Exact, Keyword, readEdn, writeEdn } from './plisp.js';

const isErr = (status, re) => (e) => e instanceof PlispError && e.status === status && (!re || re.test(e.message));

test('values come back as JS', async () => {
  const p = await open();
  assert.equal(p.eval('(+ 1 2)'), 3);
  assert.deepEqual(p.eval('(map inc [1 2 3])'), [2, 3, 4]);
  assert.deepEqual(p.eval('{:total 19 :ok true :name "x" :none nil}'), { total: 19, ok: true, name: 'x', none: null });
  assert.equal(p.eval('9223372036854775807'), 9223372036854775807n);
  assert.equal(p.eval('(* 99999999999 99999999999 99999999999)'), 999999999970000000000299999999999n);
  assert.deepEqual(p.eval('#{1}'), new Set([1]));
  const third = p.eval('(/ 1 3)');
  assert.ok(third instanceof Exact);
  assert.equal(String(third), '1/3');
  assert.equal(p.eval('(+ 0.1 0.2)').toNumber(), 0.3);
  assert.equal(p.eval('"tab\\t\\"q\\" é"'), 'tab\t"q" é');
  assert.equal(p.evalEdn('(/ 1 3)'), '1/3');
  assert.equal(p.eval('(def x 40) (+ x 2)'), 42, 'every form runs');
  assert.equal(p.eval(''), null);
  assert.ok(p.eval('inc') instanceof Exact);
  assert.deepEqual(p.eval('(take 3 (range))'), [0, 1, 2]);
  const m = p.eval('{:a 1 "a" 2}');
  assert.ok(m instanceof Map, 'a keyword and a string key that would clash give a Map');
  p.close();
});

test('JS values go in', async () => {
  const p = await open();
  p.register('t', 'echo', (x) => x);
  assert.deepEqual(p.eval('(t/echo 5)'), 5);
  assert.equal(p.eval('(keyword? (first (keys (t/echo {:a 1}))))'), true);
  assert.equal(p.call('+', 1, 2, 3), 6);
  assert.equal(p.call('count', [1, 2, 3]), 3);
  assert.equal(p.call('str', 'a', null, 1.5), 'a1.5');
  assert.equal(p.call('get', { name: 'x' }, new Keyword('name')), 'x');
  assert.equal(p.call('ratio?', new Exact('1/3')), true);
  assert.equal(writeEdn(0.1), '0.1');
  assert.throws(() => writeEdn(NaN), isErr('error'));
  assert.deepEqual(readEdn('[1 :a "b" (2) #{} {:k nil}]'), [1, 'a', 'b', [2], new Set(), { k: null }]);
});

test('printed text reaches print', async () => {
  const out = [];
  const p = await open({ print: (s) => out.push(s) });
  p.eval('(println "hi") (prn :x)');
  assert.equal(out.join(''), 'hi\n:x\n');
});

test('host functions, with JS throws as p\'lisp errors', async () => {
  const p = await open();
  const prices = { A12: 7, B7: 12 };
  p.register('app', 'price', (sku) => prices[sku]);
  assert.deepEqual(p.eval('{:total (reduce + (map app/price ["A12" "B7"]))}'), { total: 19 });
  assert.equal(p.eval('*ns*') instanceof Object, true);
  assert.equal(p.evalEdn('(ns-name *ns*)'), 'user', 'register leaves the namespace alone');
  p.register('app', 'boom', () => { throw new Error('no stock'); });
  assert.throws(() => p.eval('(app/boom)'), isErr('error', /no stock/));
  assert.equal(p.eval('(try (app/boom) (catch :default e (ex-message e)))'), 'no stock');
  p.register('app', 'add', (a, b) => a + b);
  assert.equal(p.eval('(app/add 2 3)'), 5);
  const q = await open();
  assert.throws(() => q.eval('(app/add 2 3)'), isErr('error'), 'host functions belong to one instance');
});

test('the step budget stops a runaway loop, and the instance carries on', async () => {
  const p = await open({ steps: 200_000 });
  assert.throws(() => p.eval('(loop [] (recur))'), isErr('steps', /step budget/));
  assert.ok(p.stepsUsed >= 200_000 && p.stepsUsed < 200_000 + 512, `steps used ${p.stepsUsed}`);
  assert.equal(p.eval('(* 6 7)'), 42);
  assert.ok(p.stepsUsed < 1000, "counted every 256 steps, so a short call reads 0 or 256");
});

test('the heap cap stops a runaway allocation, and the instance carries on', async () => {
  const p = await open({ heapKb: 256 });
  assert.throws(() => p.eval('(loop [v [] i 0] (recur (conj v (str "item-" i)) (inc i)))'), isErr('nomem'));
  assert.equal(p.eval('(+ 1 1)'), 2);
  assert.ok(p.heapBytes > 0 && p.heapBytes < 256 * 1024);
});

test('a script reaches nothing it was not given', async () => {
  const p = await open();
  assert.throws(() => p.eval('(js/alert 1)'), isErr('error'));
  assert.throws(() => p.eval('(slurp "/etc/passwd")'), isErr('error'));
});

test('errors are PlispErrors with the reason', async () => {
  const p = await open();
  assert.throws(() => p.eval('(+ 1'), isErr('error'));
  assert.throws(() => p.eval('(nth [1] 5)'), isErr('error', /out of bounds/));
  assert.throws(() => p.eval('(throw (ex-info "bad" {}))'), isErr('error', /bad/));
  p.close();
  assert.throws(() => p.eval('1'), isErr('bad-handle'));
});

test('a fault ends the module instance; isolate keeps others safe; open works after', async () => {
  const safe = await open({ isolate: true });
  const a = await open();
  const b = await open();
  assert.throws(() => a._trap(), isErr('panic'));
  assert.throws(() => b.eval('(+ 1 1)'), isErr('panic'));
  assert.equal(safe.eval('(+ 1 1)'), 2);
  const c = await open();
  assert.equal(c.eval('(+ 1 2)'), 3);
});

test('profile and options', async () => {
  const p = await open({ bigint: true });
  assert.equal(p.profile, 'full');
  assert.equal(p.eval('7'), 7n);
  await assert.rejects(open({ steps: 2 ** 32 }), isErr('error'));
});

test('review fixes: host functions stay with their own instance across modules', async () => {
  const a = await open();
  a.register('h', 'who', () => 'A');
  const b = await open({ isolate: true });
  b.register('h', 'who', () => 'B');
  assert.equal(a.eval('(h/who)'), 'A');
  assert.equal(b.eval('(h/who)'), 'B');
  b.close();
  assert.equal(a.eval('(h/who)'), 'A');
});

test('review fixes: big host answers, throwing print, bad input', async () => {
  const p = await open({ isolate: true });
  p.register('h', 'big', () => 'y'.repeat(60000));
  assert.equal(p.eval('(count (str (h/big) (h/big)))'), 120000);
  p.register('h', 'huge', () => 'y'.repeat(70000));
  assert.throws(() => p.eval('(h/huge)'), isErr('error', /64 KB/));
  const q = await open({ print() { throw new Error('boom'); } });
  assert.equal(q.eval('(println "x") 1'), 1);
  assert.throws(() => p.call('inc 1) (def pwn 9) (inc', 2), isErr('error'));
  await assert.rejects(open({ heapKb: 'abc' }), isErr('error'));
  await assert.rejects(open({ heapKb: 257 }), isErr('error'));
});

test('review fixes: EDN edge cases', () => {
  const m = readEdn('{:a 1 "a" 2}');
  assert.ok(m instanceof Map && m.size === 2);
  assert.equal(readEdn('#{:a "a"}').size, 2);
  assert.deepEqual(readEdn('[\\( \\) \\" \\, \\a \\newline]'), ['(', ')', '"', ',', 'a', '\n']);
  const o = readEdn('{:__proto__ {:x 1}}');
  assert.equal(Object.getPrototypeOf(o), Object.prototype);
  assert.deepEqual(o.__proto__, { x: 1 });
  assert.equal(writeEdn(1.5e-25), '0.00000000000000000000000015');
  assert.equal(writeEdn(-2.5e-7), '-0.00000025');
  assert.throws(() => writeEdn(new Date()), isErr('error'));
  assert.throws(() => writeEdn(new Keyword('x) (evil')), isErr('error'));
  assert.throws(() => writeEdn(new Exact('1) (evil')), isErr('error'));
});

test('no cap means no memory limit', async () => {
  const p = await open();
  assert.equal(p.eval('(count (vec (range 50000)))'), 50000);
});

test('review fixes: a tiny decimal reaches p\'lisp exactly', async () => {
  const p = await open();
  assert.equal(p.call('str', 1.5e-25), '0.00000000000000000000000015');
});
