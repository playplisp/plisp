(ns plisp.screen-fit
  "Test helper (SCR1-T3): what in a draw list reaches past the edge of a screen. Text widths follow
  calc-device's renderer (screen.rs `DrawCmd::Text`): :tiny 3+1 px a character and 5 tall, :small 5+1
  and 7 tall, the normal font 6 and 10 tall. A sprite or an app font of unknown size is checked at its
  top-left corner only. A clipped group is checked by its clip box, as the host clips what is inside.")

(def ^:private fonts {:tiny [3 1 5] :small [5 1 7]})
(def ^:private normal [6 0 10])

(defn- text-box [x y s opts]
  (when-let [[cw gap gh] (cond (nil? (:font opts)) normal
                               (= :normal (:font opts)) normal
                               :else (get fonts (:font opts)))]
    (let [n (count (str s))
          wd (- (* n (+ cw gap)) gap)
          left (case (:align opts :left) :left x :center (- x (quot wd 2)) :right (+ (- x wd) 1))]
      [left y wd gh])))

(defn- box
  "[x y w h] a command covers, or [x y 1 1] for one whose size is unknown, or nil for none."
  [[op & args]]
  (case op
    (:fill :rect :invert :dither) (let [[x y w h] args] [x y w h])
    :line (let [[x1 y1 x2 y2] args] [(min x1 x2) (min y1 y2) (inc (abs (- x2 x1))) (inc (abs (- y2 y1)))])
    :pixel (let [[x y] args] [x y 1 1])
    :text (let [[x y s opts] args] (or (text-box x y s opts) [x y 1 1]))
    :sprite (let [[_ x y] args] [x y 1 1])
    nil))

(defn outside
  "The commands of `cmds` (groups flattened, with their offsets) that reach past `{:w :h}`."
  ([cmds scr] (outside cmds scr 0 0))
  ([cmds {:keys [w h] :as scr} dx dy]
   (reduce
    (fn [out cmd]
      (if (= :group (first cmd))
        (let [opts (second cmd) [ox oy] (:at opts [0 0])]
          (if-let [[cx cy cw ch] (:clip opts)]
            (cond-> out
              (or (neg? (+ dx ox cx)) (neg? (+ dy oy cy)) (> (+ dx ox cx cw) w) (> (+ dy oy cy ch) h))
              (conj [:group-clip (+ dx ox cx) (+ dy oy cy) cw ch]))
            (into out (outside (drop 2 cmd) scr (+ dx ox) (+ dy oy)))))
        (if-let [[x y bw bh] (box cmd)]
          (let [x (+ x dx) y (+ y dy)]
            (cond-> out (or (neg? x) (neg? y) (> (+ x bw) w) (> (+ y bh) h)) (conj cmd)))
          out)))
    [] cmds)))

(def screens "The two screens every stretch app is tested on (CADR-0197)."
  [{:w 160 :h 120 :depth 1 :layout :tiny} {:w 200 :h 120 :depth 1 :layout :tiny}])
