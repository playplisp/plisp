(ns plisp.counter.app
  "Runner fixture app (APR1-T0): wiring only."
  (:require [plisp.app :refer [defapp]]
            [plisp.counter.rules :as rules]
            [plisp.counter.view :as view]))

(defapp counter
  {:id      :plisp/counter
   :name    "Counter"
   :version 1
   :min-fw  "1.0"
   :uses    #{:sound}
   :input   #{:raw}
   :store   {:counter/n 16}}
  :init   rules/init
  :update rules/step
  :view   view/draw
  :subs   rules/subscriptions)
