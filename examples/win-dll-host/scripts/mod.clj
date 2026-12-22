;; A mod script, loaded from disk by the DLL.
(ns my.mod)
(def ticks (atom 0))
(defn on-tick [dt]
  (swap! ticks inc)
  (game/log (str "tick " @ticks " dt=" dt))
  @ticks)
(game/log "mod.clj loaded")
:loaded
