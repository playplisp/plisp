(ns plisp.rand-test
  "CRT1-T0 red tests for CRT1-T1: the `rand` double (apps/runner/CONTRACT.md §11.1). The values
  are xorshift32 (13, 17, 5), computed from the rule in the stub's docstrings; 723471715 is the
  first value in Marsaglia's paper (seed 2463534242)."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.rand :as rand]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(deftest marsaglia-s-example
  (is (= [723471715 723471715] (rand/next 2463534242))))

(deftest a-sequence-from-seed-1
  (is (= [270369 67634689 2647435461 307599695 2398689233]
         (->> (iterate (comp second rand/next) 1) rest (take 5) vec))))

(deftest zero-and-wide-seeds-are-reduced
  ;; Seed 0 becomes zero-seed; any integer is first reduced to its low 32 bits.
  (is (= [1359758873 1359758873] (rand/next 0)))
  (is (= (rand/next 0) (rand/next 4294967296)))
  (is (= [253983 253983] (rand/next -1)))
  (is (= (rand/next 1) (rand/next 4294967297))))

(deftest bigint-seeds-and-bounds-work
  ;; CRT1-T8: (rand/next 5N) used to throw; a BigInt seed is reduced to its low 32 bits.
  (is (= (rand/next 5) (rand/next 5N)))
  (is (= (rand/next 1) (rand/next (+ 4294967296N 1))))
  (is (= (rand/next -1) (rand/next -1N)))
  (is (= (rand/next 1) (rand/next 18446744073709551617N)) "2^64 + 1")
  (is (= (rand/int 42 10) (rand/int 42N 10N))))

(deftest a-non-integer-seed-throws
  (doseq [bad [3/2 1.5 "1" nil :a]]
    (is (thrown? Exception (rand/next bad)) (pr-str bad))
    (is (thrown? Exception (rand/int bad 3)) (pr-str bad)))
  (is (thrown? Exception (rand/int 1 1.5)))
  (is (thrown? Exception (rand/int 1 3/2))))

(deftest int-examples
  (is (= [2 270369] (rand/int 1 3)))
  (is (= [2 270369] (rand/int 1 6)))
  (is (= [1 11355432] (rand/int 42 10)))
  (is (= [0 1892583] (rand/int 7 1)))
  (is (= [1 2 0 1 1 2 2 1 0 0]
         (->> (iterate (fn [[_ s]] (rand/int s 3)) [nil 12345]) rest (take 10) (mapv first)))))

(deftest a-bad-bound-throws
  (doseq [b [0 -1 4294967296 1.5 nil]]
    (is (= :rand/bad-bound
           (try (rand/int 1 b) nil (catch clojure.lang.ExceptionInfo e (or (:type (ex-data e)) (throw e))))))))

(deftest the-same-seed-gives-the-same-sequence
  (is (passes? (tc/quick-check 200
                (prop/for-all [s gen/large-integer]
                  (= (take 20 (iterate (comp second rand/next) s))
                     (take 20 (iterate (comp second rand/next) s))))))))

(deftest next-stays-in-32-bits
  (is (passes? (tc/quick-check 300
                (prop/for-all [s gen/large-integer]
                  (let [[n s'] (rand/next s)] (and (= n s') (<= 1 n 4294967295))))))))

(deftest int-is-within-its-bound
  (is (passes? (tc/quick-check 300
                (prop/for-all [s gen/large-integer
                               b (gen/one-of [(gen/choose 1 10) (gen/choose 1 4294967295)])]
                  (let [[n s'] (rand/int s b)]
                    (and (integer? n) (<= 0 n (dec b)) (<= 1 s' 4294967295))))))))
