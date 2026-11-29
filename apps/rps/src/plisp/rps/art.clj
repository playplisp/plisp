(ns plisp.rps.art
  "Rock Paper Scissors' sprites (placeholder ids), labels and texts, as data (CRT1-T0; final until
  the art pass). Contract: apps/rps/CONTRACT.md §5.")

(def throws "Index -> throw: what (rand/int seed 3) and the digit d - 1 name." [:rock :paper :scissors])

(def sprite "Throw -> the 24x24 sprite." {:rock :rps/rock :paper :rps/paper :scissors :rps/scissors})

(def icon "Throw -> the 9x9 icon in its choice box." {:rock :rps/rock-s :paper :rps/paper-s :scissors :rps/scissors-s})

(def label "Throw -> its word (the 128x32 layout)." {:rock "ROCK" :paper "PAPER" :scissors "SCISSORS"})

(def result-text "Round result -> the text between the throws." {:win "YOU WIN" :lose "CALC WINS" :tie "DRAW"})

(def text-font :lcd5x7)
