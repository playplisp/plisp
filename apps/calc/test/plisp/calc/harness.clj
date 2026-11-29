(ns plisp.calc.harness
  "Test apps for the APR2 h1 transcripts (apps/calc/CONTRACT.md §10). Each drives ONE namespace,
  so a lane's transcripts go green with that lane alone:

  - `keys-app`: events are raw events; the model is the keys part plus `:harness/intents`, the
    intents of the last event.
  - `editor-app`: events are editor intents (§3.2); the view shows the text with `|` at the
    cursor, the hint (`editor/hint`) and the flags `edited` (`:editor/rev` changed) and `cue`.
  - `session-app`: events are key-level intents (§3.1) and eval answers; the model is the
    editor and session parts; the view shows the text, `:session/shown`, the history and `ans`.
    It needs the real editor, so after APR2-T4 its transcripts wait for APR2-T3.

  Test code only: it never ships in the app."
  (:require [clojure.string :as str]
            [plisp.app :refer [defapp]]
            [plisp.calc.editor :as editor]
            [plisp.calc.keys :as keys]
            [plisp.calc.session :as session]))

(defn- with-cursor
  "The text with `|` at the cursor; a text over 60 chars shows as its length and cursor (a draw
  text holds at most 64 chars)."
  [text cursor]
  (if (> (count text) 60)
    (str "len " (count text) " cursor " cursor)
    (str (subs text 0 cursor) "|" (subs text cursor))))

;; --- keys ------------------------------------------------------------------------------------

(defn keys-init [_cx] [(assoc keys/initial :harness/intents []) []])

(defn keys-step [m ev _cx]
  (let [[m' is] (keys/intents (dissoc m :harness/intents) ev)]
    [(assoc m' :harness/intents is) []]))

(defapp keys-app
  {:id :plisp/calc-keys-harness :name "keys harness" :version 1 :input #{:raw :double-click}}
  :init keys-init
  :update keys-step)

;; --- editor ----------------------------------------------------------------------------------

(defn- hint-text [h]
  (str/join " " (map #(if (keyword? %) (name %) (str %)) h)))

(defn editor-init [_cx] [editor/initial []])

(defn editor-step [m ev _cx]
  (let [m' (editor/apply m ev)]
    [(assoc m' :harness/edited? (not= (:editor/rev m) (:editor/rev m'))) []]))

(defn editor-view [m _screen]
  [[:text 0 0 (with-cursor (:editor/text m) (:editor/cursor m))]
   [:text 0 10 (hint-text (editor/hint m))]
   [:text 0 20 (str/join " " (cond-> []
                               (:harness/edited? m) (conj "edited")
                               (:editor/cue? m) (conj "cue")))]])

(defapp editor-app
  {:id :plisp/calc-editor-harness :name "editor harness" :version 1 :input #{:raw}}
  :init editor-init
  :update editor-step
  :view editor-view)

;; --- session ---------------------------------------------------------------------------------

(defn session-init [_cx] [(merge editor/initial session/initial) []])

(defn session-step [m ev cx] (session/step m ev cx))

(defn session-view [m _screen]
  (let [shown (:session/shown m)
        pos   (:session/history-pos m)
        h     (:session/history m)]
    [[:text 0 0 (str "text " (with-cursor (:editor/text m) (:editor/cursor m)))]
     [:text 0 10 (str "shown " (if shown (name shown) "-") " pos " (if pos pos "-"))]
     [:text 0 20 (str "history " (count h) " last " (if (seq h) (:text (peek h)) "-"))]
     [:text 0 30 (str "ans " (get (:session/vars m) :ans "-")
                      (when (:session/continue? m) " continue")
                      (when (:session/busy? m) " busy"))]]))

(defapp session-app
  {:id :plisp/calc-session-harness :name "session harness" :version 1
   :uses #{:eval} :input #{:raw :double-click}}
  :init session-init
  :update session-step
  :view session-view
  :subs session/subscriptions)
