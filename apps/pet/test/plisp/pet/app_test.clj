(ns plisp.pet.app-test
  "CRT1-T0 red tests for CRT1-T7: the save and migrate (apps/pet/CONTRACT.md §7)."
  (:require [clojure.test :refer [deftest is]]
            [plisp.pet.app :as app]
            [plisp.pet.rules :as rules]))

(def child (delay (rules/advance (rules/new-egg nil 777 0) 7200000)))

(deftest the-save-is-versioned
  (is (= {:v 1 :pet @child :alarm-at 5 :badge :hungry}
         (app/->save {:pet @child :alarm-at 5 :badge :hungry :menu {} :idle-at 3 :anim-until nil :frame 9}))))

(deftest migrate-keeps-a-good-save-and-drops-a-bad-one
  (let [s {:v 1 :pet @child :alarm-at 5 :badge nil}]
    (is (= s (app/migrate s))))
  (doseq [bad [nil "x" {} {:v 2 :pet {:stage :child}} {:v 1 :pet "p"} {:v 1 :pet {}}]]
    (is (nil? (app/migrate bad)))))

(deftest the-save-fits-its-cap
  ;; 4096 bytes (the manifest) with a full memorial of 32 entries.
  (let [mem (vec (repeat 32 {:name "Juniper" :species :mote :form :scruffy :days 20 :generation 99 :cause :old-age}))
        p (assoc @child :memorial mem :poops [0 0 0 0] :poop-due [1 2 3 4 5 6])]
    (is (<= (count (.getBytes (pr-str (app/->save {:pet p :alarm-at 99999999999 :badge :hungry})) "UTF-8")) 4096))))

(deftest digest-seed
  (is (= 16909060 (app/digest->seed [1 2 3 4 9]))))

(defn- save-bytes [s] (count (.getBytes (pr-str s) "UTF-8")))

(deftest the-worst-case-save-fits-its-cap
  ;; CONTRACT §7: every time a 13-digit ms value, the longest name, 4 poops, 4 pending poops, a
  ;; full memorial, and counters far above their clamps: ->save clamps them.
  (let [big 9999999999999
        longest (apply max-key count ["Mochi" "Pip" "Biscuit" "Juniper" "Lambda" "Sprout" "Noodle" "Waffle"])
        mem (vec (repeat 32 {:name longest :species :mote :form :scruffy :days 99999 :generation 99999999 :cause :old-age}))
        p (assoc @child :name longest :form :scruffy :generation 99999999 :mistakes 99999999 :young-mistakes 99999999
                 :snacks [big 99999999] :t big :laid-at big :born big :died-at big :seed 4294967295
                 :hunger-drain big :happy-drain big :hunger-zero big :happy-zero big
                 :poops [big big big big] :poops-noted 4 :poop-due [big big big big]
                 :sick? true :sick-for big :wall-offset (- big) :cause :sickness :memorial mem)
        s (app/->save {:pet p :alarm-at big :badge :hungry})]
    (is (= [9999 999 999 [big 99]] ((juxt (comp :generation :pet) (comp :mistakes :pet) (comp :young-mistakes :pet) (comp :snacks :pet)) s)))
    (is (<= (save-bytes s) 4096))))

(deftest subscriptions-stop-the-frames-when-dead
  (is (= {:frames 0 :timer nil} (app/subscriptions {:pet (rules/advance @child 99999999999) :anim-until 5 :idle-at nil})))
  (is (= {:frames 2 :timer 3} (app/subscriptions {:pet @child :anim-until nil :idle-at 3})))
  (is (= 20 (:frames (app/subscriptions {:pet @child :anim-until 5})))))

(deftest save-never-throws
  (doseq [m [{:pet 0} {:pet nil} {} {:pet "x"} {:pet [1 2]}]] (is (map? (app/->save m)))))

(defn- cx [saved] {:now 7200000 :saved saved})

(deftest junk-saves-are-a-new-egg
  (doseq [bad [{:v 1 :pet {:stage :adult}} {:v 1 :pet (assoc @child :t "x")} {:v 1 :pet {:stage :child :t "x"}}
               {:v 1 :pet (dissoc @child :hunger)} {:v 1 :pet (assoc @child :hunger 9)}
               {:v 1 :pet (assoc @child :extra 1)}]]
    (is (nil? (app/migrate bad)))
    (let [[m _] (app/init (cx {:pet/save bad}))]
      (is (= :egg (:stage (:pet m)))))
    (is (= [{:pet/save bad} [[:alarm/clear]]] (app/on-alarm {:pet/save bad} {:now 7200000})))))

(deftest a-fuzz-of-junk-saves-never-throws
  (let [r (java.util.Random. 42)
        junk (fn junk [d]
               (case (.nextInt r (if (pos? d) 9 6))
                 0 nil 1 (.nextInt r 100) 2 "s" 3 :child 4 true 5 (- (.nextInt r 50) 25)
                 6 (vec (repeatedly (.nextInt r 4) #(junk (dec d))))
                 7 (into {} (repeatedly (.nextInt r 4) #(vector (nth [:v :pet :t :stage :hunger :poops :snacks :memorial] (.nextInt r 8)) (junk (dec d)))))
                 8 (let [p @child ks (vec (keys p)) k (nth ks (.nextInt r (count ks)))] (assoc p k (junk (dec d))))))]
    (dotimes [_ 300]
      (let [pet (junk 2) v (case (.nextInt r 3) 0 {:v 1 :pet pet} 1 {:v 1 :pet (junk 2)} (junk 3))]
        (is (nil? (try (app/migrate v) nil (catch Throwable e e))))
        (is (nil? (try (app/init (cx {:pet/save v})) nil (catch Throwable e e))))
        (is (nil? (try (app/on-alarm {:pet/save v} {:now 7200000 :wall nil}) nil (catch Throwable e e))))
        (is (nil? (try (app/->save {:pet pet}) nil (catch Throwable e e))))))))

(deftest every-save-the-app-writes-passes-migrate
  ;; Seeded random play through the rules (acts, advances, wall clocks, gaps, bedtimes, new eggs
  ;; after death): every state saves, and migrate returns that save unchanged (§7).
  (let [seen (atom #{}) bad (atom [])
        gens (atom 0) mem (atom 0)]
    (doseq [seed (range 150)]
      (let [r (java.util.Random. seed)]
        (loop [p (rules/new-egg nil seed 0) now 0 i 0]
          (when (< i 400)
            (let [k (.nextInt r 20)
                  now (+ now (case (.nextInt r 4) 0 (.nextInt r 60000) 1 (.nextInt r 3600000)
                               2 (.nextInt r 14400000) (.nextInt r 86400000)))
                  p' (cond
                       (= :dead (:stage p)) (rules/new-egg p (:seed p) now)
                       (< k 10) (rules/act p ([:meal :snack :clean :medicine :meal :clean :meal :lights :snack :medicine] k) now)
                       (< k 12) (rules/set-wall p (+ 1700000000000 (* 1000 (.nextInt r 2000000))) now)
                       (< k 13) (rules/sleep-through p now)
                       (< k 14) (rules/set-bedtime (rules/advance p now) (* 60 (.nextInt r 24)))
                       :else (rules/advance p now))
                  s (app/->save {:pet p' :alarm-at (rules/next-call-at p') :badge (first (rules/needs p'))})]
              (swap! seen conj [(:stage p') (:form p') (:asleep? p')])
              (when-not (= s (app/migrate s)) (swap! bad conj p'))
              (recur p' now (inc i)))))))
    ;; Long neglect (gaps of 1-30 days) and many generations: keep going past 100, with the
    ;; 32-entry memorial full (CRT1-T8; the reviewer's roundtrip3 style 0).
    (doseq [seed (range 2)]
      (let [r (java.util.Random. (+ 1000 seed))]
        (loop [p (rules/new-egg nil seed 0) now 0 i 0]
          (when (< i 400)
            (let [k (.nextInt r 24)
                  now (+ now (* 86400000 (inc (.nextInt r 30))))
                  p' (cond
                       (= :dead (:stage p)) (if (< k 20) (rules/new-egg p (:seed p) now) (rules/advance p now))
                       (< k 2) (rules/set-wall p (+ 1700000000000 (* 60000 (.nextInt r 1440))) now)
                       (< k 13) (rules/act p ([:snack :snack :snack :snack :snack :lights] (mod k 6)) now)
                       :else (rules/advance p now))
                  s (app/->save {:pet p' :alarm-at (rules/next-call-at p') :badge (first (rules/needs p'))})]
              (swap! gens max (:generation p'))
              (swap! mem max (count (:memorial p')))
              (when-not (= s (app/migrate s)) (swap! bad conj p'))
              (recur p' now (inc i)))))))
    (is (empty? @bad) (str (count @bad) " rejected, first " (first @bad)))
    (is (> @gens 100) (str "generations reached: " @gens))
    (is (= 32 @mem) "the memorial is full")
    (is (every? @seen [[:egg nil false] [:baby nil true] [:child nil true] [:adult :bright false] [:adult :scruffy false] [:dead :bright false]]))))
