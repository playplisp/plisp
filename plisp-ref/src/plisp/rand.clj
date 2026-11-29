(ns plisp.rand
  "WS-PL's reference for the `rand` pure service (docs/design/clojure-apps.md §3.7, §6:
  `(rand/next seed)` -> `[n seed']`, `(rand/int seed bound)` -> `[n seed']`, \"wrapping 32-bit
  math\"; contract request docs/plans/contract-requests/WS-PL-14.md, answered and adopted here).
  Adopted byte for byte from WS-AP's double (apps/runner/doubles/plisp/rand.clj); only
  docstrings differ. Contract: apps/runner/CONTRACT.md §11.1.

  The generator is Marsaglia's xorshift32 (\"Xorshift RNGs\", J. Stat. Softw. 8(14), 2003, the
  (13, 17, 5) triple). Every value is a non-negative integer below 2^32; no step ever makes a
  number of 33 bits or more, so the Rust service needs no bignum and p'lisp's exact integers
  give the same result (`docs/design/clojure-apps.md` §8.3 rule 3)."
  (:refer-clojure :exclude [next int]))

(def mask
  "2^32 - 1. Every seed is first reduced to its low 32 bits with `bit-and mask`."
  0xFFFFFFFF)

(def zero-seed
  "The seed used in place of 0 (0 is xorshift32's fixed point): 0x9E3779B9, the 32-bit golden
  ratio."
  0x9E3779B9)

(defn next
  "(next seed) -> [n seed']. `seed` is any integer (anything else throws {:type :rand/bad-seed}; a BigInt, or a negative one, is reduced to its
  low 32 bits, two's complement). Rule (CONTRACT.md §11.1):
  1. x := (bit-and seed mask); if x = 0 then x := zero-seed.
  2. x := x XOR ((x << 13) AND mask); x := x XOR (x >>> 17); x := x XOR ((x << 5) AND mask).
  3. Return [x x]: the drawn number is the new state, an integer in 1 .. 2^32 - 1.
  Example: (next 2463534242) = [723471715 723471715] (Marsaglia's own first value);
  (next 1) = [270369 270369]."
  [seed]
  (when-not (integer? seed)
    (throw (ex-info "rand/next: seed must be an integer" {:type :rand/bad-seed :seed seed})))
  (let [x0 (long (mod seed 4294967296))
        x0 (if (zero? x0) zero-seed x0)
        x1 (bit-xor x0 (bit-and (bit-shift-left x0 13) mask))
        x2 (bit-xor x1 (unsigned-bit-shift-right x1 17))
        x3 (bit-xor x2 (bit-and (bit-shift-left x2 5) mask))]
    [x3 x3]))

(defn int
  "(int seed bound) -> [n seed']: n uniform in 0 .. bound - 1, with no modulo bias.
  `bound` is an integer, 1 <= bound <= 2^32 - 1; any other bound throws
  (ex-info .. {:type :rand/bad-bound}). Rule (CONTRACT.md §11.1):
  range := 2^32 - 1 (the count of values `next` can draw); limit := range - (range mod bound).
  Loop from s := seed: [x s'] := (next s); u := x - 1 (so u is in 0 .. range - 1);
  if u < limit return [(mod u bound) s'], else s := s' and draw again.
  Examples: (int 1 3) = [2 270369]; (int 42 10) = [1 11355432]; (int 7 1) = [0 1892583]."
  [seed bound]
  (when-not (integer? seed)
    (throw (ex-info "rand/int: seed must be an integer" {:type :rand/bad-seed :seed seed})))
  (when-not (and (integer? bound) (<= 1 bound mask))
    (throw (ex-info "rand/int: bound must be an integer in 1 .. 2^32 - 1"
                    {:type :rand/bad-bound :bound bound})))
  (let [bound (long bound)
        limit (- mask (rem mask bound))]
    (loop [s seed]
      (let [[x s'] (next s)
            u (dec x)]
        (if (< u limit)
          [(rem u bound) s']
          (recur s'))))))
