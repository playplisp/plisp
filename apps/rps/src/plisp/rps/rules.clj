(ns plisp.rps.rules
  "Rock Paper Scissors: the model and every transition (CRT1-T6). Contract: apps/rps/CONTRACT.md
  §2, §4. Design: docs/workstreams/WS-AP/rps-design.md.
  CRT1-T0 stub: the constants are contract data; the functions are CRT1-T6's."
  (:require [plisp.rand :as rand]
            [plisp.rps.art :as art]))

(def wins-to-take "Round wins that take the match (best of five)." 3)
(def reveal-ms "How long a shown round stays before the next one." 1500)

(defn beats?
  "(beats? a b) -> true when throw a beats throw b: rock > scissors > paper > rock."
  [a b]
  (contains? #{[:rock :scissors] [:scissors :paper] [:paper :rock]} [a b]))

(defn outcome
  "(outcome you calc) -> :win, :lose or :tie, for the player."
  [you calc]
  (cond (beats? you calc) :win (beats? calc you) :lose :else :tie))

(defn digest->seed
  "(digest->seed d) -> the first 4 bytes of `d`, big-endian (runner CONTRACT §11.1)."
  [d]
  (reduce (fn [acc b] (+ (* acc 256) b)) 0 (take 4 d)))

(defn start-round
  "(start-round m) -> m in :choose with the calculator's pick drawn NOW, before any key
  (ASK-0047): [n s'] := (rand/int seed 3); :calc-pick := (art/throws n); :seed := s';
  :pick, :result and :reveal-until nil (§4.1)."
  [m]
  (let [[n s'] (rand/int (:seed m) 3)]
    (assoc m :calc-pick (art/throws n) :seed s' :state :choose :pick nil :result nil
           :reveal-until nil)))

(defn new-match
  "(new-match record seed) -> a match at round 1, 0-0, cursor 0, the first round started with
  `start-round` (§4.1)."
  [record seed]
  (start-round {:state :choose :round 1 :you 0 :calc 0 :cursor 0 :record record :seed seed}))

(defn throw-hand
  "(throw-hand m t now) -> m in :reveal: :pick t, :result (outcome t calc-pick), the round win
  counted, :reveal-until (+ now reveal-ms). :calc-pick and :seed are NOT changed (§4.2). Only in
  :choose; else m."
  [m t now]
  (if (not= :choose (:state m))
    m
    (let [r (outcome t (:calc-pick m))]
      (cond-> (assoc m :pick t :result r :state :reveal :reveal-until (+ now reveal-ms))
        (= r :win) (update :you inc)
        (= r :lose) (update :calc inc)))))

(defn next-round
  "(next-round m) -> from :reveal: :over when a side has `wins-to-take` (the record counted),
  else the next round (`start-round`; a tie keeps :round) (§4.3)."
  [m]
  (if (not= :reveal (:state m))
    m
    (if (or (= wins-to-take (:you m)) (= wins-to-take (:calc m)))
      (-> m
          (assoc :state :over :reveal-until nil)
          (update-in [:record (if (= wins-to-take (:you m)) :won :lost)] inc))
      (start-round (cond-> m (not= :tie (:result m)) (update :round inc))))))

(defn move-cursor
  "(move-cursor m n) -> :cursor + n, clamped to 0..2 (no wrap). Only in :choose."
  [m n]
  (if (= :choose (:state m))
    (assoc m :cursor (max 0 (min 2 (+ (:cursor m) n))))
    m))

(defn subscriptions
  "(subscriptions m) -> {:frames 0 :timer (:reveal-until m)}."
  [m]
  {:frames 0 :timer (:reveal-until m)})
