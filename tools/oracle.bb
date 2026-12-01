;; H1 oracle: bb tools/oracle.bb FORM...   (or: bb tools/oracle.bb -   |   --file PATH)
;; With `-` (stdin) or `--file PATH` the forms come one per line; blank and `;` lines are skipped.
;; Evaluates every FORM in order, in one process, printing exactly one line per form: the printed
;; value, or "!! <message>" (newlines flattened). Continues after an error. Exit 0 iff every form
;; succeeded, else 1. (docs/CONTRACTS.md §11.5, §14.8, §17.8)
;;
;; What it does to make babashka agree with the calculator where Clojure CAN agree:
;; * Symbol-level rewrite: + - * inc dec -> +' -' *' inc' dec' (calculator-safe overflow, §11.4).
;;   The rewrite does not enter quoted data: '(+ 1 2) prints (+ 1 2).
;; * Text-level, before reading: decimal and exponent literals become BigDecimal literals
;;   (`2.49` -> `2.49M`, `6.022E23` -> `6.022E23M`), because the calculator reads them exactly
;;   (DIVERGENCES rows 27, 29). Ratio literals (`3/4`) are read by Clojure as they are. Every
;;   text-level pass skips string contents and `;` comments: "1.5" stays a string.
;; * Accepted syntax (§17.8): lists, vectors, maps `{}`, sets `#{}`, integers, ratios, decimals,
;;   strings, characters (CADR-0069), hex integers, keywords (`:a`, `:ns/a`), symbols (`a`, `ns/a`), booleans, nil, quote `'`, `@x` (it
;;   reads as `(clojure.core/deref x)`) and `;` comments. Everything else calc-core rejects is
;;   rejected here too: other `#` dispatch, string
;;   escapes other than \" \\ \n \t, `::` keywords, `^ ~` and backtick, radix integers, lowercase
;;   `e` exponents. `N`-suffixed integers (`1N`) read in both, so they are compared.
;; * A call whose head resolves to clojure.string/split and whose separator is a string literal
;;   gets the separator rewritten to (re-pattern (java.util.regex.Pattern/quote sep)), so T18's
;;   cases compare like with like. The head is resolved in the current namespace when the form
;;   runs, so an alias made by an earlier form (a transcript `setup`) works.
;; * `ns` and `in-ns` change the current namespace for the forms after them, as in a REPL. The
;;   prelude is loaded in `user`.
;; * The calculator's PRELUDE (calc-core/src/prelude.rs: `m m+ m- mc`) is read out of the Rust
;;   source and evaluated first, so both sides run the same memory definitions. There is no copy
;;   to drift.
;; * Printing (§17.2): a BigDecimal prints as stripTrailingZeros().toPlainString() (no M, no
;;   trailing zeros, no exponent) at any depth; an atom prints as #atom[<value>]; maps as
;;   {k v, k v} (a record as #user.R{k v}); sets as #{a b}; everything else as pr-str.
;; Cases that need calculator-only built-ins (% sq pow sqrt) or non-terminating decimal division
;; are marked `oracle = "divergence: <row>"` in the transcript; lab never sends them here.
;; The text checks, rewrites and printing live in tools/oracle_lib.clj (namespace oracle-lib,
;; contract request WS-RT-3). `tools/` (the directory of this script) is put on the classpath at
;; run time, so it works from any working directory.
(require '[clojure.string :as str])
;; Aliases land in `user`, where transcript forms run, so they are named `oracle-lib` (not `o`/`cp`)
;; and the babashka classpath fn is called by its full name.
(require 'babashka.classpath)
(babashka.classpath/add-classpath
 (str (.getParentFile (.getCanonicalFile (java.io.File. ^String *file*)))))
(require '[oracle-lib :as oracle-lib])

;; `item` is a form string (argument mode) or [line-number src] (stdin and file mode). In line mode
;; a read error says which line, and hints that a form must sit on one line.
(defn run-one [item]
  (let [[line src] (if (vector? item) item [nil item])]
    (try
      (let [form (try (oracle-lib/one-form src)
                      (catch Throwable e
                        (if line
                          (throw (ex-info (str "line " line ": " (oracle-lib/flatten-msg e)
                                               " (one form per line)") {}))
                          (throw e))))]
        (println (oracle-lib/show (eval (oracle-lib/rewrite form))))
        true)
      (catch Throwable e
        (when (System/getenv "ORACLE_DEBUG") (.printStackTrace e))
        (println (str "!! " (oracle-lib/flatten-msg e)))
        false))))

;; The calculator's own Clojure, read from the Rust source: the text between `PRELUDE: &str = "\`
;; and the closing `";`. Escapes are not supported (there are none); the check keeps it honest.
(defn prelude-text []
  (let [root (-> (java.io.File. ^String *file*) .getCanonicalFile .getParentFile .getParentFile)
        src (slurp (java.io.File. root "calc-core/src/prelude.rs"))
        m (re-find #"(?s)PRELUDE: &str = \"\\\r?\n(.*?)\";" src)]
    (when-not m (throw (ex-info "cannot find PRELUDE in calc-core/src/prelude.rs" {})))
    (when (str/includes? (second m) "\\")
      (throw (ex-info "PRELUDE contains a backslash escape; the oracle cannot read it" {})))
    (second m)))

(defn load-prelude! []
  (doseq [f (oracle-lib/read-forms (oracle-lib/prepare (prelude-text)))]
    (eval (oracle-lib/rewrite f))))

;; The forms to run. `-` reads stdin, `--file PATH` reads a file: one form per line, blank lines and
;; lines that start with `;` skipped (WS-RT-8). Neither passes a form through the OS argument
;; list, so the Windows bb.exe glob cannot touch `*`. Anything else: one form per argument.
(defn input-forms [args]
  (let [text (cond (or (= args ["-"]) (= args ["--stdin"])) (slurp *in*)
                   (and (= (count args) 2) (= (first args) "--file")) (slurp (second args)))]
    (if text
      (->> (map-indexed (fn [i l] [(inc i) l]) (str/split-lines text))
           (remove (fn [[_ l]] (or (str/blank? l) (str/starts-with? (str/triml l) ";"))))
           vec)
      args)))

(let [args (vec *command-line-args*)
      args (if (empty? args) args (input-forms args))]
  (if (empty? args)
    (do (println "!! usage: oracle.bb FORM... | oracle.bb - | oracle.bb --stdin | oracle.bb --file PATH")
        (flush)
        (System/exit 1))
    ;; One REPL-like session: `ns` / `in-ns` in a form set `*ns*` for the forms after it.
    (binding [*ns* (create-ns 'user)]
      (try (load-prelude!)
           (catch Throwable e
             (println (str "!! prelude: " (oracle-lib/flatten-msg e)))
             (flush)
             (System/exit 2)))
      (let [oks (mapv run-one args)]
        (flush)
        (System/exit (if (every? true? oks) 0 1))))))
