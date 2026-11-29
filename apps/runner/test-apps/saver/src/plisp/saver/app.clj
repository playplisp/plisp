(ns plisp.saver.app
  "Runner fixture app (CRT1-T0) for the store double, apps/runner/CONTRACT.md §10. Not a product
  app. Two keys, :k1 and :k2; the model holds the values it last asked to save (CADR-0058
  Decision 0: the app keeps its newest model).

  Events: `[:put k v]`, `[:put2 v1 v2]` (both keys in one call), `[:del k]`, `[:noop]`.
  `[:app/suspend]` returns no effect, so the host retries the carried writes alone.
  `[:power/sleeping]` saves both keys from the model (a refusal there is held, §10.5). `saver` ignores `[:store/refused …]` (an app that does nothing extra);
  `saver-react` records each one in `:refusals`. `on-alarm` sets :k2 to the alarm count + 1."
  (:require [plisp.app :refer [defapp fx]]))

(defn init
  "(init cx) -> [model []]: the saved values, or nil."
  [cx]
  [{:k1 (get-in cx [:saved :k1]) :k2 (get-in cx [:saved :k2])} []])

(defn step
  "(step model event cx) -> [model effects]. Unknown events (the refusal included) -> [m []]."
  [m [tag a b] _cx]
  (case tag
    :put  (fx (assoc m a b) [:store/put a b])
    :put2 (fx (assoc m :k1 a :k2 b) [:store/put :k1 a] [:store/put :k2 b])
    :del  (fx (assoc m a nil) [:store/delete a])
    :power/sleeping (fx m [:store/put :k1 (:k1 m)] [:store/put :k2 (:k2 m)])
    [m []]))

(defn step-react
  "As `step`, but `[:store/refused keys reason]` is recorded in `:refusals`."
  [m [tag a b :as ev] cx]
  (if (= :store/refused tag)
    [(update m :refusals (fnil conj []) [a b]) []]
    (step m ev cx)))

(defn on-alarm
  "(on-alarm saved cx) -> [saved' []]: :k2 := (inc :k2), from 0 when it is not an integer."
  [saved _cx]
  [(assoc saved :k2 (let [n (:k2 saved)] (if (integer? n) (inc n) 1))) []])

(defapp saver
  {:id      :plisp/saver
   :name    "Saver"
   :version 1
   :min-fw  "1.0"
   :input   #{:raw}
   :store   {:k1 64 :k2 64}}
  :init     init
  :update   step
  :on-alarm on-alarm)

(def saver-react
  "The same app, but it reacts to `[:store/refused …]`."
  (assoc saver :id :plisp/saver-react :update step-react))
