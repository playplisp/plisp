(ns plisp.rps.app
  "Rock Paper Scissors: wiring, save and migrate (CRT1-T6). Contract: apps/rps/CONTRACT.md §1,
  §3, §6, §7. CRT1-T0 stub: the manifest is contract data; the handlers are CRT1-T6's."
  (:require [plisp.app :refer [defapp]]
            [plisp.hash :as hash]
            [plisp.rps.art :as art]
            [plisp.rps.rules :as rules]
            [plisp.rps.view :as view]))

(defn migrate
  "(migrate v) -> {:v 1 :won n :lost n}: a map with :v 1 and non-negative integers :won and
  :lost is kept; anything else -> {:v 1 :won 0 :lost 0}. Never throws (§7)."
  [v]
  (let [nat? #(and (integer? %) (not (neg? %)))]
    (if (and (map? v) (= 1 (:v v)) (nat? (:won v)) (nat? (:lost v)))
      v
      {:v 1 :won 0 :lost 0})))

(defn ->save
  "(->save m) -> {:v 1 :won .. :lost ..} from (:record m)."
  [m]
  {:v 1 :won (get-in m [:record :won]) :lost (get-in m [:record :lost])})

(defn init
  "(init cx) -> [(rules/new-match record seed) []]; record from the save, seed
  (rules/digest->seed (hash/digest (:now cx)))."
  [cx]
  (let [save (migrate (get-in cx [:saved :rps/save]))]
    [(rules/new-match {:won (:won save) :lost (:lost save)}
                      (rules/digest->seed (hash/digest (:now cx))))
     []]))

(defn step
  "(step m event cx) -> [m effects] (§3, §6)."
  [m event cx]
  (let [[tag a] event
        now (:now cx)
        throw! (fn [t]
                 (let [m' (rules/throw-hand m t now)]
                   [m' (if (get-in cx [:caps :sound])
                         [[:sfx (case (:result m') :win :win :lose :lose :tie)]]
                         [])]))
        advance (fn []
                  (let [m' (rules/next-round m)]
                    [m' (if (= :over (:state m')) [[:store/put :rps/save (->save m')]] [])]))]
    (case (:state m)
      :choose (case tag
                :input/digit (if (<= 1 a 3) (throw! (art/throws (dec a))) [m []])
                :input/next [(rules/move-cursor m a) []]
                :input/prev [(rules/move-cursor m (- a)) []]
                :input/select (throw! (art/throws (:cursor m)))
                [m []])
      :reveal (case tag
                :input/digit (if (<= 1 a 3) (advance) [m []])
                :input/select (advance)
                :timer (if (>= now (:reveal-until m)) (advance) [m []])
                [m []])
      :over (if (= :input/select tag)
              [(rules/new-match (:record m) (:seed m)) []]
              [m []])
      [m []])))

(defn subscriptions
  "(subscriptions m) -> (rules/subscriptions m)."
  [m]
  (rules/subscriptions m))

(defapp rps
  {:id       :plisp/rps
   :name     "Rock Paper Scissors"
   :screen   :stretch
   :version  1
   :min-fw   "1.0"
   :requires #{:display/at-least-128x32 :input/select}
   :uses     #{:sound}
   :store    {:rps/save 64}}
  :init   init
  :update step
  :view   view/draw
  :subs   subscriptions)
