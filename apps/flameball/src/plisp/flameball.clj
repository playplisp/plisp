(ns plisp.flameball
  "Flameball: a timing duel for two players; today the device plays the second one. A flaming ball flies in an arc
  between two players; when it reaches you, press any key on time to swing and send it back.
  Swing too early and you whiff; too late and the ball hits you: you lose a heart. Each return
  makes the ball faster. Three hearts each; the device misses more as a rally grows. Both
  players swing by the same rule, so later a friend on a linked calculator can play the other side.
  Controls: any key or the wheel click swings."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g]
            [plisp.live :as l]
            [plisp.view :as v]))

;; The ball's flight is `p`, 0..1000 per crossing (permille), so every speed is a whole number.
(def hearts-each 3)
(def base-step 42)            ; permille a tick at the start: a crossing takes about 1.2 s
(def max-mult 2500)           ; the ball is at most 2.5 times faster
(def window-from 780)         ; a swing returns the ball from here...
(def hit-at 1080)             ; ...until here, where it hits you
(def whiff-ticks 6)           ; after a whiff you cannot swing for this long (0.3 s)
(def swing-ticks 4)           ; how long the swing pose shows
(def serve-ticks 16)          ; the pause before a serve
(def ouch-ticks 14)           ; how long a hit player shows the hit pose
(def arc-h 26)                ; the arc's height in px

;; ---- art ---------------------------------------------------------------------------------------

;; 8x12: ready (club up behind), swing (club forward), hit.
(def player {:sprite/w 8 :sprite/h 12 :sprite/frames 3 :sprite/bits [57 122 116 52 120 176 48 48 72 72 72 204 56 120 112 48 126 177 48 48 72 72 72 204 168 112 168 48 248 52 50 48 72 132 132 198]})
;; 7x5: full, empty.
(def heart {:sprite/w 7 :sprite/h 5 :sprite/frames 2 :sprite/bits [108 254 124 56 16 108 146 68 40 16]})
(def ball {:sprite/w 4 :sprite/h 4 :sprite/frames 1 :sprite/bits [96 240 240 96]})

;; ---- the model ---------------------------------------------------------------------------------

(defn- two [n] (if (< n 10) (str "0" n) (str n)))

(defn- floor-y [screen] (- (:h screen) 3))

(defn new-match
  "A new match: three hearts each, and you serve (on a linked calculator that follows, the
  other one serves). :link is nil (the device plays the other side), :host (a linked player
  does; this calculator runs the match) or :guest (the linked calculator runs it)."
  [{:keys [screen seed best link]}]
  {:w (:w screen) :floor (floor-y screen) :seed seed :best best
   :you hearts-each :cpu hearts-each
   :phase :serve :wait serve-ticks :server :you :from :you
   :p 0 :mult 1000 :rally 0 :score 0 :link link
   :you-pose 0 :you-t 0 :cpu-pose 0 :cpu-t 0 :cool 0 :cpu-cool 0
   :hud :none})

(defn- step-of [m] (quot (* base-step (:mult m)) 1000))

(defn- other [who] (if (= who :you) :cpu :you))

(defn- pose [m who frame ticks]
  (if (= who :you)
    (assoc m :you-pose frame :you-t ticks)
    (assoc m :cpu-pose frame :cpu-t ticks)))

(defn- send-ball
  "`who` sends the ball across: a new crossing from their side."
  [m who]
  (pose (assoc m :phase :fly :from who :p 0) who 1 swing-ticks))

(defn- returned
  "The receiver hit it back: the rally grows and the ball speeds up."
  [m who]
  (let [rally (inc (:rally m))]
    (send-ball (g/sfx (assoc m :rally rally :score (max (:score m) rally)
                             :mult (min max-mult (quot (* (:mult m) 115) 100)))
                      :hit)
               who)))

(defn- device-misses?
  "[miss? seed']: the device never misses the first two returns, then more often as the rally
  grows (4% + 7% a return, at most 60%), as the site's rally animation does."
  [m]
  (let [r (plisp.rand/int (:seed m) 100)
        chance (min 60 (+ 4 (* 7 (:rally m))))]
    [(and (>= (:rally m) 2) (< (first r) chance)) (second r)]))

(defn- over
  "The match is over: the screen says who won."
  [m]
  (assoc m :state :dead
         :message [(cond (pos? (:you m)) "YOU WIN" (:link m) "THEY WIN" :else "DEVICE WINS")
                   (str "LONGEST RALLY " (two (:score m)))]))

(defn- lose-heart [m who]
  (let [m (update m who dec)
        end (<= (get m who) 0)
        m (g/sfx m (if (= who :cpu) (if end :win :point) (if end :lose :hurt)))
        m (pose (assoc m :phase :ouch :wait ouch-ticks :victim who) who 2 ouch-ticks)]
    (if end (over m) m)))

(defn- tick-poses [m]
  (let [m (if (pos? (:you-t m)) (update m :you-t dec) (assoc m :you-pose 0))
        m (if (pos? (:cpu-t m)) (update m :cpu-t dec) (assoc m :cpu-pose 0))
        m (if (pos? (:cool m)) (update m :cool dec) m)]
    (if (pos? (:cpu-cool m)) (update m :cpu-cool dec) m)))

(defn play
  "Player `who` (:you or :cpu) swings. On time, the ball goes back; otherwise it is
  a whiff, and a short wait. Both players' swings come here."
  [m who in]
  (let [ck (if (= who :you) :cool :cpu-cool)]
    (cond
      (not= in :swing) m
      (pos? (get m ck)) m
      ;; a guest shows its swing; the host decides it
      (and (not= :guest (:link m)) (= :fly (:phase m)) (not= who (:from m)) (>= (:p m) window-from))
      (returned m who)
      :else (pose (g/sfx (assoc m ck whiff-ticks) :whiff) who 1 swing-ticks))))

(defn swing
  "This calculator's player swings."
  [m in]
  (play m :you in))

(defn- device-hands
  "The device's own swing: when the ball reaches it, unless it misses (then it swings at air)."
  [m]
  (if (and (= :you (:from m)) (>= (:p m) 1000) (zero? (:cpu-cool m)))
    (let [r (device-misses? m)
          m (assoc m :seed (second r))]
      (if (first r)
        (pose (assoc m :cpu-cool whiff-ticks) :cpu 1 swing-ticks)
        (play m :cpu :swing)))
    m))

(defn tick
  "One 50 ms step: the wait before a serve, the ball's flight, the device's swing, and a hit.
  A linked calculator that follows only shows the match the other one sends."
  [m]
  (let [m (tick-poses m)
        ph (:phase m)]
    (cond
      (= :guest (:link m)) m

      (= ph :serve)
      (if (pos? (:wait m)) (update m :wait dec) (send-ball m (:server m)))

      (= ph :ouch)
      (if (pos? (:wait m))
        (update m :wait dec)
        (assoc m :phase :serve :wait serve-ticks :server (:victim m) :from (:victim m)
               :p 0 :rally 0 :mult 1000))

      :else
      (let [m (assoc m :p (+ (:p m) (step-of m)))
            m (if (:link m) m (device-hands m))]
        ;; the receiver did not swing in time
        (if (>= (:p m) hit-at) (lose-heart m (other (:from m))) m)))))

;; ---- two linked calculators ---------------------------------------------------------------------

(def phases [:serve :fly :ouch])

(defn snapshot
  "The match as a short vector of whole numbers, to send to the linked calculator."
  [m]
  [(cond (= :serve (:phase m)) 0 (= :fly (:phase m)) 1 :else 2)
   (if (= :you (:from m)) 0 1) (:p m) (:rally m) (:score m)
   (:you m) (:cpu m) (:you-pose m) (:cpu-pose m)])

(defn- match?
  "A snapshot of a match, as a guest takes it."
  [m snap]
  (and (= :guest (:link m)) (vector? snap) (= 9 (count snap)) (every? integer? snap)
       (<= 0 (get snap 0) 2) (<= 0 (get snap 7) 2) (<= 0 (get snap 8) 2)))

(defn follow
  "The match after a snapshot from the linked calculator, with the players changed over, so
  each player stands on the left. What is not a snapshot, or a match that does not follow one,
  changes nothing."
  [m snap]
  (if (match? m snap)
    (let [m (assoc m :phase (get phases (get snap 0)) :from (if (= 0 (get snap 1)) :cpu :you)
                   :p (get snap 2) :rally (get snap 3) :score (get snap 4)
                   :you (get snap 6) :cpu (get snap 5)
                   :cpu-pose (get snap 7) :cpu-t swing-ticks)
          ;; the guest's own swing shows at once; a hit comes from the host
          m (if (or (= 2 (get snap 8)) (zero? (:you-t m))) (pose m :you (get snap 8) swing-ticks) m)]
      (if (or (<= (:you m) 0) (<= (:cpu m) 0)) (over m) m))
    m))

(defn input
  "Every key and the wheel click swing. Letting go of a key, or turning the wheel, does nothing.
  [:resume] carries on with a paused match."
  [ev]
  (let [tag (first ev)]
    (cond
      (= tag :key) [:swing]
      (= tag :wheel/click) [:swing]
      (= tag :resume) [:a]
      :else [])))

(def loop-update
  (g/handle {:start new-match :tick tick :keys swing :rate 20 :input input}))

(defn init [cx]
  (let [r ((g/init new-match {:title "FLAMEBALL"}) cx)]
    [(l/start (first r)) (second r)]))

(defn- role [m] (if (l/host? m) :host :guest))

(defn- local-update
  "The game loop. A swing key also carries on with a paused match. While linked a new match
  stays linked."
  [m ev cx]
  (let [r (if (and (= :paused (:state m)) (or (= :key (first ev)) (= :wheel/click (first ev))))
            (loop-update m [:resume] cx)
            (loop-update m ev cx))
        ;; a new match is a new model: it keeps the link
        m2 (assoc (first r) :live (:live m))]
    [(if (l/up? m) (assoc m2 :link (role m)) m2) (second r)]))

;; ---- over the link (plisp.live) ---------------------------------------------------------------
;; The calculator that opened the link (:host) runs the match and shares [state snapshot]; the
;; other (:guest) shows its own swing at once, sends it, and shows the newest snapshot. A swing
;; of the guest out of play starts, resumes or restarts the match on the host.

(def states [:ready :playing :paused :dead])

(defn- state-code [s] (get {:ready 0 :playing 1 :paused 2 :dead 3} s 0))

(defn wire "What the host shares." [m] [(state-code (:state m)) (snapshot m)])

(defn- sounds
  "The guest hears what changed: a return, a heart lost, the end."
  [m was]
  (cond
    (and (= :dead (:state m)) (not= :dead (:state was))) (g/sfx m (if (pos? (:you m)) :win :lose))
    (< (:you m) (:you was)) (g/sfx m :hurt)
    (< (:cpu m) (:cpu was)) (g/sfx m :point)
    (> (:rally m) (:rally was)) (g/sfx m :hit)
    :else m))

(defn followed
  "The guest after the host's [state snapshot]. Anything else changes nothing."
  [m msg now]
  (if (and (vector? msg) (= 2 (count msg)) (integer? (first msg)) (<= 0 (first msg) 3)
           (match? m (second msg)))
    (let [s (get states (first msg))
          was m
          m (follow (assoc m :state s) (second msg))
          m (if (= :playing s)
              (if (= :playing (:state was)) m (assoc m :g/next now))
              (assoc m :g/next nil :g/flash 0))]
      (sounds m was))
    m))

(defn remote
  "The host after one input of the guest: a swing, played if the match is on, or else pressed
  here after this event (it starts, resumes or restarts the match)."
  [m in]
  (cond
    (not= in :swing) m
    (= :playing (:state m)) (play m :cpu :swing)
    :else (assoc m :remote-a true)))

(defn- linked
  "The link is up: a new match against the other calculator, on the title."
  [m]
  (let [g (new-match {:screen (:g/screen m) :best (:best m) :seed (:seed m) :link (role m)})]
    (assoc (merge m g) :state :ready :g/next nil :g/flash 0 :message nil)))

(defn- unlinked
  "The link went down: a match in play ends; a new one is against the device."
  [m]
  (let [m (assoc m :link nil)]
    (if (or (= :ready (:state m)) (= :dead (:state m)))
      m
      (assoc m :state :dead :g/next nil :g/flash 0
             :message ["LINK LOST" (str "LONGEST RALLY " (two (:score m)))]))))

(defn- guest-update
  "The guest's own keys: its swing shows at once and goes to the host."
  [m ev cx]
  (if (or (= :frame (first ev)) (= :app/resume (first ev)))
    (loop-update m ev cx)
    (reduce (fn [[m fx] in]
              ;; the pose only: the host decides a return or a whiff, and the sound comes with it
              (let [m (if (and (= in :swing) (= :playing (:state m)) (zero? (:you-t m)))
                        (pose m :you 1 swing-ticks)
                        m)
                    r (l/input m in)]
                [(first r) (into fx (second r))]))
            [m []]
            (input ev))))

(defn- live-opts [cx]
  {:on-snapshot (fn [m msg] (followed m msg (:now cx)))
   :on-input (fn [m side in] (remote m in))
   :now (:now cx)})

(defn- after-link
  "A :link/ event plisp.live took."
  [ev r cx]
  (let [m (first r) tag (first ev)]
    (cond
      (= tag :link/up) [(linked m) (second r)]
      (= tag :link/down) [(unlinked m) (second r)]
      ;; the guest's swing after a match: the host's short flash does not swallow it
      (:remote-a m) (let [r2 (local-update (assoc (dissoc m :remote-a) :g/flash 0) [:key :k/d5] cx)]
                      [(first r2) (into (second r) (second r2))])
      :else [m (second r)])))

(defn update-fn
  "Every event: the link's first, then the guest's or this calculator's own loop. While linked,
  each one ends with a share (a snapshot on the host, a waiting swing on the guest). Sounds the
  model asked for leave it here."
  [m ev cx]
  (let [r (l/handle m ev (live-opts cx))
        r (cond r (after-link ev r cx)
                (and (l/up? m) (= :guest (:link m))) (guest-update m ev cx)
                :else (local-update m ev cx))
        m2 (first r)
        fx (into (second r) (get m2 :g/fx []))
        m2 (dissoc m2 :g/fx)]
    (if (l/up? m2)
      (let [s (l/share m2 (wire m2) (:now cx))]
        [(first s) (into fx (second s))])
      [m2 fx])))

(defn subscriptions
  "Frames all the time while linked, so a snapshot or a waiting swing always goes."
  [m]
  (if (l/up? m) {:frames g/frame-hz} (g/subscriptions m)))

;; ---- drawing -----------------------------------------------------------------------------------

(defn- hearts-at [n x step]
  (vec (map (fn [i] [:sprite heart (+ x (* i step)) 9 {:frame (if (< i n) 0 1)}])
            (range hearts-each))))

(defn- ball-xy
  "The ball's top left: a straight line in x from the sender's club to the receiver's, an arc
  in y; past the receiver it keeps going (into the player who missed)."
  [m]
  (let [left 12
        right (- (:w m) 16)
        p (:p m)
        span (- right left)
        x (if (= :you (:from m)) (+ left (quot (* span p) 1000)) (- right (quot (* span p) 1000)))
        q (min p 1000)
        ;; the arc grows with the screen (26 px on 64 rows); a short screen gets a lower arc, so
        ;; the ball stays under the hearts row (y 15)
        h (min (quot (* arc-h (:floor m)) 61) (- (:floor m) 25))
        lift (quot (* 4 h q (- 1000 q)) 1000000)]
    [x (- (:floor m) 10 lift)]))

(defn draw
  "Draws the rally count, both players' hearts, the floor, the players and the ball."
  [m screen]
  (let [w (:w screen)
        fy (floor-y screen)
        py (- fy 12)
        b (ball-xy m)
        show-ball (or (= :fly (:phase m)) (= :ouch (:phase m)))]
    (g/frame screen m
             [[:text (v/x screen :center 0) 0 (str "RALLY " (two (:rally m))) {:align :center}]]
             (hearts-at (:you m) 2 8)
             (hearts-at (:cpu m) (v/x screen :right 23 2) 8)
             [[:line 0 fy (v/x screen :right 0 1) fy]
              [:sprite player 4 py {:frame (:you-pose m)}]
              [:sprite player (v/x screen :right 8 4) py {:frame (:cpu-pose m) :flip :h}]]
             (if show-ball [[:sprite ball (first b) (second b)]] []))))

;; ---- the demo ----------------------------------------------------------------------------------

(defn demo
  "Plays by itself for the preview: it swings when the ball comes near, and sometimes too early."
  [m cx]
  (if (and (= :fly (:phase m)) (= :cpu (:from m)) (> (:p m) (- 850 (quot (:rand cx) 6)))) :k/d5 nil))

(defapp flameball
  {:id :plisp/flameball :screen :stretch :help {:lines ["ANY KEY  SWING" "SWING WHEN THE BALL" "REACHES YOU" "EARLY: WHIFF" "LATE: LOSE A HEART"] :theme :light} :name "Flameball" :version 1
   :keys {[:any :click] "swing"} :tap :eq
   :requires #{:display/at-least-128x32} :input #{:raw} :uses #{:link}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
