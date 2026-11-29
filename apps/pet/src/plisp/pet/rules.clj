(ns plisp.pet.rules
  "Pocket Pet's rules: the model, `advance` (catch-up), the actions, care mistakes, death,
  `next-call-at` (CRT1-T3). Contract: apps/pet/CONTRACT.md §2, §3. Design:
  docs/workstreams/WS-AP/pet-app-mvp.md \"Pet rules\" and \"Time, sleep and attention calls\",
  with docs/design/clojure-apps.md §11. Pure; every time is a monotonic ms argument.
  The constants are contract data (CRT1-T0); the functions are CRT1-T3's."
  (:require [plisp.pet.art :as art]
            [plisp.rand :as rand]))

(def minute 60000)
(def day-ms "One day." 86400000)
(def egg-ms "The egg hatches this long after it is laid (real time)." 120000)
(def baby-ms "A baby becomes a child this long after hatching (real time)." 3600000)
(def hunger-ms "Hunger drops one heart per this much drain." 4500000)
(def happy-ms "Happy drops one heart per this much drain." 3600000)
(def poop-ms "A poop lands this long (awake) after each meal or snack." 5400000)
(def max-poops "Poops on the floor, at most." 4)
(def sick-poops "This many poops on the floor make the pet sick." 3)
(def max-snacks "Snacks a day; one more makes the pet sick." 4)
(def zero-mistake-ms "A meter at 0 this long (awake) is one care mistake." 900000)
(def poop-mistake-ms "A poop on the floor this long (awake) is one care mistake." 3600000)
(def lights-mistake-ms "The lights still on this long after bedtime is one care mistake." 1800000)
(def neglect-ms "Hunger at 0, or sick, this long (awake) kills the pet." 43200000)
(def bright-mistakes "Young (baby and child) mistakes, at most, for the bright adult form." 3)
(def memorial-cap "Memorial entries, at most (the oldest are dropped)." 32)
(def default-bedtime "Minutes after midnight (21:00)." 1260)
(def default-waketime "Minutes after midnight (07:00)." 420)

(def ^:private call-horizon-ms "`next-call-at` looks this far ahead (§3.8)." (* 30 day-ms))

;; --- helpers --------------------------------------------------------------------------------

(defn life-days
  "(life-days p) -> (max 8 (- 20 (quot (:mistakes p) 2))): the adult dies at the start of this
  day of its life, born + (life-days - 1) days (§3.5)."
  [p]
  (max 8 (- 20 (quot (:mistakes p) 2))))

(defn- hatched? [p] (contains? #{:baby :child :adult} (:stage p)))

(defn- active?
  "Time counts for the meters, poops and sickness only while hatched, alive and awake (§3.3)."
  [p]
  (and (hatched? p) (not (:asleep? p))))

(defn- rate [p] (if (or (= :baby (:stage p)) (:sick? p)) 2 1))

(defn- ceil-quot [a b] (quot (+ a b -1) b))

(defn- time-of-day
  "Wall ms after midnight at (:t p), or nil without a wall clock (§3.4)."
  [p]
  (when-let [off (:wall-offset p)] (mod (+ (:t p) off) day-ms)))

(defn- in-sleep-window?
  "Is wall time `tod` between the bedtime and the wake time (across midnight)?"
  [p tod]
  (let [b (* minute (:bedtime p)) w (* minute (:waketime p))]
    (cond (< w b) (or (>= tod b) (< tod w))
          (< b w) (and (>= tod b) (< tod w))
          :else false)))

(defn- should-sleep? [p]
  (let [tod (time-of-day p)] (boolean (and tod (hatched? p) (in-sleep-window? p tod)))))

(defn- since-bedtime
  "Wall ms since the last bedtime at (:t p); nil without a wall clock."
  [p]
  (when-let [tod (time-of-day p)] (mod (- tod (* minute (:bedtime p))) day-ms)))

(defn- day-of-life [p] (quot (- (:t p) (:born p)) day-ms))

(defn- mistake
  "One care mistake; it also counts as a young one while the pet is a baby or a child."
  [p]
  (cond-> (update p :mistakes inc)
    (#{:baby :child} (:stage p)) (update :young-mistakes inc)))

(defn- fall-sick [p] (if (:sick? p) p (assoc p :sick? true :sick-for 0)))

(defn- die [p cause]
  (let [entry {:name (:name p) :species (:species p) :form (:form p)
               :days (inc (day-of-life p)) :generation (:generation p) :cause cause}]
    (assoc p :stage :dead :cause cause :died-at (:t p)
           :memorial (vec (take-last memorial-cap (conj (vec (:memorial p)) entry))))))

;; --- consuming time (§3.3) ------------------------------------------------------------------

(defn- consume-meter [p meter drain zero r dt]
  (if (pos? (meter p))
    (update p drain - (* r dt))
    (update p zero + dt)))

(defn- consume
  "Lowers the drains, ages the zero spells, the poops and the sickness, and brings the coming
  poops closer, over `dt` ms. Nothing moves unless the pet is hatched, alive and awake. Never
  crosses an event: `advance` stops at each one."
  [p dt]
  (if (and (pos? dt) (active? p))
    (let [r (rate p)]
      (cond-> (-> p
                  (consume-meter :hunger :hunger-drain :hunger-zero r dt)
                  (consume-meter :happy :happy-drain :happy-zero r dt)
                  (update :poops (fn [ps] (mapv #(+ % dt) ps)))
                  (update :poop-due (fn [ds] (mapv #(- % dt) ds))))
        (:sick? p) (update :sick-for + dt)))
    p))

(defn- run-to
  "The pet at `t`, consuming the time up to it (no event lies before `t`)."
  [p t]
  (assoc (consume p (- t (:t p))) :t t))

;; --- the events at one moment, in the order of §3.5 -----------------------------------------

(defn- hatch [p]
  (if (and (= :egg (:stage p)) (>= (:t p) (+ (:laid-at p) egg-ms)))
    (let [[n s] (rand/int (:seed p) (count art/names))]
      (assoc p :stage :baby :born (:t p) :name (art/names n) :seed s
             :hunger-drain hunger-ms :happy-drain happy-ms))
    p))

(defn- grow [p]
  (case (:stage p)
    :baby (if (>= (:t p) (+ (:born p) baby-ms)) (assoc p :stage :child) p)
    :child (if (>= (:t p) (+ (:born p) day-ms))
             (assoc p :stage :adult
                    :form (if (<= (:young-mistakes p) bright-mistakes) :bright :scruffy))
             p)
    p))

(defn- old-age-at [p] (+ (:born p) (* (dec (life-days p)) day-ms)))

(defn- old-age [p]
  (if (and (= :adult (:stage p)) (>= (:t p) (old-age-at p))) (die p :old-age) p))

(defn- sleep-or-wake [p]
  (let [should (should-sleep? p)]
    (cond (or (not (hatched? p)) (= should (boolean (:asleep? p)))) p
          should (assoc p :asleep? true)
          :else (assoc p :asleep? false :lights? true :night-noted? false))))

(defn- lights-mistake [p]
  (if (and (hatched? p) (:asleep? p) (:lights? p) (not (:night-noted? p))
           (some-> (since-bedtime p) (>= lights-mistake-ms)))
    (assoc (mistake p) :night-noted? true)
    p))

(defn- drop-meter [p meter drain zero noted period]
  (if (and (pos? (meter p)) (<= (drain p) 0))
    (let [q (-> p (update meter dec) (update drain + period))]
      (if (zero? (meter q)) (assoc q zero 0 noted false) q))
    p))

(defn- drops [p]
  (if (active? p)
    (-> p
        (drop-meter :hunger :hunger-drain :hunger-zero :hunger-noted? hunger-ms)
        (drop-meter :happy :happy-drain :happy-zero :happy-noted? happy-ms))
    p))

(defn- zero-mistake [p zero noted]
  (if (and (some-> (zero p) (>= zero-mistake-ms)) (not (noted p)))
    (assoc (mistake p) noted true)
    p))

(defn- zero-mistakes [p]
  (if (hatched? p)
    (-> p (zero-mistake :hunger-zero :hunger-noted?) (zero-mistake :happy-zero :happy-noted?))
    p))

(defn- poops-land [p]
  (let [[landed coming] (split-with #(<= % 0) (:poop-due p))]
    (if (and (hatched? p) (seq landed))
      (let [q (assoc p :poop-due (vec coming)
                     :poops (reduce (fn [ps _] (if (< (count ps) max-poops) (conj ps 0) ps))
                                    (:poops p) landed))]
        (if (>= (count (:poops q)) sick-poops) (fall-sick q) q))
      p)))

(defn- poop-mistakes [p]
  (if (hatched? p)
    (loop [q p]
      (let [age (get (:poops q) (:poops-noted q))]
        (if (and age (>= age poop-mistake-ms))
          (recur (update (mistake q) :poops-noted inc))
          q)))
    p))

(defn- neglect [p]
  (cond (not (hatched? p)) p
        (and (zero? (:hunger p)) (some-> (:hunger-zero p) (>= neglect-ms))) (die p :hunger)
        (and (:sick? p) (some-> (:sick-for p) (>= neglect-ms))) (die p :sickness)
        :else p))

(defn- settle
  "Applies every event due at (:t p), in the order of §3.5, until none is left."
  [p]
  (let [q (-> p hatch grow old-age sleep-or-wake lights-mistake drops zero-mistakes
              poops-land poop-mistakes neglect)]
    (if (= q p) p (recur q))))

;; --- when the next event comes --------------------------------------------------------------

(defn- until-wall
  "Ms after (:t p) until wall time `x` (ms after midnight) comes next, strictly later."
  [tod x]
  (let [d (mod (- x tod) day-ms)] (if (zero? d) day-ms d)))

(defn- next-event-time
  "The earliest time after (:t p) at which an event falls due, or nil (a settled `p`)."
  [p]
  (let [t (:t p)
        stage (:stage p)
        tod (time-of-day p)
        r (rate p)
        after (fn [d] (when (and d (pos? d)) (+ t d)))
        meter-times (fn [meter drain zero noted]
                      (if (pos? (meter p))
                        [(after (ceil-quot (drain p) r))]
                        [(when-not (noted p) (after (- zero-mistake-ms (zero p))))]))
        candidates
        (concat
         (case stage
           :egg [(+ (:laid-at p) egg-ms)]
           :baby [(+ (:born p) baby-ms)]
           :child [(+ (:born p) day-ms)]
           :adult [(old-age-at p)]
           [])
         (when (and tod (hatched? p) (not= (:bedtime p) (:waketime p)))
           [(+ t (until-wall tod (* minute (:bedtime p))))
            (+ t (until-wall tod (* minute (:waketime p))))])
         (when (and tod (hatched? p) (:asleep? p) (:lights? p) (not (:night-noted? p)))
           [(after (- lights-mistake-ms (since-bedtime p)))])
         (when (active? p)
           (concat
            (meter-times :hunger :hunger-drain :hunger-zero :hunger-noted?)
            (meter-times :happy :happy-drain :happy-zero :happy-noted?)
            [(when (zero? (:hunger p)) (after (- neglect-ms (:hunger-zero p))))
             (after (first (:poop-due p)))
             (some->> (get (:poops p) (:poops-noted p)) (- poop-mistake-ms) after)
             (when (:sick? p) (after (- neglect-ms (:sick-for p))))])))
        ts (filter #(and % (> % t)) candidates)]
    (when (seq ts) (reduce min ts))))

;; --- the public rules -----------------------------------------------------------------------

(defn new-egg
  "(new-egg prev seed now) -> an egg laid at `now` (§3.1). `prev` is nil or the dead pet: the
  generation goes up by one and the memorial, the bedtime, the wake time and the wall offset
  carry over. The species is (art/species (first (rand/int seed 2)))."
  [prev seed now]
  (let [[n s] (rand/int seed (count art/species))]
    {:t now :stage :egg :species (art/species n) :name nil :form nil
     :generation (if prev (inc (:generation prev)) 1)
     :laid-at now :born nil :seed s
     :hunger 4 :happy 4 :hunger-drain hunger-ms :happy-drain happy-ms
     :hunger-zero nil :happy-zero nil :hunger-noted? false :happy-noted? false
     :poops [] :poops-noted 0 :poop-due [] :sick? false :sick-for nil
     :snacks [0 0] :mistakes 0 :young-mistakes 0
     :lights? true :asleep? false :night-noted? false
     :wall-offset (:wall-offset prev)
     :bedtime (:bedtime prev default-bedtime) :waketime (:waketime prev default-waketime)
     :cause nil :died-at nil :memorial (vec (:memorial prev []))}))

(defn advance
  "(advance p now) -> the pet at `now`, jumping from event to event (§3.2-§3.5). A `now` before
  (:t p) changes nothing. The property: (advance (advance p t1) t2) = (advance p t2) for every
  (:t p) <= t1 <= t2."
  [p now]
  (if (<= now (:t p))
    p
    (loop [q (settle p)]
      (let [te (next-event-time q)]
        (if (and te (<= te now))
          (recur (settle (run-to q te)))
          (run-to q now))))))

(defn sleep-through
  "(sleep-through p now) -> a gap the calculator could not measure counts as sleep (§3.6): the
  pet is at `now` exactly as it was at (:t p); :laid-at, :born and :died-at move by the gap;
  :wall-offset nil; :asleep? false."
  [p now]
  (let [gap (max 0 (- now (:t p)))
        shift #(some-> % (+ gap))]
    (-> p
        (assoc :t (+ (:t p) gap) :wall-offset nil :asleep? false)
        (update :laid-at shift)
        (update :born shift)
        (update :died-at shift))))

(defn set-wall
  "(set-wall p wall now) -> (advance p now) with :wall-offset (- wall now), and :asleep? and the
  lights rule applied at once for that wall time (§3.4)."
  [p wall now]
  (let [q (advance p now)]
    (settle (assoc q :wall-offset (- wall (:t q))))))

(defn set-bedtime
  "(set-bedtime p minutes) -> p with :bedtime `minutes` (0..1439)."
  [p minutes]
  (assoc p :bedtime minutes))

(defn- poop-coming
  "A poop due in `poop-ms`, unless `max-poops` are already pending (§2.1: :poop-due at most 4)."
  [p]
  (if (< (count (:poop-due p)) max-poops)
    (update p :poop-due #(vec (sort (conj % poop-ms))))
    p))

(defn- snack [p]
  (let [d (day-of-life p)
        [sd n] (:snacks p)
        n' (if (= sd d) (inc n) 1)]
    (cond-> (-> p
                (update :happy #(min 4 (inc %)))
                (assoc :happy-zero nil :snacks [d n'])
                poop-coming)
      (> n' max-snacks) fall-sick)))

(defn act
  "(act p action now) -> (advance p now), then the action (§3.7): :meal :snack :clean :medicine
  :lights. Only a hatched, living pet acts; while it sleeps, only :lights. Anything else: the
  advanced pet unchanged."
  [p action now]
  (let [q (advance p now)]
    (if (or (not (hatched? q)) (and (:asleep? q) (not= :lights action)))
      q
      (settle
       (case action
         :meal (-> q (update :hunger #(min 4 (inc %))) (assoc :hunger-zero nil) poop-coming)
         :snack (snack q)
         :clean (assoc q :poops [] :poops-noted 0)
         :medicine (if (:sick? q) (assoc q :sick? false :sick-for nil) q)
         :lights (update q :lights? not)
         q)))))

(defn needs
  "(needs p) -> the pet's needs now, a vector in this order: :sick :hungry :unhappy :poop :lights
  (§3.8). [] for an egg or a dead pet."
  [p]
  (if (hatched? p)
    (cond-> []
      (:sick? p) (conj :sick)
      (zero? (:hunger p)) (conj :hungry)
      (zero? (:happy p)) (conj :unhappy)
      (seq (:poops p)) (conj :poop)
      (and (:asleep? p) (:lights? p)) (conj :lights))
    []))

(defn next-call-at
  "(next-call-at p) -> the earliest monotonic time after (:t p) at which (needs p) gains a need it
  does not have now, or nil when none comes within 30 days, or the pet is dead (§3.8)."
  [p]
  (let [horizon (+ (:t p) call-horizon-ms)]
    (loop [q (settle p) had (set (needs q))]
      (let [te (next-event-time q)]
        (when (and te (<= te horizon))
          (let [q' (settle (run-to q te)) now (set (needs q'))]
            (if (some (complement had) now) te (recur q' now))))))))

(defn mood
  "(mood p) -> :sad when it has a need, else :happy when hunger and happy are both >= 3, else
  :ok. The Status screen shows the mood, never the mistakes."
  [p]
  (cond (seq (needs p)) :sad
        (and (>= (:hunger p) 3) (>= (:happy p) 3)) :happy
        :else :ok))
