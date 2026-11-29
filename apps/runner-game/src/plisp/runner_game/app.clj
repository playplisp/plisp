(ns plisp.runner-game.app
  "Runner: wiring, save and migrate (CRT1-T5). Contract: apps/runner-game/CONTRACT.md §1, §3, §6,
  §7. The namespace is plisp.runner-game, not plisp.runner (the bb app runner's).
  CRT1-T0 stub: the manifest is contract data; the handlers are CRT1-T5's."
  (:require [plisp.app :refer [defapp]]
            [plisp.hash :as hash]
            [plisp.runner-game.rules :as rules]
            [plisp.runner-game.view :as view]))

(defn migrate
  "(migrate v) -> {:v 1 :best n}: a map with :v 1 and a non-negative integer :best is kept;
  anything else -> {:v 1 :best 0}. Never throws (§7)."
  [v]
  (if (and (map? v) (= 1 (:v v)) (integer? (:best v)) (>= (:best v) 0))
    {:v 1 :best (:best v)}
    {:v 1 :best 0}))

(defn ->save
  "(->save m) -> {:v 1 :best (:best m)}."
  [m]
  {:v 1 :best (:best m)})

(defn- seed-of [now] (rules/digest->seed (hash/digest now)))

(defn init
  "(init cx) -> [(rules/new-run (:screen cx) best seed :ready) []]; best from the save, seed
  (rules/digest->seed (hash/digest (:now cx)))."
  [cx]
  (let [best (:best (migrate (get-in cx [:saved :runner/save])))]
    [(rules/new-run (:screen cx) best (seed-of (:now cx)) :ready) []]))

(defn- sfx [cx k] (if (get-in cx [:caps :sound]) [[:sfx k]] []))

(defn- start [m now]
  (assoc m :state :running :next-tick-at (+ now rules/tick-ms)))

(defn- on-hop-key [m cx]
  (let [now (:now cx)]
    (case (:state m)
      :ready   [(rules/hop (start m now)) (sfx cx :hop)]
      :running (let [m' (rules/hop m)] [m' (if (= m m') [] (sfx cx :hop))])
      :paused  [(start m now) []]
      :dead    (if (>= now (+ (:dead-at m) rules/restart-ms))
                 [(start (rules/new-run (:screen cx)
                                        (:best m) (seed-of now) :running) now)
                  []]
                 [m []])
      [m []])))

(defn step
  "(step m event cx) -> [m effects] (§3, §4, §6)."
  [m event cx]
  (case (first event)
    (:key :wheel/click) (on-hop-key m cx)
    :frame (if (= :running (:state m))
             (let [[m' happened] (rules/advance m (:now cx))]
               (if (seq happened)
                 [m' (into (sfx cx :die)
                           (when (> (:score m') (:best m))
                             [[:store/put :runner/save {:v 1 :best (:score m')}]]))]
                 [m' []]))
             [m []])
    :app/resume (if (= :running (:state m))
                  [(assoc m :state :paused :next-tick-at nil) []]
                  [m []])
    (:app/suspend :power/sleeping)
    [(if (= :running (:state m)) (assoc m :state :paused :next-tick-at nil) m)
     [[:store/put :runner/save (->save m)]]]
    [m []]))

(defn subscriptions
  "(subscriptions m) -> (rules/subscriptions m)."
  [m]
  (rules/subscriptions m))

(defapp runner
  {:id       :plisp/runner
   :name     "Runner"
   :screen   :stretch
   :version  1
   :min-fw   "1.0"
   :requires #{:display/at-least-128x32}
   :uses     #{:sound}
   :input    #{:raw}
   :store    {:runner/save 64}}
  :init   init
  :update step
  :view   view/draw
  :subs   subscriptions)
