(ns plisp.rps.harness
  "Test app for the CRT1 Rock Paper Scissors transcripts (apps/rps/CONTRACT.md §8). Test code only.

  `probe-app` is the real app (`plisp.rps.app/rps`) with two changes:
  - `update` also takes `[:harness/merge m]` (merge m into the model) and
    `[:harness/assoc-in path v]`, so a transcript can set the seed or the calculator's pick
    without depending on a digest (runner CONTRACT §11.2). Every other event goes to the app.
  - `view` is a probe: four text lines of model facts, and whether the REAL view's draw list
    fits the screen (`fits?`). The real view's exact commands are pinned by `view-test`."
  (:require [plisp.rps.app :as app]))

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

(defn- word [x] (if (keyword? x) (name x) (str (or x "-"))))

(defn probe
  "The probe view: model facts as text lines (each under 64 chars)."
  [m screen]
  [[:text 0 0 (str "st " (name (:state m)) " round " (:round m) " you " (:you m) " calc " (:calc m))]
   [:text 0 8 (str "pick " (word (:pick m)) " calc-pick " (word (:calc-pick m)) " result " (word (:result m)))]
   [:text 0 16 (str "cursor " (:cursor m) " until " (word (:reveal-until m)))]
   [:text 0 24 (str "record " (get-in m [:record :won]) "-" (get-in m [:record :lost])
                    " fits " (if (fits? ((:view app/rps) m screen) screen) "yes" "no"))]])

(defn- hooked-update [m [tag a b :as ev] cx]
  (case tag
    :harness/merge    [(merge m a) []]
    :harness/assoc-in [(assoc-in m a b) []]
    ((:update app/rps) m ev cx)))

(def probe-app
  "The real Rock Paper Scissors with the harness events and the probe view."
  (assoc app/rps :id :plisp/rps-probe :update hooked-update :view probe))
