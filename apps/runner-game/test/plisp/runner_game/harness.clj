(ns plisp.runner-game.harness
  "Test app for the CRT1 Runner transcripts (apps/runner-game/CONTRACT.md §8). Test code only.

  `probe-app` is the real app (`plisp.runner-game.app/runner`) with two changes:
  - `update` also takes `[:harness/merge m]` (merge m into the model) and
    `[:harness/assoc-in path v]`, so a transcript can set the seed, the cacti or the gap
    without depending on a digest (runner CONTRACT §11.2). Every other event goes to the app.
  - `view` is a probe: four text lines of model facts, and whether the REAL view's draw list
    fits the screen (`fits?`). The real view's exact commands are pinned by `view-test`."
  (:require [clojure.string :as str]
            [plisp.runner-game.app :as app]))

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

(defn- cactus-word [{:keys [x kind]}] (str (if (= :small kind) "s" "l") x))

(defn probe
  "The probe view: model facts as text lines (each under 64 chars)."
  [m screen]
  [[:text 0 0 (str "st " (name (:state m)) " sc " (:score m) " best " (:best m) " spd " (:speed m))]
   [:text 0 8 (str "y " (:y m) " vy " (:vy m) " tick " (:tick m) " next " (or (:next-tick-at m) "-"))]
   [:text 0 16 (str "cacti " (if (seq (:cacti m)) (str/join " " (map cactus-word (:cacti m))) "-"))]
   [:text 0 24 (str "dist " (:dist m) " gap " (:gap m) " ground " (:ground m)
                    " fits " (if (fits? ((:view app/runner) m screen) screen) "yes" "no"))]])

(defn- hooked-update [m [tag a b :as ev] cx]
  (case tag
    :harness/merge    [(merge m a) []]
    :harness/assoc-in [(assoc-in m a b) []]
    ((:update app/runner) m ev cx)))

(def probe-app
  "The real Runner with the harness events and the probe view."
  (assoc app/runner :id :plisp/runner-probe :update hooked-update :view probe))
