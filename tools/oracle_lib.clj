;; oracle-lib: the text checks, symbol rewrites and value printing of tools/oracle.bb, as a
;; library (contract request WS-RT-3, CLJ1-ORL1). The WS-AP app runner requires it so apps and the
;; H1 oracle agree on what source text means and how a value prints.
;;
;; Load: put `tools/` on the classpath, then `(require '[oracle-lib :as oracle-lib])`. Loading has no side
;; effect: no main, no System/exit, no stdin.
;;
;; Public: `rewrites` (the symbol map + - * inc dec -> +' -' *' inc' dec'), `segments`, `prepare`
;; (text checks + decimal literals -> BigDecimal, comments dropped), `read-forms`, `plain?`,
;; `one-form`, `rewrite` (symbol rewrite outside quote, plus the clojure.string/split separator
;; rewrite), `show` (value printing, CONTRACTS §17.2), `flatten-msg`.
;;
;; Behaviour MUST stay identical to the oracle: change it here, never in a copy. Whatever lab h1
;; checks through oracle.bb is checked through this file.
(ns oracle-lib
  (:require [clojure.string :as str]))

(def rewrites '{+ +', - -', * *', inc inc', dec dec'})

;; ---------------------------------------------------------------------------------------------
;; Text level
;; ---------------------------------------------------------------------------------------------

(def string-escapes #{\" \\ \n \t})

(def char-ends (set " \t\n\r,()[]{}\";\\@`~^"))

(defn segments
  "Split source text into [:code s], [:str s], [:chr s], [:re s] and [:comment s] segments, in order. A
  character literal is a backslash, any character, and what could be its name. A string runs
  from `\"` to the next unescaped `\"`; a comment from `;` to the end of the line. An unterminated
  string or an escape calc-core rejects is an error."
  [^String s]
  (let [n (count s)
        code (fn [acc from to] (cond-> acc (< from to) (conj [:code (subs s from to)])))]
    (loop [i 0, start 0, acc []]
      (if (>= i n)
        (code acc start n)
        (let [c (.charAt s i)]
          (cond
            (= c \")
            (let [end (loop [j (inc i)]
                        (cond
                          (>= j n) (throw (ex-info "unterminated string" {}))
                          (= \\ (.charAt s j))
                          (if (and (< (inc j) n) (string-escapes (.charAt s (inc j))))
                            (recur (+ j 2))
                            (throw (ex-info "only the string escapes \\\" \\\\ \\n \\t are supported" {})))
                          (= \" (.charAt s j)) (inc j)
                          :else (recur (inc j))))]
              (recur end end (conj (code acc start i) [:str (subs s i end)])))

            ;; a regex literal: a backslash takes the next character, whatever it is
            (and (= c \#) (< (inc i) n) (= \" (.charAt s (inc i))))
            (let [end (loop [j (+ i 2)]
                        (cond
                          (>= j n) (throw (ex-info "unterminated regex" {}))
                          (= \\ (.charAt s j)) (recur (+ j 2))
                          (= \" (.charAt s j)) (inc j)
                          :else (recur (inc j))))]
              (recur end end (conj (code acc start i) [:re (subs s i end)])))

            (= c \\)
            (let [end (loop [j (+ i 2)]
                        (if (and (< j n) (not (char-ends (.charAt s j)))) (recur (inc j)) j))]
              (recur end end (conj (code acc start i) [:chr (subs s i (min end n))])))

            (= c \;)
            (let [k (.indexOf s "\n" i)
                  end (if (neg? k) n k)]
              (recur end end (conj (code acc start i) [:comment (subs s i end)])))

            :else (recur (inc i) start acc)))))))

;; A token never starts with `'` or `@` (so `'1.5` and `@m` expose the literal or symbol after
;; them); `'` inside a symbol (`+'`) stays part of it.
(def token-re #"[^\s,()\[\]{}'@][^\s,()\[\]{}]*")

(defn rewrite-number-token
  "A decimal or exponent token gets the BigDecimal suffix; tokens the calculator's reader
  rejects are errors here too (DIVERGENCES rows 30, 36)."
  [tok]
  (cond
    (re-find #"^[+-]?\d+(?:\.\d+)?[eE][+-]?\d+$" tok)
    (if (re-find #"e" tok)
      (throw (ex-info "only a capital E starts an exponent" {}))
      (str tok "M"))

    (re-find #"^[+-]?\d+\.\d+$" tok) (str tok "M")

    (re-find #"^[+-]?\.\d+$|^[+-]?\d+\.$" tok)
    (throw (ex-info "a decimal point needs digits on both sides" {}))

    (re-find #"^[+-]?\d+(?:\.\d+)?M$" tok)
    (throw (ex-info "M-suffixed decimals are not supported" {}))

    :else tok))

(defn check-token!
  "Token shapes bb reads but calc-core does not (§17.2): `::alias/k` keywords (CADR-0170), a bare `:`, and any `/`
  that is not the symbol `/`, a ratio, or one separator between two non-empty parts."
  [tok]
  (when (and (str/starts-with? tok "::") (str/includes? tok "/"))
    (throw (ex-info "::alias/name keywords are not supported" {})))
  (when (= tok ":")
    (throw (ex-info "a keyword needs a name" {})))
  (when (and (str/includes? tok "/")
             (not= tok "/")
             (not (re-find #"^[+-]?\d+/\d+$" tok))
             (not (re-find #"^:?[^/:][^/]*/[^/]+$" tok)))
    (throw (ex-info "malformed qualified name" {})))
  ;; `N`-suffixed integers (`1N`, `0x1FN`) read since DIVERGENCES row 17 was retired: both readers
  ;; take them alike, so they are compared.
  (when (or (re-find #"^[+-]?0[xX](?![0-9a-fA-F]+N?$)" tok)
            (re-find #"^[+-]?\d+[rR]" tok))
    (throw (ex-info "bad hex and radix integers are not supported" {}))))

;; Syntax bb's reader accepts but calc-core's does not (docs/DIVERGENCES.md). Rejected at text
;; level, before reading, so the two never disagree about what is a form.
(defn prepare-code [s]
  ;; `#'x` and `^meta` are read since CORE-7 B8 (CADR-0166); syntax quote, `~`, `~@` and `x#`
  ;; since CADR-0171. A `#` right after a symbol character is part of the symbol.
  (when (re-find #"(?<![A-Za-z0-9*+!?<>=_.-])#(?![{'])" s)
    (throw (ex-info "# dispatch other than #{ and #' is not supported" {})))
  (doseq [tok (re-seq token-re s)]
    (check-token! tok))
  (str/replace s token-re rewrite-number-token))

(defn prepare [s]
  (apply str (for [[kind text] (segments s)]
               (case kind
                 :code (prepare-code text)
                 (:str :chr :re) text
                 :comment ""))))

(defn read-forms
  "All forms of text `s`, in order."
  [s]
  (binding [*read-eval* false]
    (let [r (clojure.lang.LineNumberingPushbackReader. (java.io.StringReader. s))
          eof (Object.)]
      (loop [acc []]
        (let [f (read {:eof eof} r)]
          (if (identical? f eof) acc (recur (conj acc f))))))))

;; ---------------------------------------------------------------------------------------------
;; Form level
;; ---------------------------------------------------------------------------------------------

(defn plain?
  "Only the data calc-core's reader can produce (§17.1 `Form`)."
  [x]
  (cond (nil? x) true
        (boolean? x) true
        (string? x) true
        (char? x) true
        (keyword? x) true
        (symbol? x) true
        (integer? x) true
        (ratio? x) true
        (decimal? x) true
        (instance? java.util.regex.Pattern x) true
        (seq? x) (every? plain? x)
        (vector? x) (every? plain? x)
        (map? x) (every? (fn [[k v]] (and (plain? k) (plain? v))) x)
        (set? x) (every? plain? x)
        :else false))

(defn one-form [s]
  (let [forms (read-forms (prepare s))]
    (cond (empty? forms) (throw (ex-info "empty input" {}))
          (next forms) (throw (ex-info "trailing input" {}))
          :else (let [form (first forms)]
                  (when-not (plain? form)
                    (throw (ex-info "unsupported form" {})))
                  form))))

(defn split-call?
  "`(f s \"sep\" ...)` where `f` resolves to clojure.string/split in the current namespace."
  [form]
  (and (symbol? (first form))
       (string? (nth form 2 nil))
       (= #'clojure.string/split
          (try (resolve (first form)) (catch Exception _ nil)))))

(defn rewrite
  "The symbol rewrite (outside quoted data) and the clojure.string/split separator rewrite."
  [form]
  (cond
    (and (seq? form) (= 'quote (first form))) form
    (symbol? form) (get rewrites form form)
    (seq? form)
    (let [form (if (split-call? form)
                 (let [[f s sep & more] form]
                   (list* f s (list 'clojure.core/re-pattern
                                    (list 'java.util.regex.Pattern/quote sep))
                          more))
                 form)]
      ;; Reader metadata stays on the rewritten form (CADR-0167: `^:x [1]`, `^{…} (fn …)`).
      (with-meta (apply list (map rewrite form)) (meta form)))
    (vector? form) (with-meta (mapv rewrite form) (meta form))
    (map? form) (reduce-kv (fn [m k v] (assoc m (rewrite k) (rewrite v))) (empty form) form)
    (set? form) (into (empty form) (map rewrite) form)
    :else form))

;; On Windows the JVM ends lines with "\r\n" (`println`, `prn`, `format "%n"`); the goldens and the
;; device use "\n". A string result reads as it would on Linux.
(def crlf? (= "\r\n" (System/getProperty "line.separator")))

(defn show [v]
  (cond (and crlf? (string? v)) (pr-str (str/replace v "\r\n" "\n"))
        (decimal? v) (.toPlainString (.stripTrailingZeros ^java.math.BigDecimal v))
        (instance? clojure.lang.Atom v) (str "#atom[" (show @v) "]")
        ;; A record prints with its type, as p'lisp and Clojure print it (CADR-0172).
        (record? v) (str "#" (type v) "{" (str/join ", " (map (fn [[k x]] (str (show k) " " (show x))) v)) "}")
        (map? v) (str "{" (str/join ", " (map (fn [[k x]] (str (show k) " " (show x))) v)) "}")
        (set? v) (str "#{" (str/join " " (map show v)) "}")
        (vector? v) (str "[" (str/join " " (map show v)) "]")
        (seq? v) (str "(" (str/join " " (map show v)) ")")
        :else (pr-str v)))

(defn flatten-msg [e]
  (-> (or (ex-message e) (.getName (class e)))
      (str/replace #"\s*[\r\n]+\s*" " ")
      str/trim))
