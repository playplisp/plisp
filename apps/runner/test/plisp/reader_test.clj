(ns plisp.reader-test
  "APR2-T0 red tests for APR2-T2: the `reader/tokens` double (apps/calc/CONTRACT.md §5). Sources:
  docs/CONTRACTS.md §17.2 (strings, keywords, qualified symbols, maps, sets, quote, comments, the
  rejected dispatch), §14.1 and §14.9 #6 (ratios, decimals, exponents, `@` ends a token), §1
  (commas are whitespace)."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.reader :as reader]))

(defn- toks
  "[kind start end] triples, so the expectations stay short."
  [src]
  (let [ts (partition 2 (reader/tokens src))
        n  (.codePointCount ^String src 0 (count src))]
    (mapv (fn [[kind start] end] [kind start end]) ts (concat (map second (rest ts)) [n]))))

(deftest a-list-of-numbers
  (is (= [[:open 0 1] [:symbol 1 2] [:space 2 3] [:number 3 4] [:space 4 5] [:number 5 6]
          [:close 6 7]]
         (toks "(+ 1 2)"))))

(deftest the-empty-string-has-no-tokens
  (is (= [] (toks ""))))

(deftest a-string-is-one-token-and-hides-its-parens
  ;; §17.2: escapes \" \\ \n \t; a paren inside a string is not a paren (§17.8, T22).
  (is (= [[:open 0 1] [:symbol 1 4] [:space 4 5] [:string 5 11] [:close 11 12]]
         (toks "(str \"a\\\"(\")"))))

(deftest an-unterminated-string-runs-to-the-end
  (is (= [[:open 0 1] [:symbol 1 4] [:space 4 5] [:unterminated-string 5 8]]
         (toks "(str \"ab"))))

(deftest a-comment-stops-before-the-newline
  ;; §17.2: `;` to the end of the line.
  (is (= [[:number 0 1] [:space 1 2] [:comment 2 7] [:space 7 8] [:number 8 9]]
         (toks "1 ; c (\n2"))))

(deftest numbers-signs-ratios-decimals-exponents
  ;; §14.1: `-2.49`, `3/4`, `6.022E23`, `1E-3`, `+5` are number literals; a lone `-` is a symbol.
  (is (= [[:number 0 5] [:space 5 6] [:number 6 9] [:space 9 10] [:number 10 18] [:space 18 19]
          [:number 19 23] [:space 23 24] [:number 24 26] [:space 26 27] [:symbol 27 28]
          [:space 28 29] [:symbol 29 30]]
         (toks "-2.49 3/4 6.022E23 1E-3 +5 - x"))))

(deftest keywords-and-qualified-symbols
  ;; §17.2: `:a`, `:ns/b`, `a/b`; `/` alone is the division symbol.
  (is (= [[:keyword 0 2] [:space 2 3] [:keyword 3 8] [:space 8 9] [:symbol 9 12] [:space 12 13]
          [:symbol 13 14]]
         (toks ":a :ns/b a/b /"))))

(deftest sets-maps-vectors-and-commas
  ;; §17.2 `#{…}` and `{…}`; §1 commas separate like whitespace.
  (is (= [[:open-set 0 2] [:number 2 3] [:close-map 3 4] [:space 4 5] [:open-map 5 6]
          [:keyword 6 8] [:space 8 9] [:number 9 10] [:close-map 10 11] [:space 11 12]
          [:open-vector 12 13] [:number 13 14] [:close-vector 14 15]]
         (toks "#{1} {:a 1} [2]")))
  (is (= [[:open-vector 0 1] [:number 1 2] [:space 2 3] [:number 3 4] [:close-vector 4 5]]
         (toks "[1,2]"))))

(deftest quote-and-deref-are-their-own-tokens
  ;; §17.2 quote; §14.9 #6: `@` ends a token, so `5@m` is `5 @m`.
  (is (= [[:quote 0 1] [:open 1 2] [:number 2 3] [:close 3 4] [:space 4 5] [:deref 5 6]
          [:symbol 6 7] [:space 7 8] [:number 8 9] [:deref 9 10] [:symbol 10 11]]
         (toks "'(1) @m 5@m"))))

(deftest rejected-syntax-lexes-as-invalid-and-never-throws
  ;; §17.2: every `#` dispatch but `#{`, `\` outside a string, `^ ~` backtick are read errors.
  (is (= [[:invalid 0 1] [:open 1 2] [:invalid 2 3] [:symbol 3 4] [:space 4 5] [:invalid 5 6]
          [:invalid 6 7] [:invalid 7 8]]
         (toks "#(\\a ^~`"))))

(deftest quote-and-hash-inside-a-word-and-the-literals
  ;; §17.2: a `'` inside a symbol (`+'`) is unchanged; nil, true, false lex as :symbol (CONTRACT §5).
  (is (= [[:symbol 0 2] [:space 2 3] [:symbol 3 5] [:space 5 6] [:symbol 6 9]]
         (toks "+' a# nil"))))

(deftest offsets-are-characters-and-the-tokens-tile-the-text
  ;; The keycap glyph × is one char; offsets are char indices like the editor's cursor.
  (is (= [[:open 0 1] [:symbol 1 2] [:space 2 3] [:number 3 4] [:close 4 5]] (toks "(× 2)")))
  (doseq [src ["(+ 1 (* 2 3))" "(str \"a b\" ; c\n 1)" "#{:a} [1 2] {:b 3/4}" "((( 1 2" "\"\\"]]
    (let [starts (map second (partition 2 (reader/tokens src)))]
      (is (= 0 (first starts)) src)
      (is (apply < (concat starts [(count src)])) src))))

;; APR2-T2 additions.

(deftest words-end-where-calc-core-is-delim-ends-them
  ;; reader.rs `is_delim`: `\ ^ ~` backtick do not end a word that has started (`a\b` is one bad
  ;; token); they are :invalid only at a token start. Vertical tab is not whitespace (`is_sep`).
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
  (let [ts (reader/tokens src)]
    (and (vector? ts)
         (if (= "" src)
           (= [] ts)
           (and (even? (count ts))
                (every? keyword? (take-nth 2 ts))
                (= 0 (second ts))
                (apply < (concat (take-nth 2 (rest ts)) [(count src)])))))))

(deftest tokens-tile-any-device-string-and-never-throw
  (let [r (tc/quick-check 5000 (prop/for-all [src gen-src] (tiles? src)) :seed 20261120)]
    (is (:pass? r) (pr-str (:shrunk r)))))
