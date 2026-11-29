;; `plisp.live`, real-time games over the link (CADR-0183 decision 4), in the evaluator's own subset.
;; The host loads it into an app's environment only when the app's source names `plisp.live`.
;; Side :a hosts: it runs the world and shares snapshots. Side :b follows the newest snapshot and
;; sends its inputs, none lost. State lives under `:live` in the app's model.

(ns plisp.live
  "Real-time games over :link: (l/start m), (l/handle m e opts), (l/share m snap now), (l/input m in).")

(def gap
  "The least time between two snapshots, in ms: under the link's 40 sends a second."
  26)

(defn start
  "Put the live state in model m."
  [m]
  (assoc m :live {:side nil :up false :tick 0 :sent-at nil :pending [] :next 0 :sent 0
                  :seen -1 :got-at nil :early {}}))

(defn side "This calculator's side, :a or :b; nil before the link is up." [m] (:side (:live m)))
(defn up? "True while the link is up." [m] (:up (:live m)))
(defn host? "True on side :a, which runs the world." [m] (and (up? m) (= :a (side m))))

(defn lag
  "The age in ms of the newest snapshot this side followed, at now; nil before one."
  [m now]
  (when-let [t (:got-at (:live m))] (- now t)))

(def ^:private per-call
  "The inputs sent in one call, at most: the link holds 16."
  8)

(defn- flush-inputs
  "Send the inputs that wait, oldest first; more than `per-call` wait for the next call."
  [m]
  (let [p (:pending (:live m))]
    [(assoc-in m [:live :pending] (vec (drop per-call p)))
     (mapv (fn [x] [:link/send x]) (take per-call p))]))

(defn share
  "Every step, on both sides. On :a: send snapshot (a vector or map of numbers, keywords...) if the
  last went at least `gap` ms ago. On :b: send the inputs that wait. Returns [m effects]."
  [m snapshot now]
  (let [s (:live m)]
    (cond
      (not (up? m)) [m []]
      (not (host? m)) (flush-inputs m)
      (or (nil? (:sent-at s)) (>= (- now (:sent-at s)) gap))
      [(update m :live merge {:sent-at now :tick (inc (:tick s))})
       [[:link/send [:snap (:tick s) snapshot]]]]
      :else [m []])))

(defn input
  "This side's input. On :b it is sent, numbered; one the link refuses waits and goes with the next
  call, in order. On :a it is the host's own: nothing to send. Returns [m effects]."
  [m in]
  (if (and (up? m) (not (host? m)) (<= (count (pr-str in)) 400))
    (let [k (:sent (:live m))]
      (flush-inputs (-> m
                        (update-in [:live :pending] conj [:in k in])
                        (update-in [:live :sent] inc))))
    [m []]))

(defn- take-inputs
  "Give the app side :b's inputs in order of number. One that came early (an earlier one was
  refused and sent again) waits for the ones before it."
  [m opts]
  (let [k (:next (:live m))
        early (:early (:live m))]
    (if (contains? early k)
      (recur (-> (if (some? (get early k)) ((:on-input opts) m :b (get early k)) m)
                 (update-in [:live :early] dissoc k)
                 (assoc-in [:live :next] (inc k)))
             opts)
      m)))

(defn- msg? [v tag n] (and (vector? v) (= n (count v)) (= tag (first v)) (integer? (nth v 1))))

(defn handle
  "Take one event. [m effects] for a :link/ event of this library, nil for any other.
  opts: {:on-snapshot (fn [m snap] m), on :b; :on-input (fn [m side in] m), on :a; :now (:now cx)}."
  [m e opts]
  (let [tag (when (vector? e) (first e))
        v (when (and (vector? e) (> (count e) 1)) (nth e 1))]
    (cond
      (= tag :link/up)
      [(update m :live merge {:side v :up true :tick 0 :sent-at nil :pending [] :next 0 :sent 0
                              :seen -1 :got-at nil :early {}})
       []]
      (= tag :link/down) [(assoc-in m [:live :up] false) []]
      (and (= tag :link/recv) (msg? v :snap 3))
      (if (and (not (host? m)) (> (nth v 1) (:seen (:live m))))
        (let [m (-> m
                    (assoc-in [:live :seen] (nth v 1))
                    (assoc-in [:live :got-at] (:now opts)))]
          [((:on-snapshot opts) m (nth v 2)) []])
        [m []])
      (and (= tag :link/recv) (msg? v :in 3))
      (if (and (host? m) (>= (nth v 1) (:next (:live m))))
        [(take-inputs (assoc-in m [:live :early (nth v 1)] (nth v 2)) opts) []]
        [m []])
      (and (= tag :link/refused) (msg? v :in 3))
      ;; Back in the queue, in order of number: it goes with the next call. One that can never go
      ;; goes as nil, so the host's count of inputs does not stop at it.
      (let [v (if (= (nth e 2) :too-big) [:in (nth v 1) nil] v)]
        [(update-in m [:live :pending] (fn [p] (vec (sort-by (fn [x] (nth x 1)) (conj p v))))) []])
      (and (= tag :link/refused) (msg? v :snap 3)) [m []]
      :else nil)))
