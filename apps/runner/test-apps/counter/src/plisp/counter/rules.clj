(ns plisp.counter.rules
  "Runner fixture app (APR1-T0): a counter. Not a product app."
  (:require [plisp.app :refer [fx]]))

(defn init
  "(init cx) -> [model effects]. Restores :counter/n from :saved."
  [cx]
  [{:n (get-in cx [:saved :counter/n] 0)
    :w (get-in cx [:screen :w])}
   []])

(defn step
  "(step model event cx) -> [model effects]."
  [m [tag & args] cx]
  (case tag
    :wheel/turn  [(update m :n + (first args)) []]
    :wheel/click (fx (assoc m :n 0) [:sfx :click])
    :key         (case (first args)
                   :k/d1 (fx m [:store/put :counter/n (:n m)])
                   :k/d9 (fx m [:alarm/set (+ (:now cx) 1000)]) ; not in :uses: an app error
                   [m []])
    [m []]))

(defn subscriptions
  "(subscriptions model) -> subscription map. Frames only while n is odd (a test hook)."
  [m]
  {:frames (if (odd? (:n m)) 20 0)})
