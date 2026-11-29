(ns plisp.reader-rules-test
  "One test per reader rule decided in docs/plans/contract-requests/WS-PL-5.md (its six
  questions). The expectations are the behaviour of the adopted code."
  (:require [clojure.test :refer [deftest is]]
            [plisp.reader :as reader]))

(defn- maps
  "The tokens as `{:kind :start :end}` maps, so the expectations can say where each ends."
  [src]
  (let [ts (partition 2 (reader/tokens src))]
    (mapv (fn [[k s] e] {:kind k :start s :end e})
          ts
          (concat (map second (rest ts)) [(.codePointCount ^String src 0 (count src))]))))

(defn- toks [src]
  (mapv (juxt :kind :start :end) (maps src)))

;; Rules 1-3 are decided in WS-PL-5. Rules 4-6 are the double's current behaviour, kept, not
;; yet decided.

(deftest rule-1-a-backslash-inside-a-word-does-not-end-it
  ;; Rust's word rule: `a\b` is one token; `\` is :invalid only where a token starts.
  (is (= [[:symbol 0 3]] (toks "a\\b")))
  (is (= [[:invalid 0 1] [:symbol 1 2]] (toks "\\b"))))

(deftest rule-1-caret-tilde-backtick-in-a-word-and-at-a-token-start
  (doseq [[ch s] [["^" "a^b"] ["~" "a~b"] ["`" "a`b"]]]
    (is (= [[:symbol 0 3]] (toks s)) (str "inside a word: " ch)))
  (doseq [ch ["^" "~" "`"]]
    (is (= [[:invalid 0 1] [:symbol 1 2]] (toks (str ch "b"))) (str "at a token start: " ch))))

(deftest rule-2-nil-true-false-are-symbols-and-there-is-no-literal-kind
  (is (= [[:symbol 0 3] [:space 3 4] [:symbol 4 8] [:space 8 9] [:symbol 9 14]]
         (toks "nil true false")))
  (is (not-any? #{:literal} (reader/tokens "nil true false"))))

(deftest rule-3-offsets-are-code-points-past-the-bmp
  ;; U+1F600 is two UTF-16 chars and one code point; `x` after it starts at 1, not 2.
  (is (= [[:symbol 0 1] [:space 1 2] [:symbol 2 3]] (toks "😀 x")))
  (is (= [[:symbol 0 2]] (toks "😀😀"))))

(deftest rule-4-vertical-tab-is-a-word-character
  ;; Rule 4: current behaviour, not yet decided.
  (is (= [[:symbol 0 3]] (toks "a\u000bb")))
  (is (= [[:symbol 0 1]] (toks "\u000b"))))

(deftest rule-4-non-ascii-space-is-a-word-char-and-comma-is-space
  ;; Rule 4: current behaviour, not yet decided.
  (is (= [[:symbol 0 3]] (toks "a b")))
  (is (= [[:symbol 0 1]] (toks " ")))
  (is (= [[:number 0 1] [:space 1 2] [:number 2 3]] (toks "1,2")))
  (is (= [[:space 0 3]] (toks ", ,"))))

(deftest rule-5-a-comments-newline-is-its-own-space-token
  ;; Rule 5: current behaviour, not yet decided.
  (is (= [[:comment 0 3] [:space 3 4] [:symbol 4 5]] (toks ";ab\nc")))
  (is (= [[:comment 0 3]] (toks ";ab"))))

(deftest rule-6-read-errors-still-lex
  ;; Rule 6: current behaviour, not yet decided.
  (is (= [[:symbol 0 2]] (toks ".5")))
  (is (= [[:number 0 2]] (toks "3/")))
  (is (= [[:string 0 4]] (toks "\"\\q\""))))

(deftest rule-6-bad-input-continues
  ;; Rule 6: current behaviour, not yet decided. No throw, no stop: bad text lexes as :invalid / :unterminated-string and lexing goes on.
  (is (= [[:invalid 0 1] [:symbol 1 2] [:space 2 3] [:unterminated-string 3 6]]
         (toks "^a \"bc")))
  (is (= [[:open 0 1] [:invalid 1 2] [:close 2 3]] (toks "(#)"))))
