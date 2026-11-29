(ns plisp.reader-test
  "Ported from WS-AP's apps/runner/test/plisp/reader_test.clj: the `reader/tokens` reference
  (apps/calc/CONTRACT.md §5). Sources: docs/CONTRACTS.md §17.2, §14.1 and §14.9 #6, §1."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.reader :as reader]))

(defn- maps
  "The tokens as `{:kind :start :end}` maps, so the expectations can say where each ends."
  [src]
  (let [ts (partition 2 (reader/tokens src))]
    (mapv (fn [[k s] e] {:kind k :start s :end e})
          ts
          (concat (map second (rest ts)) [(.codePointCount ^String src 0 (count src))]))))

(defn- toks
  "[kind start end] triples, so the expectations stay short."
  [src]
  (mapv (juxt :kind :start :end) (maps src)))

(deftest a-list-of-numbers
  (is (= [[:open 0 1] [:symbol 1 2] [:space 2 3] [:number 3 4] [:space 4 5] [:number 5 6]
          [:close 6 7]]
         (toks "(+ 1 2)"))))

(deftest the-empty-string-has-no-tokens
  (is (= [] (toks ""))))

(deftest a-string-is-one-token-and-hides-its-parens
  (is (= [[:open 0 1] [:symbol 1 4] [:space 4 5] [:string 5 11] [:close 11 12]]
         (toks "(str \"a\\\"(\")"))))

(deftest an-unterminated-string-runs-to-the-end
  (is (= [[:open 0 1] [:symbol 1 4] [:space 4 5] [:unterminated-string 5 8]]
         (toks "(str \"ab"))))

(deftest a-comment-stops-before-the-newline
  (is (= [[:number 0 1] [:space 1 2] [:comment 2 7] [:space 7 8] [:number 8 9]]
         (toks "1 ; c (\n2"))))

(deftest numbers-signs-ratios-decimals-exponents
  (is (= [[:number 0 5] [:space 5 6] [:number 6 9] [:space 9 10] [:number 10 18] [:space 18 19]
          [:number 19 23] [:space 23 24] [:number 24 26] [:space 26 27] [:symbol 27 28]
          [:space 28 29] [:symbol 29 30]]
         (toks "-2.49 3/4 6.022E23 1E-3 +5 - x"))))

(deftest keywords-and-qualified-symbols
  (is (= [[:keyword 0 2] [:space 2 3] [:keyword 3 8] [:space 8 9] [:symbol 9 12] [:space 12 13]
          [:symbol 13 14]]
         (toks ":a :ns/b a/b /"))))

(deftest sets-maps-vectors-and-commas
  (is (= [[:open-set 0 2] [:number 2 3] [:close-map 3 4] [:space 4 5] [:open-map 5 6]
          [:keyword 6 8] [:space 8 9] [:number 9 10] [:close-map 10 11] [:space 11 12]
          [:open-vector 12 13] [:number 13 14] [:close-vector 14 15]]
         (toks "#{1} {:a 1} [2]")))
  (is (= [[:open-vector 0 1] [:number 1 2] [:space 2 3] [:number 3 4] [:close-vector 4 5]]
         (toks "[1,2]"))))

(deftest quote-and-deref-are-their-own-tokens
  (is (= [[:quote 0 1] [:open 1 2] [:number 2 3] [:close 3 4] [:space 4 5] [:deref 5 6]
          [:symbol 6 7] [:space 7 8] [:number 8 9] [:deref 9 10] [:symbol 10 11]]
         (toks "'(1) @m 5@m"))))

(deftest rejected-syntax-lexes-as-invalid-and-never-throws
  (is (= [[:invalid 0 1] [:open 1 2] [:invalid 2 3] [:symbol 3 4] [:space 4 5] [:invalid 5 6]
          [:invalid 6 7] [:invalid 7 8]]
         (toks "#(\\a ^~`"))))

(deftest quote-and-hash-inside-a-word-and-the-literals
  (is (= [[:symbol 0 2] [:space 2 3] [:symbol 3 5] [:space 5 6] [:symbol 6 9]]
         (toks "+' a# nil"))))

(deftest offsets-are-characters-and-the-tokens-tile-the-text
  (is (= [[:open 0 1] [:symbol 1 2] [:space 2 3] [:number 3 4] [:close 4 5]] (toks "(× 2)")))
  (doseq [src ["(+ 1 (* 2 3))" "(str \"a b\" ; c\n 1)" "#{:a} [1 2] {:b 3/4}" "((( 1 2" "\"\\"]]
    (let [ts (maps src)]
      (is (= 0 (:start (first ts))) src)
      (is (= (count src) (:end (peek ts))) src)
      (is (every? (fn [[a b]] (= (:end a) (:start b))) (partition 2 1 ts)) src))))

(deftest words-end-where-calc-core-is-delim-ends-them
  (is (= [[:symbol 0 3] [:space 3 4] [:symbol 4 7] [:space 7 8] [:invalid 8 9] [:symbol 9 10]]
         (toks "a\\b a^b ^b")))
  (is (= [[:symbol 0 3]] (toks "a\u000bb")))
  (is (= [[:number 0 2] [:space 2 3] [:number 3 5] [:space 5 6] [:keyword 6 9] [:space 9 10]
          [:symbol 10 12] [:space 12 13] [:symbol 13 15]]
         (toks "3/ 1E ::a .5 -x")))
  (is (= [[:symbol 0 1] [:string 1 4] [:comment 4 6]] (toks "a\"b\";c")))
  (is (= [[:string 0 4]] (toks "\"\\q\""))))

(deftest offsets-are-code-points-outside-the-bmp
  (is (= [[:open 0 1] [:symbol 1 2] [:close 2 3]] (toks "(\uD83D\uDE00)"))))

(def ^:private device-alphabet
  (vec "0123456789abcxyzAEZ()[]{}#\";'@\\./-+ \n"))

(def ^:private gen-src
  (gen/fmap #(apply str %) (gen/vector (gen/elements device-alphabet) 0 40)))

(defn- tiles? [src]
  (let [ts (maps src)]
    (and (vector? ts)
         (if (= "" src)
           (= [] ts)
           (and (= 0 (:start (first ts)))
                (= (count src) (:end (peek ts)))
                (every? #(< (:start %) (:end %)) ts)
                (every? (fn [[a b]] (= (:end a) (:start b))) (partition 2 1 ts)))))))

(deftest tokens-tile-any-device-string-and-never-throw
  (let [r (tc/quick-check 5000 (prop/for-all [src gen-src] (tiles? src)) :seed 20261120)]
    (is (:pass? r) (pr-str (:shrunk r)))))
