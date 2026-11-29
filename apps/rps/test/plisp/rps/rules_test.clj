(ns plisp.rps.rules-test
  "CRT1-T0 red tests for CRT1-T6 (apps/rps/CONTRACT.md §4, §7, §8). The property is the plan's
  (§6): the calculator's pick does not depend on the player's key (rps-design.md §2,
  (ASK-0047))."
  (:require [clojure.test :refer [deftest is]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.rand :as rand]
            [plisp.rps.app :as app]
            [plisp.rps.art :as art]
            [plisp.rps.rules :as rules]
            [plisp.runner.core :as core]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(deftest who-beats-whom
  (is (rules/beats? :rock :scissors))
  (is (rules/beats? :scissors :paper))
  (is (rules/beats? :paper :rock))
  (is (not (rules/beats? :rock :paper)))
  (is (not (rules/beats? :rock :rock)))
  (is (= [:win :lose :tie] [(rules/outcome :paper :rock) (rules/outcome :paper :scissors)
                            (rules/outcome :paper :paper)])))

(deftest a-round-draws-its-pick-from-the-seed
  (let [[n s'] (rand/int 777 3)
        m (rules/start-round {:seed 777 :state :reveal :pick :rock :result :win :reveal-until 5})]
    (is (= (art/throws n) (:calc-pick m)))
    (is (= s' (:seed m)))
    (is (= [:choose nil nil nil] ((juxt :state :pick :result :reveal-until) m)))))

(deftest a-new-match
  (let [m (rules/new-match {:won 2 :lost 1} 777)]
    (is (= [:choose 1 0 0 0 {:won 2 :lost 1}] ((juxt :state :round :you :calc :cursor :record) m)))
    (is (= (rules/start-round (assoc m :seed 777)) m))))

(deftest migrate-never-throws
  (is (= {:v 1 :won 2 :lost 0} (app/migrate {:v 1 :won 2 :lost 0})))
  (doseq [bad [nil {:v 1 :won 2} {:v 2 :won 1 :lost 1} {:v 1 :won "2" :lost 0} 7]]
    (is (= {:v 1 :won 0 :lost 0} (app/migrate bad)))))

;; --- the property ----------------------------------------------------------------------------

(def ^:private gen-key
  (gen/one-of [(gen/fmap (fn [d] [:input/digit d]) (gen/choose 1 3))
               (gen/fmap (fn [n] [:input/next n]) (gen/choose 1 2))
               (gen/fmap (fn [n] [:input/prev n]) (gen/choose 1 2))
               (gen/return [:input/select])]))

(defn- picks
  "Play `keys` from a match on `seed`; the vector of :calc-pick at the start of each round."
  [seed keys]
  (let [cx core/default-cx
        m0 (rules/new-match {:won 0 :lost 0} seed)]
    (loop [m m0, [k & more] keys, now 0, out [(:calc-pick m0)]]
      (if-not k
        out
        (let [[m' _] ((:update app/rps) m k (assoc cx :now now))
              started? (and (= :choose (:state m')) (not= :choose (:state m)))]
          (recur m' more (+ now 100) (if started? (conj out (:calc-pick m')) out)))))))

(deftest a-throw-never-changes-the-pick
  (is (passes? (tc/quick-check 300
                (prop/for-all [seed gen/nat d (gen/choose 1 3)]
                  (let [m (rules/new-match {:won 0 :lost 0} seed)
                        [m' _] ((:update app/rps) m [:input/digit d] (assoc core/default-cx :now 9))]
                    (and (= :reveal (:state m'))
                         (= (:calc-pick m) (:calc-pick m'))
                         (= (:seed m) (:seed m')))))))))

(deftest the-picks-do-not-depend-on-the-keys
  ;; Two players on the same seed, with different keys: the sequence of picks of one is a prefix
  ;; of the other's (they may play a different number of rounds).
  (is (passes? (tc/quick-check 200
                (prop/for-all [seed gen/nat
                               a (gen/vector gen-key 0 40)
                               b (gen/vector gen-key 0 40)]
                  (let [pa (picks seed a) pb (picks seed b) n (min (count pa) (count pb))]
                    (= (take n pa) (take n pb))))))))

(deftest the-picks-do-not-depend-on-the-keys-500
  (is (passes? (tc/quick-check 600
                (prop/for-all [seed gen/nat
                               a (gen/vector gen-key 0 60)
                               b (gen/vector gen-key 0 60)]
                  (let [pa (picks seed a) pb (picks seed b) n (min (count pa) (count pb))]
                    (= (take n pa) (take n pb))))))))
