(ns plisp.calc.editor-test
  "APR2-T3 unit tests: `plisp.calc.editor` (apps/calc/CONTRACT.md §3.2, §7). Cases ported from
  calc-core/src/editor.rs (its unit tests) and calc-core/tests/editor_rev6.rs (`c_on`)."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.calc.editor :as editor]))

(defn- run
  "Apply the intents in order to a fresh editor."
  [& intents]
  (reduce editor/apply editor/initial intents))

(defn- typed
  "Insert each char of `s` as its own key."
  [s]
  (apply run (map (fn [c] [:insert (str c)]) s)))

(defn- with
  "editor_rev6.rs `with`: `text`, cursor `back` chars before the end."
  [text back]
  (run [:set-text text] [:cursor (- back)]))

(defn- c-on
  "editor_rev6.rs `c_on`: C on `text` with the cursor `back` before the end -> [text cursor]."
  [text back]
  (let [m (editor/apply (with text back) [:c])]
    [(:editor/text m) (:editor/cursor m)]))

(defn- depth-of [s] (editor/depth (run [:set-text s])))

(defn- closes
  "The text after `[:close]` on `s`, and the hint."
  [s]
  (let [m (run [:set-text s] [:close])]
    [(:editor/text m) (editor/hint m)]))

(deftest strings-and-comments-do-not-count
  (testing "editor.rs brackets_in_strings_and_comments_do_not_count"
    (is (= 0 (depth-of "(str \"(\")")))
    (is (= 0 (depth-of "(str \"\\\"(\")")))
    (is (= 0 (depth-of "(str \"\\\\\" \")\")")))
    (is (= 0 (depth-of "(+ 1 2) ; )")))
    (is (nil? (editor/hint (run [:set-text "(+ 1 2) ; )"]))))
    (is (= 0 (depth-of "; (\n(+ 1 2)")))
    (is (= 1 (depth-of "(str \"(")))
    (is (= -2 (depth-of "(+ 1))) ")))
    (is (= [:extra-close 5] (editor/hint (run [:set-text "(+ 1))) "]))))))

(deftest close-ends-a-comment-first
  (is (= ["(+ 1 2 ; note\n)" nil] (closes "(+ 1 2 ; note")))
  (is (= ["(str \";\")" nil] (closes "(str \";\""))))

(deftest form-count
  (testing "editor.rs form_count_reads_maps_sets_quote_strings_comments"
    (doseq [s ["{:a 1 :b \"x\"}" "{:x 1.50}" "#{1 2}" "#{1}" "'(+ 1 2)" "'a/b" "''a"
               "@(atom 5)" "@x" "@'x" "'@x" "[:a \"b\" 'c]" "(+ 1 2) ; three"
               "(+ 1 2) ; ) (" "\"a (b\"" "\"a\\\" b\"" "; only a comment"]]
      (is (nil? (second (closes s))) s))
    (doseq [s ["@a b" "{:a 1} {:b 2}" "(a)b" "1 2" "(+ 1 2) ; c\n(+ 3 4)"]]
      (is (= [:start-with-paren] (second (closes s))) s))))

(deftest c-removes-a-token
  (testing "editor_rev6.rs"
    (is (= ["(+ 1 " 5] (c-on "(+ 1 23" 0)))
    (is (= ["(+ 34)" 3] (c-on "(+ 12 34)" 5)))
    (is (= ["(+ 34)" 3] (c-on "(+ 12 34)" 6)))
    (is (= ["(+ 3/4 2" 7] (c-on "(+ 3/4 1E3 2" 5)))
    (is (= ["(+ 1E3 2" 3] (c-on "(+ 3/4 1E3 2" 8)))
    (is (= ["(+ 5)" 3] (c-on "(+ ans 5)" 4)))
    (is (= ["(9)" 1] (c-on "(sqrt 9)" 5)))
    (is (= ["(+ @m " 6] (c-on "(+ @m 1" 0)))
    (is (= ["(1 2)" 1] (c-on "(+ 1 2)" 6)))
    (is (= ["(* 4 (1 2))" 6] (c-on "(* 4 (+ 1 2))" 7)))
    (is (= ["(+ 1 )" 5] (c-on "(+ 1 2)" 1)))
    (is (= ["(* (+ 1 ) 3)" 8] (c-on "(* (+ 1 2) 3)" 4)))
    (is (= ["(+ (* 2 3))" 3] (c-on "(+ 1 (* 2 3))" 8)))
    (is (= ["(+  2" 3] (c-on "(+ 1  2" 2)))
    (is (= ["(+ " 3] (c-on "(+ 1 " 0)))
    (is (= ["34" 0] (c-on "12 34" 5)))))

(deftest c-never-reaches-into-a-closed-form
  (doseq [[text back] [["(+ 1 2)" 0] ["(+ 1 (* 2 3))" 0] ["(* (+ 1 2) 3)" 3] ["(+ 1)" 5]]]
    (let [m (editor/apply (with text back) [:c])]
      (is (= text (:editor/text m)) text)
      (is (:editor/cue? m) text)
      (is (nil? (:editor/undo m)) "an ignored C leaves UNDO alone"))))

(deftest number-rules
  (testing "a second dot anywhere in the number"
    (let [m (editor/apply (run [:set-text "1.5"] [:cursor -2]) [:insert "."])]
      (is (= "1.5" (:editor/text m)))
      (is (:editor/cue? m))))
  (testing "÷ after an exponent: fractions need whole numbers"
    (is (= [:fractions-need-whole] (:editor/hint (editor/apply (typed "1E3") [:op "/"])))))
  (testing "a negative literal is a number"
    (is (= "(+ -3/" (:editor/text (editor/apply (run [:set-text "(+ -3"]) [:op "/"])))))
  (testing "after a letter it is not a number: ÷ is an operator"
    (is (= "x3/ " (:editor/text (editor/apply (typed "x3") [:op "/"]))))))

(deftest dangling-slash-anywhere
  (let [m (run [:set-text "(+ 3/ 4"] [:close])]
    (is (= "(+ 3/ 4" (:editor/text m)))
    (is (= [:fraction-needs-denominator] (editor/hint m)))
    (is (:editor/cue? m))
    (is (= 1 (:editor/rev m)) "an ignored = is not an edit")))

(deftest cap
  (let [full (apply str (repeat 1024 "1"))]
    (testing "set-text over the cap only sets the hint"
      (let [m (run [:insert "7"] [:set-text (str full "1")])]
        (is (= "7" (:editor/text m)))
        (is (= [:too-long] (:editor/hint m)))
        (is (= 1 (:editor/rev m)))))
    (testing "close cannot close within the cap"
      (let [m (run [:set-text (str "(" (subs full 1))] [:close])]
        (is (= 1024 (count (:editor/text m))))
        (is (= [:too-long] (editor/hint m)))))))

(deftest unknown-intents-change-nothing
  (let [m (assoc (run [:insert "1"] [:c]) :other 1)]
    (is (identical? m (editor/apply m [:eval])))
    (is (= 1 (:other (editor/apply m [:insert "2"]))) "other keys come back unchanged")))

(deftest touch-is-an-edit
  (let [m (editor/apply (run [:set-text "(+ 3/"] [:close]) [:touch])]
    (is (nil? (:editor/hint m)))
    (is (= 2 (:editor/rev m)))
    (is (false? (:editor/cue? m)))))
