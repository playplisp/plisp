(defn ^:aot/micro setup []
  (pin-mode 13 OUTPUT))

(defn ^:aot/micro tick []
  (let [pins [13 12 11]]
    (doseq [p (map inc pins)]
      (digital-write p HIGH))))
