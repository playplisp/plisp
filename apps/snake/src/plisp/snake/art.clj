(ns plisp.snake.art
  "The words and fonts Snake shows on screen.")

(def score-font "The score line's font: a 3x4 digit face that fits the 4 px line." :tiny)
(def text-font "The font of the centred messages." :lcd5x7)

(def messages
  "The lines of text shown in the middle of the screen, for each state of the game."
  {:ready  ["SNAKE" "click to start"]
   :paused ["PAUSED"]
   :dead   ["GAME OVER"]})
