(ns plisp.game
  "Double of the `defsprite` macro (CADR-0074, CADR-0099) for the bb app runner, for the tests of an
  app that uses no other `plisp.game` helper. The real one is calc-core/src/expand.rs.")

(defmacro defsprite
  "(defsprite name [rows]) or (defsprite name frame-a frame-b) => a sprite-shaped map whose rows
  hold each frame's rows."
  [name & frames]
  `(def ~name
     (let [rows# [~@frames]]
       {:sprite/w (count (ffirst rows#)) :sprite/h (count (first rows#))
        :sprite/frames (count rows#) :sprite/rows rows#})))
