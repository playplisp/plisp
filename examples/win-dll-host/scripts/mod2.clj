;; Hot reload: redefine on-tick, keep the ticks atom from mod.clj.
(ns my.mod)
(defn on-tick [dt]
  (game/log "v2 on-tick")
  (* 10 (swap! ticks inc)))
:reloaded
