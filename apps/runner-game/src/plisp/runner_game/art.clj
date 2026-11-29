(ns plisp.runner-game.art
  "Runner's sprites (placeholder ids and sizes) and texts, as data (CRT1-T0; final until the art
  pass, APP-6). Contract: apps/runner-game/CONTRACT.md §5.")

(def sizes
  "Sprite id -> [w h] in pixels."
  {:runner/run-0 [10 12] :runner/run-1 [10 12] :runner/hop [10 12] :runner/dead [10 12]
   :runner/cactus-small [6 10] :runner/cactus-large [8 14]})

(def cactus-sprite
  "Cactus kind -> sprite id."
  {:small :runner/cactus-small :large :runner/cactus-large})

(def text-font "The font of every text." :lcd5x7)

(def messages
  "State -> the centred message, or none."
  {:ready "PRESS ANY KEY" :paused "PAUSED" :dead "GAME OVER"})
