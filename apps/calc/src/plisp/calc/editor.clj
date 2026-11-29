(ns plisp.calc.editor
  "The entry: text plus cursor, and every edit to it (APR2-T3).

  Contract: apps/calc/CONTRACT.md §2.2 (model keys), §3.2 (editor intents), §7 (the rules, from
  calc-core/src/editor.rs and docs/CONTRACTS.md §12.3, §14.5, §14.10). Uses `plisp.reader/tokens`
  (§5) where calc-core uses its `Lex`: the paren scan, `depth`, the stray `)`, the form count.
  The number rules (`num_before`) and the C token rule (§14.10 #1) are char rules, as in Rust.
  Pure: no atoms, no interop; text positions are char indices."
  (:refer-clojure :exclude [apply])
  (:require [clojure.string :as str]
            [plisp.reader :as reader]))

(def max-entry-chars
  "calc-core editor.rs `MAX_ENTRY_CHARS`: the entry never holds more chars than this."
  1024)

(def initial
  "The editor's part of the model (CONTRACT.md §2.2)."
  {:editor/text     ""
   :editor/cursor   0
   :editor/undo     nil
   :editor/hint     nil
   :editor/refused? false
   :editor/cue?     false
   :editor/rev      0})

;; --- chars -----------------------------------------------------------------------------------

(def ^:private digits #{\0 \1 \2 \3 \4 \5 \6 \7 \8 \9})

(defn- digit?
  "An ASCII digit (Rust `is_ascii_digit`)."
  [c]
  (contains? digits c))

(defn- char-at
  "The char of `s` at index `i`, or nil outside it."
  [s i]
  (when (and (<= 0 i) (< i (count s))) (nth s i)))

(defn- back-while
  "The smallest index j <= i such that every char of `s` in j..i satisfies `ok?`."
  [s i ok?]
  (loop [j i] (if (and (pos? j) (ok? (nth s (dec j)))) (recur (dec j)) j)))

(defn- forward-while
  "The first index j >= i (up to the length) whose char fails `ok?`."
  [s i ok?]
  (loop [j i] (if (and (< j (count s)) (ok? (nth s j))) (recur (inc j)) j)))

;; --- the number before the cursor (editor.rs `num_before`) -----------------------------------

(defn- num-char?
  "A char a number literal may hold: digits and `. / E -`."
  [c]
  (or (digit? c) (contains? #{\. \/ \E \-} c)))

(defn- num-boundary?
  "A char that may stand before a number literal: space, parens, brackets."
  [c]
  (contains? #{\space \( \) \[ \]} c))

(defn- num-step
  "One step of the `Num` state machine; nil where Rust returns `Num::None`."
  [st c]
  (let [d (digit? c)]
    (case st
      :none         (when d :int)
      :int          (cond d :int (= c \.) :dot0 (= c \/) :den0 (= c \E) :e0)
      :dot0         (when d :dec)
      :dec          (cond d :dec (= c \E) :e0)
      (:den0 :den)  (when d :den)
      :e0           (cond (= c \-) :esign d :exp)
      (:esign :exp) (when d :exp))))

(defn- num-before
  "editor.rs `num_before`: where the number literal ending at char index `idx` of `text` stands:
  :none :int :dot0 :dec :den0 :den :e0 :esign or :exp."
  [text idx]
  (let [start (back-while text idx num-char?)]
    (if (or (= start idx) (and (pos? start) (not (num-boundary? (nth text (dec start))))))
      :none
      (let [run (subs text start idx)
            run (if (str/starts-with? run "-") (subs run 1) run)]
        (reduce (fn [st c] (or (num-step st c) (reduced :none))) :none run)))))

(defn- in-number-with-dot?
  "editor.rs `in_number_with_dot`: the run of digits and dots around the cursor holds a `.`."
  [text cursor]
  (let [part? #(or (digit? %) (= \. %))
        s (back-while text cursor part?)
        e (forward-while text cursor part?)]
    (str/includes? (subs text s e) ".")))

(defn- dangling-slash?
  "editor.rs `has_dangling_slash`: a fraction `/` with no denominator digit after it."
  [text]
  (some (fn [i]
          (and (= \/ (nth text i))
               (not (digit? (char-at text (inc i))))
               ;; a fraction's slash follows a digit; asked first, as a run of slashes is slow
               (digit? (char-at text (dec i)))
               (= :den0 (num-before text (inc i)))))
        (range (count text))))

;; --- the paren scan and the form count (editor.rs `scan`, `form_count`) ----------------------

(defn- reduce-tokens
  "(f acc kind start) over the reader's flat vector `[kind start kind start ...]`."
  [f acc toks]
  (let [n (count toks)]
    (loop [i 0 acc acc]
      (if (< i n)
        (recur (+ i 2) (f acc (nth toks i) (nth toks (inc i))))
        acc))))

(defn- scan
  "editor.rs `scan` over the reader's tokens: `{:open n :extra n :first-extra p :in-comment? b}`.
  Parens in strings and comments do not count; `[ ]` are not parens here."
  [text]
  (let [toks (reader/tokens text)
        acc  (reduce-tokens (fn [acc kind start]
                              (case kind
                                :open  (update acc :open inc)
                                :close (if (pos? (:open acc))
                                         (update acc :open dec)
                                         (-> acc
                                             (update :extra inc)
                                             (update :first-extra #(if (nil? %) start %))))
                                acc))
                            {:open 0 :extra 0 :first-extra nil}
                            toks)
        n    (count toks)]
    (assoc acc :in-comment? (and (pos? n) (= :comment (nth toks (- n 2)))))))

(defn- scan-depth
  "View::depth: open forms, or minus the stray `)` count when there are any."
  [sc]
  (if (pos? (:extra sc)) (- (:extra sc)) (:open sc)))

(defn- form-start
  "A form starts here: count it at depth 0, unless a `'` or `@` already counted it."
  [st]
  (cond
    (pos? (:depth st)) st
    (:glued st)        (assoc st :glued false)
    :else              (update st :n inc)))

(defn- form-step
  "One reader token of `form_count`. Words and :invalid chars are one run (`in-tok`), as Rust
  treats them; `'` and `@` glue to the next form; `#{` `{` `[` `(` open one form."
  [st kind _start]
  (case kind
    (:space :comment)
    (assoc st :in-tok false)

    (:string :unterminated-string)
    (assoc (if (:in-tok st) st (form-start st)) :in-tok false)

    (:open :open-vector :open-map :open-set)
    (-> st form-start (update :depth inc) (assoc :in-tok false))

    (:close :close-vector :close-map)
    (-> st (update :depth #(max 0 (dec %))) (assoc :in-tok false))

    (:quote :deref)
    (if (or (:in-tok st) (pos? (:depth st)) (:glued st))
      st
      (assoc st :n (inc (:n st)) :glued true))

    (assoc (if (:in-tok st) st (form-start st)) :in-tok true)))

(defn- form-count
  "editor.rs `form_count`: how many top-level forms `text` holds (`(a)b` 2, `1 2` 2, `[1 2]` 1)."
  [text]
  (:n (reduce-tokens form-step {:n 0 :depth 0 :in-tok false :glued false} (reader/tokens text))))

;; --- edit, ignore, insert --------------------------------------------------------------------

(defn- edited
  "calc-core `edited()`: rev + 1, hint and refusal cleared."
  [m]
  (-> m (update :editor/rev inc) (assoc :editor/hint nil :editor/refused? false)))

(defn- ignore
  "calc-core `ignore`: the cue, and the hint when there is one; the entry is untouched."
  [m hint]
  (cond-> (assoc m :editor/cue? true) hint (assoc :editor/hint hint)))

(defn- snapshot
  "Save the text and cursor for UNDO."
  [m]
  (assoc m :editor/undo {:text (:editor/text m) :cursor (:editor/cursor m)}))

(defn- insert
  "editor.rs `insert`: `s` at the cursor; over the cap it is refused with `[:too-long]`."
  [m s]
  (let [{t :editor/text c :editor/cursor} m]
    (if (> (+ (count t) (count s)) max-entry-chars)
      (assoc m :editor/hint [:too-long] :editor/refused? true)
      (assoc m :editor/text (str (subs t 0 c) s (subs t c)) :editor/cursor (+ c (count s))))))

(defn- state
  "The number state before the cursor."
  [m]
  (num-before (:editor/text m) (:editor/cursor m)))

;; --- typing ----------------------------------------------------------------------------------

(defn- insert-key
  "Action::Insert: a literal at the cursor, with the fraction, dot and exponent-sign rules."
  [m s]
  (let [st (state m)]
    (cond
      (and (= :den0 st) (not (every? digit? s)))
      (ignore m [:fraction-needs-denominator])

      (or (and (= "." s)
               (or (contains? #{:dot0 :dec :den :e0 :esign :exp} st)
                   (in-number-with-dot? (:editor/text m) (:editor/cursor m))))
          (and (= "-" s) (= :esign st)))
      (ignore m nil)

      :else (insert (edited m) s))))

(defn- op-key
  "Action::Operator (Continue from answer is the session's): `op ` at the cursor; `/` after a
  whole number types the ratio slash."
  [m op]
  (let [st (state m)]
    (cond
      (= :den0 st)                    (ignore m [:fraction-needs-denominator])
      (or (not= "/" op) (= :none st)) (insert (edited m) (str op " "))
      (= :int st)                     (insert (edited m) "/")
      (= :den st)                     (ignore m nil)
      :else                           (ignore m [:fractions-need-whole]))))

(defn- space-key
  "Action::Space: an edit; a space unless the cursor is at 0 or after a space or `(`."
  [m]
  (if (= :den0 (state m))
    (ignore m [:fraction-needs-denominator])
    (let [m    (edited m)
          prev (char-at (:editor/text m) (dec (:editor/cursor m)))]
      (if (contains? #{nil \space \(} prev) m (insert m " ")))))

(defn- exponent-key
  "Action::Exponent: `E` after a whole or decimal number only."
  [m]
  (case (state m)
    :den0        (ignore m [:fraction-needs-denominator])
    (:int :dec)  (insert (edited m) "E")
    (ignore m nil)))

;; --- removing --------------------------------------------------------------------------------

(defn- delete
  "editor.rs `delete`: the char before the cursor; at 0 nothing at all."
  [m]
  (let [{t :editor/text c :editor/cursor} m]
    (if (zero? c)
      m
      (-> (snapshot m)
          (assoc :editor/text (str (subs t 0 (dec c)) (subs t c)) :editor/cursor (dec c))
          edited))))

(defn- clear-entry
  "editor.rs `clear_entry` (AC): snapshot when not empty; the text goes; always an edit."
  [m]
  (-> (cond-> m (not= "" (:editor/text m)) snapshot)
      (assoc :editor/text "" :editor/cursor 0)
      edited))

(defn- c-char?
  "A char of a C token (§14.10 #1): not a space, `(` or `)`."
  [c]
  (and (some? c) (not (contains? #{\space \( \)} c))))

(defn- c-probe
  "The index of a char of the token C removes, or nil: the char at the cursor, else the nearest
  before it looking back over spaces only."
  [t cursor]
  (if (c-char? (char-at t cursor))
    cursor
    (let [p (back-while t cursor #(= \space %))]
      (when (and (pos? p) (c-char? (nth t (dec p)))) (dec p)))))

(defn- c-span
  "[start end] of the C token around `probe`, with one space after it."
  [t probe]
  (let [s (back-while t probe c-char?)
        e (forward-while t (inc probe) c-char?)]
    [s (if (= \space (char-at t e)) (inc e) e)]))

(defn- remove-token
  "editor.rs `remove_token` (C) on the editor's side: the session handles an empty entry with
  something to clear and the Continue back-out (CONTRACT.md §6.3)."
  [m]
  (let [{t :editor/text c :editor/cursor} m
        probe (when (not= "" t) (c-probe t c))]
    (if (nil? probe)
      (ignore m nil)
      (let [[s e] (c-span t probe)]
        (-> (snapshot m)
            (assoc :editor/text (str (subs t 0 s) (subs t e)) :editor/cursor s)
            edited)))))

(defn- undo
  "Action::Undo: restore the snapshot (one use); none: nothing."
  [m]
  (if-let [{ut :text uc :cursor} (:editor/undo m)]
    (edited (assoc m :editor/text ut :editor/cursor uc :editor/undo nil))
    m))

;; --- cursor, replace -------------------------------------------------------------------------

(defn- move
  "The wheel on a non-empty entry: the cursor by `n`, clamped. Not an edit."
  [m n]
  (assoc m :editor/cursor (max 0 (min (count (:editor/text m)) (+ (:editor/cursor m) n)))))

(defn- jump
  "PRESS on a non-empty entry: to 0 from the end, else to the end. Not an edit."
  [m]
  (let [len (count (:editor/text m))]
    (assoc m :editor/cursor (if (= len (:editor/cursor m)) 0 len))))

(defn- set-text
  "editor.rs `set_buffer` and `edited`; over the cap only the hint `[:too-long]`. With `save?`
  a non-empty text is saved for UNDO first (REPLAY)."
  [m s save?]
  (if (> (count s) max-entry-chars)
    (assoc m :editor/hint [:too-long])
    (-> (cond-> m (and save? (not= "" (:editor/text m))) snapshot)
        (assoc :editor/text s :editor/cursor (count s))
        edited)))

;; --- `=` preparation (editor.rs `eval_key`, `close_and_check`) -------------------------------

(defn- append-closers
  "Append `)` x depth (a newline first when the text ends in a comment), within the cap."
  [m]
  (let [t  (:editor/text m)
        sc (scan t)
        d  (scan-depth sc)
        nl (if (:in-comment? sc) "\n" "")]
    (cond
      (<= d 0) m
      (> (+ (count t) (count nl) d) max-entry-chars) (assoc m :editor/hint [:too-long])
      :else (let [t' (str t nl (str/join (repeat d ")")))]
              (assoc m :editor/text t' :editor/cursor (count t'))))))

(defn- check-forms
  "A stray `)` gives `[:extra-close p]`; more than one form gives `[:start-with-paren]`."
  [m]
  (let [t (:editor/text m)]
    (if-let [p (:first-extra (scan t))]
      (assoc m :editor/hint [:extra-close p])
      (cond-> m (> (form-count t) 1) (assoc :editor/hint [:start-with-paren])))))

(defn- close
  "The `=` preparation: ready to evaluate iff `:editor/hint` is nil afterwards."
  [m]
  (let [t (:editor/text m)]
    (cond
      (str/blank? t)       m
      (:editor/refused? m) (assoc m :editor/hint [:too-long])
      (dangling-slash? t)  (ignore m [:fraction-needs-denominator])
      :else                (let [m (append-closers (edited m))]
                             (if (:editor/hint m) m (check-forms m))))))

;; --- the public functions --------------------------------------------------------------------

(defn apply
  "(apply model intent) -> model.

  `intent` is one editor intent of CONTRACT.md §3.2 (`[:insert s]`, `[:type s]`, `[:op s]`, `[:spc]`,
  `[:exponent]`, `[:del]`, `[:c]`, `[:ac]`, `[:undo]`, `[:cursor n]`, `[:jump]`,
  `[:set-text s]`, `[:recall s]`, `[:close]`, `[:touch]`). Any other intent returns `model`
  unchanged, `:editor/cue?` included. Pure; no effects. Touches only `:editor/*` keys.

  Every call with an editor intent sets `:editor/cue?`: true if this intent was ignored with
  the cue, else false (an unknown intent is the exception: it does not touch it). An
  accepted edit (where calc-core's `Editor::edited` runs) increments `:editor/rev` by one and
  clears `:editor/hint` and `:editor/refused?` before any new hint is set (CONTRACT.md §7.1)."
  [model intent]
  (let [[tag arg] intent
        m (assoc model :editor/cue? false)]
    (case tag
      :insert   (insert-key m arg)
      :type     (insert (edited m) arg)
      :op       (op-key m arg)
      :spc      (space-key m)
      :exponent (exponent-key m)
      :del      (delete m)
      :c        (remove-token m)
      :ac       (clear-entry m)
      :undo     (undo m)
      :cursor   (move m arg)
      :jump     (jump m)
      :set-text (set-text m arg false)
      :recall   (set-text m arg true)
      :close    (close m)
      :touch    (edited m)
      model)))

(defn hint
  "(hint model) -> the hint line 2 shows, or nil.

  The stored `:editor/hint` if there is one; else `[:extra-close p]` when the text has an
  unmatched `)` (outside strings and comments) at char index `p`, the first such; else nil.
  calc-core editor.rs `View::hint`."
  [model]
  (or (:editor/hint model)
      (when-let [p (:first-extra (scan (:editor/text model)))]
        [:extra-close p])))

(defn facts
  "(facts model) -> `{:depth n :hint h :match p}`, in one pass over the tokens: `depth`, `hint`, and
  the char index of the paren that matches the one at the cursor, else the one just before it, or
  nil (calc-core editor.rs `paren_match`, `View::match_pos`)."
  [model]
  (let [c  (:editor/cursor model)
        ;; :stack holds the open parens; :at and :before the partners of the parens at c and c - 1
        sc (reduce-tokens
            (fn [acc kind start]
              (case kind
                :open  (assoc acc :stack (conj (:stack acc) start))
                :close (let [stack (:stack acc)]
                         (if (empty? stack)
                           (assoc acc :extra (inc (:extra acc))
                                  :first-extra (if (nil? (:first-extra acc)) start (:first-extra acc)))
                           (let [o   (peek stack)
                                 acc (assoc acc :stack (pop stack))]
                             (cond
                               (= o c)             (assoc acc :at start)
                               (= start c)         (assoc acc :at o)
                               (= o (dec c))       (assoc acc :before start)
                               (= start (dec c))   (assoc acc :before o)
                               :else               acc))))
                acc))
            {:stack [] :extra 0 :first-extra nil :at nil :before nil}
            (reader/tokens (:editor/text model)))]
    {:depth (if (pos? (:extra sc)) (- (:extra sc)) (count (:stack sc)))
     :hint  (or (:editor/hint model) (when-let [p (:first-extra sc)] [:extra-close p]))
     :match (or (:at sc) (:before sc))}))

(defn match-pos [model] (:match (facts model)))

(defn depth
  "(depth model) -> int: open forms at the end of the text (outside strings and comments), or
  minus the number of unmatched `)` when there are any. calc-core editor.rs `scan` /
  `View::depth`."
  [model]
  (scan-depth (scan (:editor/text model))))
