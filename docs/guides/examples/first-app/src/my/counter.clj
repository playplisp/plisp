(ns my.counter
  "My first app: turn the wheel, or press + and -, to count. Click the wheel to start again."
  (:require [plisp.app :refer [defapp]]))

;; A short rising beep and a falling one.
(def up-song "tempo=400 step=16\npulse1: duty=50 vol=6 decay=2 C6 E6")
(def down-song "tempo=400 step=16\npulse1: duty=50 vol=6 decay=2 Eb6 C6")

(defn init
  "Where the app starts: the model is a map, and there is nothing to do yet."
  [cx]
  [{:n 0} []])

(defn count-by
  "Move the count by d, with a beep that goes up or down."
  [m d]
  [(update m :n + d) [[:chip/song (if (pos? d) up-song down-song)]]])

(defn step
  "One event in, the new model and a list of things to do out."
  [m [tag k] cx]
  (case tag
    :wheel/turn  (count-by m k)
    :wheel/click [(assoc m :n 0) []]
    :key         (case k
                   :k/add (count-by m 1)
                   :k/sub (count-by m -1)
                   [m []])
    [m []]))

(defn draw
  "What the screen shows, as a list of drawing steps. `screen` says how big the screen is."
  [m screen]
  (let [mid (quot (:w screen) 2)
        h   (:h screen)]
    [[:clear]
     [:text mid (quot h 3) (str (:n m)) {:align :center}]
     [:text mid (- h 9) "click: back to 0" {:align :center :font :small}]]))

(defapp counter
  {:id :my/counter :name "Counter" :version 1
   :input #{:raw} :uses #{:sound} :screen :stretch}
  :init   init
  :update step
  :view   draw)
