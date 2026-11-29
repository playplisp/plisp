(ns plisp.calc.clock
  "What changes on the Calculator's screen with time (CLC1-T6): the ignored-key cue, the scroll of
  a long hint, Fish (CADR-0111), and when to save. A port of calc-core editor.rs `tick`,
  `step_fish`, `scroll_long_hint`. Pure: the time is `(:now cx)`; it asks for the next moment with
  a `:timer` subscription. It reads the editor's and the session's keys and writes `:clock/*`,
  and `:session/result-scroll` for the hint scroll, as Rust keeps both in one field."
  (:require [plisp.calc.result :as result]))

(def cue-ms 300)
(def fish-ms 1000)
(def fish-letter-ms 120)
(def hint-scroll-ms 300)
(def hint-end-pause-ms 1200)
(def save-idle-ms 2000)

(def initial
  {:clock/cue-until nil   ; the cue shows until then
   :clock/fish-at   nil   ; when Fish began
   :clock/fish      nil   ; the letters left, 4 to 0; nil: no Fish
   :clock/hint-at   nil   ; the last step of the hint scroll
   :clock/save-at   nil}) ; save then

(def hint-texts
  "calc-core `Hint::text`."
  {:start-with-paren            "start with ("
   :extra-close                 "extra )"
   :too-long                    "too long"
   :fractions-need-whole        "fractions need whole numbers"
   :fraction-needs-denominator  "fraction needs a denominator"})

(defn- hint-over
  "How many columns the stored hint is too wide, or nil when it fits."
  [m]
  (when-let [h (:editor/hint m)]
    (let [n (- (count (hint-texts (first h))) result/result-cols)]
      (when (pos? n) n))))

(defn before
  "Before an input is acted on: the cue and Fish end at once (editor.rs `input_inner`)."
  [m]
  (assoc m :clock/cue-until nil :clock/fish-at nil :clock/fish nil :clock/hint-at nil))

(defn after
  "After a step. `was` is the model before it. Starts the cue, Fish and the save clock. Fish needs
  a clock that runs (Rust `ticked`): with `:now` 0 nothing could ever end it."
  [was m input? cx]
  (let [now     (:now cx 0)
        newest  (peek (:session/history m))
        settled? (and (:session/pending was) (not= (:session/pending was) (:session/pending m)))
        m (if (and input? (:editor/cue? m)) (assoc m :clock/cue-until (+ now cue-ms)) m)
        m (if (and settled? (pos? now) (= :result (:session/shown m)) (= "(+ 2 2)" (:input newest)))
            (assoc m :clock/fish-at now :clock/fish 4)
            m)
        m (if (and settled? (nil? (:clock/save-at m)))
            (assoc m :clock/save-at (+ now save-idle-ms))
            m)]
    (if (hint-over m)
      (if (:clock/hint-at m) m (assoc m :clock/hint-at now))
      (assoc m :clock/hint-at nil))))

(defn- step-fish [m now]
  (if-let [t0 (:clock/fish-at m)]
    (let [t    (- now t0 fish-ms)
          left (if (neg? t) 4 (- 3 (quot t fish-letter-ms)))]
      (if (neg? left)
        (assoc m :clock/fish-at nil :clock/fish nil)
        (assoc m :clock/fish left)))
    m))

(defn- hint-wait [m over]
  (if (>= (:session/result-scroll m) over) hint-end-pause-ms hint-scroll-ms))

(defn- step-hint [m now]
  (let [over (hint-over m) at (:clock/hint-at m)]
    (if (and over at (>= now (+ at (hint-wait m over))))
      (assoc m
             :session/result-scroll (if (>= (:session/result-scroll m) over)
                                      0
                                      (inc (:session/result-scroll m)))
             :clock/hint-at now)
      m)))

(defn tick
  "A `[:timer]`."
  [m cx]
  (let [now (:now cx 0)
        cue (:clock/cue-until m)
        m   (if (and cue (>= now cue)) (assoc m :clock/cue-until nil) m)]
    (step-hint (step-fish m now) now)))

(defn save-due? [m cx]
  (let [t (:clock/save-at m)] (and (some? t) (>= (:now cx 0) t))))

(defn- fish-next [m]
  (when-let [t0 (:clock/fish-at m)]
    (+ t0 fish-ms (* fish-letter-ms (- 4 (:clock/fish m))))))

(defn- hint-next [m]
  (let [over (hint-over m) at (:clock/hint-at m)]
    (when (and over at) (+ at (hint-wait m over)))))

(defn next-time
  "The next moment anything here changes, or nil."
  [m]
  (let [ts (filterv some? [(:clock/cue-until m) (fish-next m) (hint-next m) (:clock/save-at m)])]
    (when (seq ts) (apply min ts))))
