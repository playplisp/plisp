(defn ^:aot/micro tick []
  (digital-write 13 (blink-state 3)))
