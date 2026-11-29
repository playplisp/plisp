(ns plisp.pet.rules-test
  "CRT1-T0 red tests for CRT1-T3: Pocket Pet's rules (apps/pet/CONTRACT.md §2, §3). Sources:
  docs/workstreams/WS-AP/pet-app-mvp.md \"Pet rules\", \"Life stages\", \"Death\", \"Fairness rules\",
  \"Time, sleep and attention calls\", \"Testing\" (the property: advancing to t1 and then to t2
  gives exactly the same pet as advancing straight to t2; plan §6)."
  (:require [clojure.test :refer [deftest is testing]]
            [clojure.test.check :as tc]
            [clojure.test.check.generators :as gen]
            [clojure.test.check.properties :as prop]
            [plisp.pet.art :as art]
            [plisp.pet.rules :as rules]
            [plisp.rand :as rand]))

(defn- passes?
  "The :pass? of a quick-check result; an exception inside the property (a stub's \"not
  implemented\") is rethrown, so the report names it."
  [r]
  (when (instance? Throwable (:result r)) (throw (:result r)))
  (:pass? r))

(def m 60000)
(def egg (delay (rules/new-egg nil 777 0)))
(def baby (delay (rules/advance @egg 120000)))     ; hatched at 120000
(defn at [minutes] (rules/advance @baby (+ 120000 (* minutes m))))

(deftest a-new-egg
  (let [e @egg [n s] (rand/int 777 2)]
    (is (= [:egg 0 0 1 nil] ((juxt :stage :t :laid-at :generation :name) e)))
    (is (= (art/species n) (:species e)))
    (is (= s (:seed e)))
    (is (= [4 4 [] false true []] ((juxt :hunger :happy :poops :sick? :lights? :memorial) e)))))

(deftest the-egg-hatches-after-2-minutes-with-a-name-from-the-seed
  (is (= :egg (:stage (rules/advance @egg 119999))))
  (let [b @baby [n s] (rand/int (:seed @egg) 64)]
    (is (= [:baby 120000 (art/names n) s] ((juxt :stage :born :name :seed) b)))))

(deftest a-baby-s-meters-drop-twice-as-fast
  ;; Hunger every 75 min, happy every 60 min, at rate 2 for the first hour (§3.3).
  (is (= [4 4] ((juxt :hunger :happy) (at 29))))
  (is (= [4 3] ((juxt :hunger :happy) (at 30))))
  (is (= 4 (:hunger (rules/advance @baby (+ 120000 2249999)))))
  (is (= 3 (:hunger (rules/advance @baby (+ 120000 2250000))))))

(deftest a-child-at-one-hour-drains-at-rate-1
  (is (= [:child 3 2] ((juxt :stage :hunger :happy) (at 60))))
  (is (= 3 (:hunger (rules/advance @baby (dec (+ 120000 (* 90 m)))))))
  (is (= [2 2] ((juxt :hunger :happy) (at 90))))
  (is (= [2 1] ((juxt :hunger :happy) (at 120))))
  (is (= [1 0] ((juxt :hunger :happy) (at 180)))))

(deftest meals-and-snacks
  (let [p (at 120)
        fed (rules/act p :meal (:t p))
        sn (rules/act p :snack (:t p))]
    (is (= 3 (:hunger fed)))
    (is (= 2 (:happy sn)))
    (is (= 4 (:hunger (rules/act (rules/act (rules/act p :meal (:t p)) :meal (:t p)) :meal (:t p)))) "capped at 4")
    (testing "a poop lands 90 awake minutes after a meal"
      (is (= 0 (count (:poops (rules/advance fed (+ (:t p) (dec (* 90 m))))))))
      (is (= 1 (count (:poops (rules/advance fed (+ (:t p) (* 90 m))))))))))

(deftest a-fifth-snack-in-a-day-is-a-stomachache
  (let [p (at 120)
        snacks (fn [n] (reduce (fn [q _] (rules/act q :snack (:t p))) p (range n)))]
    (is (not (:sick? (snacks 4))))
    (is (:sick? (snacks 5)))))

(deftest three-poops-make-it-sick-and-clean-and-medicine-fix-it
  (let [p (at 120)
        p3 (rules/advance (reduce (fn [q _] (rules/act q :meal (:t p))) p (range 3)) (+ (:t p) (* 90 m)))]
    (is (= 3 (count (:poops p3))))
    (is (:sick? p3))
    (is (= [:sick :poop] (filterv #{:sick :poop} (rules/needs p3))))
    (let [c (rules/act p3 :clean (:t p3))]
      (is (= [] (:poops c)))
      (is (:sick? c) "clean does not cure")
      (is (not (:sick? (rules/act c :medicine (:t c))))))))

(deftest care-mistakes
  ;; A meter at 0 for 15 awake minutes is one mistake, once; happy reaches 0 at 180 min.
  (is (= 0 (:mistakes (at 194))))
  (is (= 1 (:mistakes (at 195))))
  (is (= 1 (:mistakes (at 254))) "once, however long it stays at 0")
  (is (= 2 (:mistakes (at 255))) "hunger reached 0 at 240 min")
  (testing "a poop on the floor for 60 minutes"
    (let [p (at 120) q (rules/act p :meal (:t p))]
      (is (= 1 (- (:mistakes (rules/advance q (+ (:t p) (* 150 m))))
                  (:mistakes (rules/advance q (+ (:t p) (dec (* 150 m))))))))))
  (testing "mistakes as a baby or child count for the adult form"
    (is (= (:mistakes (at 300)) (:young-mistakes (at 300))))))

(deftest death-from-hunger-after-12-awake-hours
  ;; Hunger reaches 0 at 240 min after the hatch (14520000); 12 h later it dies.
  (let [t0 (+ 120000 (* 240 m)) d (+ t0 43200000)
        alive (rules/advance @baby (dec d)) dead (rules/advance @baby d)]
    (is (= 0 (:hunger (rules/advance @baby t0))))
    (is (not= :dead (:stage alive)))
    (is (= [:dead :hunger d] ((juxt :stage :cause :died-at) dead)))
    (is (= [{:name (:name @baby) :species (:species @baby) :form nil :days 1 :generation 1 :cause :hunger}]
           (:memorial dead)))
    (testing "a dead pet does not change"
      (is (= (assoc dead :t (+ d 999)) (rules/advance dead (+ d 999)))))
    (testing "a new egg carries the generation and the memorial"
      (let [e (rules/new-egg dead 5 (+ d 10))]
        (is (= [:egg 2 (:memorial dead)] ((juxt :stage :generation :memorial) e)))))))

(deftest death-from-untreated-sickness
  (let [p (at 120)
        s (reduce (fn [q _] (rules/act q :snack (:t p))) p (range 5))
        s (reduce (fn [q _] (rules/act q :meal (:t p))) s (range 4))]
    (is (:sick? s))
    (is (= :sickness (:cause (rules/advance s (+ (:t p) 43200000)))))))

(deftest old-age
  ;; Fed every hour and cleaned: the adult (bright: few young mistakes) dies at the start of day
  ;; (life-days p), born + (life-days - 1) days (§3.5).
  (let [p (reduce (fn [q h] (let [t (+ 120000 (* h 60 m))]
                              (-> q (rules/act :meal t) (rules/act :clean t))))
                  @baby (range 1 (* 24 25)))]
    (is (= :dead (:stage p)))
    (is (= :old-age (:cause p)))
    (is (= :bright (:form p)))
    (is (= (+ 120000 (* (dec (rules/life-days p)) rules/day-ms)) (:died-at p)))))

(deftest life-days-shrink-with-mistakes
  (is (= [20 20 19 15 8 8] (mapv #(rules/life-days {:mistakes %}) [0 1 2 10 24 99]))))

(deftest sleep-freezes-the-meters
  ;; Wall 21:10 at (at 118): asleep at once; at 07:00 it wakes and the lights come on.
  (let [p (at 118)
        n (rules/set-wall p (* 1270 m) (:t p))
        wake (+ (:t p) (* 590 m))]
    (is (:asleep? n))
    (is (= [:lights] (rules/needs n)))
    (is (= ((juxt :hunger :happy) n) ((juxt :hunger :happy) (rules/advance n (dec wake)))))
    (is (not (:asleep? (rules/advance n wake))))
    (testing "the lights still on at bedtime + 30 min is one mistake"
      (is (= (inc (:mistakes n)) (:mistakes (rules/advance n (+ (:t p) (* 20 m))))))
      (is (= (:mistakes n) (:mistakes (rules/advance (rules/act n :lights (:t n)) (+ (:t p) (* 20 m)))))))
    (testing "while it sleeps, only :lights acts"
      (is (= n (rules/act n :meal (:t n)))))))

(deftest a-gap-counts-as-sleep
  (let [p (at 118) g (rules/sleep-through p (+ (:t p) 99999999))]
    (is (= (+ (:t p) 99999999) (:t g)))
    (is (= ((juxt :hunger :happy :mistakes :stage) p) ((juxt :hunger :happy :mistakes :stage) g)))
    (is (= (+ (:born p) 99999999) (:born g)))
    (is (nil? (:wall-offset g)))))

(deftest the-next-call
  ;; The first new need of a fresh baby: happy at 0, 180 min after the hatch.
  (is (= (+ 120000 (* 180 m)) (rules/next-call-at @baby)))
  (is (= (+ 120000 (* 180 m)) (rules/next-call-at @egg)))
  (is (= (+ 120000 (* 240 m)) (rules/next-call-at (at 180))) "then hunger at 0")
  (is (nil? (rules/next-call-at (rules/advance @baby 99999999999))) "dead"))

(deftest needs-and-mood
  (is (= [] (rules/needs @egg)))
  (is (= :happy (rules/mood @baby)))
  (is (= [:hungry :unhappy] (rules/needs (at 240))))
  (is (= :sad (rules/mood (at 240))))
  (is (= :ok (rules/mood (at 120)))))

;; --- the property --------------------------------------------------------------------------

(def ^:private gen-steps
  (gen/vector (gen/tuple (gen/choose 0 20000000) (gen/elements [:meal :snack :clean :medicine :lights]))
              0 25))

(defn- build [seed wall steps]
  (reduce (fn [p [dt a]] (rules/act p a (+ (:t p) dt)))
          (cond-> (rules/new-egg nil seed 0) wall (rules/set-wall wall 0))
          steps))

(deftest advancing-in-two-steps-equals-one
  (is (passes? (tc/quick-check 300
                (prop/for-all [seed gen/nat
                               wall (gen/one-of [(gen/return nil) (gen/choose 0 86399999)])
                               steps gen-steps
                               d1 (gen/choose 0 200000000)
                               d2 (gen/choose 0 200000000)]
                  (let [p (build seed wall steps) t1 (+ (:t p) d1) t2 (+ t1 d2)]
                    (= (rules/advance (rules/advance p t1) t2) (rules/advance p t2))))))))

(deftest advance-to-the-same-time-changes-nothing
  (is (passes? (tc/quick-check 100
                (prop/for-all [seed gen/nat steps gen-steps]
                  (let [p (build seed nil steps)] (= p (rules/advance p (:t p)) (rules/advance p (dec (:t p))))))))))

;; --- added by CRT1-T3 ----------------------------------------------------------------------

(def ^:private contract-keys
  "CONTRACT.md §2.1: exactly these keys."
  #{:t :stage :species :name :form :generation :laid-at :born :seed :hunger :happy
    :hunger-drain :happy-drain :hunger-zero :happy-zero :hunger-noted? :happy-noted?
    :poops :poops-noted :poop-due :sick? :sick-for :snacks :mistakes :young-mistakes
    :lights? :asleep? :night-noted? :wall-offset :bedtime :waketime :cause :died-at :memorial})

(deftest the-literal-child-and-the-keys
  ;; CONTRACT.md §8 "The literal child" and §3.8 (its next call, 10920000).
  (let [c (rules/advance @egg 7200000)]
    (is (= [:child "Scoot" 120000 2 2 2820000 120000]
           ((juxt :stage :name :born :hunger :happy :hunger-drain :happy-drain) c)))
    (is (= 10920000 (rules/next-call-at c)))
    (is (= contract-keys (set (keys @egg)) (set (keys c))
           (set (keys (rules/advance @baby 99999999999)))))))

(deftest pending-poops-are-capped-at-4
  ;; CONTRACT.md §2.1 :poop-due (plan owner, 2026-11-20): a fifth pending poop is not added.
  (let [p (at 120)
        q (reduce (fn [q _] (rules/act q :meal (:t p))) p (range 20))]
    (is (= 4 (count (:poop-due q))))
    (is (= 4 (count (:poops (rules/advance q (+ (:t p) (* 90 m)))))))))
