(ns plisp.pet.menu-test
  "CRT1-T0 red tests for CRT1-T7: the menu tree and navigation (apps/pet/CONTRACT.md §4; pet-app-mvp.md
  \"Menu tree and controls\", CRT1 scope from ASK-0048: no Peek game, no visits)."
  (:require [clojure.test :refer [deftest is]]
            [plisp.pet.menu :as menu]
            [plisp.pet.rules :as rules]))

(def child (delay (rules/advance (rules/new-egg nil 777 0) 7200000)))
(def root {:path [] :cursor 0 :screen nil})

(deftest the-root-of-a-living-pet
  (let [t (menu/tree @child)]
    (is (= ["Feed" "Play" "Clean" "Care" "Friends" "Info"] (mapv :label t)))
    (is (= [true true false true false true] (mapv :enabled? t)) "Clean dim (clean floor); Friends dim (1.1)")
    (is (= [{:id :meal :label "Meal" :do :meal :enabled? true} {:id :snack :label "Snack" :do :snack :enabled? true}]
           (:children (first t))))
    (is (= [{:id :peek :label "Peek" :enabled? false}] (:children (second t))))
    (is (= ["Medicine" "Lights off"] (mapv :label (:children (nth t 3)))))
    (is (= [:status :memorial :bedtime] (mapv :open (:children (nth t 5)))))))

(deftest the-root-follows-the-situation
  (is (= [] (menu/tree (rules/new-egg nil 1 0))) "egg: no menu")
  (is (= ["Memorial" "New egg"] (mapv :label (menu/tree (rules/advance @child 99999999999)))) "dead")
  (is (= "Lights on" (:label (second (:children (nth (menu/tree (rules/act @child :lights 7200000)) 3))))))
  (let [asleep (rules/set-wall @child 76200000 7200000)]
    (is (= [false false false true false true] (mapv :enabled? (menu/tree asleep))) "asleep: no feeding")))

(deftest rows-add-back-to-a-submenu
  (let [t (menu/tree @child)]
    (is (= t (menu/rows t [])))
    (is (= [menu/back "Meal" "Snack"] (update (mapv :label (menu/rows t [0])) 0 (constantly menu/back))))
    (is (= menu/back (first (menu/rows t [3]))))))

(deftest navigation
  (let [t (menu/tree @child) p @child nav (fn [mn i] (menu/nav mn t p i))]
    (is (= [{:path [] :cursor 5 :screen nil} nil] (nav root [:next 9])) "stops at the end")
    (is (= [root nil] (nav root [:prev 1])))
    (is (= [{:path [0] :cursor 1 :screen nil} nil] (nav root [:select])) "a submenu opens on its first row")
    (is (= [{:path [0] :cursor 1 :screen nil} :meal] (nav {:path [0] :cursor 1 :screen nil} [:select])) "the row stays")
    (is (= [{:path [] :cursor 0 :screen nil} nil] (nav {:path [0] :cursor 0 :screen nil} [:select])) "Back")
    (is (= [{:path [] :cursor 3 :screen nil} nil] (nav {:path [3] :cursor 2 :screen nil} [:back])))
    (is (= [root nil] (nav {:path [3] :cursor 2 :screen nil} [:home])))
    (is (= [{:path [] :cursor 2 :screen nil} nil] (nav {:path [] :cursor 2 :screen nil} [:select])) "dim row")
    (is (= [{:path [5] :cursor 1 :screen :status} nil] (nav {:path [5] :cursor 1 :screen nil} [:select])))
    (is (= [{:path [5] :cursor 1 :screen nil} nil] (nav {:path [5] :cursor 1 :screen :status} [:back])))))

(deftest care-opens-on-lights-while-asleep
  (let [p (rules/set-wall @child 76200000 7200000)]
    (is (= [{:path [3] :cursor 2 :screen nil} nil] (menu/nav {:path [] :cursor 3 :screen nil} (menu/tree p) p [:select])))))

(deftest digits-select-a-visible-row
  (let [t (menu/tree @child) p @child]
    (is (= [{:path [3] :cursor 1 :screen nil} nil] (menu/nav root t p [:digit 4])))
    (is (= 1 (menu/top 5)))
    (is (= [{:path [1] :cursor 1 :screen nil} nil] (menu/nav {:path [] :cursor 5 :screen nil} t p [:digit 1])))
    (is (= [root nil] (menu/nav root t p [:digit 9])))))

(deftest the-idle-return-goes-to-the-most-urgent-row
  (let [t (menu/tree @child) p @child]
    (is (= [{:path [] :cursor 0 :screen nil} nil] (menu/nav {:path [3] :cursor 2 :screen nil} t p [:idle []])))
    (is (= [{:path [] :cursor 2 :screen nil} nil] (menu/nav {:path [3] :cursor 2 :screen nil} t p [:idle [:poop]])))
    (is (= [{:path [] :cursor 3 :screen nil} nil] (menu/nav root t p [:idle [:sick :hungry]])))))
