(ns plisp.pet.menu
  "Pocket Pet's menu tree, built from the pet, and the cursor navigation (CRT1-T7). Contract:
  apps/pet/CONTRACT.md §4. CRT1-T0 stub: `back` and `urgent` are contract data."
  (:require [plisp.pet.art :as art]))

(def back "The row every submenu starts with." {:id :back :label "Back" :enabled? true})

(def urgent
  "Need -> the root row the 10 s idle return puts the cursor on."
  {:sick :care :hungry :feed :unhappy :feed :poop :clean :lights :care})

(defn- awake? [pet] (not (:asleep? pet)))

(defn- leaf [id label action enabled?]
  {:id id :label label :do action :enabled? (boolean enabled?)})

(defn tree
  "(tree pet) -> the root rows (§4.1)."
  [pet]
  (let [l art/labels
        awake (awake? pet)]
    (case (:stage pet)
      :egg []
      :dead [{:id :memorial :label (l :memorial) :open :memorial :enabled? true}
             (leaf :new-egg (l :new-egg) :new-egg true)]
      [{:id :feed :label (l :feed) :enabled? awake
        :children [(leaf :meal (l :meal) :meal awake) (leaf :snack (l :snack) :snack awake)]}
       {:id :play :label (l :play) :enabled? awake
        :children [{:id :peek :label (l :peek) :enabled? false}]}
       (leaf :clean (l :clean) :clean (and awake (seq (:poops pet))))
       {:id :care :label (l :care) :enabled? true
        :children [(leaf :medicine (l :medicine) :medicine (and awake (:sick? pet)))
                   (leaf :lights (if (:lights? pet) (l :lights-off) (l :lights-on)) :lights true)]}
       {:id :friends :label (l :friends) :children [] :enabled? false}
       {:id :info :label (l :info) :enabled? true
        :children [{:id :status :label (l :status) :open :status :enabled? true}
                   {:id :memorial :label (l :memorial) :open :memorial :enabled? true}
                   {:id :bedtime :label (l :bedtime) :open :bedtime :enabled? true}]}])))

(defn rows
  "(rows tree path) -> the rows shown: the root rows when path is [], else (into [back] the
  children of the root row at (first path))."
  [tree path]
  (if (empty? path)
    (vec tree)
    (into [back] (:children (get tree (first path))))))

(defn top
  "(top cursor) -> the first visible row of a 5-row window: (max 0 (- cursor 4))."
  [cursor]
  (max 0 (- cursor 4)))

(def ^:private root-menu {:path [] :cursor 0 :screen nil})

(defn- select [menu tree pet]
  (let [{:keys [path cursor]} menu
        rs (rows tree path)
        row (get rs cursor)]
    (cond
      (nil? row) [menu nil]
      (not (:enabled? row)) [menu nil]
      (= :back (:id row)) [{:path [] :cursor (first path) :screen nil} nil]
      (contains? row :children)
      [{:path [cursor] :cursor (if (and (= :care (:id row)) (:asleep? pet)) 2 1) :screen nil} nil]
      (:open row) [(assoc menu :screen (:open row)) nil]
      (:do row) [menu (:do row)]
      :else [menu nil])))

(defn nav
  "(nav menu tree pet intent) -> [menu' action]: one menu intent (§4.2). action is nil or the
  :do of the row that ran."
  [menu tree pet [kind a]]
  (let [{:keys [path cursor screen]} menu]
    (case kind
      :home [root-menu nil]
      :idle (let [first-need (first a)
                  id (urgent first-need)
                  i (or (some (fn [[k r]] (when (= id (:id r)) k)) (map-indexed vector tree)) 0)]
              [{:path [] :cursor i :screen nil} nil])
      (cond
        screen (case kind
                 (:select :back) [(assoc menu :screen nil) nil]
                 [menu nil])
        :else
        (case kind
          (:next :prev)
          (let [n (count (rows tree path))
                c (if (= :next kind) (+ cursor a) (- cursor a))]
            [(assoc menu :cursor (max 0 (min (max 0 (dec n)) c))) nil])
          :select (select menu tree pet)
          :back (if (seq path)
                  [{:path [] :cursor (first path) :screen nil} nil]
                  [menu nil])
          :digit (let [i (+ (top cursor) (dec a))]
                   (if (and (<= 1 a 5) (< i (count (rows tree path))))
                     (select (assoc menu :cursor i) tree pet)
                     [menu nil]))
          [menu nil])))))
