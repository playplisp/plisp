(ns plisp.missingref.app
  "Runner fixture app (APR1-T0): requires a plisp-ref namespace that does not exist."
  (:require [plisp.app :refer [defapp]]
            [plisp.nosuchref :as ref]))

(defapp missingref
  {:id :plisp/missingref :name "Missing ref" :version 1 :min-fw "1.0"}
  :init (fn [_] [{} []]) :update (fn [m _ _] [m []]))
