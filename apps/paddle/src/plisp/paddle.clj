(ns plisp.paddle
  "Paddle: a paddle-and-ball game, light on dark. On the title a wheel chooses one or two players;
  one player uses either wheel, or the two halves of the keypad; two players get a wheel each."
  (:require [plisp.app :refer [defapp]]
            [plisp.game :as g :refer [defsprite]]
            [plisp.live :as l]
            [plisp.view :as v]))

;; Positions are in 1/16 pixel, so the ball moves at angles with whole numbers.
(def sub 16)
(def win-points 7)
(def serve-ticks 30)
(def paddle-speed 40)
; One tap or wheel detent (6 px).
(def tap-step 96)
(def device-speed 22)
;; The device aims this many px off at most, more as the ball speeds up, so a person can win.
(def device-err 4)
;; Each return makes the ball this much faster (1/16 px a tick).
(def speed-up 2)
(def max-ball-speed 48)
(def paddle-w 2)
(def ball 2)
;; The flattest a ball leaves a paddle, so no rally stalls.
(def min-slope 5)

;; ---- block digits ------------------------------------------------------------------------------

(def digit-0
  ["XXX"
   "X.X"
   "X.X"
   "X.X"
   "XXX"])

(def digit-1
  [".X."
   "XX."
   ".X."
   ".X."
   "XXX"])

(def digit-2
  ["XXX"
   "..X"
   "XXX"
   "X.."
   "XXX"])

(def digit-3
  ["XXX"
   "..X"
   ".XX"
   "..X"
   "XXX"])

(def digit-4
  ["X.X"
   "X.X"
   "XXX"
   "..X"
   "..X"])

(def digit-5
  ["XXX"
   "X.."
   "XXX"
   "..X"
   "XXX"])

(def digit-6
  ["XXX"
   "X.."
   "XXX"
   "X.X"
   "XXX"])

(def digit-7
  ["XXX"
   "..X"
   "..X"
   "..X"
   "..X"])

(def digit-8
  ["XXX"
   "X.X"
   "XXX"
   "X.X"
   "XXX"])

(def digit-9
  ["XXX"
   "X.X"
   "XXX"
   "..X"
   "XXX"])

(defsprite digits
  digit-0 digit-1 digit-2 digit-3 digit-4
  digit-5 digit-6 digit-7 digit-8 digit-9)

(defn- score-sprite
  "The score n, 0 to 9, at x, y, c pixels to a block."
  [n x y c]
  [[:sprite digits x y {:frame n :scale c}]])

;; Pixels in a block of a digit: 3 on 128 x 64, 1 on 128 x 32.
(defn- cell-size [screen] (max 1 (quot (:h screen) 21)))

;; ---- the game ----------------------------------------------------------------------------------

(defn- px [v] (quot v sub))

(defn- landing
  "The ball's y (1/16 px) when it reaches x (px), off the top and bottom walls."
  [m x]
  (let [ar (:arena m)
        top (* sub (:y ar))
        span (* sub (- (:h ar) ball))
        steps (quot (- (* sub x) (:bx m)) (max 1 (:vx m)))
        k (mod (- (+ (:by m) (* (:vy m) steps)) top) (* 2 span))]
    (+ top (if (> k span) (- (* 2 span) k) k))))

(defn- aim
  "The ball is coming to the device: where its paddle's top should go."
  [m]
  (let [ar (:arena m)
        e (+ device-err (quot (- (abs (:vx m)) 20) 6))
        r (plisp.rand/int (:seed m) (inc (* 2 e)))
        off (* sub (- (first r) e))]
    (assoc m :seed (second r)
           :aim (+ (landing m (- (:w ar) 2 paddle-w)) off (- (* sub (quot (:ph m) 2)))))))

(defn- serve
  "The ball waits in the middle, then goes toward `dir` (-1 left, +1 right)."
  [m dir]
  (let [ar (:arena m)
        m (assoc m
                 :bx (* sub (quot (:w ar) 2))
                 :by (* sub (+ (:y ar) (quot (:h ar) 2)))
                 :vx (* dir 20)
                 :vy (if (even? (+ (:you m) (:cpu m))) 9 -9)
                 :wait serve-ticks)]
    (if (and (pos? dir) (not (:link m))) (aim m) m)))

(defn new-game
  "A new match. :link says who has the right paddle: nil the device, :wheels the right wheel,
  :host or :guest a linked calculator's player, as this one runs the match or follows it."
  [{:keys [screen best seed link]}]
  (let [ar {:x 0 :y 0 :w (:w screen) :h (:h screen)}
        ph (max 8 (quot (:h ar) 5))
        mid (* sub (quot (- (:h ar) ph) 2))]
    (serve {:arena ar :ph ph :you 0 :cpu 0 :score 0 :best best
            :py mid :pv 0 :cy mid :cv 0 :link link :hud :none :g/invert true :seed (or seed 1)}
           -1)))

(defn- clamp-paddle [m y]
  (let [ar (:arena m)
        top (* sub (:y ar))
        bottom (* sub (- (+ (:y ar) (:h ar)) (:ph m)))]
    (max top (min bottom y))))

(defn play
  "Moves one player's paddle, :you or :cpu: :up and :down step and keep moving,
  :middle and :release stop, a wheel detent is one step."
  [m who input]
  (let [yk (if (= who :you) :py :cy)
        vk (if (= who :you) :pv :cv)
        go (fn [v d] (assoc m vk v yk (clamp-paddle m (+ (get m yk) d))))]
    (cond
      (= input :up) (go (- paddle-speed) (- tap-step))
      (= input :down) (go paddle-speed tap-step)
      (= input :middle) (assoc m vk 0)
      (= input :release) (assoc m vk 0)
      (= input :wheel-up) (go 0 (- tap-step))
      (= input :wheel-down) (go 0 tap-step)
      :else m)))

(defn steer
  "With two players, a wheel turn moves that side's paddle. Keys do nothing."
  [m input]
  (let [turn (vector? input)
        step (if turn (first input) input)
        side (if turn (second input) nil)]
    (cond
      (not= :wheels (:link m)) (play m :you step)
      (not turn) m
      :else (let [m (if (= side :right) m (play m :you step))]
              (if (= side :left) m (play m :cpu step))))))

(defn input
  "A key moves up or down by which half of the keypad it is on; = is a click.
  A wheel detent is one step."
  [ev]
  (cond
    (= :wheel/turn (first ev))
    (let [n (second ev)]
      (vec (repeat (abs n) [(if (pos? n) :wheel-up :wheel-down) (get ev 2)])))
    (and (= :key (first ev)) (= :k/eq (second ev))) [:a]
    :else (g/halves ev)))

(defn- device-hands
  "The device's speed: to where it aimed, or back to the middle while the ball goes away."
  [m]
  (let [ar (:arena m)
        target (if (pos? (:vx m))
                 (get m :aim (:cy m))
                 (* sub (+ (:y ar) (quot (- (:h ar) (:ph m)) 2))))
        d (- target (:cy m))]
    (max (- device-speed) (min device-speed d))))

(defn- move-paddles [m]
  (let [py (clamp-paddle m (+ (:py m) (:pv m)))
        cv (if (:link m) (:cv m) (device-hands m))
        cy (clamp-paddle m (+ (:cy m) cv))]
    (assoc m :py py :pv (if (= py (:py m)) 0 (:pv m))
           :cy cy :cv (if (= cy (:cy m)) 0 cv))))

(defn- hit
  "The ball meets a paddle whose top is `top` (1/16 px): it turns back, steeper the farther
  from the middle, and a little faster. It never leaves flat (min-slope), or two still
  paddles would rally forever."
  [m top]
  (let [off (- (+ (:by m) sub) (+ top (* sub (quot (:ph m) 2))))
        vy (max -30 (min 30 (quot (* off 2) (:ph m))))
        hits (inc (get m :hits 0))
        vy (cond
             (>= vy min-slope) vy
             (<= vy (- min-slope)) vy
             (pos? off) min-slope
             (neg? off) (- min-slope)
             (even? hits) min-slope
             :else (- min-slope))
        speed (min max-ball-speed (+ speed-up (if (neg? (:vx m)) (- (:vx m)) (:vx m))))]
    (g/sfx (assoc m :hits hits :vx (if (neg? (:vx m)) speed (- speed)) :vy vy) :hit)))

(defn- over
  "The end of a match: who won."
  [m]
  (assoc m :state :dead
         :message [(let [two (= :wheels (:link m))]
                     (if (> (:you m) (:cpu m))
                       (if two "LEFT WINS" "YOU WIN")
                       (cond two "RIGHT WINS" (:link m) "THEY WIN" :else "DEVICE WINS")))
                   (str (:you m) " - " (:cpu m))]))

(defn- point [m who]
  (let [m (update m who inc)
        end (>= (get m who) win-points)
        m (g/sfx (assoc m :score (:you m))
                 (if (or (= who :you) (= :wheels (:link m))) (if end :win :point) (if end :lose :hurt)))]
    (if end
      (over m)
      (serve m (if (= who :you) 1 -1)))))

(defn tick
  "One step: the paddles, then the ball. A linked calculator that follows gets the ball
  from the other one."
  [m]
  (let [m (move-paddles m)]
    (cond
      (= :guest (:link m)) m
      (pos? (:wait m)) (update m :wait dec)
      :else
      (let [ar (:arena m)
            w (:w ar)
            top (* sub (:y ar))
            bottom (* sub (- (+ (:y ar) (:h ar)) ball))
            by (+ (:by m) (:vy m))
            m (cond
                (< by top) (g/sfx (assoc m :by (- (* 2 top) by) :vy (- (:vy m))) :wall)
                (> by bottom) (g/sfx (assoc m :by (- (* 2 bottom) by) :vy (- (:vy m))) :wall)
                :else (assoc m :by by))
            m (assoc m :bx (+ (:bx m) (:vx m)))
            x (px (:bx m))
            y (px (:by m))
            on (fn [pt] (and (< (- y (px pt)) (:ph m)) (> (+ y ball) (px pt))))
            left 2
            right (- w 2 paddle-w)]
        (cond
          (and (neg? (:vx m)) (<= x (+ left paddle-w)) (>= x left) (on (:py m)))
          (let [m (hit (assoc m :bx (* sub (+ left paddle-w 1))) (:py m))]
            (if (:link m) m (aim m)))
          (and (pos? (:vx m)) (>= x (- right ball)) (<= x right) (on (:cy m)))
          (hit (assoc m :bx (* sub (- right ball 1))) (:cy m))
          (< x (- ball)) (point m :cpu)
          (> x (+ w ball)) (point m :you)
          :else m)))))

;; ---- two linked calculators ---------------------------------------------------------------------

;; A link carries no pixels: every position goes as thousandths of its travel on the
;; sender's court, and velocities as millionths of it a tick, so two calculators with different
;; screens (a 128 x 64 FSTN and a 200 x 120 Sharp) see one match. Each maps them to its own court.
;; A ball past the edge (a point is being scored) goes as the edge: 0 to 1000 always.
(defn- frac [span v] (if (pos? span) (max 0 (min 1000 (quot (+ (* 1000 v) (quot span 2)) span))) 0))
(defn- unfrac [span f] (quot (+ (* f span) 500) 1000))
(defn- vfrac [span v] (if (pos? span) (quot (* 1000000 v) span) 0))
(defn- unvfrac [span f] (quot (* f span) 1000000))

(defn- spans
  "The travel, 1/16 px, of the ball across and down and of a paddle down, and the court's top."
  [m]
  (let [ar (:arena m)]
    {:top (* sub (:y ar)) :bx (* sub (- (:w ar) ball)) :by (* sub (- (:h ar) ball))
     :p (* sub (- (:h ar) (:ph m)))}))

(defn- paddle-frac "A paddle's top as thousandths of its travel." [m y]
  (let [s (spans m)] (frac (:p s) (- y (:top s)))))

(defn- paddle-at "A paddle's top from thousandths of its travel, on this court." [m f]
  (let [s (spans m)] (clamp-paddle m (+ (:top s) (unfrac (:p s) f)))))

(defn snapshot
  "The host's match, for the guest: [bx by vx vy py cy you cpu], positions in thousandths of their
  travel and velocities in millionths of it a tick, never pixels."
  [m]
  (let [s (spans m)]
    [(frac (:bx s) (:bx m)) (frac (:by s) (- (:by m) (:top s)))
     (vfrac (:bx s) (:vx m)) (vfrac (:by s) (:vy m))
     (paddle-frac m (:py m)) (paddle-frac m (:cy m)) (:you m) (:cpu m)]))

(defn- court?
  "A snapshot, as a guest takes it: of any court's size."
  [m snap]
  (and (= :guest (:link m)) (vector? snap) (= 8 (count snap)) (every? integer? snap)
       (every? (fn [i] (<= 0 (get snap i) 1000)) [0 1 4 5])
       (<= 0 (get snap 6) win-points) (<= 0 (get snap 7) win-points)))

(defn follow
  "The match as the other calculator sends it, on this court, seen from the other end. Anything
  but a snapshot changes nothing."
  [m snap]
  (if (court? m snap)
    (let [s (spans m)
          m (assoc m
                   :bx (unfrac (:bx s) (- 1000 (get snap 0))) :by (+ (:top s) (unfrac (:by s) (get snap 1)))
                   :vx (- (unvfrac (:bx s) (get snap 2))) :vy (unvfrac (:by s) (get snap 3))
                   :cy (paddle-at m (get snap 4)) :cv 0
                   :you (get snap 7) :cpu (get snap 6) :score (get snap 7))]
      (if (or (>= (:you m) win-points) (>= (:cpu m) win-points)) (over m) m))
    m))

(defn draw
  "Draws the frame, dark on light. The game turns it around, so you see light on dark."
  [m screen]
  (let [w (:w screen)
        h (:h screen)
        c (cell-size screen)
        ph (:ph m)
        mid (v/x screen :center 0)
        net (vec (map (fn [y] [:fill (dec mid) y 2 2]) (range 0 h 4)))]
    (g/frame screen m
             net
             (score-sprite (:you m) (- mid (* 6 c)) (* 2 c) c)
             (score-sprite (:cpu m) (+ mid (* 3 c)) (* 2 c) c)
             [[:fill 2 (px (:py m)) paddle-w ph]
              [:fill (v/x screen :right paddle-w 2) (px (:cy m)) paddle-w ph]
              [:fill (px (:bx m)) (px (:by m)) ball ball]]
             (if (= :ready (:state m))
               [[:fill (v/x screen :center 92) (- h 8) 92 8 {:ink :white}]
                [:text mid (- h 7) (if (l/up? m) "LINKED" (str "TURN: PLAYERS " (:players m)))
                 {:font :lcd5x7 :align :center}]]
               []))))

;; ---- one or two players --------------------------------------------------------------------------

(defn choose
  "The match for n players."
  [m n]
  (assoc m :players n :link (if (= n 2) :wheels nil)))

(defn init [cx]
  (let [r ((g/init new-game {:title "PADDLE"}) cx)]
    [(l/start (assoc (choose (first r) 1) :hold true)) (second r)]))

(def loop-update
  (g/handle {:start new-game :tick tick :keys steer :rate 40 :input input :held true}))

(defn- role [m] (if (l/host? m) :host :guest))

(defn- local-update
  "The loop. On the title a wheel turn chooses; the first click there (it may have closed the
  instructions) starts nothing. After a match a turn does nothing; a press goes to the title.
  While linked a turn on the title chooses nothing, and a new match stays linked."
  [m ev cx]
  (let [s (:state m)
        turn (= :wheel/turn (first ev))
        up (l/up? m)]
    (cond
      (and turn (= s :ready) up) [m []]
      (and turn (= s :ready)) [(assoc (choose m (if (pos? (second ev)) 1 2)) :hold false) []]
      (and (:hold m) (= s :ready) (= [:a] (input ev))) [(assoc m :hold false) []]
      (and turn (= s :dead)) [m []]
      :else (let [r (loop-update m ev cx)
                  m2 (first r)
                  m2 (if (= (:players m) (:players m2))
                       m2
                       (assoc (choose m2 (:players m)) :state :ready :g/next nil))
                  ;; a new match is a new model: it keeps the link
                  m2 (assoc m2 :live (:live m))
                  ;; out of play the other player's paddle stops: a pause must not carry it on
                  m2 (if (and up (not= :playing (:state m2))) (assoc m2 :cv 0) m2)]
              [(if up (assoc m2 :link (role m)) m2) (second r)]))))

;; ---- over the link (plisp.live) ---------------------------------------------------------------
;; The calculator that opened the link (:host) runs the match and shares [state snapshot]; the
;; other (:guest) moves its own paddle at once, sends each step with where its paddle is, and
;; shows the newest snapshot. Its click goes to the host, which starts, pauses and restarts.

(def states [:ready :playing :paused :dead])

(defn- state-code [s] (get {:ready 0 :playing 1 :paused 2 :dead 3} s 0))

(defn wire "What the host shares." [m] [(state-code (:state m)) (snapshot m)])

(defn followed
  "The guest after the host's [state snapshot]. Out of play its paddle is where the host has it,
  so a new match starts both in the middle. Anything else changes nothing."
  [m msg now]
  (if (and (vector? msg) (= 2 (count msg)) (integer? (first msg)) (<= 0 (first msg) 3)
           (court? m (second msg)))
    (let [s (get states (first msg))
          was (:state m)
          before m
          m (follow (assoc m :state s) (second msg))
          m (if (= :playing s)
              (if (= :playing was) m (assoc m :g/next now))
              (assoc m :g/next nil :py (paddle-at m (get (second msg) 5)) :pv 0))]
      (cond
        (and (= :dead s) (not= :dead was))
        (g/sfx (assoc m :g/flash 0) (if (> (:you m) (:cpu m)) :win :lose))
        (or (not= :playing s) (not= :playing was)) m
        (> (:cpu m) (:cpu before)) (g/sfx m :hurt)
        (> (:you m) (:you before)) (g/sfx m :point)
        (not= (pos? (:vx m)) (pos? (:vx before))) (g/sfx m :hit)
        (not= (pos? (:vy m)) (pos? (:vy before))) (g/sfx m :wall)
        :else m))
    m))

(defn remote
  "The host after one input of the guest: a step and where the guest's paddle is (thousandths of
  its travel), or :a (its click, pressed here after this event)."
  [m in]
  ;; [step f 1]: the trailing 1 is the wire's version, so a step from an older Paddle,
  ;; which sent pixels, is ignored, never read as thousandths.
  (let [step? (and (vector? in) (= 3 (count in)) (keyword? (first in)) (integer? (second in)) (= 1 (get in 2)))]
    (cond
      (= in :a) (assoc m :remote-a true)
      (and step? (= :playing (:state m)))
      (assoc (play m :cpu (first in)) :cy (paddle-at m (second in)))
      ;; a key let go while paused: the paddle stays where the guest has it
      (and step? (= :release (first in)))
      (assoc m :cv 0 :cy (paddle-at m (second in)))
      :else m)))

(defn- linked
  "The link is up: a new match against the other calculator, on the title."
  [m]
  (let [g (new-game {:screen (:g/screen m) :best (:best m) :seed (:seed m) :link (role m)})]
    (assoc (merge m g) :players 1 :hold false :state :ready :g/next nil :g/flash 0 :message nil)))

(defn- unlinked
  "The link went down: a match in play ends; a new one is against the device."
  [m]
  (let [m (choose m 1)]
    (if (or (= :ready (:state m)) (= :dead (:state m)))
      m
      (assoc m :state :dead :g/next nil :g/flash 0
             :message ["LINK LOST" (str (:you m) " - " (:cpu m))]))))

(defn- guest-update
  "The guest's own keys and wheels: its paddle moves at once and each step goes to the host."
  [m ev cx]
  (if (or (= :frame (first ev)) (= :app/resume (first ev)))
    (loop-update m ev cx)
    (reduce (fn [[m fx] in]
              (let [step (if (vector? in) (first in) in)
                    playing (= :playing (:state m))
                    m (if (and playing (not= in :a)) (play m :you step) m)
                    r (cond (= in :a) (l/input m :a)
                            (or playing (= step :release)) (l/input m [step (paddle-frac m (:py m)) 1])
                            :else [m []])]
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
      ;; the guest's press after a match: the host's short flash does not swallow it
      (:remote-a m) (let [r2 (local-update (assoc (dissoc m :remote-a) :g/flash 0) [:key :k/eq] cx)]
                      [(first r2) (into (second r) (second r2))])
      ;; the guest's sounds come from the snapshot (followed)
      :else [(dissoc m :g/fx) (into (second r) (get m :g/fx []))])))

(defn update-fn
  "Every event: the link's first, then the guest's or this calculator's own loop. While linked,
  each one ends with a share (a snapshot on the host, waiting steps on the guest)."
  [m ev cx]
  (let [r (l/handle m ev (live-opts cx))
        r (cond r (after-link ev r cx)
                (and (l/up? m) (= :guest (:link m))) (guest-update m ev cx)
                :else (local-update m ev cx))
        m2 (first r)]
    (if (l/up? m2)
      (let [s (l/share m2 (wire m2) (:now cx))]
        [(first s) (into (second r) (second s))])
      r)))

(defn subscriptions
  "Frames all the time while linked, so a snapshot or a waiting step always goes."
  [m]
  (if (l/up? m) {:frames g/frame-hz} (g/subscriptions m)))

;; ---- the demo ----------------------------------------------------------------------------------

(defn demo
  "Plays by itself for the preview: it follows where the ball was a moment ago, and sometimes waits."
  [m cx]
  (let [seen (:late cx)
        middle (+ (:py m) (* sub (quot (:ph m) 2)))]
    (cond
      (pos? (:vx seen)) nil
      (< (:rand cx) 150) nil
      (< (:by seen) (- middle 48)) :k/d8
      (> (:by seen) (+ middle 48)) :k/d2
      :else nil)))

(defapp paddle
  {:id :plisp/paddle :screen :stretch :help {:lines ["TOP, LOW KEYS  MOVE" "WHEEL  A STEP A TURN" "TITLE  TURN: 1 OR 2" "2: A WHEEL EACH" "CLICK  START, PAUSE"] :theme :dark} :name "Paddle" :version 1
   :keys {:wheel "move" :top "up" :bottom "down"
          [:d4 :d5 :d6 :mul :div] "stop" [:click :eq] "start, pause"}
   :requires #{:display/at-least-128x32} :input #{:raw} :uses #{:link}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
