(defn ^:aot/micro fib [n]
  (if (< n 2) n (+ (fib (- n 1)) (fib (- n 2)))))

(defn ^:aot/micro tick []
  (digital-write 13 (if (> (fib (digital-read 2)) 100) HIGH LOW)))
