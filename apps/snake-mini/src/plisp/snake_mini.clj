(ns plisp.snake-mini
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g :refer [defsprite defsong on-key]]))

(defsprite apple
  ".X."
  "XXX"
  ".X.")

(defsong yum  :tempo 480 C5 G5)
(defsong ouch :tempo 160 E3 C3 _ -)

(defn place-food [m]
  (let [[cell seed] (g/free-cell (:grid m) (set (:body m)) (:seed m))]
    (assoc m :food cell :seed seed)))

(defn new-game [{:keys [grid seed best]}]
  (let [head (g/center grid)]
    (place-food {:grid grid :seed seed :best best :score 0
                 :body [head (g/move head :w) (g/move (g/move head :w) :w)]
                 :dir :e :next :e})))

(defn speed [m]
  (min 10 (+ 5 (quot (:score m) 5))))

(defn aim [m dir]
  (if (= dir (g/opposite (:dir m))) m (assoc m :next dir)))

(defn steer [m key]
  (on-key key
    :up         (aim m :n)
    :down       (aim m :s)
    :left       (aim m :w)
    :right      (aim m :e)
    :turn-left  (aim m (g/left-of (:next m)))
    :turn-right (aim m (g/right-of (:next m)))
    m))

(defn tick [m]
  (let [body (:body m)
        head (g/wrap (:grid m) (g/move (first body) (:next m)))
        m    (assoc m :dir (:next m))]
    (cond
      (some #{head} (butlast body))            ; the tail moves away, so it never kills
      (-> m (assoc :state :dead) (g/play ouch))

      (= head (:food m))
      (-> m (assoc :body (into [head] body)) (update :score inc) place-food (g/play yum))

      :else
      (assoc m :body (into [head] (pop body))))))

(defn draw [m screen]
  (g/frame screen m
    (g/cells (:grid m) (:body m))
    (g/sprite-at (:grid m) apple (:food m))))

(defn demo [m cx]                              ; toward the apple as it was 0.2 s ago
  (let [[hx hy] (first (:body m))
        [fx fy] (:food (:late cx))]
    (cond (< hx fx) :k/d6 (> hx fx) :k/d4 (< hy fy) :k/d2 :else :k/d8)))

(defapp snake
  {:id :plisp/snake-mini :screen :stretch :help {:lines ["8 4 6 2  STEER" "EAT TO GROW" "THE EDGES WRAP" "DO NOT HIT YOURSELF" "=  START, PAUSE"] :theme :light} :name "Mini Snake" :version 1
   :keys {[:d8 :d2 :d4 :d6] "steer" [:wheel :open :close] "turn" [:click :eq] "start, pause"}
   :requires [[:display/w :>= 64]] :uses #{:sound} :input #{:raw}
   :store {:game/best 16}}
  :init   (g/init new-game {:cell 4 :title "SNAKE"})
  :update (g/handle {:start new-game :tick tick :keys steer :rate speed})
  :view   draw
  :demo   demo
  :subs   g/subscriptions)
