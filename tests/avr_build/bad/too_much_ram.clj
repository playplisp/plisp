(defmicro-buffer frames :u8 1800)

(defn ^:aot/micro tick []
  (buf-set! frames 0 (digital-read 2))
  (digital-write 13 (buf-get frames 0)))
