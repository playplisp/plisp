(ns plisp.misbehave.app
  "Runner fixture app (APR1-T0): each key misbehaves in one way the runner must catch."
  (:require [plisp.app :refer [defapp]]))

(defn init [_cx] [{:ok true} []])

(defn step [m [tag k] _cx]
  (case [tag k]
    [:key :k/d1] (throw (ex-info "boom" {}))                ; :app/crash
    [:key :k/d2] (loop [] (recur))                          ; :app/hung
    [:key :k/d3] {:not "a pair"}                            ; :app/bad-return
    [:key :k/d4] [m '([:log "x"])]                          ; :app/bad-return (effects not a vector)
    [:key :k/d5] [m [[:power/off]]]                         ; :effect/not-allowed (needs :system)
    [:key :k/d6] [m [[:no/such-effect]]]                    ; :effect/unknown
    [:key :k/d7] [(assoc m :draw :many) []]                 ; :draw/limit (513 commands)
    [:key :k/d8] [(assoc m :draw :bad) []]                  ; :draw/unknown-command
    [m []]))

(defn draw [m _screen]
  (case (:draw m)
    :many (into [[:clear]] (repeat 512 [:fill 0 0 1 1]))
    :bad  [[:clear] [:circle 1 1 1]]
    [[:clear]]))

(defapp misbehave
  {:id :plisp/misbehave :name "Misbehave" :version 1 :min-fw "1.0" :uses #{} :store {}}
  :init init :update step :view draw)
