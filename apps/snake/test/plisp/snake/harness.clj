(ns plisp.snake.harness
  "Test app for the CRT1 Snake transcripts (apps/snake/CONTRACT.md §8). Test code only.

  `probe-app` is the real app (`plisp.snake.app/snake`) with two changes:
  - `update` also takes `[:harness/merge m]` (merge m into the model) and
    `[:harness/assoc-in path v]`, so a transcript can set the seed, the food or the body
    without depending on a digest (runner CONTRACT §11.2). Every other event goes to the app.
  - `view` is a probe: four text lines of model facts, and whether the REAL view's draw list
    fits the screen (`fits?`). The real view's exact commands are pinned by `view-test`."
  (:require [clojure.string :as str]
            [plisp.snake.app :as app]))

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

(defn- food-word [{:keys [food occupied board]}]
  (cond (nil? food) "-"
        (and (< -1 (first food) (first board)) (< -1 (second food) (second board))
             (not (contains? occupied food))) "ok"
        :else "bad"))

(defn probe
  "The probe view: model facts as text lines (each under 64 chars)."
  [m screen]
  (let [[hx hy] (first (:body m))
        [cols rows] (:board m)]
    [[:text 0 0 (str "st " (name (:state m)) " sc " (:score m) " best " (:best m)
                     " len " (count (:body m)))]
     [:text 0 8 (str "head " hx "," hy " dir " (name (:dir m)) " turns "
                     (if (seq (:turns m)) (str/join " " (map name (:turns m))) "-"))]
     [:text 0 16 (str "board " cols "x" rows " next " (or (:next-step-at m) "-"))]
     [:text 0 24 (str "food " (food-word m) " flash " (:flash m)
                      " fits " (if (fits? ((:view app/snake) m screen) screen) "yes" "no"))]]))

(defn- hooked-update [m [tag a b :as ev] cx]
  (case tag
    :harness/merge    [(merge m a) []]
    :harness/assoc-in [(assoc-in m a b) []]
    ((:update app/snake) m ev cx)))

(def probe-app
  "The real Snake with the harness events and the probe view."
  (assoc app/snake :id :plisp/snake-probe :update hooked-update :view probe))
