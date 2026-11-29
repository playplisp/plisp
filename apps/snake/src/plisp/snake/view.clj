(ns plisp.snake.view
  "Draws Snake: the score, the food, the snake and the messages."
  (:require [plisp.snake.art :as art]
            [plisp.view :as v]))

(defn draw
  "The list of things to draw for this moment of the game, sized to the screen."
  [m scr]
  (let [[cols rows] (:board m)
        ox (v/x scr :center (* 4 cols)) ; the board in the middle of any screen (plisp.view)
        px (fn [[x y]] [(+ ox (* 4 x)) (+ 4 (* 4 y))])
        mid (v/x scr :center 0)
        y0 (- (+ 4 (quot (* 4 rows) 2)) 8)]
    (-> [[:clear]
         [:text 0 0 (str (:score m)) {:font art/score-font}]
         [:text (v/x scr :right 0 1) 0 (str "HI " (:best m)) {:font art/score-font :align :right}]]
        (into (when-let [f (:food m)] (let [[x y] (px f)] [[:rect x y 3 3]])))
        (into (map (fn [c] (let [[x y] (px c)] [:fill x y 3 3])) (:body m)))
        (into (when (and (= :dead (:state m)) (pos? (:flash m)))
                [[:dither ox 4 (* 4 cols) (* 4 rows) 8]]))
        (into (map-indexed (fn [i line]
                             [:text mid (+ y0 (* 9 i)) line
                              {:font art/text-font :align :center}])
                           (get art/messages (:state m)))))))
