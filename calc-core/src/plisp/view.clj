;; `plisp.view`: lay out on a screen of any size (CADR-0197 decision 3). The one source: calc-core
;; bakes this file into its code image, and the bb app runner loads it from plisp-ref/.
;; An app that says `:screen :stretch` in its manifest gets the target's screen in `(:screen cx)`
;; (200 x 120 on the Sharp, 160 x 120 on the TFT, never less than `min-w` x `min-h`) and places
;; everything with these helpers instead of numbers typed for one size.

(ns plisp.view
  "Layout on any screen: (v/x scr :right w 2), (v/y scr :bottom h), (v/part (:w scr) 1 3), (v/safe scr).
  The helper set of CADR-0209 (docs/design/screen-size.md section 3): measure, gaps, splits, cells,
  rows, list windows, fit scale, art per size, cover counts and court fractions. All are pure
  integer sums with no floor, so they work at 128 x 64 too.")

(def min-w "The least screen width every app must work on." 160)
(def min-h "The least screen height every app must work on." 120)

(defn- place [total anchor size off]
  (case anchor
    :start off
    :center (+ (quot (- total size) 2) off)
    :end (- total size off)))

(defn x
  "The left edge of a thing `w` wide at `anchor` (:left, :center or :right), `off` pixels in from
  that side (or right of the centre)."
  ([scr anchor w] (x scr anchor w 0))
  ([scr anchor w off]
   (place (:w scr) (case anchor :left :start :center :center :right :end) w off)))

(defn y
  "The top edge of a thing `h` tall at `anchor` (:top, :center or :bottom), `off` pixels in."
  ([scr anchor h] (y scr anchor h 0))
  ([scr anchor h off]
   (place (:h scr) (case anchor :top :start :center :center :bottom :end) h off)))

(defn at
  "[x y] of a thing `[w h]` at `[ax ay]`, for example [:right :bottom]; `[dx dy]` in from them."
  ([scr anchors size] (at scr anchors size [0 0]))
  ([scr [ax ay] [w h] [dx dy]] [(x scr ax w dx) (y scr ay h dy)]))

(defn part
  "`n`/`d` of `total`, rounded down: (part (:w scr) 1 3) is a third of the width."
  [total n d]
  (quot (* total n) d))

(defn safe
  "The min-w x min-h rectangle [x y w h] in the middle of the screen: for what cannot stretch."
  [scr]
  [(quot (- (:w scr) min-w) 2) (quot (- (:h scr) min-h) 2) min-w min-h])

(defn in-safe
  "Draw `cmds` laid out for min-w x min-h in the middle of the screen, clipped to it."
  [scr & cmds]
  (let [[sx sy sw sh] (safe scr)]
    (into [:group {:at [sx sy] :clip [0 0 sw sh]}] cmds)))

;; ---- measure (docs/design/screen-size.md 3.2) ------------------------------------------------

(defn text-w
  "Width in px of `s` in `font`, the renderer's metrics: :tiny 4n-1, :small and :lcd5x7 6n-1, the
  default font (nil) 6n. 0 for an empty string."
  [s font]
  (let [n (count s)]
    (cond (zero? n) 0
          (= font :tiny) (dec (* 4 n))
          (or (= font :small) (= font :lcd5x7)) (dec (* 6 n))
          :else (* 6 n))))

;; ---- gaps, and numbers tuned at 64 rows (3.3) --------------------------------------------------

(defn between
  "The start of a thing `size` long, centred in the gap from `a` to `b`."
  [a b size]
  (+ a (quot (- b a size) 2)))

(defn from-64
  "`n`, tuned on a 64-row screen, scaled to this screen's height."
  [scr n]
  (quot (* n (:h scr)) 64))

;; ---- divide space (3.4) ------------------------------------------------------------------------

(defn split
  "One [start size] per entry of `sizes`: a number is a fixed size, :fill shares what is left (the
  remainder goes to the first :fill). A sidebar is (split w :fill 56). When the fixed sizes add up
  to more than `total`, each :fill is 0 and the fixed sizes run past it."
  [total & sizes]
  (let [fixed (reduce + 0 (filter number? sizes))
        fills (count (filter #(= :fill %) sizes))
        left (max 0 (- total fixed))
        each (if (pos? fills) (quot left fills) 0)
        extra (if (pos? fills) (- left (* each fills)) 0)]
    (loop [ss sizes at 0 first? true out []]
      (if (empty? ss)
        out
        (let [sz (first ss)
              fill? (= :fill sz)
              n (if fill? (if first? (+ each extra) each) sz)]
          (recur (next ss) (+ at n) (if fill? false first?) (conj out [at n])))))))

(defn cells
  "`n` equal cells with `gap` between them and at both ends: [[start size] ...]. The odd pixels
  are shared at the ends (the extra one at the right). Size 0 when they do not fit; [] for n 0."
  [total n gap]
  (if-not (pos? n)
    []
  (let [room (- total (* gap (inc n)))
        size (max 0 (quot room n))
        r (max 0 (- room (* size n)))
        x0 (+ gap (quot r 2))]
    (loop [i 0 out []]
      (if (= i n) out (recur (inc i) (conj out [(+ x0 (* i (+ size gap))) size])))))))

(defn rows
  "The tops of the whole rows of `pitch` that fit from `a` to `b`, at most `most`; [] when `pitch` is
  not positive."
  ([a b pitch] (rows a b pitch -1))
  ([a b pitch most]
   (loop [y a out []]
     (if-not (pos? pitch) out
     (if (or (> (+ y pitch) b) (= (count out) most))
       out
       (recur (+ y pitch) (conj out y)))))))

(defn list-window
  "The window over a list of `n` with `focus`, in rows of `pitch` from `a` to `b` (the menu rule,
  CADR-0209): {:top y :rows r :start i}. Row k shows item (+ start k); item -1 and item n are the
  bumper rows. The window is the odd number of rows that fit, with the focus in the middle row; it
  stops at the ends. A list that fits with both bumpers is centred in the gap, n + 2 rows."
  [n focus a b pitch]
  (let [pitch (max 1 pitch)
        fit (max 1 (quot (- b a) pitch))
        odd (if (even? fit) (dec fit) fit)
        top (+ a (max 0 (quot (- b a (* odd pitch)) 2)))
        short? (< (+ n 2) odd)
        top (if short? (+ top (* pitch (quot (- odd n 2) 2))) top)
        rs (if short? (+ n 2) odd)
        start (max -1 (min (- focus (quot rs 2)) (max -1 (- (inc n) rs))))]
    {:top top :rows rs :start start}))

(defn stack-up
  "[[y item] ...] with the last of `items` on the bottom row of `pitch` above `b`, older ones above
  it up to `a`; what does not fit is dropped."
  [items a b pitch]
  (let [fit (if (pos? pitch) (max 0 (quot (- b a) pitch)) 0)
        v (vec items)
        n (count v)
        from (max 0 (- n fit))]
    (loop [i from out []]
      (if (= i n)
        out
        (recur (inc i) (conj out [(- b (* pitch (- n i))) (nth v i)]))))))

;; ---- size things (3.5) -------------------------------------------------------------------------

(defn fit-scale
  "The biggest whole scale k in lo..hi at which [w h] fits in [bw bh]; lo when none fits."
  [[w h] [bw bh] lo hi]
  (loop [k hi]
    (cond (<= k lo) lo
          (and (<= (* k w) bw) (<= (* k h) bh)) k
          :else (recur (dec k)))))

(defn for-size
  "From {[w h] value}, the value for the size that fits in `scr` (no side bigger) with the most
  pixels, ties to the wider; nil when none fits."
  [scr m]
  (loop [es (seq m) best nil bk nil]
    (if (empty? es)
      best
      (let [e (first es) [w h] (key e)
            better? (and (<= w (:w scr)) (<= h (:h scr))
                         (or (nil? bk)
                             (> (* w h) (* (first bk) (second bk)))
                             (and (= (* w h) (* (first bk) (second bk))) (> w (first bk)))))]
        (if better?
          (recur (next es) (val e) [w h])
          (recur (next es) best bk))))))

;; ---- repeat across the screen, send over a link (3.6) ------------------------------------------

(defn cover
  "How many things `spacing` apart cover `length` plus `extra`."
  [length spacing extra]
  (inc (quot (+ length extra) spacing)))

(defn frac
  "`x` as thousandths of `total` (truncated toward zero); 0 for a `total` of 0. Send these over a
  link, never pixels."
  [total x]
  (if (zero? total) 0 (quot (* x 1000) total)))

(defn unfrac
  "Thousandths `f` back to a position in `total`."
  [total f]
  (quot (* f total) 1000))
