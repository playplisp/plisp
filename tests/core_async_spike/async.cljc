;; PLI-95 spike: channels, a run queue and a virtual-clock timer in plain p'lisp.
;; Not shipped. Every call that would block takes a callback instead (E1).
;; A `go` block is rewritten by the host into these callbacks (see go.cljc, E2).
(ns async)

(def q (atom []))          ; run queue of thunks
(def timers (atom []))     ; vector of [deadline chan]
(def now (atom 0))         ; virtual clock, ms

(defn dispatch! [f] (swap! q conj f) nil)

;; A chan is an atom of a small map. A field is absent until used (an empty vector costs ~100 B).
(defn chan
  ([] (atom {}))
  ([n] (atom {:cap n})))

(defn conj-v [v x] (conj (or v []) x))
(defn rest-v [v] (if (next v) (subvec v 1) nil))

;; Takers are [cb claim!]. An alts! arm that lost its race fails claim! and is skipped.
(defn always [] true)

(defn live-taker! [ch]
  (loop []
    (let [ts (:takers @ch)]
      (when (seq ts)
        (let [t (first ts)]
          (swap! ch update :takers rest-v)
          (if ((second t)) t (recur)))))))

;; put! cb gets true when the value was accepted, false when the chan is closed.
(defn put! [ch v cb]
  (let [s @ch]
    (if (:closed s)
      (do (when cb (dispatch! (fn [] (cb false)))) nil)
      (let [t (live-taker! ch)]
        (cond
          t (do (dispatch! (fn [] ((first t) v)))
                (when cb (dispatch! (fn [] (cb true))))
                nil)
          (< (count (:buf s)) (or (:cap s) 0))
          (do (swap! ch update :buf conj-v v)
              (when cb (dispatch! (fn [] (cb true))))
              nil)
          :else
          (do (swap! ch update :putters conj-v [v cb]) nil))))))

;; take! cb gets the value, or nil when the chan is closed and empty.
(defn take!
  ([ch cb] (take! ch cb always))
  ([ch cb claim!]            ; claim! returns true once per alts! race; always true for a plain take
   (let [s @ch]
     (cond
       (seq (:buf s))
       (when (claim!)
         (let [v (first (:buf s))
               ps (:putters s)]
           (swap! ch update :buf rest-v)
           (when (seq ps)
             (let [p (first ps)]
               (swap! ch (fn [m] (-> m (update :putters rest-v) (update :buf conj-v (first p)))))
               (when (second p) (dispatch! (fn [] ((second p) true))))))
           (dispatch! (fn [] (cb v)))
           nil))
       (seq (:putters s))
       (when (claim!)
         (let [p (first (:putters s))]
           (swap! ch update :putters rest-v)
           (when (second p) (dispatch! (fn [] ((second p) true))))
           (dispatch! (fn [] (cb (first p))))
           nil))
       (:closed s) (when (claim!) (dispatch! (fn [] (cb nil))) nil)
       :else (do (swap! ch update :takers conj-v [cb claim!]) nil)))))

(defn close! [ch]
  (let [s @ch]
    (when-not (:closed s)
      (swap! ch assoc :closed true)
      (doseq [t (:takers s)] (when ((second t)) (dispatch! (fn [] ((first t) nil)))))
      (swap! ch dissoc :takers))
    nil))

(defn timeout [ms]
  (let [c (chan)]
    (swap! timers conj [(+ @now ms) c])
    c))

;; alts: take from the first ready chan; else park on all and let the first win.
(defn alts! [chans cb]
  (let [fired (atom false)
        claim! (fn [] (if @fired false (do (reset! fired true) true)))
        ;; the winner removes its lost arms, so an idle chan does not collect a taker per race
        prune (fn [c] (swap! c update :takers (fn [ts] (when ts (let [r (filterv (fn [t] (not (identical? (second t) claim!))) ts)] (when (seq r) r))))))
        arm (fn [c] (take! c (fn [v] (doseq [x chans] (when-not (identical? x c) (prune x))) (cb [v c])) claim!))]
    (doseq [c chans] (arm c))
    nil))

(defn fire-timers! []
  (let [due (filterv (fn [t] (<= (first t) @now)) @timers)]
    (reset! timers (filterv (fn [t] (> (first t) @now)) @timers))
    (doseq [t due] (close! (second t)))))

(defn run! []
  (loop [n 0]
    (let [v @q]
      (if (seq v)
        (let [f (first v)]
          (reset! q (subvec v 1))
          (f)
          (recur (inc n)))
        n))))

;; Advance the virtual clock to `t`, firing timers as it passes them.
(defn advance-to! [t]
  (loop [steps 0]
    (let [next (reduce (fn [m x] (if (or (nil? m) (< (first x) m)) (first x) m)) nil @timers)]
      (if (and next (<= next t))
        (do (reset! now next) (fire-timers!) (run!) (recur (inc steps)))
        (do (reset! now t) steps)))))
