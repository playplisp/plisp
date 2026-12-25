(defn ^:aot/micro tick []
  (if (digital-read 2)
    (digital-write 13 HIGH)
    (digital-write 13 LOW)))
