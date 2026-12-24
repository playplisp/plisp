;; Heap: N idle channels (arg 1) and M parked go! tasks, each on its own channel (arg 2).
(def n (parse-long (or (first *command-line-args*) "0")))
(def m (parse-long (or (second *command-line-args*) "0")))
(def chans (vec (repeatedly n chan)))
(def tasks (vec (for [i (range m)]
                  (let [c (chan)] (go-loop! [] (let [v (<! c)] (when (some? v) (recur)))) c))))
(run!)
(println "chans" (count chans) "tasks" (count tasks))
