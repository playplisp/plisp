;; `plisp.game`, the game helpers (docs/design/game-macros.md §5), in the evaluator's own subset.
;; The host loads it into an app's environment only when the app's source names `plisp.game`.
;; Slice 2b: the loop, input, the HUD and the messages; no macros (`defsprite`, `defsong`,
;; `on-key` wait for the host-side expansion CADR, game-macros.md §10 item 1).

(ns plisp.game
  "Game helpers: (g/init start opts), (g/handle {...}), g/subscriptions, (g/frame screen m & lists).")

;; ---- input -------------------------------------------------------------------------------------

;; The p'lisp calc keypad, key -> row 0 (top) .. 4 (bottom), as calc-device's KEYMAP. This table is
;; the board's data: it moves to the board profile (game-macros.md §5.4, CADR-0053).
(def calc-rows
  {:k/shift 0 :k/c 0 :k/del 0 :k/mr 0 :k/mplus 0 :k/sqrt 0
   :k/d7 1 :k/d8 1 :k/d9 1 :k/open 1 :k/close 1
   :k/d4 2 :k/d5 2 :k/d6 2 :k/mul 2 :k/div 2
   :k/d1 3 :k/d2 3 :k/d3 3 :k/add 3 :k/sub 3
   :k/d0 4 :k/dot 4 :k/spc 4 :k/ans 4 :k/eq 4})

(def rows 5)

;; The game buttons of game-macros.md §5.4, p'lisp calc column.
(def calc-buttons
  {:k/d8 :up :k/d2 :down :k/d4 :left :k/d6 :right
   :k/open :turn-left :k/close :turn-right :k/eq :a :k/d0 :b})

(defn- turns
  "A wheel turn of n detents (+ toward the top) as n inputs."
  [n up down]
  (vec (repeat (if (neg? n) (- n) n) (if (pos? n) up down))))

;; Two wheels (CADR-0106): a wheel event ends with the wheel that moved, :left or :right. Up means
;; toward the top of the device, on either wheel. The wheels face opposite ways, so the hardware
;; turns them in opposite directions for the same thumb movement; p'lisp corrects that before your
;; app sees it. Positive is up on both. An event with no side counts for every choice.
(defn- from? [side choice]
  (or (nil? side) (nil? choice) (= choice :both) (= side choice)))

(defn wheel
  "(wheel event) -> the detents of a turn (+ toward the top), 0 for any other event. (wheel event
  :left), :right or :both (the default): of that wheel only."
  ([ev] (wheel ev :both))
  ([ev choice]
   (if (and (= :wheel/turn (first ev)) (from? (get ev 2) choice)) (second ev) 0)))

(defn click?
  "(click? event) -> whether it is a click of a wheel; (click? event :left), :right or :both."
  ([ev] (click? ev :both))
  ([ev choice]
   (and (= :wheel/click (first ev)) (from? (get ev 1) choice))))

(defn buttons
  "(buttons event) -> the game buttons an event gives (game-macros.md §5.4): keys by the board's
  table, a wheel turn as one :turn-left (toward the top) or :turn-right per detent, a click as :a.
  (buttons event :left), :right or :both (the default): the wheel's part from that wheel only."
  ([ev] (buttons ev :both))
  ([ev choice]
   (let [tag (first ev)]
     (cond
       (= tag :key) (if-let [b (get calc-buttons (second ev))] [b] [])
       (= tag :wheel/turn) (turns (wheel ev choice) :turn-left :turn-right)
       (= tag :wheel/click) (if (click? ev choice) [:a] [])
       ;; a key let go (CADR-0077): a game that moves while a key is held stops here
       (= tag :key/up) [:release]
       :else []))))

(defn halves
  "(halves event) -> the keypad read as two halves: a key on the top half is :up, on the bottom
  half :down, on the middle row (an odd count of rows) :middle. A wheel turn is one :up or :down
  per detent, a click is :a. (halves event :left), :right or :both (the default), as in `buttons`."
  ([ev] (halves ev :both))
  ([ev choice]
   (let [tag (first ev)]
     (cond
       (= tag :key) (let [r (get calc-rows (second ev))
                          mid (quot rows 2)]
                      (cond
                        (nil? r) []
                        (< r mid) [:up]
                        (> r mid) [:down]
                        :else [:middle]))
       (= tag :wheel/turn) (turns (wheel ev choice) :up :down)
       (= tag :wheel/click) (if (click? ev choice) [:a] [])
       (= tag :key/up) [:release]
       :else []))))

;; ---- loop constants ----------------------------------------------------------------------------

(def frame-hz 20)
(def max-catch-up 2)
(def flash-frames 4)

(defn- seed-of [cx]
  (let [n (:now cx)]
    (+ 1 (mod (* (+ n 7) 2654435761) 4294967295))))

;; ---- the grid (game-macros.md §5.2) ------------------------------------------------------------

(def hud-h 6)

(defn grid
  "(grid screen opts) -> {:cols :rows :cell :x0 :y0}, a board that fills the screen below the
  HUD line. {:cell 4} fixes the cell size; {:cols 20 :rows 10} fixes the board and fits the cell."
  [screen opts]
  (let [w (:w screen)
        h (- (:h screen) hud-h)
        cell (cond
               (and (:cols opts) (:rows opts)) (max 1 (min (quot w (:cols opts)) (quot h (:rows opts))))
               (:cols opts) (max 1 (quot w (:cols opts)))
               :else (max 1 (get opts :cell 4)))
        cols (if (:cols opts) (:cols opts) (quot w cell))
        rows (if (:rows opts) (:rows opts) (quot h cell))]
    {:cols cols :rows rows :cell cell
     :x0 (quot (- w (* cols cell)) 2)
     :y0 (+ hud-h (quot (- h (* rows cell)) 2))}))

(defn center
  "(center grid) -> the middle cell [x y]."
  [g]
  [(quot (:cols g) 2) (quot (:rows g) 2)])

(defn move
  "(move cell dir) -> the next cell toward :n :s :e or :w."
  [cell dir]
  (let [x (first cell) y (second cell)]
    (cond
      (= dir :n) [x (dec y)]
      (= dir :s) [x (inc y)]
      (= dir :e) [(inc x) y]
      (= dir :w) [(dec x) y]
      :else cell)))

(defn wrap
  "(wrap grid cell) -> the cell wrapped onto the board."
  [g cell]
  [(mod (first cell) (:cols g)) (mod (second cell) (:rows g))])

(defn inside?
  "(inside? grid cell) -> true if the cell is on the board."
  [g cell]
  (let [x (first cell) y (second cell)]
    (and (>= x 0) (>= y 0) (< x (:cols g)) (< y (:rows g)))))

(defn left-of [d] (get {:n :w :w :s :s :e :e :n} d d))
(defn right-of [d] (get {:n :e :e :s :s :w :w :n} d d))
(defn opposite [d] (get {:n :s :s :n :e :w :w :e} d d))

(defn free-cell
  "(free-cell grid taken seed) -> [cell seed']: a random cell not in the set `taken`, or
  [nil seed] when the board is full, so the seed is never lost."
  [g taken seed]
  (let [n (* (:cols g) (:rows g))
        free (- n (count taken))]
    (if (<= free 0)
      [nil seed]
      (let [r (plisp.rand/int seed free)
            k (first r)
            seed2 (second r)]
        ;; the k-th free cell, in reading order
        (loop [i 0 left k]
          (let [cell [(mod i (:cols g)) (quot i (:cols g))]]
            (cond
              (>= i n) [nil seed2]
              (contains? taken cell) (recur (inc i) left)
              (zero? left) [cell seed2]
              :else (recur (inc i) (dec left)))))))))

;; ---- the loop ----------------------------------------------------------------------------------

(defn- begin
  "A new round: the game's start function, then the loop's own keys. With :cell or :cols in
  opts, start also gets :grid (g/grid of the screen)."
  [start opts screen seed best]
  (let [arg {:screen screen :seed seed :best best}
        arg (if (or (:cell opts) (:cols opts)) (assoc arg :grid (grid screen opts)) arg)]
    (assoc (start arg)
           :g/screen screen :g/opts opts :g/title (get opts :title "GAME")
           :best best :state :ready :g/next nil :g/flash 0)))

(defn init
  "(init start opts) -> an :init handler. `start` gets {:screen s :seed n :best n}, and :grid when
  opts give :cell or :cols, and returns the game's model. opts: {:title \"PONG\"} for the ready
  screen; {:cell 4} or {:cols 20 :rows 10} for a grid."
  [start opts]
  (fn [cx]
    [(begin start opts (:screen cx) (seed-of cx) 0) []]))

(defn- rate-of [rate m]
  (let [r (if (fn? rate) (rate m) rate)]
    (max 1 (min 100 r))))

(defn- run-game [m now rate]
  (assoc m :state :playing :g/next (+ now (quot 1000 (rate-of rate m)))))

(defn sfx
  "(sfx m id) -> m with [:sfx id] added to the effects g/handle returns: a named sound of the
  host (:start :eat :pick :point :level :flap :hop :hit :wall :whiff :hurt :crash :die :win :lose
  :tie :ping :chirp :click). The newest sound plays; a device without sound ignores it."
  [m id]
  (update m :g/fx (fn [fx] (conj (or fx []) [:sfx id]))))

(defn- end-round
  "The game set :state :dead: start the flash and keep the best score. A game that asked for no
  sound of its own ends with :die."
  [m]
  (assoc (if (:g/fx m) m (sfx m :die))
         :g/flash flash-frames
         :g/next nil
         :best (max (get m :best 0) (get m :score 0))))

(defn- steps
  "Run the fixed step up to `max-catch-up` times while it is due."
  [m now tick rate]
  (loop [m m i 0]
    (let [due (:g/next m)]
      (cond
        (not= :playing (:state m)) m
        (or (nil? due) (> due now)) m
        (>= i max-catch-up) (assoc m :g/next (+ now (quot 1000 (rate-of rate m))))
        :else (let [m2 (tick (assoc m :g/next (+ due (quot 1000 (rate-of rate m)))))]
                (recur (if (= :dead (:state m2)) (end-round m2) m2) (inc i)))))))

(defn- press-a [m now start rate cx]
  (let [s (:state m)]
    (cond
      (= s :ready) (run-game m now rate)
      (= s :playing) (assoc m :state :paused :g/next nil)
      (= s :paused) (run-game m now rate)
      (and (= s :dead) (zero? (:g/flash m)))
      (run-game (begin start (:g/opts m) (:g/screen m) (seed-of cx) (:best m)) now rate)
      :else m)))

(defn handle
  "(handle {:start f :tick f :keys f :rate n-or-f :input f}) -> an :update handler.
  It owns the states :ready :playing :paused :dead, the fixed step (:tick runs :rate times a
  second while playing, catching up at most 2 steps a frame), the death flash and :best. :keys
  gets (m input) for each input while playing; :input reads an event into inputs (default
  `buttons`; `halves` reads the keypad as top and bottom). :a starts, pauses, resumes and
  restarts; in :ready any input starts, and in :dead after the flash any input restarts. A key let go is the input :release (CADR-0077): it reaches :keys while playing, never starts or restarts a round, and a pause sends one, so a game that moves while a key is held stops. With :held true, letting go of a key while another is still held presses the newest held key again instead (:g/held keeps them; a key that reads as :a is never pressed again). Use it for games that move while a key is down; a game that acts once per press leaves it off. The game ends a round by setting :state :dead."
  [opts]
  (let [start (:start opts)
        tick (:tick opts)
        keys-fn (:keys opts)
        rate (get opts :rate 10)
        input (get opts :input buttons)
        held? (:held opts)]
    (fn [m ev cx]
      (let [now (:now cx)
            tag (first ev)
            m2
            (cond
           (= tag :frame)
           (let [m (if (pos? (get m :g/flash 0)) (update m :g/flash dec) m)]
             (steps m now tick rate))

           (= tag :app/resume)
           (if (= :playing (:state m)) (assoc m :state :paused :g/next nil) m)

           :else
           ;; The keys held down, newest last (:g/held). With :held, letting go of one while
           ;; another is still down presses the newest held one again instead of letting go, so a
           ;; game that moves while a key is down never drops its input on rolling taps
           ;; (Slipstream lost its steering this way). A key that reads as :a never comes back:
           ;; it would pause the game.
           (let [k (second ev)
                 key? (or (= tag :key) (= tag :key/up))
                 held (if key? (vec (filter (fn [x] (not= x k)) (get m :g/held []))) (get m :g/held []))
                 held (if (= tag :key) (conj held k) held)
                 again (when (and held? (= tag :key/up) (= :playing (:state m)))
                         (last (filter (fn [x] (not (some #{:a} (input [:key x])))) held)))
                 ev (if again [:key again] ev)
                 m (if key? (assoc m :g/held held) m)]
           (reduce (fn [m in]
                     (cond
                       (= in :a) (press-a m now start rate cx)
                       ;; a release never starts or restarts a round
                       (and (= in :release) (not= :playing (:state m))) m
                       (= :ready (:state m)) (run-game m now rate)
                       ;; after the flash, any input restarts (a keypad-only player has no :a)
                       (= :dead (:state m)) (press-a m now start rate cx)
                       (= :playing (:state m)) (let [m2 (keys-fn m in)]
                                                 (if (= :dead (:state m2)) (end-round m2) m2))
                       :else m))
                   m
                   (input ev))))
            ;; A pause lets go of any held key: the game gets :release, so nothing keeps moving
            ;; after a resume although its key came up while paused (or in the menu).
            m2 (if (and (= :playing (:state m)) (= :paused (:state m2)))
                 (assoc (keys-fn m2 :release) :g/held [])
                 m2)]
        ;; Effects the game asked for (g/play) leave the model here.
        [(dissoc m2 :g/fx) (get m2 :g/fx [])]))))

(defn subscriptions
  "(subscriptions m) -> frames at 20 Hz while playing or flashing, none otherwise."
  [m]
  (if (or (= :playing (:state m)) (pos? (get m :g/flash 0)))
    {:frames frame-hz}
    {}))

;; ---- drawing -----------------------------------------------------------------------------------

(defn arena
  "(arena screen) -> {:x 0 :y top :w w :h h}: the screen below the HUD line."
  [screen]
  {:x 0 :y hud-h :w (:w screen) :h (- (:h screen) hud-h)})

(defn- state-lines [m]
  (let [s (:state m)]
    (cond
      (= s :ready) [(:g/title m) "click to start"]
      (= s :paused) ["PAUSED"]
      (= s :dead) (conj (vec (get m :message ["GAME OVER"])) "press to restart")
      :else [])))

(defn frame
  "(frame screen m & lists) -> a whole frame: clear, the HUD, the game's draw lists, the death
  dither and the state message. The HUD is the model's :hud [left right], else the score and HI
  best; :hud :none leaves the whole screen to the game. With :g/invert true in the model the
  frame is inverted at the end (light on dark)."
  [screen m & lists]
  (let [w (:w screen)
        h (:h screen)
        hud (get m :hud [(str (get m :score 0)) (str "HI " (get m :best 0))])
        top (if (= hud :none) 0 hud-h)
        lines (state-lines m)
        y0 (- (quot (+ h top) 2) (* 5 (count lines)))
        out (if (= hud :none)
              [[:clear]]
              [[:clear]
               [:text 0 0 (first hud) {:font :tiny}]
               [:text (dec w) 0 (second hud) {:font :tiny :align :right}]
               [:line 0 (dec hud-h) (dec w) (dec hud-h)]])
        out (reduce into out lists)
        out (if (pos? (get m :g/flash 0)) (conj out [:dither 0 top w (- h top) 8]) out)
        out (if (empty? lines)
              out
              (into (conj out [:fill 0 (- y0 2) w (+ 3 (* 10 (count lines))) {:ink :white}])
                    (map-indexed (fn [i s] [:text (quot w 2) (+ y0 (* 10 i)) s {:align :center}])
                                 lines)))]
    (if (get m :g/invert false) (conj out [:invert 0 0 w h]) out)))

(defn cells
  "(cells grid cells) -> a filled square for each cell (one pixel of gap between cells)."
  [g cs]
  (let [c (:cell g)
        s (max 1 (dec c))]
    (vec (map (fn [cell]
                [:fill (+ (:x0 g) (* c (first cell))) (+ (:y0 g) (* c (second cell))) s s])
              cs))))

(defn sprite-at
  "(sprite-at grid sprite cell) -> the sprite centred on the cell, as a draw list; empty when
  `cell` is nil. A sprite is the value `defsprite` makes (CADR-0075)."
  [g sprite cell]
  (if (nil? cell)
    []
    (let [c (:cell g)]
      [[:sprite sprite
        (+ (:x0 g) (* c (first cell)) (quot (- c (:sprite/w sprite)) 2))
        (+ (:y0 g) (* c (second cell)) (quot (- c (:sprite/h sprite)) 2))]])))

;; ---- first person: the raycaster ---------------------------------------------------------------

;; (raycast cam cave opts): a first-person view, made in Rust: the Ray module (plisp.native.ray/cast,
;; CADR-0203), whose wasm build the simulator runs; a host with no module runs calc-core's own copy
;; (plisp.ray/cast, CADR-0085), with the same results. cam {:x :y :angle}, 1/256 cell and 1/1024 turn
;; (0 east, 256 south); cave {:w :h :cells}; opts in calc-core/src/corelib/ray.rs.
;; (sin a) and (cos a) are times 256, calc-core's own: many small calls are cheaper there.
(defn raycast
  ([cam cave] (plisp.native/call :ray 0 'cast [cam cave]))
  ([cam cave opts] (plisp.native/call :ray 0 'cast [cam cave opts])))
(def sin plisp.ray/sin)
(def cos plisp.ray/cos)

;; ---- sound, as effects (game-macros.md §5.1) ----------------------------------------------------

(defn play
  "(play m song) -> m with [:chip/song song] added to the effects g/handle returns."
  [m song]
  (update m :g/fx (fn [fx] (conj (or fx []) [:chip/song song]))))

;; ---- the macros (CADR-0074) ---------------------------------------------------------------------

;; `defsprite`, `defsong` and `on-key` expand on the host before code reaches the device
;; (calc_core::expand). These vars only let `(:require [plisp.game :refer [defsprite ...]])`
;; resolve; a call that reaches the device is refused at load with a message.
(def defsprite nil)
(def defsong nil)
(def on-key nil)

;; ---- system status, if the game wants it (CADR-0078) --------------------------------------------

(defn battery
  "(battery screen x y) -> a 9x5 battery glyph at x, y, filled by the level in (:battery screen),
  with a dot when it charges; empty when the target has no battery. The system draws no status
  over an app, so a game shows the battery only where it chooses."
  [screen x y]
  (let [b (:battery screen)]
    (if (nil? b)
      []
      (let [fill (quot (* 6 (max 0 (min 100 (:level b)))) 100)]
        (into [[:rect x y 8 5]
               [:fill (+ x 8) (+ y 1) 1 3]]
              (concat (if (pos? fill) [[:fill (+ x 1) (+ y 1) fill 3]] [])
                      (if (:charging b) [[:fill (+ x 3) (+ y 2) 2 1 {:ink :xor}]] [])))))))
