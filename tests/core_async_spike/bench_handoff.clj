;; Speed: N hand-offs through one unbuffered chan. N comes from the argument (default 2000).
(def n (let [a (first *command-line-args*)] (if a (parse-long a) 2000)))
(def c (chan))
(def sum (atom 0))
(go-loop [i 0] (when (< i n) (>! c i) (recur (inc i))))
(go-loop [] (let [v (<! c)] (when (some? v) (swap! sum + v) (recur))))
(run!)
(println "handoffs" n "sum" @sum)
