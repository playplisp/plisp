(ns plisp.calc.save
  "What the Calculator keeps when it unloads or the power goes (CLC1-T6; CADR-0117 decision 4):
  the history, the typed line, the view mode and which result was showing, so a return looks like a
  Calculator that stayed (docs/CONTRACTS.md §20.1). What a person defined (`ans`, `m`, their own
  vars) is the evaluator's, not the app's. The save is not the model
  (docs/design/clojure-apps.md §8.3 rule 4). Pure.

  `{:v 1 :history [[input ok? text approx?] …] :text s :cursor n :view mode :shown s :continue? b}`
  under `:calc/save`."
  (:require [plisp.calc.editor :as editor]
            [plisp.calc.session :as session]))

(def store-key :calc/save)

(def max-bytes
  "The byte cap in the manifest. History text is at most 8192 bytes and the line 1024 characters;
  written as EDN a `\"`, `\\` or newline takes two."
  24576)

(def max-row
  "An entry longer than this (input plus text, in characters) is not saved. The session keeps the
  newest entry however long it is, and only that one can be over 8192 bytes; 6000 characters of
  three bytes each still fit `max-bytes` with the line."
  6000)

(defn- fits? [[input _ text]] (<= (+ (count input) (count text)) max-row))

(defn- row [e] [(:input e) (:ok? e) (:text e) (boolean (:approx? e))])

(defn ->save
  "(->save model) -> the value to store."
  [m]
  (let [newest (peek (:session/history m))
        kept?  (and newest (fits? (row newest)))
        shown  (when (and kept? (not (:editor/hint m))) (:session/shown m))]
  {:v       1
   :history (filterv fits? (mapv row (:session/history m)))
   :text    (:editor/text m)
   :cursor  (:editor/cursor m)
   :view    (:session/view-mode m)
   :shown     shown
   ;; Continue from answer is of the result that shows
   :continue? (and (some? shown) (boolean (:session/continue? m)))}))

(defn- entry
  "A saved history row as an entry, or nil."
  [row]
  (when (and (vector? row) (= 4 (count row)))
    (let [[input ok? text approx?] row]
      (when (and (string? input) (boolean? ok?) (string? text) (boolean? approx?)
                 (<= (count input) editor/max-entry-chars) (fits? row))
        {:input input :ok? ok? :text text :approx? approx?}))))

(defn migrate
  "(migrate saved) -> the part of the model a save gives: `{}` for anything that is not exactly a
  save (nothing is restored then, as calc-core `Snapshot::restore`). Never throws."
  [s]
  (let [rows (when (and (map? s) (= 1 (:v s)) (vector? (:history s))) (mapv entry (:history s)))
        {:keys [text cursor view shown continue?]} (if (map? s) s {})]
    (if (and rows
             (every? some? rows)
             (string? text) (<= (count text) editor/max-entry-chars)
             (integer? cursor) (<= 0 cursor (count text))
             (contains? #{:exact :decimal :sci} view)
             (boolean? continue?)
             (or (nil? shown)
                 (and (seq rows) (= shown (if (:ok? (peek rows)) :result :error)))))
      {:session/history   (session/trim-history rows)
       :editor/text       text
       :editor/cursor     cursor
       :session/view-mode view
       :session/shown     shown
       :session/continue? (and (= :result shown) continue?)}
      {})))
