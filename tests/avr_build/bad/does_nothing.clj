;; Builds fine and never touches a pin. The simulator checks must catch that.
(defn ^:aot/micro tick []
  (delay-ms 100))
