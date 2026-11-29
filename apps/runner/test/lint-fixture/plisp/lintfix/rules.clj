(ns plisp.lintfix.rules
  "APR1-T0 fixture for the required-functions list (lint_test.clj). Never run."
  (:require [clojure.string :as str]
            [clojure.set :refer [union]]))

(defn helper [m] (assoc m :k 1))

(defn step [m [tag & args] _cx]
  (let [count 3                                   ; a local that shadows clojure.core/count
        data '(first x)]                          ; quoted: first is data, not a call
    (case tag
      :a (->> args (map inc) (str/join ","))
      :b (if (seq args) (update m :n + count) (helper m))
      :c (union #{1} #{2})
      [m data])))
