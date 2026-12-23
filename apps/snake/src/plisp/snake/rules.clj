(ns plisp.snake.rules
  "The rules of Snake: the board, the snake, the food and how each step plays out.
  Every function here is pure. The time comes in as `now`, and the random numbers come
  from the `:seed` in the model, so the same moves always give the same game."
  (:require [plisp.hash :as hash]
            [plisp.rand :as rand]))

(def cell "Cell size in pixels." 4)
(def score-line "Height of the score line above the board, in pixels." 4)
(def start-length "Body length of a new snake." 3)
(def start-speed "Steps per second at score 0." 5)
(def max-speed "Steps per second, at most." 10)
(def food-per-speed "Food eaten for each +1 step per second." 5)
(def max-turns "Queued turns, at most." 2)
(def max-catch-up "Steps one [:frame] may run, at most." 2)
(def flash-frames "Frames of the death dither." 4)

(defn board
  "How many cells fit on the screen, as [columns rows], below the score line."
  [{:keys [w h]}]
  [(quot w cell) (quot (- h score-line) cell)])

(defn period
  "How long one step takes, in milliseconds. The snake speeds up as the score grows."
  [score]
  (quot 1000 (min max-speed (+ start-speed (quot score food-per-speed)))))

(defn digest->seed
  "Turns a hash into a whole number to start the random numbers from."
  [d]
  (reduce (fn [acc b] (+ (* acc 256) b)) 0 (take 4 d)))

(defn place-food
  "Puts the food on a random free cell. If no cell is free, there is no food.
  Cells are numbered row by row. It picks the i-th free cell by stepping over the snake's cells,
  so it never lists the whole board: on a big screen that takes seconds."
  [{:keys [board occupied seed] :as m}]
  (let [[cols rows] board
        free (- (* cols rows) (count occupied))]
    (if (pos? free)
      (let [[i s'] (rand/int seed free)
            taken (sort (map (fn [[x y]] (+ x (* cols y))) occupied))
            cell (reduce (fn [n t] (if (<= t n) (inc n) n)) i taken)]
        (assoc m :food [(rem cell cols) (quot cell cols)] :seed s'))
      (assoc m :food nil))))

(defn new-game
  "A new game, waiting for a click: a short snake in the middle, heading right."
  [board best seed]
  (let [[cols rows] board
        hx (quot cols 2)
        hy (quot rows 2)
        body (vec (for [i (range start-length)] [(- hx i) hy]))]
    (place-food {:state :ready :board board :body body :occupied (set body) :dir :e :turns []
                 :food nil :seed seed :score 0 :best best :next-step-at nil :flash 0})))

(defn enqueue
  "Remembers a turn for the next steps, unless enough turns are already waiting."
  [m turn]
  (if (>= (count (:turns m)) max-turns) m (update m :turns conj turn)))

(def ^:private left-of {:e :n :n :w :w :s :s :e})
(def ^:private right-of {:e :s :s :w :w :n :n :e})
(def ^:private opposite {:e :w :w :e :n :s :s :n})

(defn- turned [dir t]
  (case t
    :left (left-of dir)
    :right (right-of dir)
    (if (= t (opposite dir)) dir t)))

(defn move
  "Moves the snake one cell. Returns the new model and what happened: :eat, :die or nil.
  The snake wraps around the edges, and it dies when it runs into itself."
  [m]
  (let [[t & more] (:turns m)
        m (if (seq (:turns m)) (assoc m :dir (turned (:dir m) t) :turns (vec more)) m)
        [cols rows] (:board m)
        [hx hy] (first (:body m))
        [dx dy] (case (:dir m) :n [0 -1] :s [0 1] :e [1 0] :w [-1 0])
        head [(mod (+ hx dx) cols) (mod (+ hy dy) rows)]
        tail (peek (:body m))]
    (cond
      (and (contains? (:occupied m) head) (not= head tail))
      [(assoc m :state :dead :flash flash-frames :next-step-at nil
              :best (max (:best m) (:score m)))
       :die]

      (= head (:food m))
      [(place-food (assoc m :body (into [head] (:body m))
                          :occupied (conj (:occupied m) head)
                          :score (inc (:score m))))
       :eat]

      :else
      [(assoc m :body (into [head] (pop (:body m)))
              :occupied (conj (disj (:occupied m) tail) head))
       nil])))

(defn advance
  "Takes every step that is due by `now`, and returns the new model and what happened.
  If the game fell behind, it catches up a little, then carries on from now."
  [m now]
  (case (:state m)
    :dead [(assoc m :flash (max 0 (dec (:flash m)))) []]
    :playing
    (let [[m' happened]
          (loop [m m n 0 happened []]
            (if (and (< n max-catch-up) (= :playing (:state m)) (>= now (:next-step-at m)))
              (let [[m2 h] (move m)
                    m2 (if (= :playing (:state m2))
                         (update m2 :next-step-at + (period (:score m2)))
                         m2)]
                (recur m2 (inc n) (if h (conj happened h) happened)))
              [m happened]))]
      [(if (and (= :playing (:state m')) (>= now (:next-step-at m')))
         (assoc m' :next-step-at (+ now (period (:score m'))))
         m')
       happened])
    [m []]))

(defn subscriptions
  "Asks for 20 frames a second while the snake moves or flashes, and none while it waits."
  [m]
  (if (or (= :playing (:state m)) (and (= :dead (:state m)) (pos? (:flash m))))
    {:frames 20}
    {:frames 0}))
