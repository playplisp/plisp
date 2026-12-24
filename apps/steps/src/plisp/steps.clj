(ns plisp.steps
  "Steps: a four-voice chiptune step sequencer.
  The 16 keys 7 8 9 ( / 4 5 6 x / 1 2 3 + / 0 . SPC ANS are the steps of the voice you see.
  Each wheel is a knob for the panel on its own side: turn to change, click for the next setting.
  Hold step keys while you turn to change only those steps. = plays and stops, ) changes the view,
  the divide key picks the next voice, M+ mutes it, SHIFT and a step sets the loop length.
  The engine plays the loop as a song, so timing does not depend on frames."
  (:require [plisp.app :refer [defapp]]
            [plisp.view :as pv]))

;; ---- the voices and the keys

(def step-keys [:k/d7 :k/d8 :k/d9 :k/open
                :k/d4 :k/d5 :k/d6 :k/mul
                :k/d1 :k/d2 :k/d3 :k/add
                :k/d0 :k/dot :k/spc :k/ans])

(def voice-names ["SQ1" "SQ2" "WAV" "NOI"])
(def song-voices ["pulse1:" "pulse2:" "wave:" "noise:"])
(def drums ["K" "S" "H" "O"])
(def drum-names ["KIK" "SNR" "HAT" "OPN"])

;; What each knob can control, per voice. Pitch is per step; the rest set the whole voice,
;; because the song format has one instrument per voice.
(def left-settings [[:pitch :duty] [:pitch :duty] [:pitch] [:drum]])
(def right-settings [[:vol :decay :len :tempo] [:vol :decay :len :tempo] [:len :tempo] [:len :tempo]])
(def setting-names {:pitch "PITCH" :duty "DUTY" :drum "DRUM" :vol "VOL" :decay "DECAY" :len "LEN" :tempo "TEMPO"})

(def duties [12 25 50 75])
(def low-note 36)                                 ; C2, the song format's lowest
(def high-note 107)                               ; B7
;; The engine's step is a whole number of 1/60 s ticks (song_text.rs), so only these tempos are
;; exact for sixteenth notes: each is 900 / ticks, rounded so the engine gets that many ticks back.
(def tempos [60 64 69 75 82 90 100 113 129 150 180 225])
(def song-cap 192)                                ; steps in one song: 3.2 KB of the 3.5 KB song memory
(def save-ms 2000)

(defn- clamp [x lo hi] (max lo (min hi x)))

(defn- index-of [v x] (loop [i 0] (cond (>= i (count v)) nil (= (get v i) x) i :else (recur (inc i)))))

(def note-letters ["C" "C#" "D" "D#" "E" "F" "F#" "G" "G#" "A" "A#" "B"])

(defn note-name
  "60 -> \"C4\"."
  [n]
  (str (get note-letters (mod n 12)) (- (quot n 12) 1)))

;; ---- the model

(defn- voice [first-note duty vol decay]
  {:steps (vec (repeat 16 nil)) :len 16 :duty duty :vol vol :decay decay :last first-note :mute false})

(defn fresh-voices []
  [(assoc (voice 72 25 12 3) :steps [72 nil 76 79 nil 84 nil 79 nil 72 nil 79 77 nil 76 74])
   (voice 67 50 9 2)
   (assoc (voice 48 50 15 0) :len 12 :steps [48 nil nil 48 nil nil 55 nil nil 53 nil nil nil nil nil nil])
   (assoc (voice 0 50 15 0) :len 8 :steps [0 nil 2 nil 1 nil 2 2 nil nil nil nil nil nil nil nil])])

(defn init [cx]
  (let [saved (:steps/pattern (:saved cx))]
    [{:voices (if (and (map? saved) (= 1 (:v saved))) (:voices saved) (fresh-voices))
      :tempo (let [t (when (map? saved) (:tempo saved))] (if (index-of tempos t) t 113))
      :cur 0 :view :steps :playing false :t0 0 :now (:now cx)
      :held [] :touched false :knobs [0 0] :shift false
      :resend-at nil :save-at nil :hold true}
     []]))

(defn ticks
  "A sixteenth note in 1/60 s ticks, rounded exactly as the song player does."
  [tempo]
  (quot (+ 14400 (* tempo 8)) (* tempo 16)))

(defn step-at
  "The ms after t0 at which global step g starts (rounded up to a whole ms)."
  [m g]
  (quot (+ (* g (ticks (:tempo m)) 50) 2) 3))

(defn global-step
  "Steps since play started, or nil when stopped."
  [m]
  (when (:playing m) (quot (* 3 (max 0 (- (:now m) (:t0 m)))) (* 50 (ticks (:tempo m))))))

(defn voice-step
  "Where the playhead of voice v is, or nil when stopped."
  [m v]
  (let [g (global-step m)] (when g (mod g (:len (get (:voices m) v))))))

;; ---- the song: every voice rotated to start at step g, as long as all loops take to line up

(defn- gcd [a b] (if (zero? b) a (recur b (mod a b))))

(defn loop-lcm [m]
  (reduce (fn [acc v] (let [n (:len v)] (quot (* acc n) (gcd acc n)))) 1 (:voices m)))

(defn song-length
  "Steps in one song: all loops line up after this many, or the cap, and then the app resends
  before the song wraps (see song-end)."
  [m]
  (min (loop-lcm m) song-cap))

(defn- word [vi n]
  (cond (nil? n) "-"
        (= vi 3) (get drums n)
        :else (note-name n)))

(defn song-text
  "The loop as song text (calc-core/src/song_text.rs), starting at global step g."
  [m g]
  (let [n (song-length m)
        lines (map-indexed
               (fn [vi v]
                 (let [opts (cond (< vi 2) (str " duty=" (:duty v) " vol=" (:vol v) " decay=" (:decay v)) :else "")
                       len (:len v)
                       ;; one pass of the loop, written once and repeated
                       words (mapv (fn [i] (str " " (if (:mute v) "-" (word vi (get (:steps v) (mod (+ g i) len)))))) (range len))
                       pass (apply str words)]
                   (str (get song-voices vi) opts
                        (apply str (repeat (quot n len) pass))
                        (apply str (subvec words 0 (mod n len))))))
               (:voices m))]
    (str "tempo=" (:tempo m) " step=16 loop\n" (apply str (interpose "\n" lines)))))

(defn- next-boundary [m]
  (+ (:t0 m) (step-at m (inc (global-step m)))))

(defn- sent
  "The song just sent starts at global step g. If it does not hold whole loops, resend it on the
  step where it would wrap, so the voices never jump."
  [m g]
  (assoc m :resend-at (when (> (loop-lcm m) song-cap) (+ (:t0 m) (step-at m (+ g song-cap))))))

(defn- changed
  "After an edit: play the new loop from the next step, and save a little later."
  [m]
  (assoc m :resend-at (when (:playing m) (next-boundary m)) :save-at (+ (:now m) save-ms)))

(defn- save-fx [m]
  [:store/put :steps/pattern {:v 1 :voices (:voices m) :tempo (:tempo m)}])

(defn play [m]
  (let [m (assoc m :playing true :t0 (:now m))]
    [(sent m 0) [[:chip/song (song-text m 0)]]]))

(defn stop [m] [(assoc m :playing false :resend-at nil) [[:chip/off]]])

(defn on-timer
  "A due resend (at a step boundary, so the beat never moves) and a due save."
  [m]
  (let [now (:now m)
        resend? (and (:resend-at m) (<= (:resend-at m) now) (:playing m))
        save? (and (:save-at m) (<= (:save-at m) now))
        fx (cond-> []
             resend? (conj [:chip/song (song-text m (global-step m))])
             save? (conj (save-fx m)))]
    [(cond-> m resend? (sent (global-step m)) save? (assoc :save-at nil)) fx]))

;; ---- editing

(defn- cur-voice [m] (get (:voices m) (:cur m)))
(defn- update-voice [m f] (update-in m [:voices (:cur m)] f))

(defn setting
  "What knob side (0 left, 1 right) controls now."
  [m side]
  (let [opts (get (if (= side 0) left-settings right-settings) (:cur m))]
    (get opts (mod (get (:knobs m) side) (count opts)))))

(defn- bump-pitch [vi n d]
  (if (= vi 3) (mod (+ n d) 4) (clamp (+ n d) low-note high-note)))

(defn turn
  "Turn knob side by d detents."
  [m side d]
  (let [s (setting m side)
        vi (:cur m)
        held (:held m)
        m (if (seq held) (assoc m :touched true) m)]
    (changed
     (case s
       (:pitch :drum)
       (if (seq held)
         (update-voice m (fn [v]
                           (let [steps (reduce (fn [st i] (if (get st i) (update st i #(bump-pitch vi % d)) st))
                                               (:steps v) held)
                                 last-i (last held)]
                             (assoc v :steps steps :last (or (get steps last-i) (:last v))))))
         (update-voice m (fn [v]
                           (let [ns (filter some? (conj (:steps v) (:last v)))
                                 d (if (= vi 3) d (clamp d (- low-note (reduce min ns)) (- high-note (reduce max ns))))]
                             (assoc v :steps (mapv (fn [n] (when n (bump-pitch vi n d))) (:steps v))
                                    :last (bump-pitch vi (:last v) d))))))
       :duty (update-voice m (fn [v] (assoc v :duty (get duties (clamp (+ (index-of duties (:duty v)) d) 0 3)))))
       :vol (update-voice m (fn [v] (assoc v :vol (clamp (+ (:vol v) d) 0 15))))
       :decay (update-voice m (fn [v] (assoc v :decay (clamp (+ (:decay v) d) 0 7))))
       :len (update-voice m (fn [v] (assoc v :len (clamp (+ (:len v) d) 1 16))))
       :tempo (let [g (global-step m)
                    m2 (assoc m :tempo (get tempos (clamp (+ (index-of tempos (:tempo m)) d) 0 11)))]
                ;; keep the step the loop is on: the new grid starts where the old one was
                (if g (assoc m2 :t0 (- (:now m) (step-at m2 g))) m2))
       m))))

(defn click [m side]
  (update-in m [:knobs side] inc))

(defn press-step
  "A step key goes down: an empty step gets the voice's last note at once; a full one waits
  for the release, so holding it to edit never clears it."
  [m i]
  (cond
    (:shift m) (changed (update-voice (assoc m :shift false) #(assoc % :len (inc i))))
    (get (:steps (cur-voice m)) i) (assoc m :held (conj (:held m) i) :was-on (conj (or (:was-on m) #{}) i))
    :else (changed (assoc (update-voice m (fn [v] (assoc-in v [:steps i] (:last v))))
                          :held (conj (:held m) i)))))

(defn release-step
  "A step key comes up. A full step that was only tapped (no turn while held) is cleared."
  [m i]
  (let [held (vec (remove #{i} (:held m)))
        clear? (and (contains? (or (:was-on m) #{}) i) (not (:touched m)))
        m (assoc m :held held :was-on (disj (or (:was-on m) #{}) i)
                 :touched (if (empty? held) false (:touched m)))]
    (if clear? (changed (update-voice m (fn [v] (assoc-in v [:steps i] nil)))) m)))

(defn key-down [m k]
  (let [i (index-of step-keys k)
        m (if (or i (= k :k/shift)) m (assoc m :shift false))]
    (cond
      i (press-step m i)
      (= k :k/eq) (if (:playing m) (stop m) (play m))
      (= k :k/close) [(assoc m :view (if (= :steps (:view m)) :all :steps)) []]
      (= k :k/div) [(assoc m :cur (mod (inc (:cur m)) 4) :held [] :was-on #{} :touched false) []]
      (= k :k/mplus) [(changed (update-voice m #(update % :mute not))) []]
      (= k :k/del) [(if (seq (:held m))
                      (changed (update-voice (assoc m :touched true)
                                             (fn [v] (reduce (fn [v i] (assoc-in v [:steps i] nil)) v (:held m)))))
                      m) []]
      (= k :k/shift) [(assoc m :shift (not (:shift m))) []]
      :else [(assoc m :shift false) []])))

(defn- result [x] (if (vector? x) x [x []]))

(defn update-fn [m ev cx]
  (let [m (assoc m :now (:now cx))
        [tag a b] ev
        side (if (= :left (last ev)) 0 1)
        hold? (:hold m)
        m (if (contains? #{:key :wheel/turn :wheel/click} tag) (assoc m :hold false) m)
        [m fx] (case (if (and hold? (= tag :wheel/click)) :held-click tag)
                 :held-click [m []]           ; the click that closed the instructions
                 :key (result (key-down m a))
                 :key/up (let [i (index-of step-keys a)] [(if i (release-step m i) m) []])
                 :wheel/turn [(turn m side a) []]
                 :wheel/click [(click m side) []]
                 :timer (on-timer m)
                 :app/suspend [(assoc m :playing false :resend-at nil :shift false) [[:chip/off] (save-fx m)]]
                 :app/resume [(assoc m :shift false :held [] :was-on #{} :touched false :hold true) []]
                 [m []])
        ;; a resend that is already due goes out now
        [m fx2] (if (and (:resend-at m) (<= (:resend-at m) (:now m))) (on-timer m) [m []])]
    [m (into fx fx2)]))

(defn subscriptions [m]
  (let [ts (remove nil? [(:resend-at m) (:save-at m)])]
    (cond-> {:frames (if (:playing m) 10 0)}
      (seq ts) (assoc :timer (reduce min ts)))))

;; ---- drawing (the centred grid, a knob panel on each side)

(defn- value-text [m side]
  (let [v (cur-voice m)
        vi (:cur m)
        held (:held m)
        s (setting m side)
        n (when (seq held) (get (:steps v) (last held)))]
    (case s
      :pitch (if n (note-name n) (note-name (:last v)))
      :drum (get drum-names (if n n (:last v)))
      :duty (str (:duty v) "%")
      :vol (str (:vol v))
      :decay (str (:decay v))
      :len (str (:len v))
      :tempo (str (:tempo m))
      "")))

(defn- gauge-frac [m side]
  (let [v (cur-voice m)
        n (when (seq (:held m)) (get (:steps v) (last (:held m))))]
    (case (setting m side)
      :pitch (/ (- (or n (:last v)) low-note) (- high-note low-note))
      :drum (/ (or n (:last v)) 3)
      :duty (/ (index-of duties (:duty v)) 3)
      :vol (/ (:vol v) 15)
      :decay (/ (:decay v) 7)
      :len (/ (:len v) 16)
      :tempo (/ (index-of tempos (:tempo m)) 11)
      0)))

(defn- edge
  "Dots kept clear round the screen: none at 128 x 64, 3 once the screen is the 200 x 120 panel's size."
  [scr]
  (if (>= (:h scr) pv/min-h) 3 0))

(defn- panel
  "Adds to the drawing d a knob's panel, 31 px wide, at the screen's left (side 0) or right edge, `edge` dots
  in; the gauge runs its height."
  [d m side scr]
  (let [left? (= side 0)
        e (edge scr)
        px (if left? e (- (:w scr) 31 e))
        tx (if left? (+ e 5) (+ px 2))
        gx (if left? e (- (:w scr) 4 e))
        sh (- (:h scr) e)
        opts (get (if left? left-settings right-settings) (:cur m))
        cur (mod (get (:knobs m) side) (count opts))
        per-step? (contains? #{:pitch :drum} (setting m side))
        scope (cond (and per-step? (seq (:held m))) (str "S" (inc (last (:held m))))
                    :else "ALL")
        h (int (* (- sh e 12) (gauge-frac m side)))
        head (if left?
               (str (get voice-names (:cur m)) (if (:mute (cur-voice m)) " M" ""))
               (if (:playing m) "PLAY" "STOP"))]
    (reduce (fn [d i]
              (let [y (+ e 24 (* 8 i))
                    d (conj d [:text tx y (get setting-names (get opts i)) {:font :small}])]
                (if (= i cur) (conj d [:invert (- tx 1) (- y 1) 26 9]) d)))
            (conj d
                  [:fill px e 31 9]
                  [:text tx (+ e 1) head {:font :small :ink :white}]
                  [:text tx (+ e 11) (value-text m side)]
                  [:rect gx (+ e 10) 4 (- sh e 10)]
                  [:fill (+ gx 1) (- sh 1 h) 2 h]
                  [:line tx (- sh 8) (+ tx 23) (- sh 8)]
                  [:text tx (- sh 7) scope {:font :small}])
            (range (count opts)))))

(defn- cell-size
  "The side of a step's square: the 4 x 4 grid fills the height between the panels (16 on 128 x 64)."
  [scr]
  (max 16 (min (quot (- (:h scr) (* 2 (edge scr))) 4) (quot (- (:w scr) 64 (* 2 (edge scr))) 4))))

(defn- cell
  "Adds to the drawing d a step that plays the note n (or nil), in the square of side cs at cx, cy."
  [d cx cy cs vi n out? playing? held?]
  (let [in (- cs 2)
        x (+ cx 1)
        y (+ cy 1)
        half (quot cs 2)]
    (cond-> (cond out? (conj d [:dither x y in in 2])
                  n (conj d [:rect x y in in]
                          [:text (+ cx half) (+ cy (quot (- cs 7) 2)) (if (= vi 3) (get drums n) (get note-letters (mod n 12)))
                           {:font :small :align :center}])
                  :else (conj d [:fill (+ x half -2) (+ y half -2) 2 2]))
      playing? (conj [:invert x y in in])
      held? (conj [:rect cx cy cs cs]))))

(defn draw-steps [m scr]
  (let [vi (:cur m)
        v (cur-voice m)
        steps (:steps v)
        len (:len v)
        held (:held m)
        cs (cell-size scr)
        left (pv/x scr :center (* 4 cs))
        top (pv/y scr :center (* 4 cs))
        at (voice-step m vi)
        [bx by] (pv/at scr [:center :center] [64 12])]
    ;; One vector, added to: a lazy sequence of the steps takes ten times as long.
    (-> (reduce (fn [d i]
                  (cell d (+ left (* cs (mod i 4))) (+ top (* cs (quot i 4))) cs vi (get steps i)
                        (>= i len) (= i at) (some #{i} held)))
                [[:clear]] (range 16))
        (panel m 0 scr)
        (panel m 1 scr)
        (into (when (:shift m) [[:fill bx by 64 12 {:ink :white}] [:rect bx by 64 12] [:text (+ bx 32) (+ by 2) "LOOP LEN?" {:font :small :align :center}]])))))

(defn- row
  "Adds voice vi's row to the drawing d: its name, then its steps from the top y down, sw by rh each."
  [d m vi y sw rh e]
  (let [v (get (:voices m) vi)
        steps (:steps v)
        mid (+ y (quot (- rh 7) 2))
        at (voice-step m vi)
        d (conj d [:text e mid (get voice-names vi) {:font :small}])
        d (if (:mute v) (conj d [:line e (+ mid 3) (+ e 14) (+ mid 3)]) d)
        d (reduce (fn [d i]
                    (let [x (+ e 16 (* sw i))
                          d (conj d (if (get steps i)
                                      [:fill (+ x 1) (+ y 1) (- sw 2) (- rh 3)]
                                      [:fill (+ x (quot (dec sw) 2)) (+ y (quot (- rh 3) 2)) 1 2]))]
                      (if (= i at) (conj d [:invert x y sw (dec rh)]) d)))
                  d (range (min 16 (:len v))))]
    (if (= vi (:cur m)) (conj d [:rect (+ e 15) (- y 1) (+ 1 (* 16 sw)) (inc rh)]) d)))

(defn draw-all
  "Every voice's loop, a row each: 16 steps across the width right of the names, the rows down the height."
  [m scr]
  (let [{:keys [w h]} scr
        e (edge scr)
        sw (quot (- w 16 (* 2 e)) 16)
        rh (quot (- h 11 (* 2 e)) 4)]
    (reduce (fn [d vi] (row d m vi (+ e 11 (* rh vi)) sw rh e))
            [[:clear] [:fill e e (- w e e) 9]
             [:text (+ e 2) (+ e 1) (str (if (:playing m) "PLAY " "STOP ") (:tempo m)) {:font :small :ink :white}]
             [:text (- w e 2) (+ e 1) "ALL VOICES" {:font :small :ink :white :align :right}]]
            (range 4))))

(defn draw [m scr]
  (if (= :all (:view m)) (draw-all m scr) (draw-steps m scr)))


;; ---- the demo: plays and edits the loop the way a person would, with keys and clicks

(defn demo
  "Start the loop, then tap steps on and off (one held key at a time, let go on the next ask),
  change voice, look at the overview now and then, and click the right knob. Taps keep each voice
  between 4 and 11 notes, so the loop never empties or fills."
  [m cx]
  (let [r (:rand cx)
        v (cur-voice m)
        steps (:steps v)
        on (filterv (fn [i] (get steps i)) (range (count steps)))
        off (filterv (fn [i] (not (get steps i))) (range (count steps)))
        pick (fn [xs] (when (seq xs) (get step-keys (get xs (mod r (count xs))))))]
    (cond
      (not (:playing m)) :k/eq
      (seq (:held m)) nil
      (= :all (:view m)) (if (< r 300) :k/close nil)
      (< r 450) (cond (< (count on) 4) (pick off)
                      (> (count on) 11) (pick on)
                      (even? r) (pick off)
                      :else (pick on))
      (< r 600) :k/div
      (< r 680) :k/close
      (< r 760) :click
      :else nil)))

(defapp steps
  {:id :plisp/steps :name "Steps" :version 1 :demo-every 400
   :help {:lines ["16 KEYS ARE THE STEPS" "WHEELS ARE KNOBS" "HOLD STEPS + TURN" "=  PLAY, STOP" ")  VIEW   /  VOICE"] :theme :light}
   :keys {[:d7 :d8 :d9 :open :d4 :d5 :d6 :mul :d1 :d2 :d3 :add :d0 :dot :spc :ans] "steps"
          :wheel "knob" :click "next setting" :eq "play, stop" :close "view" :div "next voice"
          :mplus "mute voice" :del "clear held steps" :shift "+ step: loop length"}
   :screen :stretch
   :requires [[:display/w :>= 128] [:display/h :>= 64]] :input #{:raw} :uses #{:sound}
   :store {:steps/pattern 2048}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
