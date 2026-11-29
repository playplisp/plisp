(ns plisp.app
  "Double of WS-PL's `plisp-app` (`defapp`, `fx`) for the bb app runner (APR1-T0).

  `plisp-app/` does not exist yet. `docs/design/clojure-apps.md` §3.1: `defapp` expands to a
  `def` of a plain map and has no side effects. Delete this file when WS-PL lands
  `plisp-app/src/plisp/app.clj`; the runner then puts the real one on the classpath.")

(defmacro defapp
  "(defapp name manifest & handler-kvs) => (def name (merge manifest {handler-kvs}))."
  [name manifest & kvs]
  `(def ~name (merge ~manifest (hash-map ~@kvs))))

(defn fx
  "(fx m & effects) => [m (vec effects)]. `docs/design/clojure-apps.md` §8.3 rule 5."
  [m & effects]
  [m (vec effects)])
