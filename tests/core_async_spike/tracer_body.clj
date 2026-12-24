;; Tracer: go loops park on channels and a timer, then resume. Exit 0 = all pass.
(def fails (atom 0))
(defn check [nm ok] (println (if ok "PASS" "FAIL") nm) (when-not ok (swap! fails inc)))

;; T1: producer parks on an unbuffered chan until the consumer starts.
(def log (atom []))
(def c1 (chan))
(go-loop [i 0] (when (< i 3) (>! c1 i) (swap! log conj [:put i]) (recur (inc i))))
(swap! log conj :producer-parked)
(go-loop [] (let [v (<! c1)] (when (some? v) (swap! log conj [:take v]) (recur))))
(run!)
(check "T1 park then resume, values in order"
       (= @log [:producer-parked [:put 0] [:take 0] [:put 1] [:take 1] [:put 2] [:take 2]]))

;; T2: a go loop sleeps on timeouts; the virtual clock wakes it at 100, 200, 300 ms.
(def t2 (atom []))
(go-loop [n 0] (when (< n 3) (<! (timeout 100)) (swap! t2 conj @a/now) (recur (inc n))))
(run!)
(check "T2 not woken before the clock moves" (= @t2 []))
(advance-to! 1000)
(check "T2 wakes at 100, 200, 300" (= @t2 [100 200 300]))

;; T3: blink + button. The button chan switches blink speed; alts! waits on both.
(def btn (chan 4))
(def leds (atom []))
(def t0 @a/now)
(go-loop [period 500 on false]
  (let [[v ch] (alts! [btn (timeout period)])]
    (if (= ch btn)
      (recur (if (= v :fast) 100 500) on)
      (do (swap! leds conj [(- @a/now t0) (if on 0 1)])
          (recur period (not on))))))
(run!)
(advance-to! (+ t0 1100))              ; slow blinks at 500, 1000
(put! btn :fast nil)
(run!)
(advance-to! (+ t0 1400))             ; button at 1100, then fast blinks 1200, 1300, 1400
(check "T3 blink slow then fast after button" (= (mapv first @leds) [500 1000 1200 1300 1400]))


;; T4: the last expression of go and go! runs once (it was run twice, and dropped by go!).
(def L (atom []))
(def x4 (chan 1))
(put! x4 7 nil)
(def r4 (go (let [v (<! x4)] (swap! L conj [:go v]))))
(put! x4 8 nil)
(go! (let [v (<! x4)] (swap! L conj [:go! v])))
(run!)
(check "T4 last expression once" (= @L [[:go 7] [:go! 8]]))

;; T5: 100 blinks on an idle button leave no parked takers behind.
(def btn5 (chan))
(go-loop! [n 0] (when (< n 100) (alts! [btn5 (timeout 10)]) (recur (inc n))))
(run!)
(advance-to! (+ @a/now 2000))
(check "T5 alts! leaves no taker" (nil? (:takers @btn5)))

(println "leds" @leds)
(when (pos? @fails) (throw (ex-info "core.async tracer failed" {:fails @fails})))
(println "ALL PASS")
