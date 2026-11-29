(ns plisp.runner.eval
  "The runner's `:eval` double: WS-PL's `eval` service answered by tools/oracle.bb run as a
  command (APR2-T5). Contract: apps/runner/CONTRACT.md §8."
  (:require [babashka.fs :as fs]
            [babashka.process :as proc]
            [clojure.string :as str]
            [plisp.runner.core :as core]))

(def var-order
  "The session vars the double keeps, in the order it defines them (CONTRACT.md §8.2)."
  '[ans *1 *2 *3 m])

(defn new-double
  "(new-double) -> the double's state before any effect: `{:vars {}}` (CONTRACT.md §8.2)."
  []
  {:vars {}})

(defn- value-text
  "The value as the oracle can read it: a BigInt `N` suffix on an integer is dropped."
  [v]
  (if-let [[_ digits] (re-matches #"(-?\d+)N" v)] digits v))

(defn- quoted
  "A value as a form: a plain number literal as it is, anything else quoted, so a printed list or
  symbol binds as itself (CONTRACT.md §8.3 step 1)."
  [v]
  (if (re-matches #"[+-]?\d+(?:/\d+)?(?:\.\d+)?(?:[eE][+-]?\d+)?" v) v (str "'" v)))

(defn definitions
  "(definitions vars) -> vector of form strings that recreate `vars` in a fresh oracle run, in
  `var-order`: `(def <sym> <v>)` for ans *1 *2 *3, `(reset! m <v>)` for m. An integer value
  with a BigInt `N` suffix loses the `N` (the oracle rejects it). CONTRACT.md §8.3."
  [vars]
  (vec (for [sym var-order :when (contains? vars sym)
             :let [v (quoted (value-text (get vars sym)))]]
         (if (= 'm sym) (str "(reset! m " v ")") (str "(def " sym " " v ")")))))

(defn oracle-args
  "(oracle-args vars src) -> the FORM arguments for `bb tools/oracle.bb`: `(definitions vars)`,
  then `src`, then `\"@m\"` (CONTRACT.md §8.3)."
  [vars src]
  (conj (definitions vars) src "@m"))

(defn- double-failure [msg]
  (ex-info msg {:type :eval/double}))

(defn oracle-arg
  "A form as a command-line argument bb.exe does not glob-expand. On Windows bb.exe expands a
  token with `*` or `?` (`*1`, `*`, `calc*`) into file names, and neither quoting, a trailing
  space nor any whitespace stops it. Only an argument that starts with `(` is safe, so the
  argument is trimmed first and, if it is a single bare token with `*` or `?`, sent as
  `(do <token>)`, which has the same value (and the oracle reads whitespace around a form as
  nothing).
  Only a single bare token is wrapped: no whitespace inside, no comma, no delimiter, string,
  quote or comment character, so the argument is exactly one form and `(do …)` cannot merge
  several forms into one value. Any other argument is sent as it is: a form that starts with
  `(` (definitions, `(+ *1 1)`), `@m`, and a multi-form source such as `*1 *2` or `*1,*2`
  (already the error `trailing input`), which may still glob on Windows until WS-RT-8 (an
  oracle stdin mode) lands; only its error text could change."
  [form]
  (let [t (str/trim form)]
    (if (and (re-find #"[*?]" t) (not (re-find #"[\s,()\[\]{}\"';]" t)))
      (str "(do " t ")")
      form)))

(defn run-oracle
  "(run-oracle args [timeout-ms]) -> vector of output lines of `bb tools/oracle.bb args...`, run from the
  repo root with the runner's bb. Throws ex-info `{:type :eval/double}` if the oracle exits 2
  or prints a number of lines other than `(count args)`, or runs past `timeout-ms` (default
  2000; the process is destroyed) (CONTRACT.md §8.3)."
  ([args] (run-oracle args 2000))
  ([args timeout-ms]
  (let [root (core/repo-root)
        p    (try (proc/process (into [(core/bb-executable) (str (fs/path root "tools" "oracle.bb"))] (map oracle-arg) args)
                                {:out :string :err :string :dir root})
                  (catch Exception e
                    (throw (double-failure (str "cannot run the oracle: " (ex-message e))))))
        r    (deref p timeout-ms ::timeout)
        _    (when (= ::timeout r)
               (proc/destroy-tree p)
               (throw (double-failure (str "the oracle ran past " timeout-ms " ms"))))
        out  (core/normalize-eol (:out r))
        lines (str/split-lines out)]
    (cond (not (#{0 1} (:exit r)))
          (throw (double-failure (str "oracle exited " (:exit r) ": "
                                      (str/trim (str out (core/normalize-eol (:err r)))))))
          (not= (count args) (count lines))
          (throw (double-failure (str "oracle printed " (count lines) " line(s) for " (count args)
                                      " form(s): " (pr-str out))))
          :else (vec lines)))))

(defn- error-line
  "The message of a `!! <message>` line, else nil."
  [line]
  (when (str/starts-with? line "!!") (str/triml (subs line 2))))

(defn report-vars
  "What the app is told of the person's session (docs/CONTRACTS.md §20.2): `{:ans s :m-nonzero? b}`,
  nil when there is none (or `m` is not a number)."
  [vars]
  (let [m (get vars 'm)]
    {:ans        (get vars 'ans)
     :m-nonzero? (when (and m (re-find #"^-?\d" m))
                   (boolean (re-find #"[1-9]" (first (str/split m #"E")))))}))

(defn answer
  "(answer state start-effect lines) -> [state' event]. Pure. `start-effect` is
  `[:eval/start id src opts]`, `lines` the oracle's output for `(oracle-args (:vars state) src)`.
  Gives `[:eval/done id {:printed s :vars vars'}]` or `[:eval/error id {:message s}]` with `report-vars`, and the
  new recorded vars (CONTRACT.md §8.3)."
  [state [_ id _src opts] lines]
  (let [vars    (:vars state)
        result  (nth lines (count (definitions vars)))
        mline   (peek (vec lines))
        vars    (if (error-line mline) vars (assoc vars 'm mline))]
    (if-let [msg (error-line result)]
      [{:vars vars} [:eval/error id {:message msg}]]
      (let [vars (if (false? (:bind? opts))
                   vars
                   (cond-> vars
                     (contains? vars '*2) (assoc '*3 (get vars '*2))
                     (contains? vars '*1) (assoc '*2 (get vars '*1))
                     true (assoc '*1 result 'ans result)))]
        [{:vars vars} [:eval/done id {:printed result :approx? false :vars (report-vars vars)}]]))))

(def calc-builtins
  "The calculator's own functions, as one form the oracle can read (CLC1-T6). The oracle has none
  of them; calc-core/src/numbers.rs does. Enough for `tests/keys`, not a second implementation:
  `pow` takes whole exponents, `sqrt` answers exactly or to 12 digits."
  (str "(do (defn sq [x] (* x x))"
       " (defn % [x] (/ x 100))"
       " (defn pow [x n]"
       "   (if (not (integer? n)) (throw (ex-info \"pow needs a whole exponent\" {}))"
       "     (if (neg? n) (/ 1 (pow x (- n))) (loop [i n acc 1]"
       "       (if (zero? i) acc"
       "         (if (> (count (str acc)) 4933) (throw (ex-info \"too big\" {}))"
       "           (recur (dec i) (* acc x))))))))"
       " (defn isqrt* [n] (.sqrt (biginteger n)))"
       " (defn sqrt [x]"
       "   (if (neg? x) (throw (ex-info \"sqrt of a negative number\" {}))"
       "     (let [r (rationalize x)"
       "           n (if (ratio? r) (numerator r) r)"
       "           d (if (ratio? r) (denominator r) 1)"
       "           a (isqrt* n) b (isqrt* d)]"
       "       (if (and (= (bigint n) (* (bigint a) a)) (= (bigint d) (* (bigint b) b)))"
       "         (cond (int? x) (long a) (decimal? x) (bigdec (/ (bigint a) b)) :else (/ (bigint a) b))"
       "         (.sqrt (bigdec x) (java.math.MathContext. 12 java.math.RoundingMode/HALF_UP)))))))"))

(defn- needs-builtins? [src] (boolean (re-find #"(?<![\w*!?'-])(?:sq|sqrt|pow|%)(?![\w*!?'-])" src)))

(defn- calc-message
  "The oracle's words for an error, as calc-core says them."
  [msg]
  (if (= "Divide by zero" msg) "÷ by zero" msg))

(defn- calc-answer
  "The oracle's answer as calc-core would give it: its error texts, and `:approx?` for a root that
  is not exact."
  [src [st [tag id r :as ev]]]
  [st (case tag
        :eval/error [tag id (update r :message calc-message)]
        :eval/done  (if (and (str/starts-with? src "(sqrt ") (re-find #"\." (:printed r))
                               (= 12 (count (str/replace (str/replace (:printed r) #"\." "") #"^-?0*" ""))))
                      [tag id (assoc r :approx? true)]
                      ev)
        ev)])

(defn- ask
  "The oracle's lines for `src`, with the calculator's functions defined first when it uses one."
  [vars src timeout-ms]
  (if (needs-builtins? src)
    (vec (rest (run-oracle (into [calc-builtins] (oracle-args vars src)) timeout-ms)))
    (run-oracle (oracle-args vars src) timeout-ms)))

(defn handle
  "(handle state effect [opts]) -> [state' events]. `opts`: `:timeout-ms` for the oracle. `:eval/start` runs the oracle and gives one answer
  event; `:eval/set-vars` records vars and gives `[]`; `:eval/cancel` and every other effect
  give `[]` (CONTRACT.md §8.3–§8.5)."
  ([state effect] (handle state effect {}))
  ([state effect opts]
  (case (first effect)
    :eval/start (let [src (nth effect 2)
                      [st ev] (calc-answer src (answer state effect
                                                       (ask (:vars state) src (or (:timeout-ms opts) 2000))))]
                  [st [ev]])
    :eval/set-vars [{:vars (into {} (map (fn [[k v]] [k (if (string? v) v (pr-str v))]))
                                 (select-keys (second effect) var-order))}
                    []]
    [state []])))
