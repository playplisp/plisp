(ns plisp.lintfix.review
  "APR1-T3 review fixture (lint_test.clj): interop, defmethod params, try syntax. Never run.")

(defmulti area :shape)

(defmethod area :square [{:keys [count]}]          ; count is a local here, not clojure.core/count
  (* count count))

(defn shout [s]
  (try
    (.toUpperCase (String. s))
    (catch Exception e (Math/abs (hash e)))
    (finally (class? Math))))
