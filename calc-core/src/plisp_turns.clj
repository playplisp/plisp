;; `plisp.turns`, turn games over the link (CADR-0183 decision 3), in the evaluator's own subset.
;; The host loads it into an app's environment only when the app's source names `plisp.turns`.
;; It keeps its state under `:turns` in the app's model and takes only `:link/` events: every key,
;; wheel turn and tick still reaches the app on either side's turn, so nothing locks.

(ns plisp.turns
  "Turn games over :link: (t/start m opts), (t/handle m e opts), (t/move m mv opts).")

(defn start
  "Put the turn state in model m. opts: {:first :a}, :b, or :together (both move at once, and
  neither sees the other's move first)."
  [m opts]
  (assoc m :turns {:first (get opts :first :a) :side nil :up false :n 0 :status :waiting
                   :premove nil :dropped false :mine nil :theirs nil :last nil}))

(defn side "This calculator's side, :a or :b; nil before the link is up." [m] (:side (:turns m)))
(defn up? "True while the link is up." [m] (:up (:turns m)))
(defn turn "The number of the turn being played, from 0." [m] (:n (:turns m)))
(defn status "One of :waiting, :playing, :down, :out-of-step." [m] (:status (:turns m)))
(defn premove "The move kept for this side's next turn, or nil." [m] (:premove (:turns m)))
(defn last-move "The last move played, [side move], or for :together [mine theirs]." [m] (:last (:turns m)))
(defn dropped? "True when the pre-move was illegal once it was tried; until the next move." [m]
  (:dropped (:turns m)))
(defn cancel "Drop the pre-move." [m] (assoc-in m [:turns :premove] nil))

(defn- together? [m] (= :together (:first (:turns m))))

(defn- other [s] (if (= s :a) :b :a))

(defn- mover
  "Who moves at turn n."
  [m n]
  (let [f (:first (:turns m))]
    (if (even? n) f (other f))))

(defn- playing? [m] (and (up? m) (= :playing (status m))))

(defn both
  "For :together: [mine theirs] once both moves of this turn are in, else nil."
  [m]
  (let [s (:turns m)]
    (when (and (some? (:mine s)) (some? (:theirs s)))
      [(:mine s) (:theirs s)])))

(defn mine?
  "True when this side may move now."
  [m]
  (and (playing? m)
       (if (together? m)
         (or (nil? (:mine (:turns m))) (some? (both m)))
         (= (side m) (mover m (turn m))))))

(defn- send-move [n mv] [:link/send [:turn n mv]])

(defn- played
  "Record a move of side s at turn n and go to the next turn."
  [m s mv]
  (-> m
      (assoc-in [:turns :last] [s mv])
      (update-in [:turns :n] inc)))

(defn- try-premove
  "After the other side's move: play the kept pre-move, if it is still legal."
  [m opts]
  (let [pm (premove m)]
    (if (and (some? pm) (mine? m))
      (let [n (turn m)
            m (cancel m)
            m2 ((:apply opts) m (side m) pm)]
        (if (some? m2)
          [(played m2 (side m) pm) [(send-move n pm)]]
          [(assoc-in m [:turns :dropped] true) []]))
      [m []])))

(defn- next-together
  "For :together: once both moves are in, the next move starts the next turn."
  [m]
  (if (some? (both m))
    (-> m
        (assoc-in [:turns :last] (both m))
        (update-in [:turns :n] inc)
        (assoc-in [:turns :mine] nil)
        (assoc-in [:turns :theirs] nil))
    m))

(defn- settle
  "For :together: when both are in, the game scores them (:apply with side :both)."
  [m opts]
  (if-let [b (both m)]
    (let [m2 ((:apply opts) m :both b)]
      [(if (some? m2) m2 m) []])
    [m []]))

(defn move
  "This side plays mv. On its turn a legal move is applied with (:apply opts), sent and numbered;
  off its turn it is kept as the pre-move (a later one replaces it). Returns [m effects]."
  [m mv opts]
  (let [m (assoc-in m [:turns :dropped] false)]
    (cond
      ;; A move must reach the other side: nil, or one too long for the link, is never played.
      (or (not (playing? m)) (nil? mv) (> (count (pr-str mv)) 400)) [m []]
      (together? m)
      (let [m (next-together m)
            n (turn m)]
        (if (some? (:mine (:turns m)))
          [m []]
          (let [[m fx] (settle (assoc-in m [:turns :mine] mv) opts)]
            [m (conj fx (send-move n mv))])))
      (mine? m)
      (let [n (turn m)
            m2 ((:apply opts) m (side m) mv)]
        (if (some? m2)
          [(played m2 (side m) mv) [(send-move n mv)]]
          [m []]))
      :else [(assoc-in m [:turns :premove] mv) []])))

(defn- receive
  [m msg opts]
  (let [n (nth msg 1)
        mv (nth msg 2)
        them (other (side m))
        out [(assoc-in m [:turns :status] :out-of-step) []]]
    (cond
      (not (playing? m)) [m []]
      (together? m)
      (let [m (if (= n (inc (turn m))) (next-together m) m)]
        (if (and (= n (turn m)) (nil? (:theirs (:turns m))))
          (settle (assoc-in m [:turns :theirs] mv) opts)
          out))
      (or (not= n (turn m)) (not= them (mover m n))) out
      :else
      (let [m2 ((:apply opts) m them mv)]
        (if (some? m2)
          (try-premove (played m2 them mv) opts)
          out)))))

(defn- turn-msg? [v] (and (vector? v) (= 3 (count v)) (= :turn (first v)) (integer? (nth v 1))))

(defn handle
  "Take one event. [m effects] for a :link/ event of this library, nil for any other: the app goes
  on with its own input then. opts: {:apply (fn [m side move] m-or-nil)}."
  [m e opts]
  (let [tag (when (vector? e) (first e))]
    (cond
      (= tag :link/up)
      [(update m :turns merge {:side (nth e 1) :up true :status :playing :n 0 :mine nil
                               :theirs nil :premove nil :last nil :dropped false})
       []]
      (= tag :link/down) [(update m :turns merge {:up false :status :down}) []]
      (and (= tag :link/recv) (turn-msg? (nth e 1))) (receive m (nth e 1) opts)
      (and (= tag :link/refused) (turn-msg? (nth e 1)))
      [(assoc-in m [:turns :status] :out-of-step) []]
      :else nil)))
