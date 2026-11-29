(ns plisp.calc.app-test
  "APR2-T0 red tests for APR2-T6: `plisp.calc.app/screen` (apps/calc/CONTRACT.md §8.2). Source:
  calc-device/src/screen.rs `screen_text`, `line1_source`, `line2_text`, `display_chars`;
  docs/CONTRACTS.md §12.5, §12.8 #1, #13."
  (:require [clojure.test :refer [deftest is]]
            [plisp.calc.app :as app]
            [plisp.calc.editor :as editor]
            [plisp.calc.keys :as keys]
            [plisp.calc.session :as session]))

(def blank (merge keys/initial editor/initial session/initial))

(defn- typed [text] (assoc blank :editor/text text :editor/cursor (count text)))

(def e11 {:input "(+ 1 1)" :ok? true :text "2"})
(def e23 {:input "(* 2 3)" :ok? true :text "6"})

(deftest a-fresh-calculator-is-blank
  (is (= ["" ""] (app/screen blank))))

(deftest line-1-adds-a-space-between-a-paren-and-an-atom
  ;; §12.8 #1: the buffer holds `(* (+ 1 2)3)`; the display shows `(* (+ 1 2) 3)`.
  (is (= ["(* (+ 1 2) 3)" ""] (app/screen (typed "(* (+ 1 2)3)")))))

(deftest a-shown-result-shows-its-input-on-line-1
  ;; §12.5: with an empty buffer and a result shown, line 1 shows that entry's input.
  (is (= ["(+ 1 1)" "2"]
         (app/screen (assoc blank :session/history [e11] :session/shown :result)))))

(deftest a-shown-error-shows-the-message
  ;; §12.3 rule 2: an error keeps the entry; line 2 shows the error text.
  (is (= ["(ans)" "Unable to resolve symbol: ans"]
         (app/screen (assoc (typed "(ans)")
                            :session/history [{:input "(ans)" :ok? false
                                               :text "Unable to resolve symbol: ans"}]
                            :session/shown :error)))))

(deftest a-browsed-entry-shows-on-both-lines
  ;; §12.8 #13: while browsing history, both lines show that entry.
  (is (= ["(+ 1 1)" "2"]
         (app/screen (assoc blank :session/history [e11 e23] :session/history-pos 0)))))

(deftest a-hint-shows-on-line-2
  ;; §12.3 rule 2: several forms give the hint "start with (".
  (is (= ["1 2" "start with ("]
         (app/screen (assoc (typed "1 2") :editor/hint [:start-with-paren])))))

(deftest a-live-extra-close-shows-while-typing
  ;; §12.8 #13: "A live \"extra )\" also shows on line 2."
  (is (= ["(+ 1))" "extra )"] (app/screen (typed "(+ 1))")))))

(deftest an-error-text-turns-every-control-char-into-a-space
  ;; screen.rs `short_error_chars` uses char::is_control: U+007F and U+0080-U+009F too.
  (is (= "a b c d"
         (second (app/screen (assoc (typed "(x)")
                                    :session/history [{:input "(x)" :ok? false
                                                       :text "eval error: a\u007fb\u0085c\nd"}]
                                    :session/shown :error))))))

(deftest an-out-of-range-history-pos-falls-back-to-the-shown-result
  ;; screen.rs `source_entry`: no entry at history-pos -> the shown Result or Error.
  (is (= ["(+ 1 1)" "2"]
         (app/screen (assoc blank :session/history [e11] :session/history-pos 5
                            :session/shown :result)))))
