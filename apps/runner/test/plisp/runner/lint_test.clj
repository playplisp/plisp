(ns plisp.runner.lint-test
  "APR1-T0 red tests for APR1-T3 (apps/runner/CONTRACT.md §7)."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.runner.lint :as l]))

(def fixture "apps/runner/test/lint-fixture")

(deftest required-functions-of-fixture
  (let [req (set (l/required-functions [fixture]))]
    (testing "core vars, macros included"
      (doseq [s '[clojure.core/map clojure.core/inc clojure.core/defn clojure.core/let
                  clojure.core/case clojure.core/->> clojure.core/update clojure.core/assoc]]
        (is (contains? req s) (str s))))
    (testing "aliased namespaces resolve to their full name"
      (is (contains? req 'clojure.string/join))
      (is (contains? req 'clojure.set/union)))
    (testing "special forms are bare"
      (is (contains? req 'if)))
    (testing "locals, the app's own vars, keywords and quoted data are not listed"
      (is (not-any? #(re-find #"plisp\." (str %)) req))
      (is (not (contains? req 'clojure.core/count)) "count is only a local in the fixture")
      (is (not (contains? req 'clojure.core/first)) "first is only inside quoted data")))
  (testing "sorted and fully qualified"
    (let [v (l/required-functions [fixture])]
      (is (vector? v))
      (is (= v (vec (sort-by str v)))))))

(deftest subset-lint
  (is (= {:missing [] :warn? true} (l/subset-lint '[clojure.core/map] nil)))
  (is (= {:missing '[clojure.core/juxt] :warn? false}
         (l/subset-lint '[clojure.core/juxt clojure.core/map] '[clojure.core/map]))))

(deftest interop-is-listed-as-written
  (let [req (set (l/required-functions [fixture]))]
    (doseq [s '[.toUpperCase String. Math Exception Math/abs]]
      (is (contains? req s) (str s)))))

(deftest defmethod-params-are-locals
  (let [req (set (l/required-functions [fixture]))]
    (is (contains? req 'clojure.core/defmethod))
    (is (not (contains? req 'clojure.core/count)) "count is a defmethod param in review.clj")))

(deftest try-syntax-is-not-listed
  (let [req (set (l/required-functions [fixture]))]
    (is (contains? req 'try))
    (is (not (contains? req 'catch)))
    (is (not (contains? req 'finally)))))

(deftest arity-lint
  (let [hits (l/arity-hits [fixture])
        forms (map :form hits)]
    (testing "transducer arities are hits, with the file"
      (is (some #{'(map inc)} forms))
      (is (some #{'(remove odd?)} forms))
      (is (some #{'(dedupe)} forms))
      (is (some #{'cat} forms) "the var cat")
      (is (every? #(re-find #"arity\.clj$" (:file %)) hits)))
    (testing "legal forms are not hits"
      (is (= 14 (count hits)) (pr-str forms))
      (is (not-any? #{'(map inc xs) '(mapv inc xs) '(filter odd? xs) '(distinct xs)} forms))
      (is (not-any? #{'(take 2)} forms) "threaded call")
      (is (not-any? #{'(filter odd?)} forms) "threaded call")
      (is (not-any? #{'(doto xs (map inc))} forms) "doto is a threading macro"))
    (testing "more arities and the consumers"
      (doseq [f '[(partition-by odd?) (take-nth 2) (replace {1 2}) (completing +) (halt-when odd?)
                  (sequence xs) (transduce identity + xs) (eduction xs)]]
        (is (some #{f} forms) (str f))))
    (testing "a threaded child is checked with one more argument"
      (is (some #{'(filter)} forms))
      (is (some #{'(map)} forms))
      (is (= 1 (count (filter #{'(partition-by odd?)} forms))) "only the unthreaded one"))))

(deftest arity-lint-from-any-cwd
  ;; app-src-dirs resolves from the repo root, not the cwd; it never scans nothing silently.
  (is (zero? (l/arity-lint!))))
