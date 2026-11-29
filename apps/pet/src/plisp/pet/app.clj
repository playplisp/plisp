(ns plisp.pet.app
  "Pocket Pet: wiring, the save, the alarm, the badge, headless on-alarm (CRT1-T7). Contract:
  apps/pet/CONTRACT.md §1, §6, §7. CRT1-T0 stub: the manifest is contract data."
  (:require [plisp.app :refer [defapp]]
            [plisp.hash :as hash]
            [plisp.pet.menu :as menu]
            [plisp.pet.rules :as rules]
            [plisp.pet.view :as view]))

(def ^:private idle-ms 10000)
(def ^:private anim-ms 1500)
(def ^:private root-menu {:path [] :cursor 0 :screen nil})

(defn- int-in? [x lo hi] (and (integer? x) (<= lo x hi)))
(defn- nat? [x] (int-in? x 0 9007199254740991))
(defn- opt-nat? [x] (or (nil? x) (nat? x)))
(defn- nats? [v n] (and (vector? v) (<= (count v) n) (every? nat? v)))

(def ^:private pet-keys
  #{:t :stage :species :name :form :generation :laid-at :born :seed :hunger :happy :hunger-drain
    :happy-drain :hunger-zero :happy-zero :hunger-noted? :happy-noted? :poops :poops-noted
    :poop-due :sick? :sick-for :snacks :mistakes :young-mistakes :lights? :asleep? :night-noted?
    :wall-offset :bedtime :waketime :cause :died-at :memorial})

(defn- memorial-entry? [e]
  (and (map? e)
       (= #{:name :species :form :days :generation :cause} (set (keys e)))
       (or (nil? (:name e)) (string? (:name e)))
       (contains? #{:mote :pip} (:species e))
       (contains? #{nil :bright :scruffy} (:form e))
       (nat? (:days e)) (nat? (:generation e))
       (contains? #{nil :hunger :sickness :old-age} (:cause e))))

(defn- valid-pet?
  "Is `p` a §2.1 pet that `init` and `on-alarm` can run (§7)? Pure; true or false, never throws."
  [p]
  (and (map? p)
       (= pet-keys (set (keys p)))
       (nat? (:t p))
       (contains? #{:egg :baby :child :adult :dead} (:stage p))
       (contains? #{:mote :pip} (:species p))
       (or (nil? (:name p)) (string? (:name p)))
       (contains? #{nil :bright :scruffy} (:form p))
       (int-in? (:generation p) 1 9007199254740991)
       (nat? (:laid-at p))
       (if (= :egg (:stage p)) (nil? (:born p)) (nat? (:born p)))
       (integer? (:seed p))
       (int-in? (:hunger p) 0 4) (int-in? (:happy p) 0 4)
       (integer? (:hunger-drain p)) (integer? (:happy-drain p)) ; the overshoot carries: 0 or below is legal
       (opt-nat? (:hunger-zero p)) (opt-nat? (:happy-zero p))
       (boolean? (:hunger-noted? p)) (boolean? (:happy-noted? p))
       (nats? (:poops p) rules/max-poops)
       (int-in? (:poops-noted p) 0 rules/max-poops)
       (vector? (:poop-due p)) (<= (count (:poop-due p)) rules/max-poops) (every? integer? (:poop-due p))
       (boolean? (:sick? p)) (opt-nat? (:sick-for p))
       (vector? (:snacks p)) (= 2 (count (:snacks p))) (every? nat? (:snacks p))
       (nat? (:mistakes p)) (nat? (:young-mistakes p))
       (boolean? (:lights? p)) (boolean? (:asleep? p)) (boolean? (:night-noted? p))
       (or (nil? (:wall-offset p)) (integer? (:wall-offset p)))
       (int-in? (:bedtime p) 0 1439) (int-in? (:waketime p) 0 1439)
       (contains? #{nil :hunger :sickness :old-age} (:cause p))
       (opt-nat? (:died-at p))
       (vector? (:memorial p)) (<= (count (:memorial p)) rules/memorial-cap)
       (every? memorial-entry? (:memorial p))))

(defn migrate
  "(migrate v) -> v when it is a map with :v 1 and a VALID §2.1 :pet; else nil (a new egg).
  Never throws (§7)."
  [v]
  (when (and (map? v) (= 1 (:v v)) (valid-pet? (:pet v)))
    v))

(defn- clamp [x hi] (if (integer? x) (min x hi) x))

(defn- clamp-pet
  "The unbounded counters, clamped so the save stays under its 4096 bytes (§7). A non-map is
  returned as it is."
  [p]
  (if-not (map? p)
    p
    (cond-> p
    (contains? p :generation) (update :generation clamp 9999)
    (contains? p :mistakes) (update :mistakes clamp 999)
    (contains? p :young-mistakes) (update :young-mistakes clamp 999)
    (vector? (:snacks p)) (update :snacks (fn [[d n]] [d (clamp n 99)]))
    (vector? (:memorial p)) (update :memorial (fn [ms] (mapv #(cond-> % (map? %) (update :generation clamp 9999)) ms))))))

(defn ->save
  "(->save m) -> {:v 1 :pet (:pet m) :alarm-at (:alarm-at m) :badge (:badge m)} (§7)."
  [m]
  {:v 1 :pet (clamp-pet (:pet m)) :alarm-at (:alarm-at m) :badge (:badge m)})

(defn digest->seed
  "(digest->seed d) -> the first 4 bytes of `d`, big-endian (runner CONTRACT §11.1)."
  [d]
  (reduce (fn [acc b] (+ (* acc 256) b)) 0 (take 4 d)))

(defn- catch-up
  "§6.1: the gap counts as sleep, else advance; then the wall clock."
  [p cx]
  (let [now (:now cx)
        q (if (:wall-gap? cx) (rules/sleep-through p now) (rules/advance p now))]
    (if (some? (:wall cx)) (rules/set-wall q (:wall cx) now) q)))

(defn- settle-at
  "(advance p now), and also the events due at (:t p) itself: `advance` returns p unchanged when
  now <= (:t p), but a model edited at that moment (pt04's :poop-due [0 0 0]) has events due now.
  Relies on `rules/act`: for an action it does not know (:settle) it advances and then settles
  the moment (CONTRACT plan-owner answer 6). `act` does not settle an egg or a sleeping pet, so
  this does not either."
  [p now]
  (rules/act p :settle now))

(defn- alarm-fx [at] (if at [:alarm/set at] [:alarm/clear]))
(defn- badge-fx [b] (if b [:badge/set b] [:badge/clear]))

(defn init
  "(init cx) -> [model effects] (§6.1)."
  [cx]
  (let [now (:now cx)
        saved (migrate (get-in cx [:saved :pet/save]))
        p0 (if saved
             (:pet saved)
             (rules/new-egg nil (digest->seed (hash/digest now)) now))
        p (catch-up p0 cx)
        na (rules/next-call-at p)
        b (first (rules/needs p))
        m {:pet p :menu root-menu :alarm-at na :badge b :idle-at nil :anim-until nil :frame 0}]
    [m (cond-> []
         (or (nil? saved) (not= (:stage p0) (:stage p))) (conj [:store/put :pet/save (->save m)])
         true (conj (alarm-fx na) (badge-fx b)))]))

(def ^:private intents
  {:input/next :next :input/prev :prev :input/select :select :input/back :back
   :input/home :home :input/digit :digit})

(defn- sync
  "§6.2 step 7: save, then alarm, then badge."
  [m save?]
  (let [p (:pet m)
        na (rules/next-call-at p)
        b (first (rules/needs p))
        m' (assoc m :alarm-at na :badge b)]
    [m' (cond-> []
          save? (conj [:store/put :pet/save (->save m')])
          (not= na (:alarm-at m)) (conj (alarm-fx na))
          (not= b (:badge m)) (conj (badge-fx b)))]))

(defn- menu-event [m intent now]
  (let [p (:pet m)
        {:keys [screen]} (:menu m)
        [kind n] intent]
    (if (and (= :bedtime screen) (#{:next :prev} kind))
      [(-> m
           (assoc :pet (rules/set-bedtime p (mod (+ (:bedtime p) (* (if (= :next kind) 60 -60) n)) 1440))
                  :idle-at (+ now idle-ms)))
       true]
      (let [[menu' action] (menu/nav (:menu m) (menu/tree p) p intent)
            m1 (assoc m :menu menu' :idle-at (+ now idle-ms))]
        (if action
          [(assoc m1
                  :pet (if (= :new-egg action)
                         (rules/new-egg p (:seed p) now)
                         (rules/act p action now))
                  :anim-until (+ now anim-ms))
           true]
          [m1 false])))))

(defn step
  "(step m event cx) -> [model effects] (§6.2)."
  [m event cx]
  (let [now (:now cx)
        [tag] event
        old-stage (:stage (:pet m))
        m (assoc m :pet (if (= :app/resume tag) (catch-up (:pet m) cx) (settle-at (:pet m) now)))
        [m save?]
        (cond
          (intents tag)
          (menu-event m (into [(intents tag)] (rest event)) now)

          (= :timer tag)
          (if (and (:idle-at m) (>= now (:idle-at m)))
            (let [p (:pet m)
                  [menu' _] (menu/nav (:menu m) (menu/tree p) p [:idle (rules/needs p)])]
              [(assoc m :menu menu' :idle-at nil) false])
            [m false])

          (= :frame tag)
          [(cond-> (update m :frame inc)
             (and (:anim-until m) (>= now (:anim-until m))) (assoc :anim-until nil))
           false]

          (= :app/suspend tag) [m true]
          (= :power/sleeping tag) [(assoc m :menu root-menu :idle-at nil) true]
          :else [m false])
        changed? (not= old-stage (:stage (:pet m)))
        m (if changed? (assoc m :menu root-menu) m)]
    (sync m (or save? changed?))))

(defn on-alarm
  "(on-alarm saved cx) -> [saved' effects], headless (§6.3)."
  [saved cx]
  (if-let [s (migrate (:pet/save saved))]
    (let [p0 (:pet s)
          p (catch-up p0 cx)
          na (rules/next-call-at p)
          b (first (rules/needs p))
          had (set (rules/needs p0))
          fresh? (some (complement had) (rules/needs p))]
      [(assoc saved :pet/save (->save {:pet p :alarm-at na :badge b}))
       (cond-> [(alarm-fx na)]
         (not= b (:badge s)) (conj (badge-fx b))
         (and fresh? (not (:asleep? p)) (get-in cx [:caps :sound])) (conj [:sfx :chirp]))])
    [saved [[:alarm/clear]]]))

(defn subscriptions
  "(subscriptions m) -> {:frames 0|2|20 :timer (:idle-at m)} (§6.4): 0 when the pet is dead, 20
  during an action's animation, else 2."
  [m]
  {:frames (cond (= :dead (:stage (:pet m))) 0 (:anim-until m) 20 :else 2) :timer (:idle-at m)})

(defapp pet
  {:id       :plisp/pet
   :name     "Pocket Pet"
   :screen   :stretch
   :version  1
   :min-fw   "1.0"
   :requires #{:display/at-least-128x32 :input/select}
   :uses     #{:alarm :badge :sound}
   :store    {:pet/save 4096}}
  :init     init
  :update   step
  :view     view/draw
  :subs     subscriptions
  :on-alarm on-alarm)
