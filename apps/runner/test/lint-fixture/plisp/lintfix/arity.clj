(ns plisp.lintfix.arity)

;; Legal: the collection arity, and threaded calls.
(defn ok [xs]
  (let [a (map inc xs)
        b (mapv inc xs)
        c (filter odd? xs)
        d (->> xs (map inc) (filter odd?))
        e (-> xs (take 2))]
    [a b c d e (distinct xs)]))

;; Illegal: transducer arities (p'lisp has no transducers).
(defn bad [xs]
  (into [] (comp (map inc) (remove odd?)) xs))

(defn bad2 [xs]
  (into [] cat xs))

(defn bad3 [xs]
  (into [] (dedupe) xs))

;; More transducer arities and consumers.
(defn bad4 [xs]
  [(partition-by odd?) (take-nth 2) (replace {1 2}) (completing +) (halt-when odd?)
   (sequence xs) (transduce identity + xs) (eduction xs)])

;; Threaded children count one more argument.
(defn threaded [xs]
  [(->> odd? (filter)) (-> inc (map)) (doto xs (map inc)) (->> xs (partition-by odd?))])
