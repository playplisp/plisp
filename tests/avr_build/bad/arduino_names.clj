(defn ^:aot/micro setup []
  (pinMode 13 OUTPUT))

(defn ^:aot/micro tick []
  (digitalWrite 13 HIGH)
  (delay 500))
