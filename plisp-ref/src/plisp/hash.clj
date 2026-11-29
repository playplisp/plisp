(ns plisp.hash
  "WS-PL's reference for the `hash` pure service (docs/design/clojure-apps.md §3.7, §6:
  `(hash/digest bytes)`; contract request docs/plans/contract-requests/WS-PL-14.md, answered and
  adopted here). Adopted byte for byte from WS-AP's double (apps/runner/doubles/plisp/hash.clj);
  only docstrings differ. Contract: apps/runner/CONTRACT.md §11.2.

  **This is a stand-in until DG-5, not the real hash.** The real `hash/digest` is CADR-0013's
  package hash, SHA-256 or BLAKE3 (D-013; `docs/design/clojure-apps.md` §13 lists it as open).
  This code uses FNV-1a (32-bit) in 8 lanes, which is short, exact and obviously neither
  candidate, so no test can pass by accident on the real one. Its output has the real one's
  shape (32 bytes). When DG-5 picks the hash, this file and its tests are replaced.
  **Rule for transcripts and tests:** never expect a value that comes from a digest (a seed made
  from `(:now cx)`, a name, a species). Set the seed in the model through the test harness
  (`[:harness/assoc-in [:seed] n]`), or compare with a value computed by calling
  `hash/digest` in the test itself. A test that must pin a digest value (only this file's own
  tests) is re-blessed when DG-5 lands the real hash.")

(def fnv-offset
  "FNV-1a 32-bit offset basis."
  2166136261)

(def fnv-prime
  "FNV-1a 32-bit prime."
  16777619)

(def digest-length
  "Bytes in a digest: 32, as SHA-256 and BLAKE3 (default output) give."
  32)

(defn digest
  "(digest bytes) -> a vector of 32 integers, each 0..255.

  What `bytes` may be (CONTRACT.md §11.2):
  - a string: its UTF-8 bytes (a lone surrogate is \"?\", 0x3F, as Java's encoder gives);
  - an integer n (a BigInt too) with 0 <= n <= 2^63 - 1 (for example `(:now cx)`): its 8 bytes, big-endian;
  - a vector (or other sequential collection) of integers, each 0..255: those bytes.
  Anything else (a negative integer, a ratio, a map, a byte outside 0..255) throws
  (ex-info .. {:type :hash/bad-input}).

  The stand-in's function: for lane i = 0..7, h_i := FNV-1a-32 over the bytes followed by the one
  byte i (h := fnv-offset; for each byte b: h := ((h XOR b) * fnv-prime) mod 2^32). The digest
  is h_0 .. h_7, each as 4 bytes big-endian.
  Examples: (digest \"\") starts [5 12 93 31 4 12 91 140]; (digest 0) starts [200 229 129 255]."
  [bytes]
  (let [bad (fn [] (throw (ex-info "hash/digest: bad input" {:type :hash/bad-input})))
        utf8 (fn [^String str]
               (loop [cs (map int (seq str)) out []]
                 (if-let [[c & more] (seq cs)]
                   (let [hi? (<= 0xD800 c 0xDBFF)
                         lo (when (and hi? (seq more)) (first more))
                         pair? (and lo (<= 0xDC00 lo 0xDFFF))
                         cp (if pair?
                              (+ 0x10000 (bit-shift-left (- c 0xD800) 10) (- lo 0xDC00))
                              c)
                         rest-cs (if pair? (rest more) more)]
                     (recur rest-cs
                            (into out
                                  (cond
                                    (<= 0xD800 cp 0xDFFF) [0x3F] ; lone surrogate: Java's encoder gives \"?\"
                                    (< cp 0x80) [cp]
                                    (< cp 0x800) [(bit-or 0xC0 (bit-shift-right cp 6))
                                                  (bit-or 0x80 (bit-and cp 0x3F))]
                                    (< cp 0x10000) [(bit-or 0xE0 (bit-shift-right cp 12))
                                                    (bit-or 0x80 (bit-and (bit-shift-right cp 6) 0x3F))
                                                    (bit-or 0x80 (bit-and cp 0x3F))]
                                    :else [(bit-or 0xF0 (bit-shift-right cp 18))
                                           (bit-or 0x80 (bit-and (bit-shift-right cp 12) 0x3F))
                                           (bit-or 0x80 (bit-and (bit-shift-right cp 6) 0x3F))
                                           (bit-or 0x80 (bit-and cp 0x3F))]))))
                   out)))
        bs (cond
             (string? bytes) (utf8 bytes)
             (integer? bytes) (if (<= 0 bytes 9223372036854775807)
                                (mapv #(bit-and 0xFF (bit-shift-right (long bytes) %))
                                      [56 48 40 32 24 16 8 0])
                                (bad))
             (sequential? bytes) (if (every? #(and (integer? %) (<= 0 % 255)) bytes)
                                   (mapv long bytes)
                                   (bad))
             :else (bad))
        fnv (fn [coll]
              (reduce (fn [h b] (bit-and (* (bit-xor h b) fnv-prime) 0xFFFFFFFF))
                      fnv-offset coll))]
    (vec (mapcat (fn [i]
                   (let [h (fnv (conj bs i))]
                     (mapv #(bit-and 0xFF (bit-shift-right h %)) [24 16 8 0])))
                 (range 8)))))
