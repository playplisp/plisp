(ns plisp.calc.app
  "The Calculator app: wiring, the screen's text and the view data (APR2-T6, CLC1-T6). Contract:
  apps/calc/CONTRACT.md §8, §11."
  (:require [clojure.string :as str]
            [plisp.app :refer [defapp]]
            [plisp.calc.clock :as clock]
            [plisp.calc.editor :as editor]
            [plisp.calc.keys :as keys]
            [plisp.calc.result :as result]
            [plisp.calc.save :as save]
            [plisp.calc.session :as session]))

(def ^:private input-tags #{:key :wheel/turn :wheel/click :wheel/double-click :input/text})
(def ^:private leaving-tags #{:app/suspend :power/sleeping})

(defn- save-now
  "[model effects] with the save, when it differs from what the store holds."
  [m effects]
  (let [s (save/->save m)
        m (assoc m :clock/save-at nil)]
    (if (= s (:app/saved m))
      [m effects]
      [(assoc m :app/saved s) (conj effects [:store/put save/store-key s])])))

(defn- act
  "One event, before the view is made."
  [model event cx]
  (let [tag    (first event)
        input? (contains? input-tags tag)
        leave? (contains? leaving-tags tag)
        m      (if (or input? leave? (= :app/resume tag)) (clock/before model) model)
        ;; a key the editor does not see leaves its flag alone; the cue is for this input only
        m      (if input? (assoc m :editor/cue? false) m)
        ;; the host keeps refused writes; ask again all the same when there is a next time
        m      (if (= :store/refused tag) (assoc m :app/saved nil) m)
        [m intents] (keys/intents m event)
        [m effects] (reduce (fn [[m effects] intent]
                              (let [[m' fx] (session/step m intent cx)]
                                [m' (into effects fx)]))
                            [m []]
                            intents)
        m      (clock/after model m input? cx)
        m      (if (= :timer tag) (clock/tick m cx) m)]
    (if (or leave? (and (= :timer tag) (clock/save-due? m cx)))
      (save-now m effects)
      [m effects])))

(defn subscriptions
  "(subscriptions model) -> one `:timer`, the next moment the session or the clock waits for."
  [model]
  (let [a (:timer (session/subscriptions model))
        b (clock/next-time model)]
    (cond (and a b) {:timer (min a b)}
          (or a b)  {:timer (or a b)}
          :else     {})))

(defn- atom-char? [c] (not (or (str/blank? (str c)) (= c \() (= c \)))))

(defn- spaced
  "calc-device `display_chars`: a space after each `)` followed by an atom char."
  [s]
  (apply str
         (map (fn [c nxt] (if (and (= c \)) nxt (atom-char? nxt)) (str c " ") (str c)))
              s (concat (rest s) [nil]))))

(defn- error-text
  "calc-device `entry_output` for an error: the prefix removed, control chars as spaces."
  [t]
  (let [t (cond (str/starts-with? t "eval error: ") (subs t 12)
                (str/starts-with? t "read error: ") (subs t 12)
                :else t)]
    (apply str (map #(let [i (int %)] (if (or (< i 32) (<= 0x7F i 0x9F)) \space %)) t))))

(defn- entry-text
  "The line-2 text of an entry when the session holds no result text for it (an error, or a model
  a test made by hand)."
  [e mode]
  (if (:ok? e) (result/line2 (:text e) mode) (error-text (:text e))))

(defn- result-text
  "View::result_text: Fish, else the session's text."
  [m]
  (if-let [left (:clock/fish m)]
    (subs "Fish" 0 left)
    (:session/result-text m)))

(defn screen
  "(screen model) -> [line1 line2]: the two text lines calc-device `screen_text` gives for the
  same state (no scrolling, no arrows, with the display spacing). Pure. CONTRACT.md §8.2."
  [model]
  (let [h      (:session/history model)
        newest (peek h)
        source (when (= "" (:editor/text model))
                 (or (when-let [pos (:session/history-pos model)]
                       (nth h pos nil))
                     (when (and (#{:result :error} (:session/shown model)) newest)
                       newest)))
        hint   (editor/hint model)
        stored (:editor/hint model)
        shown  (:session/shown model)
        mode   (:session/view-mode model)
        rtext  (result-text model)]
    [(spaced (if source (:input source) (:editor/text model)))
     (cond
       (= :extra-close (first hint)) (clock/hint-texts :extra-close)
       rtext                         rtext
       source                        (entry-text source mode)
       stored                        (clock/hint-texts (first stored))
       (and (#{:result :error} shown) newest (seq (:text newest))) (entry-text newest mode)
       :else                         "")]))

(defn view-data
  "(view-data model) -> the Calculator view of docs/CONTRACTS.md §20.4: calc-core `editor::View` as
  data."
  [m]
  (let [h   (:session/history m)
        pos (:session/history-pos m)
        sh  (:session/shown m)
        e   (cond pos (nth h pos nil) (= :result sh) (peek h) :else nil)
        f   (or (:app/facts m) (editor/facts m))]
    {:calc/buffer          (:editor/text m)
     :calc/cursor          (:editor/cursor m)
     :calc/depth           (:depth f)
     :calc/match           (:match f)
     :calc/hint            (:hint f)
     :calc/shift?          (:keys/shift? m)
     :calc/shown           (cond (:editor/hint m) :hint sh sh :else :nothing)
     :calc/view-mode       (:session/view-mode m)
     :calc/result-scroll   (:session/result-scroll m)
     :calc/history         h
     :calc/history-pos     pos
     :calc/ans             (:ans (:session/vars m))
     :calc/memory-nonzero? (:m-nonzero? (:session/vars m))
     :calc/approx?         (boolean (:approx? e))
     :calc/cue?            (some? (:clock/cue-until m))
     :calc/result-text     (result-text m)}))

(defn- with-view
  "The view is made once a step and kept in the model: the host reads it again only when it is
  another map."
  [m]
  (let [k [(:editor/text m) (:editor/cursor m) (:editor/hint m)]
        ;; the parens are read again only when the entry changed
        m (if (= k (:app/facts-key m)) m (assoc m :app/facts-key k :app/facts (editor/facts m)))
        v (view-data m)]
    (if (= v (:app/view m)) m (assoc m :app/view v))))

(defn view
  "(view model screen) -> the Calculator view."
  [m _screen]
  (:app/view m))

(defn init
  "(init cx) -> [model []]: the merge of every namespace's `initial`, what `(:saved cx)` gives back,
  and the evaluator's `(:eval cx)` (CONTRACT.md §8.1, §11). `:app/saved` is what the store holds."
  [cx]
  (let [saved (get (:saved cx) save/store-key)
        back  (save/migrate saved)]
    [(-> (merge keys/initial editor/initial session/initial clock/initial back
                {:app/saved (when (seq back) saved)
                 :session/vars (or (:eval cx) {})})
         session/sync-text
         with-view)
     []]))

(defn step
  "(step model event cx) -> [model effects]: `keys/intents`, then `session/step` on each
  intent in order, effects concatenated, with the clock around them and the save after
  (CONTRACT.md §8.1, §11)."
  [model event cx]
  (let [model (if (contains? cx :eval) (assoc model :session/vars (:eval cx)) model)
        [m effects] (act model event cx)]
    [(with-view m) effects]))

(defapp calc
  {:id      :plisp/calc
   :name    "Calculator"
   :version 1
   :min-fw  "1.0"
   :uses    #{:eval}
   :input   #{:raw :double-click}
   :store   {:calc/save 24576}}
  :init   init
  :update step
  :view   view
  :subs   subscriptions)
