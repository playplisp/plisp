(ns plisp.counter.view
  "Runner fixture app (APR1-T0): the counter's draw list.")

(defn draw
  "(draw model screen) -> draw list (`docs/design/clojure-apps.md` §5)."
  [m screen]
  [[:clear]
   [:text 0 0 (str "n=" (:n m)) {:font :lcd5x7}]
   [:fill 0 10 (max 0 (min (:w screen) (* 4 (:n m)))) 4]])
