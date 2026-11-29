(ns plisp.runner-game.view
  "Runner's draw list (CRT1-T5). Contract: apps/runner-game/CONTRACT.md §5."
  (:require [plisp.runner-game.art :as art]
            [plisp.runner-game.rules :as rules]
            [plisp.view :as v]))

(defn- digits5 [n]
  (let [s (str n)] (str (apply str (repeat (max 0 (- 5 (count s))) "0")) s)))

(defn- runner-id [{:keys [state y tick]}]
  (cond (= state :dead) :runner/dead
        (> y 0) :runner/hop
        :else (if (even? (quot tick 4)) :runner/run-0 :runner/run-1)))

(defn draw
  "(draw m screen) -> draw list (§5)."
  [m {:keys [w] :as scr}]
  (let [ground (rules/ground scr)
        font art/text-font
        msg (get art/messages (:state m))]
    (-> [[:clear]
         [:line 0 ground (v/x scr :right 0 1) ground]]
        (into (for [{:keys [x kind]} (:cacti m)
                    :when (< (quot x 16) w)]
                [:sprite (art/cactus-sprite kind) (quot x 16)
                 (- ground (second (rules/cactus-size kind)))]))
        (conj [:sprite (runner-id m) rules/runner-x (max 0 (- ground 12 (quot (:y m) 16)))]
              [:text (v/x scr :right 0 1) 1 (digits5 (:score m)) {:font font :align :right}]
              [:text 0 1 (str "HI " (digits5 (:best m))) {:font font}])
        (cond-> msg (conj [:text (v/x scr :center 0) (- (quot ground 2) 4) msg {:font font :align :center}])))))
