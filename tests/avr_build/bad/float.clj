(defn ^:aot/micro setup []
  (pin-mode 13 OUTPUT))

(defn ^:aot/micro tick []
  (let [t 1.5]
    (digital-write 13 HIGH)
    (delay-ms 500)))
