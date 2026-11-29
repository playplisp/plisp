(ns plisp.runner.spec
  "ap:spec: the tests/keys/*.toml key scripts run through the Clojure Calculator (APR2-T5).
  Contract: apps/runner/CONTRACT.md §9; the key names and token map: apps/calc/CONTRACT.md §4.
  The reason sets are contract data (APR2-T0)."
  (:require [babashka.fs :as fs]
            [clojure.edn :as edn]
            [clojure.string :as str]
            [plisp.runner.core :as core]
            [plisp.runner.eval :as ev]))

(def result-only-reasons
  "Pending reasons that relax the `result` field only (CONTRACT.md §9.5)."
  #{:needs-result-views :needs-num-format :needs-error-text :needs-calc-builtins
    :pending-in-rust})

(def all-field-reasons
  "Pending reasons that relax every field mismatch (never an app error, CONTRACT.md §9.5)."
  #{:needs-persistence :system-off :blocked-by :shell-only})

(def pending-reasons
  "The fixed list of pending reasons. Nothing else may make a case pending."
  (into result-only-reasons all-field-reasons))

(def table-reasons
  "The reasons the pending table (apps/calc/test/spec-pending.edn) may name. The others are
  given by ap:spec itself (:shell-only by file, :blocked-by by session, :pending-in-rust by a
  case's TOML `pending`, :needs-persistence by `power_cycle_before`)."
  (disj pending-reasons :shell-only :blocked-by :pending-in-rust :needs-persistence))

(defn- format-error [msg]
  (ex-info msg {:type :spec/format}))

;; ------------------------------------------------------------------ TOML subset

(defn- read-basic-string
  "Read a basic string starting at the opening quote of `s`. [value rest]."
  [s]
  (loop [i 1, sb (StringBuilder.)]
    (when (>= i (count s)) (throw (format-error (str "unterminated string: " s))))
    (let [c (.charAt ^String s i)]
      (cond
        (= c \") [(str sb) (subs s (inc i))]
        (= c \\) (let [n (when (< (inc i) (count s)) (.charAt ^String s (inc i)))]
                   (case n
                     \" (recur (+ i 2) (.append sb \"))
                     \\ (recur (+ i 2) (.append sb \\))
                     \n (recur (+ i 2) (.append sb \newline))
                     \t (recur (+ i 2) (.append sb \tab))
                     \u (let [hex (when (<= (+ i 6) (count s)) (subs s (+ i 2) (+ i 6)))]
                          (when-not (and hex (re-matches #"[0-9a-fA-F]{4}" hex))
                            (throw (format-error (str "bad \\u escape: " s))))
                          (recur (+ i 6) (.append sb (char (Integer/parseInt hex 16)))))
                     (throw (format-error (str "bad escape in string: " s)))))
        :else (recur (inc i) (.append sb c))))))

(defn- read-value
  "Parse the text after `=`: a string, integer or boolean, then an optional `#` comment."
  [text]
  (let [t (str/triml text)
        [v rest-text] (cond
                        (str/starts-with? t "\"") (read-basic-string t)
                        (str/starts-with? t "'") (let [j (str/index-of t "'" 1)]
                                                   (when-not j (throw (format-error (str "unterminated string: " t))))
                                                   [(subs t 1 j) (subs t (inc j))])
                        :else (let [m (re-find #"^[^\s#]+" t)
                                    tok (or m "")]
                                (cond (= tok "true") [true (subs t (count tok))]
                                      (= tok "false") [false (subs t (count tok))]
                                      (re-matches #"-?\d+" tok) [(parse-long tok) (subs t (count tok))]
                                      :else (throw (format-error (str "bad value: " text))))))
        rest-text (str/triml rest-text)]
    (when-not (or (str/blank? rest-text) (str/starts-with? rest-text "#"))
      (throw (format-error (str "text after the value: " text))))
    v))

(def ^:private case-keys
  {"name" [:name string?] "keys" [:keys string?] "screen" [:screen string?]
   "result" [:result string?] "history" [:history integer?] "pending" [:pending string?]
   "power_cycle_before" [:power-cycle-before boolean?]})

(defn parse-keys-toml
  "(parse-keys-toml text) -> vector of units in file order. A unit is
  `{:name s :session? bool :cases [case ...]}`; a top-level `[[case]]` is a unit of one case
  with `:session? false`. A case is `{:name s :keys s}` plus any of `:screen :result :history
  :pending :power-cycle-before` that the TOML names. Throws ex-info `{:type :spec/format}` on
  anything outside the subset of CONTRACT.md §9.2."
  [text]
  (let [fin-case (fn [c where]
                   (doseq [k [:name :keys]]
                     (when-not (contains? c k)
                       (throw (format-error (str where ": case without " (name k))))))
                   (when-not (some #(contains? c %) [:screen :result :history])
                     (throw (format-error (str where " " (pr-str (:name c)) ": compares nothing (needs screen, result or history)"))))
                   c)
        ;; state: units (finished), cur = {:kind :case|:session|:session-case, :data m}
        close (fn [{:keys [units cur] :as st}]
                (case (:kind cur)
                  nil st
                  :case (update st :units conj {:name (get-in cur [:data :name]) :session? false
                                                :cases [(fin-case (:data cur) "[[case]]")]})
                  :session (do (when-not (contains? (:data cur) :name)
                                 (throw (format-error "[[session]] without name")))
                               (update st :units conj {:name (get-in cur [:data :name]) :session? true :cases []}))
                  :session-case (update-in st [:units (dec (count units)) :cases] conj
                                           (fin-case (:data cur) "[[session.case]]"))))
        step (fn [st line]
               (let [l (str/trim line)]
                 (cond
                   (or (str/blank? l) (str/starts-with? l "#")) st
                   (str/starts-with? l "[")
                   (let [st (close st)
                         in-session? (some-> (peek (:units st)) :session?)
                         kind (case l
                                "[[case]]" :case
                                "[[session]]" :session
                                "[[session.case]]" :session-case
                                (throw (format-error (str "unknown header: " l))))]
                     (when (and (= kind :session-case)
                                (not (and in-session? (not= :case (:kind (:cur st))) (seq (:units st)))))
                       (throw (format-error "[[session.case]] outside a session")))
                     (assoc st :cur {:kind kind :data {}}))
                   :else
                   (let [[_ k v] (re-matches #"([A-Za-z_][A-Za-z0-9_-]*)\s*=(.*)" l)]
                     (when-not k (throw (format-error (str "cannot parse line: " l))))
                     (when-not (:kind (:cur st)) (throw (format-error (str "key before any header: " l))))
                     (let [session? (= :session (:kind (:cur st)))
                           [kw ok?] (if session?
                                      (when (= k "name") [:name string?])
                                      (get case-keys k))
                           val (read-value v)]
                       (when-not kw (throw (format-error (str "unknown key: " k))))
                       (when-not (ok? val) (throw (format-error (str "bad value type for " k))))
                       (when (contains? (get-in st [:cur :data]) kw)
                         (throw (format-error (str "duplicate key: " k))))
                       (assoc-in st [:cur :data kw] val))))))
        st (reduce step {:units [] :cur nil} (str/split-lines text))]
    (:units (close st))))

;; ------------------------------------------------------------------ notation

(def ^:private keycaps
  (merge {"(" :k/open ")" :k/close "+" :k/add "−" :k/sub "×" :k/mul "÷" :k/div "=" :k/eq
          "." :k/dot "SPC" :k/spc "ANS" :k/ans "C" :k/c "DEL" :k/del "MR" :k/mr "M+" :k/mplus
          "√" :k/sqrt "SHIFT" :k/shift
          "-" :k/sub "*" :k/mul "/" :k/div}
         (into {} (map (fn [d] [(str d) (keyword "k" (str "d" d))])) (range 10))))

(defn- key-item [k] [:key k])

(declare token->items)

(defn- sided
  "The items of wheel token `tok` from the wheel on `side`, :left or :right (CADR-0106): the side
  is each event's last element. Any other token after a side is a format error."
  [tok side]
  (let [items (token->items tok)]
    (when-not (every? #(= "wheel" (namespace (first %))) items)
      (throw (format-error (str "a side before a token that is not the wheel's: " tok))))
    (mapv #(assoc % (dec (count %)) side) items)))

(defn- token->items
  "The items of one notation token (apps/calc/CONTRACT.md §4.2), in the order given there. A bare
  wheel token is the right wheel (CADR-0106 decision 17)."
  [tok]
  (let [turns (fn [n d] (vec (repeat n [:wheel/turn d :right])))
        count-of (fn [x] (if (str/blank? x) 1 (parse-long x)))]
    (cond
      (re-matches #"[LR]:(?![LR]:).*" tok) (sided (subs tok 2) (if (= \L (first tok)) :left :right))
      (= tok "AC") [(key-item :k/shift) (key-item :k/c)]
      (= tok "HOLD-C") [[:spec/hold-c]]
      (keycaps tok) [(key-item (keycaps tok))]
      (re-matches #"CW\d*" tok) (let [n (count-of (subs tok 2))]
                                  (if (pos? n) (turns n -1) (throw (format-error (str "bad token: " tok)))))
      (re-matches #"CCW\d*" tok) (let [n (count-of (subs tok 3))]
                                   (if (pos? n) (turns n 1) (throw (format-error (str "bad token: " tok)))))
      (#{"PRESS" "CLICK"} tok) [[:wheel/click :right]]
      (= tok "DCLICK") [[:wheel/double-click :right]]
      (re-matches #"TURN[+-]\d+" tok) (let [n (parse-long (subs tok 5)) sign (if (= \- (nth tok 4)) -1 1)]
                                        (if (pos? n) [[:wheel/turn (* sign n) :right]] (throw (format-error (str "bad token: " tok)))))
      (re-matches #"WAIT\d+" tok) [[:spec/wait (parse-long (subs tok 4))]]
      (and (str/starts-with? tok "SHIFT") (keycaps (subs tok 5)))
      [(key-item :k/shift) (key-item (keycaps (subs tok 5)))]
      (re-matches #"[0-9.]+" tok) (mapv #(key-item (keycaps (str %))) tok)
      (or (#{"LONG" "RELEASE" "BOOT" "PLUG" "UNPLUG" "FULL"} tok)
          (re-matches #"RELEASE[+-]\d+" tok) (re-matches #"BATTERY\d+" tok))
      (throw (ex-info (str "shell-only token: " tok) {:type :spec/shell-only}))
      :else (throw (format-error (str "unknown token: " tok))))))

(defn notation->items
  "(notation->items s) -> vector of raw events and bridge directives (`[:spec/hold-c]`,
  `[:spec/wait ms]`) for key notation `s` (apps/calc/CONTRACT.md §4.2). Throws ex-info
  `{:type :spec/shell-only}` for a shell-only token, `{:type :spec/format}` for an unknown one."
  [s]
  (into [] (mapcat token->items) (remove str/blank? (str/split s #"\s+"))))

;; ------------------------------------------------------------------ pending table

(defn read-pending
  "(read-pending file) -> map of case id (string) to reason (keyword). A missing file is `{}`.
  Throws ex-info `{:type :spec/format}` for a reason outside `table-reasons` or a value that
  is not a keyword (CONTRACT.md §9.5)."
  [file]
  (if-not (fs/exists? file)
    {}
    (let [m (try (edn/read-string (slurp (str file)))
                 (catch Exception e (throw (format-error (str "cannot read " file ": " (ex-message e))))))]
      (when-not (map? m) (throw (format-error (str file ": not a map"))))
      (doseq [[id r] m]
        (when-not (string? id) (throw (format-error (str file ": id is not a string: " (pr-str id)))))
        (when-not (keyword? r) (throw (format-error (str file ": reason of " id " is not a keyword"))))
        (when-not (table-reasons r)
          (throw (format-error (str file ": reason " r " of " id " is not allowed in the table")))))
      m)))

;; ------------------------------------------------------------------ judging

(defn judge
  "(judge case actual reason) -> `{:status :pass|:fail|:pending :diff {field {:expected e
  :actual a}} :stale? bool}`. `case` is a parsed case; `actual` is `{:screen s :result s
  :history n}`, or `{:error {:error kind :message s}}` when the run stopped on an app error;
  `reason` is nil or a pending reason (CONTRACT.md §9.4, §9.5)."
  [case actual reason]
  (let [diff (if (:error actual)
               {:error {:expected nil :actual (:error actual)}}
               (into {} (keep (fn [f] (when (and (contains? case f) (not= (get case f) (get actual f)))
                                        [f {:expected (get case f) :actual (get actual f)}])))
                     [:screen :result :history]))
        base {:diff diff :stale? false}]
    (cond
      (:error actual) (assoc base :status :fail)
      (empty? diff) (if reason (assoc base :status :pass :stale? true) (assoc base :status :pass))
      (nil? reason) (assoc base :status :fail)
      (all-field-reasons reason) (assoc base :status :pending)
      (and (result-only-reasons reason) (= #{:result} (set (keys diff)))) (assoc base :status :pending)
      :else (assoc base :status :fail))))

;; ------------------------------------------------------------------ running

(defn- app-var
  "Resolve a qualified symbol, loading its namespace."
  [sym what]
  (try (some-> (requiring-resolve sym) deref)
       (catch Throwable e
         (throw (ex-info (str what " " sym " does not load: " (ex-message e)) {:type :spec/app})))))

(def ^:private timeout-ms 2000)

(defn- apply-outcome
  "Fold a step outcome `o` (from `core/step-outcome`) into the run state `st`: the model, the
  last subs, and the eval double's answers delivered as synthetic steps. Sets :error on a stop."
  [st cx o]
  (let [actual (:actual o)]
    (if (:error actual)
      (assoc st :error actual)
      (let [fx (:effects actual)
            st (-> (assoc st :model (:model o) :subs (:subs actual))
                   (update :store into (for [[tag k v] fx :when (= :store/put tag)]
                                        [k (edn/read-string (pr-str v))])))]
        (if (seq fx)
          (let [s (core/settle {:app (:app st) :cx cx :model (:model o)} (:dbl st) fx timeout-ms)]
            (cond-> (assoc st :model (:model s) :dbl (:dbl s))
              (:last s) (assoc :subs (:subs (:last s)))
              (:error s) (assoc :error (:error s))))
          st)))))

(defn- with-eval
  "`cx` with what the evaluator says of the session, for an app that uses it (docs/CONTRACTS.md §20.2)."
  [cx st]
  (cond-> cx
    (contains? (set (:uses (:app st))) :eval) (assoc :eval (ev/report-vars (:vars (:dbl st))))))

(defn- cx-now [st] (with-eval (assoc core/default-cx :now (get-in st [:bridge :now])) st))

(defn- deliver-event [st event]
  (let [cx (cx-now st)]
    (apply-outcome st cx (core/step-outcome {:app (:app st) :cx cx :model (:model st)}
                                            {:event event} timeout-ms))))

(defn- init-run
  "`:init` with the store's contents as `:saved`."
  [st]
  (let [cx (with-eval (assoc core/default-cx :saved (:store st)) st)]
    (apply-outcome (assoc st :model nil :subs {} :bridge {:off? false :now 0}) cx
                   (core/step-outcome {:app (:app st) :cx cx :model nil} {:init {}} timeout-ms))))

(defn- new-run [app]
  (init-run {:app app :dbl (ev/new-double) :store {}}))

(defn- power-cycle
  "Off and on again (CONTRACT.md §9.3): the app sees `[:power/sleeping]`, its model goes, and
  `:init` gets what it stored. The eval double keeps its vars: the person's environment is the
  evaluator's (CADR-0117 decision 4)."
  [st]
  (if (:error st)
    st
    (let [st (if (get-in st [:bridge :off?]) st (deliver-event st [:power/sleeping]))]
      (if (:error st) st (init-run st)))))

(defn- run-item
  "Deliver one item through the bridge (CONTRACT.md §9.3)."
  [st item]
  (let [{:keys [off?]} (:bridge st)
        wake (fn [st] (-> (deliver-event st [:app/resume]) (assoc-in [:bridge :off?] false)))]
    (cond
      (= item [:spec/hold-c]) (if off?
                                (wake st)
                                (-> (deliver-event st [:power/sleeping]) (assoc-in [:bridge :off?] true)))
      (= :spec/wait (first item)) (let [st (update-in st [:bridge :now] + (second item))
                                        t (:timer (:subs st))]
                                    (if (and t (<= t (get-in st [:bridge :now])))
                                      (deliver-event st [:timer])
                                      st))
      off? (wake st)
      :else (deliver-event st item))))

(defn- read-fields
  "The compared fields of the run's current state, or {:error err}."
  [st screen-fn]
  (if (:error st)
    {:error (:error st)}
    (try (let [lines (screen-fn (:model st))
               off? (get-in st [:bridge :off?])]
           {:screen (if off? "" (first lines))
            :result (if off? "" (second lines))
            :history (count (:session/history (:model st)))})
         (catch Throwable e {:error {:error :app/crash :message (str "screen failed: " (ex-message e))}}))))

(defn- run-case
  "Run a case's keys on `st`. [st' actual]. A run that has stopped in an earlier case is not
  run again; `fresh?` is true for the case that starts the run (an `init` error is its own)."
  [st items fresh? first-error-id screen-fn]
  (if (and (:error st) (not fresh?))
    [st {:error {:error :app/not-run :message (str "not run: app error in " first-error-id)}}]
    (let [st (reduce (fn [st item] (let [st' (run-item st item)] (if (:error st') (reduced st') st')))
                     st items)]
      [st (read-fields st screen-fn)])))

(defn- first-token [keys-str] (first (remove str/blank? (str/split keys-str #"\s+"))))

(defn- ends-with-shift-mr? [keys-str]
  (= ["SHIFT" "MR"] (take-last 2 (remove str/blank? (str/split keys-str #"\s+")))))

(defn- verdict-unit
  "Judge the cases of one unit in order: pending reasons and the :blocked-by rule (§9.5).
  `actuals` is a vector of [case id actual]."
  [file actuals table session?]
  (loop [[[c id actual] & more] actuals, block nil, out []]
    (cond
      (not id) out
      (:skip actual)
      (recur more block
             (conj out (merge {:file file :id id :status :pending :diff {} :stale? false}
                              (:skip actual))))
      :else
      (let [block (if (= "AC" (first-token (:keys c))) nil block)
            reason0 (or (get table id) (when (:pending c) :pending-in-rust))
            j (judge c actual reason0)
            errored? (boolean (:error actual))
            blocked? (and session? block (not errored?) (= :fail (:status j)))
            res (if blocked?
                  {:file file :id id :status :pending :reason :blocked-by :blocker block
                   :diff (:diff j) :stale? false}
                  {:file file :id id :status (:status j) :reason reason0 :diff (:diff j)
                   :stale? (:stale? j)})
            starts? (and session? (nil? block) (not errored?) (= :pending (:status j))
                         (result-only-reasons reason0)
                         (not (ends-with-shift-mr? (:keys c))))]
        (recur more (if starts? id block) (conj out res))))))

(defn- shell-file? [f] (#{"menu.toml" "power.toml"} (str (fs/file-name f))))

(defn- case-id [unit c] (if (:session? unit) (str (:name unit) "/" (:name c)) (:name c)))

(defn- parse-file [f]
  (try (parse-keys-toml (slurp (str f)))
       (catch clojure.lang.ExceptionInfo e
         (throw (ex-info (str f ": " (ex-message e)) (ex-data e))))
       (catch java.io.IOException e
         (throw (ex-info (str "cannot read " f ": " (ex-message e)) {:type :spec/format})))))

(defn- validate-notation! [f unit]
  (doseq [c (:cases unit)]
    (try (notation->items (:keys c))
         (catch clojure.lang.ExceptionInfo e
           (throw (ex-info (str f ": " (case-id unit c) ": " (ex-message e)) {:type :spec/format}))))))

(defn run-spec
  "(run-spec opts) -> `{:cases [{:file f :id id :status st :reason r :diff d :stale? b}]
  :counts {:pass n :fail n :pending n}}`. `opts`: `:files` (default every tests/keys/*.toml,
  sorted), `:pending-file` (default apps/calc/test/spec-pending.edn), `:app` (default
  `plisp.calc.app/calc`), `:screen` (default `plisp.calc.app/screen`). CONTRACT.md §9.3."
  [opts]
  (let [root (core/repo-root)
        default-files (->> (fs/glob (fs/path root "tests" "keys") "*.toml") (map str) sort)
        files (or (seq (:files opts)) default-files)
        shown (fn [f] (str (if (fs/absolute? f) (fs/relativize root f) f)))
        parsed (mapv (fn [f] [f (parse-file f)]) files)
        _ (doseq [[f units] parsed :when (not (shell-file? f)), u units] (validate-notation! f u))
        known (into #{} (for [f (distinct (concat files default-files)) :when (not (shell-file? f))
                              u (if-let [p (some (fn [[pf us]] (when (= pf f) us)) parsed)] p (parse-file f))
                              c (:cases u)]
                          (case-id u c)))
        table (read-pending (or (:pending-file opts) (str (fs/path root "apps" "calc" "test" "spec-pending.edn"))))
        _ (doseq [id (keys table)]
            (when-not (known id)
              (throw (ex-info (str "spec-pending.edn: " id " names no in-scope case") {:type :spec/format}))))
        app-sym (or (:app opts) 'plisp.calc.app/calc)
        screen-sym (or (:screen opts) 'plisp.calc.app/screen)
        app (app-var app-sym "app")
        screen-fn (app-var screen-sym "screen function")
        _ (when-not (map? app) (throw (ex-info (str "app " app-sym " is not a map") {:type :spec/app})))
        cases
        (vec (for [[f units] parsed
                   :let [file (shown f)]
                   u units
                   r (if (shell-file? f)
                       (for [c (:cases u)]
                         {:file file :id (case-id u c) :status :pending :reason :shell-only :diff {} :stale? false})
                       (let [;; a top-level case is one fresh run; a session shares one
                             runs (loop [cs (:cases u), st nil, err-id nil, acc []]
                                    (if (empty? cs)
                                      acc
                                      (let [c (first cs) id (case-id u c)
                                            fresh? (nil? st)
                                            st (or st (new-run app))
                                            st (if (:power-cycle-before c) (power-cycle st) st)
                                            [st' actual] (run-case st (notation->items (:keys c)) fresh? err-id screen-fn)
                                            err-id (or err-id (when (:error st') id))]
                                        (recur (rest cs) (when (:session? u) st') err-id
                                               (conj acc [c id actual])))))]
                         (verdict-unit file runs table (:session? u))))]
               r))
        counts (frequencies (map :status cases))]
    {:cases cases
     :counts {:pass (get counts :pass 0) :fail (get counts :fail 0) :pending (get counts :pending 0)}}))

;; ------------------------------------------------------------------ report

(defn- case-lines [verbose? {:keys [file id status reason blocker diff stale?]}]
  (when (or verbose? (not= :pass status) stale?)
    (cons (str (str/upper-case (name status)) " " file " " id
               (when reason (str " " (name reason) (when blocker (str " (" blocker ")"))))
               (when (and blocker (seq diff)) ", hidden diff:")
               (when (and stale? (= :pass status)) " stale"))
          (when (#{:fail :pending} status)
            (for [[field {:keys [expected actual]}] diff]
              (str "  " (name field) " expected " (pr-str expected) " actual " (pr-str actual)))))))

(defn report
  "(report result [verbose?]) -> string (CONTRACT.md §9.6). Also gives per-file counts."
  ([result] (report result false))
  ([{:keys [cases counts]} verbose?]
   (let [by-file (group-by :file cases)
         tally (fn [cs] (let [f (frequencies (map :status cs))]
                          (format "%d pass, %d fail, %d pending" (get f :pass 0) (get f :fail 0) (get f :pending 0))))
         reasons (->> cases (filter #(= :pending (:status %))) (map :reason) frequencies (sort-by (comp name key)))]
     (str/join "\n"
               (concat (mapcat #(case-lines verbose? %) cases)
                       (for [f (distinct (map :file cases))] (str f ": " (tally (by-file f))))
                       [(str "pending by reason: "
                             (if (seq reasons)
                               (str/join ", " (map (fn [[r n]] (str (name r) " " n)) reasons))
                               "none"))
                        (format "ap:spec: %d pass, %d fail, %d pending (%d cases, %d stale)"
                                (:pass counts) (:fail counts) (:pending counts) (count cases)
                                (count (filter :stale? cases)))])))))

(defn -main
  "ap:spec [--verbose] [file.toml ...]. Returns the exit code (CONTRACT.md §9.6); does not call
  System/exit."
  [& args]
  (let [flags (filter #(str/starts-with? % "--") args)
        files (remove #(str/starts-with? % "--") args)]
    (if (seq (remove #{"--verbose"} flags))
      (do (println "usage: ap:spec [--verbose] [file.toml ...]") 2)
      (try (let [r (run-spec {:files files})]
             (println (report r (boolean (seq flags))))
             (if (pos? (get-in r [:counts :fail])) 1 0))
           (catch clojure.lang.ExceptionInfo e
             (if (#{:spec/format :spec/shell-only :spec/app} (:type (ex-data e)))
               (do (println (str "ap:spec: " (ex-message e))) 2)
               (throw e)))))))
