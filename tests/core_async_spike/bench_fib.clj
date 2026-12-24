;; Speed baseline: calls of one plain function. (fib k) makes 2*fib(k+1)-1 calls.
(defn fib [k] (if (< k 2) k (+ (fib (- k 1)) (fib (- k 2)))))
(def k (let [a (first *command-line-args*)] (if a (parse-long a) 20)))
(println "fib" k (fib k))
