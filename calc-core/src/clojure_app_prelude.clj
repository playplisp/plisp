;; The Clojure app host's prelude (CADR-0066; PCR1 B4). Loaded into every app's environment before
;; the app's own files. It holds what apps use that the evaluator does not have yet, written in the
;; evaluator's own subset. Each part goes when WS-RT or the pure services provide it natively.

(ns plisp.host
  "Host helpers. Not an app API: apps never require this namespace.")

(def two32 4294967296)

(defn bxor32
  "(bxor32 a b) -> a XOR b on the low 32 bits of two non-negative integers."
  [a b]
  ;; `long`: `mod` of a BigInt is a BigInt, and the bit operations take longs only.
  (bit-xor (long (mod a two32)) (long (mod b two32))))

(ns plisp.rand
  "The `rand` pure service (docs/design/clojure-apps.md §3.7): xorshift32, the same numbers as
  plisp-ref/src/plisp/rand.clj (CONTRACT.md §11.1).")

(def mask 4294967295)

(defn next
  "(next seed) -> [n seed']."
  [seed]
  (let [x0 (mod seed plisp.host/two32)
        x0 (if (zero? x0) 2654435769 x0)
        x1 (plisp.host/bxor32 x0 (mod (* x0 8192) plisp.host/two32))
        x2 (plisp.host/bxor32 x1 (quot x1 131072))
        x3 (plisp.host/bxor32 x2 (mod (* x2 32) plisp.host/two32))]
    [x3 x3]))

(defn int
  "(int seed bound) -> [n seed'], n uniform in 0 .. bound - 1."
  [seed bound]
  (let [limit (- mask (rem mask bound))]
    (loop [s seed]
      (let [[x s2] (plisp.rand/next s)
            u (dec x)]
        (if (< u limit)
          [(rem u bound) s2]
          (recur s2))))))

(ns plisp.hash
  "The `hash` pure service's stand-in until DG-5: FNV-1a in 8 lanes, as
  plisp-ref/src/plisp/hash.clj, for integers and byte vectors (strings come later).")

(defn fnv
  "FNV-1a 32 over a sequence of bytes."
  [bs]
  (reduce (fn [h b] (mod (* (plisp.host/bxor32 h b) 16777619) plisp.host/two32))
          2166136261
          bs))

(defn digest
  "(digest bytes) -> 32 integers 0..255. `bytes` is a non-negative integer (its 8 bytes,
  big-endian) or a vector of bytes."
  [bytes]
  (let [bs (if (vector? bytes)
             bytes
             (mapv (fn [d] (mod (quot bytes d) 256))
                   [72057594037927936 281474976710656 1099511627776 4294967296
                    16777216 65536 256 1]))]
    (reduce (fn [out i]
              (let [h (fnv (conj bs i))]
                (conj out (quot h 16777216) (mod (quot h 65536) 256)
                      (mod (quot h 256) 256) (mod h 256))))
            []
            (range 8))))

(ns plisp.app
  "`defapp` is read by the host (it is not a function): `(defapp name manifest & handlers)`
  becomes `(def name (merge manifest (hash-map handlers...)))`. This var only lets
  `(:require [plisp.app :refer [defapp]])` resolve.")

(def defapp nil)
