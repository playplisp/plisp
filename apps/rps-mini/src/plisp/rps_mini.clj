(ns plisp.rps-mini
  "Rock Paper Scissors: first to 3 wins. Pick a light or dark hand, then press 1, 2 or 3, or turn
  the wheel and click. The calculator picks before you press a key, so it cannot cheat."
  (:require [plisp.app :refer [defapp]]
            [plisp.hash :as hash]
            [plisp.rand :as rand]))

;; ---- the rules

(def throws [:rock :paper :scissors])
(def label {:rock "ROCK" :paper "PAPER" :scissors "SCISSORS"})
(def result-text {:win "YOU WIN" :lose "CALC WINS" :tie "DRAW"})
(def wins-to-take 3)

;; A round, in ms after the throw.
(def beat 400)
(def impact 1200)
(def reveal 2000)
(def result-ms 3800)

(defn beats? [a b]
  (contains? #{[:rock :scissors] [:scissors :paper] [:paper :rock]} [a b]))

(defn outcome [you calc]
  (cond (beats? you calc) :win (beats? calc you) :lose :else :tie))

(defn digest->seed [d]
  (reduce (fn [acc b] (+ (* acc 256) b)) 0 (take 4 d)))

(defn start-round
  "The calculator picks NOW, before any key. A linked player picks for themselves."
  [m]
  (let [m (assoc m :turn (inc (get m :turn 0)) :state :choose
                 :pick nil :result nil :at nil :result-at nil)]
    (if (:link m)
      (assoc m :calc-pick nil)
      (let [r (rand/int (:seed m) 3)]
        (assoc m :calc-pick (get throws (first r)) :seed (second r))))))

(defn new-match
  "A new match; the calculator's hand is light or dark at random."
  [old]
  (let [r (rand/int (:seed old) 2)]
    (start-round {:state :choose :round 1 :you 0 :calc 0 :cursor 0 :record (:record old)
                  :seed (second r) :link (:link old) :hand (:hand old)
                  :their-hand (get [:light :dark] (first r)) :turn (get old :turn 0) :theirs (:theirs old) :now (:now old)})))

(defn- settle
  "Both throws are in: score and show the round."
  [m now]
  (let [r (outcome (:pick m) (:calc-pick m))
        m (assoc m :result r :state :reveal :at now :result-at (+ now result-ms))]
    (cond
      (= r :win) (update m :you inc)
      (= r :lose) (update m :calc inc)
      :else m)))

(defn- meet
  "Settles the round once both linked throws are here."
  [m now]
  (if (and (= :wait (:state m)) (= (:turn m) (first (:theirs m))))
    (let [[_ tt th] (:theirs m)] (settle (assoc m :calc-pick tt :their-hand th :theirs nil) now))
    m))

(defn throw-hand
  "Your throw, against the pick already made, or held for the linked player's."
  [m t now]
  (cond
    (not= :choose (:state m)) m
    (:link m) (meet (assoc m :pick t :state :wait) now)
    :else (settle (assoc m :pick t) now)))

;; ---- two linked calculators: each throw goes with its own hand

(defn message
  "[turn throw hand] for the linked player."
  [m]
  (if (:pick m) [(:turn m) (:pick m) (:hand m)] nil))

(defn receive
  "Keeps the linked player's throw hidden until you throw. Only their next throw counts."
  [m msg now]
  (let [shown (or (= :reveal (:state m)) (= :over (:state m)))
        due (if shown (inc (:turn m)) (:turn m))]
    (if (and (:link m) (vector? msg) (= 3 (count msg)) (= due (first msg)) (contains? label (second msg))
             (contains? #{:light :dark} (last msg)) (not= due (first (:theirs m))))
      (meet (assoc m :theirs msg) now)
      m)))

(defn next-round [m]
  (cond
    (not= :reveal (:state m)) m
    (or (= wins-to-take (:you m)) (= wins-to-take (:calc m)))
    (-> m
        (assoc :state :over :result-at nil)
        (update-in [:record (if (= wins-to-take (:you m)) :won :lost)] inc))
    :else (start-round (if (= :tie (:result m)) m (update m :round inc)))))

(defn move-cursor [m n]
  (if (= :choose (:state m))
    (assoc m :cursor (max 0 (min 2 (+ (:cursor m) n))))
    m))

(defn- moving?
  "True while something on the screen moves."
  [m]
  (let [now (or (:now m) 0)]
    (cond
      (= :reveal (:state m)) (< now (+ (:result-at m) 4000))
      (= :over (:state m)) (< now (+ (or (:over-at m) 0) 4000))
      :else (< now (+ (or (:moved-at m) 0) 250)))))

(defn subscriptions [m]
  {:frames (if (moving? m) 20 0)
   :timer (if (= :reveal (:state m)) (:result-at m) nil)})

;; ---- the art (edit it in Sprites; rows of bits, 8 a byte, the left pixel high)

(def icon-rock {:sprite/w 18 :sprite/h 16 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 0 0 1 254 0 30 113 0 38 1 0 76 0 128 64 0 128 64 0 128 64 1 0 64 1 0 66 170 0 65 86 0 50 172 0 15 240 0 0 0 0]})

(def icon-paper {:sprite/w 18 :sprite/h 16 :sprite/frames 1 :sprite/bits [31 254 0 16 30 0 16 30 0 16 30 0 16 2 0 23 250 0 23 250 0 16 2 0 23 250 0 23 250 0 16 2 0 23 226 0 23 226 0 16 2 0 16 2 0 31 254 0]})

(def icon-scissors {:sprite/w 18 :sprite/h 16 :sprite/frames 1 :sprite/bits [48 3 0 56 7 0 28 14 0 12 12 0 6 24 0 3 48 0 1 224 0 0 192 0 1 224 0 3 240 0 31 62 0 34 17 0 65 32 128 65 32 128 34 17 0 28 14 0]})

(def fist {:sprite/w 24 :sprite/h 17 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 3 240 0 2 15 252 2 0 114 243 128 18 254 124 18 242 3 254 242 2 2 242 2 2 242 3 254 242 2 2 242 2 2 242 2 2 254 3 252 242 2 8 1 255 248]})

(def fist-dark {:sprite/w 24 :sprite/h 17 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 3 240 0 3 255 252 3 255 142 242 127 238 157 131 238 157 252 2 157 253 254 157 253 254 157 252 2 157 253 254 157 253 254 157 253 254 157 252 4 243 253 248 1 255 248]})

(def fist-shape {:sprite/w 24 :sprite/h 17 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 3 240 0 3 255 252 3 255 254 243 255 254 255 255 254 255 255 254 255 255 254 255 255 254 255 255 254 255 255 254 255 255 254 255 255 254 255 255 252 243 255 248 1 255 248]})

(def hand-rock {:sprite/w 39 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 254 0 0 0 2 1 240 0 0 2 0 15 240 0 2 0 0 72 0 99 128 0 68 255 228 124 0 68 255 228 3 240 68 255 252 0 63 248 255 228 0 32 4 255 228 0 64 2 255 228 0 64 2 255 228 0 64 2 255 228 0 63 252 255 228 0 32 4 255 228 0 64 2 255 228 0 64 2 255 228 0 64 2 255 228 0 127 228 255 254 0 64 56 255 227 0 128 16 255 224 255 192 32 0 96 0 127 224]})

(def hand-rock-dark {:sprite/w 39 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 254 0 0 0 3 255 240 0 0 3 255 255 240 0 3 255 255 184 0 98 127 255 188 255 231 131 255 188 128 231 252 15 188 128 251 255 192 8 128 251 255 223 252 128 251 255 191 254 128 251 255 191 254 128 251 255 191 254 128 251 255 192 4 128 251 255 223 252 128 251 255 191 254 128 251 255 191 254 128 251 255 191 254 128 251 255 128 28 128 253 255 191 200 128 227 255 127 240 255 224 255 191 224 0 96 0 127 224]})

(def hand-paper {:sprite/w 46 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 15 0 0 0 0 0 16 128 0 0 0 0 32 128 0 0 0 0 64 128 0 0 0 0 128 128 0 0 0 1 1 0 0 0 0 2 2 0 0 0 0 4 63 255 224 0 97 255 192 0 16 255 226 0 128 0 8 255 228 0 128 0 8 255 252 0 64 0 16 255 228 0 127 255 252 255 228 0 64 0 4 255 228 0 128 0 4 255 228 0 64 0 4 255 228 0 127 255 252 255 228 0 64 0 8 255 228 0 128 0 4 255 228 0 128 0 4 255 228 0 64 0 8 255 228 0 255 255 240 255 252 0 128 0 128 255 228 0 128 0 128 255 226 0 255 255 128 0 97 255 240 0 0]})

(def hand-paper-dark {:sprite/w 46 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 15 0 0 0 0 0 31 128 0 0 0 0 63 128 0 0 0 0 127 128 0 0 0 0 255 128 0 0 0 1 255 0 0 0 0 3 254 0 0 0 0 7 193 255 224 0 97 248 63 255 240 255 227 255 127 255 248 128 231 255 127 255 248 128 251 255 191 255 240 128 251 255 128 0 12 128 251 255 191 255 252 128 251 255 127 255 252 128 251 255 191 255 252 128 251 255 128 0 4 128 251 255 191 255 248 128 251 255 127 255 252 128 251 255 127 255 252 128 251 255 191 255 248 128 251 255 0 0 112 128 251 255 127 255 128 128 231 255 127 255 128 255 227 255 15 255 128 0 97 255 240 0 0]})

(def hand-scissors {:sprite/w 46 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 0 0 0 0 24 0 0 0 0 0 100 0 0 0 0 3 132 0 0 0 0 12 4 0 1 252 0 48 4 0 2 3 193 192 56 0 2 0 62 0 192 0 98 0 3 7 0 255 227 128 0 152 0 255 228 120 0 224 0 255 252 7 128 128 0 255 228 0 127 0 0 255 228 0 3 0 0 255 228 0 2 240 0 255 228 0 2 15 0 255 228 0 31 128 248 255 228 0 96 96 4 255 228 0 128 16 4 255 228 0 128 30 4 255 228 0 128 17 228 255 228 0 255 224 24 255 252 0 128 64 0 255 226 1 0 32 0 255 227 0 128 64 0 0 96 255 255 192 0]})

(def hand-scissors-dark {:sprite/w 46 :sprite/h 26 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 0 0 0 0 24 0 0 0 0 0 124 0 0 0 0 3 252 0 0 0 0 15 252 0 1 252 0 63 252 0 3 255 193 255 248 0 3 255 255 255 192 0 99 255 252 255 0 255 226 127 255 120 0 128 231 135 255 96 0 128 251 248 127 128 0 128 251 255 129 0 0 128 251 255 253 0 0 128 251 255 253 240 0 128 251 255 253 255 0 128 251 255 224 127 248 128 251 255 159 159 252 128 251 255 127 239 252 128 251 255 127 239 252 128 251 255 127 241 252 128 251 255 0 32 24 128 255 255 127 192 0 128 227 254 255 224 0 255 227 255 127 192 0 0 96 255 255 192 0]})

(def burst {:sprite/w 32 :sprite/h 32 :sprite/frames 1 :sprite/bits [255 255 255 255 255 255 255 255 255 255 255 223 255 254 255 199 255 254 31 131 255 255 7 129 255 255 1 128 255 255 128 0 255 131 192 0 255 192 0 0 255 224 0 0 255 248 0 0 252 0 0 0 224 0 0 0 252 0 0 0 255 192 0 0 255 192 0 0 252 0 0 0 224 0 0 0 252 0 0 0 255 248 0 0 255 224 0 0 255 192 0 0 255 131 192 0 255 255 128 0 255 255 1 128 255 255 7 129 255 254 31 131 255 254 255 199 255 255 255 223 255 255 255 255 255 255 255 255]})

(def burst-small {:sprite/w 18 :sprite/h 12 :sprite/frames 1 :sprite/bits [255 255 192 255 60 64 255 128 0 248 0 0 254 0 0 224 0 0 224 0 0 254 0 0 248 0 0 255 128 0 255 60 64 255 255 192]})

(def glyph-a {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [124 198 198 198 254 198 198 198 198]})

(def glyph-c {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [124 198 192 192 192 192 192 198 124]})

(def glyph-d {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [252 198 198 198 198 198 198 198 252]})

(def glyph-e {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [254 192 192 192 252 192 192 192 254]})

(def glyph-g {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [124 198 192 192 222 198 198 198 124]})

(def glyph-i {:sprite/w 6 :sprite/h 9 :sprite/frames 1 :sprite/bits [252 48 48 48 48 48 48 48 252]})

(def glyph-k {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [198 204 216 240 224 240 216 204 198]})

(def glyph-l {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [192 192 192 192 192 192 192 192 254]})

(def glyph-n {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [198 230 230 246 222 206 206 198 198]})

(def glyph-o {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [124 198 198 198 198 198 198 198 124]})

(def glyph-p {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [252 198 198 198 252 192 192 192 192]})

(def glyph-r {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [252 198 198 198 252 216 204 198 198]})

(def glyph-s {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [124 198 192 192 124 6 6 198 124]})

(def glyph-t {:sprite/w 6 :sprite/h 9 :sprite/frames 1 :sprite/bits [252 48 48 48 48 48 48 48 48]})

(def glyph-w {:sprite/w 7 :sprite/h 9 :sprite/frames 1 :sprite/bits [198 198 198 198 214 214 254 238 198]})

(def glyph-y {:sprite/w 6 :sprite/h 9 :sprite/frames 1 :sprite/bits [204 204 204 120 48 48 48 48 48]})

(def glyph-bang {:sprite/w 2 :sprite/h 9 :sprite/frames 1 :sprite/bits [192 192 192 192 192 192 0 192 192]})

(def glyph-dot {:sprite/w 2 :sprite/h 9 :sprite/frames 1 :sprite/bits [0 0 0 0 0 0 0 192 192]})

(def glyphs {"A" glyph-a "C" glyph-c "D" glyph-d "E" glyph-e "G" glyph-g "I" glyph-i "K" glyph-k "L" glyph-l "N" glyph-n "O" glyph-o "P" glyph-p "R" glyph-r "S" glyph-s "T" glyph-t "W" glyph-w "Y" glyph-y "!" glyph-bang "." glyph-dot})

;; ---- input

(def digit-keys {:k/d1 1 :k/d2 2 :k/d3 3})

(defn read-input
  "What a key or the wheel means here."
  [ev]
  (let [tag (first ev)
        a (second ev)]
    (cond
      (= tag :wheel/click) [:input/select]
      (= tag :wheel/turn) (if (pos? a) [:input/prev a] [:input/next (- a)])
      (= tag :key) (cond
                     (contains? digit-keys a) [:input/digit (get digit-keys a)]
                     (= a :k/eq) [:input/select]
                     (= a :k/d4) [:input/prev 1]
                     (= a :k/d6) [:input/next 1]
                     :else nil)
      (= tag :timer) [:timer]
      :else nil)))

;; ---- the save: matches won and lost, and your hand

(defn migrate [v]
  (if (and (map? v) (= 1 (:v v))
           (integer? (:won v)) (not (neg? (:won v)))
           (integer? (:lost v)) (not (neg? (:lost v))))
    (if (contains? #{:light :dark} (:hand v)) v (dissoc v :hand))
    {:v 1 :won 0 :lost 0}))

(defn ->save [m]
  {:v 1 :won (get-in m [:record :won]) :lost (get-in m [:record :lost]) :hand (:hand m)})

;; ---- the sounds

(def shake-song "tempo=150 step=16
pulse1: duty=12 vol=5 decay=1 C4 - - - D4 - - - E4 - - - G4 _ - - G4 _ - - - -
pulse2: duty=25 vol=3 decay=1 - - - - - - - - E3 - - - G3 _ - - G3 _ - - - -
noise: K - H - K - H - K - H - S - H - S - H - O - - -")
(def songs
  {:win "tempo=150 step=16
pulse1: duty=25 vol=9 decay=2 C5 E5 G5 C6 _ - G5 C6 _ _ _ -
pulse2: duty=50 vol=6 decay=3 C4 - - - - - E4 - - G4 _ -"
   :lose "tempo=100 step=8
pulse1: duty=50 vol=7 decay=0 G4 - F#4 - F4 - E4 _ _ _ -"
   :tie "tempo=100 step=8
noise: S - - S - - S - -"
   :winner "tempo=140 step=16
pulse1: duty=25 vol=10 decay=3 G4 C5 E5 G5 _ E5 G5 _ C6 _ _ _ _ _ _ -
pulse2: duty=50 vol=6 decay=4 C3 - - - G3 - - - C4 _ _ _ _ _ _ -
noise: K - - - S - - - K - S - O - - -"
   :again "tempo=90 step=8
pulse1: duty=12 vol=6 decay=3 - E4 - D4 - C4 _ _ -"
   :tick "tempo=120 step=16
noise: H"})

;; ---- the app

(defn init [cx]
  (let [save (migrate (get-in cx [:saved :rps/save]))]
    [(let [m (new-match {:record {:won (:won save) :lost (:lost save)}
                         :seed (digest->seed (hash/digest (:now cx)))})
           r (rand/int (:seed m) 2)]
       (let [o (get [[:light :dark] [:dark :light]] (first r))]
         (assoc m :hold true :state :hand :hand (or (:hand save) (first o)) :now (:now cx)
                :seed (second r) :order o)))
     []]))

(defn- pick-hand [m h]
  (let [m (assoc m :hand h :state :choose :moved-at (:now m))]
    [m [[:store/put :rps/save (->save m)]]]))

(defn- move [m n]
  (let [m2 (if (= :hand (:state m))
             (let [o (:order m)] (assoc m :hand (get o (max 0 (min 1 (+ (if (= (:hand m) (first o)) 0 1) n))))))
             (move-cursor m n))]
    (if (= m m2) [m []] [(assoc m2 :moved-at (:now m)) [[:chip/song (:tick songs)]]])))

(defn- play-step [m event cx]
  (let [[tag a] (read-input event)
        now (:now cx)
        state (:state m)
        thrown (fn [t] (let [m2 (throw-hand m t now)]
                         [m2 (if (and (:link m) (not= m m2)) [[:link/send (message m2)]] [])]))
        advance (fn []
                  (let [m2 (next-round m)]
                    (if (= :over (:state m2))
                      [(assoc m2 :over-at now)
                       [[:store/put :rps/save (->save m2)]
                        [:chip/song (if (= wins-to-take (:you m2)) (:winner songs) (:again songs))]]]
                      [(assoc m2 :moved-at now) []])))]
    (cond
      (nil? tag) [m []]
      (= tag :input/next) (if (contains? #{:hand :choose} state) (move m a) [m []])
      (= tag :input/prev) (if (contains? #{:hand :choose} state) (move m (- a)) [m []])
      (= state :hand) (cond
                        (and (= tag :input/digit) (<= a 2)) (pick-hand m (get (:order m) (dec a)))
                        (= tag :input/select) (pick-hand m (:hand m))
                        :else [m []])
      (= state :choose) (cond
                          (= tag :input/digit) (thrown (get throws (dec a)))
                          (= tag :input/select) (thrown (get throws (:cursor m)))
                          :else [m []])
      (= state :reveal) (if (and (contains? #{:input/digit :input/select} tag) (> now (+ (:result-at m) 100)))
                          (advance)
                          [m []])
      (and (= state :over) (= tag :input/select)) [(assoc (new-match m) :moved-at now) []]
      :else [m []])))

(defn- with-sound
  "Adds the shake song, then the result's song."
  [before [m fx]]
  (let [due (:result-at before)]
    [m (cond-> fx
         (and (= :reveal (:state m)) (not= :reveal (:state before))) (conj [:chip/song shake-song])
         (and (= :reveal (:state before) (:state m)) due (< (or (:now before) 0) due) (<= due (:now m)))
         (conj [:chip/song (get songs (:result before))]))]))

(defn step
  "The click that closes the help only starts play."
  [m event cx]
  (let [m1 (assoc m :now (:now cx))
        sel (= [:input/select] (read-input event))
        tag (first event)]
    (with-sound m (cond
                    (= tag :link/recv) [(receive m1 (second event) (:now cx)) []]
                    (contains? #{:link/up :link/down :link/refused} tag)
                    (let [n (new-match (assoc m1 :link (= tag :link/up) :turn 0 :theirs nil))]
                      [(if (= :hand (:state m1)) (assoc n :state :hand :order (:order m1)) n) []])
                    (= :app/resume (first event)) [(assoc m1 :hold true) []]
                    (and (:hold m1) sel) [(assoc m1 :hold false) []]
                    (and (:hold m1) (read-input event) (not= :timer (first event))) (play-step (assoc m1 :hold false) event cx)
                    :else (play-step m1 event cx)))))

;; ---- drawing

(defn- char-w [c] (if (get glyphs c) (:sprite/w (get glyphs c)) 3))

(defn word-w [s] (dec (reduce + 0 (map (fn [i] (inc (char-w (subs s i (inc i))))) (range (count s))))))

(defn- word-at
  "`s` in the big letters, from x."
  [s x y]
  (loop [i 0 x x out []]
    (if (= i (count s))
      out
      (let [c (subs s i (inc i))]
        (recur (inc i) (+ x (inc (char-w c))) (if (get glyphs c) (conj out [:sprite (get glyphs c) x y]) out))))))

(defn- word [s cx y] (word-at s (- cx (quot (word-w s) 2)) y))

(def drop-keys [[0 -3] [40 -1] [80 3] [130 2] [170 1] [210 0]])
(def sag-keys [[0 -3] [60 -1] [140 5] [260 4] [400 2]])
(def nudge-keys [[0 -3] [50 2] [100 0]])

(defn- ease [ms ks]
  (loop [i 1]
    (if (= i (count ks))
      (second (last ks))
      (let [[t1 v1] (get ks i)
            [t0 v0] (get ks (dec i))]
        (cond (<= ms t0) v0
              (< ms t1) (+ v0 (quot (* (- v1 v0) (- ms t0)) (- t1 t0)))
              :else (recur (inc i)))))))

(def inks [{:ink :white} {:ink :black}])

(defn- rings [cx cy rx ry t]
  (loop [r (+ (mod (quot t 55) 8) rx 4) j 0 out []]
    (if (> r 3)
      (let [v (quot (* r ry) rx) a (quot (* r 3) 4) b (quot (* r 2) 5) p (quot (* v 3) 4) q (quot (* v 2) 5)
            ink (get inks (mod j 2))]
        (recur (- r 4) (inc j)
               (conj out [:fill (- cx r) (- cy q) (* 2 r) (* 2 q) ink] [:fill (- cx a) (- cy p) (* 2 a) (* 2 p) ink]
                     [:fill (- cx b) (- cy v) (* 2 b) (* 2 v) ink])))
      out)))

(defn- bubble
  "The spiky bubble with a white plate for the word."
  [half x0 t cx cy rx ry pw ph]
  (let [x1 (+ x0 (* 2 (:sprite/w half)))
        both (fn [[dx dy ink]] [[:sprite half (+ x0 dx) dy {:ink ink :scale 2}]
                                [:sprite half (+ x1 dx) dy {:ink ink :scale 2 :flip :h}]])]
    [(-> [:group {:clip [x0 0 (- (* 2 x1) (* 2 x0)) (* 2 (:sprite/h half))]}]
         (into (rings cx cy rx ry t))
         (into (mapcat both [[-1 0 :black] [1 0 :black] [0 -1 :black] [0 1 :black] [0 0 :white]]))
         (conj [:fill (- cx (quot pw 2)) (- cy (quot ph 2)) pw ph {:ink :white}]
               [:rect (- cx (quot pw 2)) (- cy (quot ph 2)) pw ph]))]))

(def fists {:light fist :dark fist-dark})
(def hand-art {:light {:rock hand-rock :paper hand-paper :scissors hand-scissors}
               :dark {:rock hand-rock-dark :paper hand-paper-dark :scissors hand-scissors-dark}})
(def icons [icon-rock icon-paper icon-scissors])

(defn- skin
  "Your hand, or theirs."
  [m who]
  (if (= who :you) (:hand m) (:their-hand m)))

(defn- pips
  "The score: a square for each round won, in the bottom corners."
  [m you calc]
  (let [y (- (:sh m 64) (:sy m 0) 4 (:se m 0))]
    (vec (for [i (range 3)
               [x n] [[(+ 2 (:se m 0) (* i 5)) you] [(- (+ 123 (:sr m 0)) (* i 5)) calc]]
               cmd (if (< i n) [[:fill x y 3 3]] [[:fill x y 3 3] [:fill (inc x) (inc y) 1 1 {:ink :white}]])]
           cmd))))

(defn- flash
  "Invert the whole screen."
  [m]
  [:invert 0 (- (:sy m 0)) (:sw m 128) (:sh m 64)])

(defn- fist-y [t]
  (let [p (mod t beat)]
    (cond (or (>= t impact) (< p 60)) 4
          (< p 260) (- 4 (quot (* 9 (- p 60)) 200))
          :else -5)))

(defn- shake
  "ROCK, PAPER, SCISSORS with a fist each side, then four flashes."
  [m t you calc]
  (let [k (min 2 (quot t beat))
        w (get label (get throws k))
        fy (+ 22 (fist-y t))
        x (:sx m 0)
        r (+ 104 (:sr m 0))
        scene (-> (bubble burst x t (+ 64 x) 32 62 31 (+ (word-w w) 10) 19)
                  (into (word w (+ 64 x) (+ 27 (ease (- t (* k beat)) drop-keys))))
                  (conj [:sprite fist-shape (:se m 0) fy {:ink :white}] [:sprite (get fists (skin m :you)) (:se m 0) fy]
                        [:sprite fist-shape r fy {:ink :white :flip :h}]
                        [:sprite (get fists (skin m :them)) r fy {:flip :h}])
                  (into (pips m you calc)))]
    (cond (< t impact) (into [[:clear]] scene)
          (< t (+ impact 100)) [[:clear] (into [:group {:at [2 1]}] scene) (flash m)]
          (even? (quot (- t impact) 200)) (-> [[:clear]] (into scene) (conj (flash m)))
          :else (into [[:clear]] scene))))

(defn- shown
  "Both hands; after the long look, the result."
  [m t]
  (let [slide (quot (* 34 (max 0 (- 90 (- t reveal)))) 90)
        p (- t result-ms)
        r (:result m)
        x (:sx m 0)
        w (get {:win "WIN" :lose "LOSE" :tie "DRAW"} r)
        out [[:clear]
             [:sprite (get-in hand-art [(skin m :you) (:pick m)]) (- (:se m 0) slide) 25]
             (let [s (get-in hand-art [(skin m :them) (:calc-pick m)])] [:sprite s (+ (- (+ 128 (:sr m 0)) (:sprite/w s)) slide) 25 {:flip :h}])]]
    (cond
      (< p 0) (into out (pips m (- (:you m) (if (= r :win) 1 0)) (- (:calc m) (if (= r :lose) 1 0))))
      (= r :win) (-> out (into (bubble burst-small (+ 28 x) p (+ 64 x) 12 36 12 (+ (word-w w) 8) 17))
                     (into (word w (+ 64 x) (+ 8 (ease p drop-keys)))) (into (pips m (:you m) (:calc m))))
      :else (-> out (into (word w (+ 64 x) (+ 8 (ease p (if (= r :lose) sag-keys drop-keys)))))
                (into (pips m (:you m) (:calc m)))))))

(defn- them [m] (if (:link m) "THEM" "CALC"))

(defn- winner-line [m]
  (str (cond (= 3 (:you m)) "YOU WIN" (:link m) "THEY WIN" :else "CALC WINS") " " (:you m) "-" (:calc m)))

(def font {:font :lcd5x7})
(defn- ctext [x y s] [:text x y s {:font :lcd5x7 :align :center}])

(defn- mid
  "Commands drawn for 128 wide, in the middle of a wider screen."
  [m cmds]
  [(into [:group {:at [(:sx m 0) 0]}] cmds)])

(defn- match-end
  "WINNER! or TRY AGAIN."
  [m t]
  (into (if (= wins-to-take (:you m))
          (into [[:clear]] (mid m (-> (bubble burst 0 t 64 32 62 31 74 27)
                                      (into (word "WINNER!" 64 (+ 23 (ease t drop-keys)))) (conj (ctext 64 34 (winner-line m))))))
          (let [dots (count (filter (fn [d] (<= d t)) [333 1000 1667]))]
            (into [[:clear]] (mid m (-> (word-at (subs "TRY AGAIN..." 0 (+ 9 dots)) (- 64 (quot (word-w "TRY AGAIN...") 2))
                                                 (+ 22 (ease t sag-keys)))
                                        (conj (ctext 64 40 (winner-line m))))))))
        (pips m (:you m) (:calc m))))

(def hand-name {:light "LIGHT" :dark "DARK"})

(defn- panel [m]
  (let [state (:state m)
        now (or (:now m) 0)
        since (fn [k] (- now (or (get m k) now)))]
    (cond
      (= state :hand)
      (let [[a b] (:order m)
            f {:light fist :dark fist-dark}]
        (into [[:clear]] (mid m [(ctext 64 1 "PICK YOUR HAND")
                                 [:sprite (f a) 20 13] [:sprite (f b) 84 13]
                                 [:fill (if (= a (:hand m)) 17 81) 37 30 3]
                                 (ctext 32 45 (str "1 " (hand-name a))) (ctext 96 45 (str "2 " (hand-name b)))])))

      (= state :reveal)
      (let [t (since :at)
            r (:result m)]
        (if (< t reveal)
          (shake m t (- (:you m) (if (= r :win) 1 0)) (- (:calc m) (if (= r :lose) 1 0)))
          (shown m t)))

      (= state :over) (match-end m (since :over-at))

      :else
      (let [xs [22 64 106]
            c (:cursor m)]
        (-> [[:clear]]
            (into (mid m (-> (vec (mapcat (fn [i] [(ctext (get xs i) 1 (str (inc i))) [:sprite (get icons i) (- (get xs i) 9) 11]])
                                          (range 3)))
                             (conj [:fill (- (get xs c) 11) 31 22 3])
                             (into (cond (:hold m) [(ctext 64 42 "CLICK TO PLAY")]
                                         (= :wait state) [(ctext 64 42 "WAITING")]
                                         :else (word (get label (get throws c)) 64 (+ 41 (ease (since :moved-at) nudge-keys))))))))
            (into (pips m (:you m) (:calc m))))))))

(defn- tiny
  "Text for a short screen."
  [m]
  (let [st (:state m)
        lines (cond
                (= st :hand) ["PICK YOUR HAND" (let [[a b] (:order m)] (str "1 " (hand-name a) "  2 " (hand-name b))) (str "> " (hand-name (:hand m)))]
                (= st :over) [(winner-line m) (str "W " (get-in m [:record :won]) " L " (get-in m [:record :lost])) "click"]
                :else [(str "R" (:round m) " " (:you m) "-" (:calc m)
                            (if (= st :reveal) (str " " (get result-text (:result m))) ""))
                       (str "YOU " (get label (or (:pick m) (get throws (:cursor m)))))
                       (str (them m) " " (if (= st :reveal) (get label (:calc-pick m)) "?"))])]
    (into [[:clear]] (map-indexed (fn [i s] [:text 0 (* 11 i) s font]) lines))))

(defn draw
  "Sprites, or text on a short screen. On a screen bigger than 128 x 64 the hands, the fists and the
  score go to its edges, the rest to its middle, and the flashes cover all of it."
  [m screen]
  (let [w (:w screen) h (:h screen) y (max 0 (quot (- h 64) 2))
        se (if (and (>= w 160) (>= h 120)) 3 0)]
    (if (>= h 48)
      (let [[c & cmds] (panel (assoc m :sx (quot (- w 128) 2) :sr (- w 128 se) :sw w :sy y :sh h :se se))]
        [c (into [:group {:at [0 y]}] cmds)])
      (tiny m))))

;; ---- the demo

(defn demo
  "Plays by itself for the preview."
  [m cx]
  (let [st (:state m)]
    (cond
      (or (:hold m) (= :over st) (= :hand st)) :click
      (= :choose st) (get [:k/d1 :k/d2 :k/d3] (mod (:rand cx) 3))
      (= :reveal st) (if (> (or (:now m) 0) (+ (:result-at m) 100)) :click nil)
      :else nil)))

(defapp rps
  {:id       :plisp/rps :demo-every 900 :help {:lines ["1 ROCK  2 PAPER" "3 SCISSORS" "4 6  MOVE, OR WHEEL" "= OR CLICK  THROW" "FIRST PICK A HAND"] :theme :light}
   :keys     {:d1 "rock" :d2 "paper" :d3 "scissors" [:wheel :d4 :d6] "move" [:click :eq] "throw"}
   :name     "Rock Paper Scissors"
   :version  1
   :screen   :stretch
   :requires #{:display/at-least-128x32}
   :input    #{:raw}
   :store    {:rps/save 64}
   :uses     #{:link}}
  :init   init
  :update step
  :view   draw
  :demo   demo
  :subs   subscriptions)
