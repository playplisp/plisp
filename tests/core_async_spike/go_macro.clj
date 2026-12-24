;; PLI-95 spike E2: `go` and `go-loop` by a callback rewrite done by the host expander.
;; Subset: do, let, if, when, recur, ordinary calls; <! and >! anywhere an expression may be.
;; Not supported (a real macro must reject them): cond, case, try, loop, and, or, ->, <! inside
;; fn bodies or map literals.
(defn ctl? [f]
  (cond
    (seq? f) (or (contains? #{'<! '>! 'recur 'alts!} (first f)) (boolean (some ctl? f)))
    (vector? f) (boolean (some ctl? f))
    :else false))

(declare cps)

(defn cps-args [args k]
  ;; evaluate args left to right, parking where needed, then call (k exprs)
  (if (empty? args)
    (k [])
    (let [a (first args)]
      (if (ctl? a)
        (cps a (fn [v] (cps-args (rest args) (fn [vs] (k (into [v] vs))))))
        (if (or (symbol? a) (keyword? a) (number? a) (string? a) (nil? a))
          (cps-args (rest args) (fn [vs] (k (into [a] vs))))   ; atoms need no binding
          (let [g (gensym "a")]
            `(~'let [~g ~a] ~(cps-args (rest args) (fn [vs] (k (into [g] vs)))))))))))

(defn reify-k [k body-fn]
  ;; bind the continuation once so an `if` does not copy it into both branches
  (let [kf (gensym "k") r (gensym "r")]
    `(~'let [~kf (~'fn [~r] ~(k r))]
       ~(body-fn (fn [v] `(~kf ~v))))))

(defn cps [f k]
  (cond
    (not (ctl? f)) (k f)
    (not (seq? f)) (k f)
    :else
    (let [op (first f)]
      (cond
        (= op '<!) (cps-args [(second f)]
                     (fn [[c]] (let [v (gensym "v")] `(a/take! ~c (~'fn [~v] ~(k v))))))
        (= op '>!) (cps-args (rest f)
                     (fn [[c x]] (let [r (gensym "r")] `(a/put! ~c ~x (~'fn [~r] ~(k r))))))
        (= op 'alts!) (cps-args [(second f)]
                        (fn [[cs]] (let [v (gensym "v")] `(a/alts! ~cs (~'fn [~v] ~(k v))))))
        (= op 'recur) (cps-args (rest f) (fn [vs] `(~'go-lp ~@vs)))
        (= op 'do) (cond (empty? (rest f)) (k nil)
                         (empty? (rest (rest f))) (cps (second f) k)
                         :else (let [rest-k (fn [] (cps `(~'do ~@(rest (rest f))) k))]
                                (if (ctl? (second f))
                                  (cps (second f) (fn [_] (rest-k)))
                                  `(~'do ~(second f) ~(rest-k)))))
        (= op 'when) (cps `(~'if ~(second f) (~'do ~@(rest (rest f))) nil) k)
        (= op 'if) (reify-k k
                     (fn [k2]
                       (let [[_ c t e] f]
                         (cps c (fn [cv] `(~'if ~cv ~(cps t k2) ~(cps e k2)))))))
        (= op 'let) (let [bs (second f) body (rest (rest f))]
                      (if (empty? bs)
                        (cps `(~'do ~@body) k)
                        (cps (second bs)
                             (fn [v] `(~'let [~(first bs) ~v]
                                        ~(cps `(~'let [~@(rest (rest bs))] ~@body) k))))))
        :else (cps-args f (fn [xs] (k (seq xs))))))))

(defn finish [out]
  (fn [v] (let [r (gensym "res")] `(~'let [~r ~v] (~'when (some? ~r) (a/put! ~out ~r nil)) (a/close! ~out)))))

(defmacro go-loop [bs & body]
  (let [names (vec (take-nth 2 bs)) inits (take-nth 2 (rest bs)) out (gensym "out")]
    `(~'let [~out (a/chan 1)]
       ((~'fn ~'go-lp ~names ~(cps `(~'do ~@body) (finish out))) ~@inits)
       ~out)))

(defmacro go [& body] `(go-loop [] ~@body))

;; go-loop! and go! do not make the result chan (about 700 B at rest in v1, less in v2).
(defmacro go-loop! [bs & body]
  (let [names (vec (take-nth 2 bs)) inits (take-nth 2 (rest bs))]
    `((~'fn ~'go-lp ~names ~(cps `(~'do ~@body) (fn [v] v))) ~@inits)))

(defmacro go! [& body] `(go-loop! [] ~@body))
