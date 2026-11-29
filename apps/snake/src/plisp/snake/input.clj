(ns plisp.snake.input
  "Turns keys and wheel moves into the things Snake cares about: turns and clicks.")

(def keys->turns
  "The keys that steer. ( and ) turn left and right, like the wheel.
  8 4 6 2 point the snake up, left, right and down."
  {:k/open :left :k/close :right :k/d8 :n :k/d4 :w :k/d6 :e :k/d2 :s})

(defn intents
  "What one event means for Snake, as a vector. One wheel detent is one turn."
  [event]
  (case (first event)
    :wheel/turn (let [n (second event)]
                  (cond (pos? n) (vec (repeat n [:turn :left]))
                        (neg? n) (vec (repeat (- n) [:turn :right]))
                        :else []))
    :key (if-let [t (keys->turns (second event))] [[:turn t]] [event])
    :wheel/click [[:click]]
    [event]))
