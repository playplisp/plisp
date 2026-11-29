(ns plisp.snake.app
  "Snake: eat the food, grow longer and don't run into yourself.
  This file connects the rules, the keys and the drawing, and keeps your best score."
  (:require [plisp.app :refer [defapp]]
            [plisp.hash :as hash]
            [plisp.snake.input :as input]
            [plisp.snake.rules :as rules]
            [plisp.snake.view :as view]))

(defn migrate
  "Reads the saved best score. Anything it does not understand becomes a best of 0."
  [v]
  (if (and (map? v) (= 1 (:v v)) (integer? (:best v)) (not (neg? (:best v))))
    v
    {:v 1 :best 0}))

(defn ->save
  "What Snake saves: the best score."
  [m]
  {:v 1 :best (:best m)})

(defn- fresh-seed [cx]
  (rules/digest->seed (hash/digest (:now cx))))

(defn init
  "Starts a new game with the saved best score."
  [cx]
  [(rules/new-game (rules/board (:screen cx))
                   (:best (migrate (get-in cx [:saved :snake/save])))
                   (fresh-seed cx))
   []])

(defn- pause [m]
  (if (= :playing (:state m)) (assoc m :state :paused :next-step-at nil) m))

(defn- intent [[m effects] [tag a :as ev] cx]
  (let [now (:now cx)
        sound? (get-in cx [:caps :sound])]
    (case tag
      :turn [(if (= :playing (:state m)) (rules/enqueue m a) m) effects]
      :click (case (:state m)
               :ready [(assoc m :state :playing :next-step-at (+ now (rules/period 0))) effects]
               :playing [(pause m) effects]
               :paused [(assoc m :state :playing
                               :next-step-at (+ now (rules/period (:score m)))) effects]
               :dead [(rules/new-game (:board m) (:best m) (fresh-seed cx)) effects]
               [m effects])
      :frame (let [[m' happened] (rules/advance m now)
                   sfx (when sound?
                         (mapv (fn [h] [:sfx (case h :eat :eat :die :die)]) happened))
                   save (when (and (some #{:die} happened) (> (:score m') (:best m)))
                          [[:store/put :snake/save {:v 1 :best (:score m')}]])]
               [m' (-> effects (into sfx) (into save))])
      :app/resume [(pause m) effects]
      (:app/suspend :power/sleeping)
      [(pause m) (conj effects [:store/put :snake/save (->save m)])]
      [m effects])))

(defn step
  "Handles one event. Returns the new model and the effects: sounds, and saving the best score."
  [m event cx]
  (reduce (fn [acc ev] (intent acc ev cx)) [m []] (input/intents event)))

(defn subscriptions
  "How often Snake wants a frame (see the rules)."
  [m]
  (rules/subscriptions m))

(defn demo
  "Plays Snake by itself for the preview. It steers toward where the food was a moment ago,
  and sometimes waits, so it plays like a person."
  [m cx]
  (let [[hx hy] (first (:body m))
        [fx fy] (or (:food (:late cx)) [hx hy])
        d (:dir m)
        want (cond (< hx fx) :e (> hx fx) :w (< hy fy) :s :else :n)
        want (cond
               (= [d want] [:e :w]) :s
               (= [d want] [:w :e]) :n
               (= [d want] [:n :s]) :e
               (= [d want] [:s :n]) :w
               :else want)]
    (if (or (= d want) (< (:rand cx) 80))
      nil
      (get {:n :k/d8 :w :k/d4 :e :k/d6 :s :k/d2} want))))

(defapp snake
  {:id       :plisp/snake :help {:lines ["8 4 6 2  STEER" "( )  TURN, OR WHEEL" "EAT, GROW, AND DO" "NOT HIT YOURSELF" "CLICK  START, PAUSE"] :theme :light}
   :keys     {[:d8 :d2 :d4 :d6] "steer" [:wheel :open :close] "turn" :click "start, pause"}
   :name     "Snake"
   :screen   :stretch
   :version  1
   :min-fw   "1.0"
   :requires #{:display/at-least-128x32}
   :uses     #{:sound}
   :input    #{:raw}
   :store    {:snake/save 64}}
  :init   init
  :update step
  :view   view/draw
  :demo   demo
  :subs   subscriptions)
