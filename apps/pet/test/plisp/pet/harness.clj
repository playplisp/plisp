(ns plisp.pet.harness
  "Test app for the CRT1 Pocket Pet transcripts (apps/pet/CONTRACT.md §8). Test code only.

  `probe-app` is the real app (`plisp.pet.app/pet`) with three changes:
  - `update` also takes `[:harness/merge m]` and `[:harness/assoc-in path v]`.
  - After `init` and each `update`, the model gets `:harness/fx`, a short summary of the effects
    (`save`, `alarm <ms>`, `alarm-clear`, `badge <g>`, `badge-clear`, `sfx <id>`), because the
    save's value holds the whole pet (and a seed from a digest). The real effects still go to the
    runner's checks. The real app ignores the key.
  - `view` is a probe: five text lines of model facts, and whether the REAL view's draw list fits
    the screen (`fits?`)."
  (:require [clojure.string :as str]
            [plisp.pet.app :as app]
            [plisp.pet.menu :as menu]))

(defn- cmds-fit?
  "True when every positioned command of `cmds` (groups flattened with their :at) lies inside
  [0 w) x [0 h): rect/fill/invert/dither boxes, line ends, text and sprite anchors."
  [cmds w h dx dy]
  (every? (fn [[op & args]]
            (let [inside? (fn [x y] (and (<= 0 (+ dx x) (dec w)) (<= 0 (+ dy y) (dec h))))
                  [a b c d] args]
              (case op
                (:rect :fill :invert :dither) (and (inside? a b) (inside? (+ a c -1) (+ b d -1)))
                :line (and (inside? a b) (inside? c d))
                :text (inside? a b)
                :sprite (inside? b c)
                :group (let [[ox oy] (:at a [0 0])] (cmds-fit? (rest args) w h (+ dx ox) (+ dy oy)))
                true)))
          cmds))

(defn fits?
  "True when the real view's draw list fits `screen`."
  [cmds {:keys [w h]}]
  (cmds-fit? cmds w h 0 0))

(defn fx-summary
  "The effects as one short line."
  [effects]
  (if (empty? effects)
    "-"
    (str/join " " (for [[k a] effects]
                    (case k
                      :store/put "save"
                      :alarm/set (str "alarm " a)
                      :alarm/clear "alarm-clear"
                      :badge/set (str "badge " (name a))
                      :badge/clear "badge-clear"
                      :sfx (str "sfx " (name a))
                      (str k))))))

(defn- yn [x] (if x "y" "n"))

(defn- word [x] (cond (keyword? x) (name x) (nil? x) "-" :else (str x)))

(defn probe
  "The probe view: model facts as text lines (each under 64 chars)."
  [m screen]
  (let [p (:pet m)
        {:keys [path cursor] scr :screen} (:menu m)
        tree (menu/tree p)
        rows (menu/rows tree path)]
    [[:text 0 0 (str "st " (name (:stage p)) " h " (:hunger p) " j " (:happy p) " p " (count (:poops p))
                     " sick " (yn (:sick? p)) " m " (:mistakes p))]
     [:text 0 8 (str "menu " (if (seq path) (str "<" (:label (nth tree (first path)))) "root")
                     " @" (word (:label (get rows cursor))) " scr " (word scr))]
     [:text 0 16 (str "alarm " (word (:alarm-at m)) " badge " (word (:badge m)) " idle " (word (:idle-at m)))]
     [:text 0 24 (str "fx " (:harness/fx m))]
     [:text 0 32 (str "t " (:t p) " gen " (:generation p) " bed " (:bedtime p) " sleep " (yn (:asleep? p))
                      " lights " (yn (:lights? p)) " fits " (if (fits? ((:view app/pet) m screen) screen) "yes" "no"))]]))

(defn- hooked-init [cx]
  (let [[m fx] ((:init app/pet) cx)] [(assoc m :harness/fx (fx-summary fx)) fx]))

(defn- hooked-update [m [tag a b :as ev] cx]
  (case tag
    :harness/merge    [(assoc (merge m a) :harness/fx "-") []]
    :harness/assoc-in [(assoc (assoc-in m a b) :harness/fx "-") []]
    (let [[m' fx] ((:update app/pet) m ev cx)] [(assoc m' :harness/fx (fx-summary fx)) fx])))

(def probe-app
  "The real Pocket Pet with the harness events, the effect summary and the probe view."
  (assoc app/pet :id :plisp/pet-probe :init hooked-init :update hooked-update :view probe))
