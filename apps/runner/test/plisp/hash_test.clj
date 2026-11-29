(ns plisp.hash-test
  "CRT1-T0 red tests for CRT1-T1: the `hash` double (apps/runner/CONTRACT.md §11.2). The values
  pin the DOUBLE (FNV-1a in 8 lanes), not the real hash/digest: these tests are re-blessed when
  WS-PL lands the real reference (SHA-256 or BLAKE3, D-013). No app test may pin a digest."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.hash :as hash]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(deftest the-empty-string
  (is (= [5 12 93 31 4 12 91 140 7 12 96 69 6 12 94 178 1 12 86 211 0 12 85 64 3 12 89 249 2 12 88 102]
         (hash/digest ""))))

(deftest a-string-is-its-utf-8-bytes
  (is (= [106 51 220 81 105 51 218 190 104 51 217 43 103 51 215 152
          110 51 226 157 109 51 225 10 108 51 223 119 107 51 221 228]
         (hash/digest "abc")))
  (is (= (hash/digest "abc") (hash/digest [97 98 99])))
  (is (= (hash/digest "é") (hash/digest [195 169]))))

(deftest a-lone-surrogate-is-a-question-mark
  ;; CRT1-T8: as Java's UTF-8 encoder, not WTF-8 (a lone surrogate is "?", 0x3F).
  (is (= (hash/digest "?") (hash/digest (str (char 0xD800)))))
  (is (= (hash/digest "a?b") (hash/digest (str "a" (char 0xDC00) "b"))))
  (is (= (hash/digest "a?") (hash/digest (str "a" (char 0xD800)))) "a high surrogate at the end")
  (is (= (hash/digest (mapv #(bit-and 0xFF %) (.getBytes (str "x" (char 0xDFFF) "y") "UTF-8")))
         (hash/digest (str "x" (char 0xDFFF) "y"))) "matches Java's encoder")
  (is (= (hash/digest [240 159 152 128]) (hash/digest "\uD83D\uDE00")) "a pair is still one code point"))

(deftest bigint-input-works
  (is (= (hash/digest 1000) (hash/digest 1000N)))
  (is (= (hash/digest 9223372036854775807) (hash/digest 9223372036854775807N)))
  (is (= (hash/digest [1 2 3]) (hash/digest [1N 2N 3N])))
  (is (thrown? Exception (hash/digest 9223372036854775808N))))

(deftest an-integer-is-8-bytes-big-endian
  (is (= [200 229 129 255] (subvec (hash/digest 0) 0 4)))
  (is (= (hash/digest 0) (hash/digest [0 0 0 0 0 0 0 0])))
  (is (= (hash/digest 1000) (hash/digest [0 0 0 0 0 0 3 232]))))

(deftest a-byte-vector
  (is (= [83 52 162 49] (subvec (hash/digest [1 2 3]) 0 4))))

(deftest bad-input-throws
  (doseq [x [-1 1/2 {:a 1} [256] [-1] :k nil]]
    (is (= :hash/bad-input
           (try (hash/digest x) nil (catch clojure.lang.ExceptionInfo e (or (:type (ex-data e)) (throw e))))))))

(deftest a-digest-is-32-bytes
  (is (passes? (tc/quick-check 200
                (prop/for-all [x (gen/one-of [gen/string (gen/vector (gen/choose 0 255))
                                              (gen/large-integer* {:min 0})])]
                  (let [d (hash/digest x)]
                    (and (vector? d) (= 32 (count d)) (every? #(<= 0 % 255) d)
                         (= d (hash/digest x)))))))))
