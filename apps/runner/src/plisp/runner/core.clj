(ns plisp.runner.core
  "The bb app runner: drives a defapp map from a transcript (apps/runner/CONTRACT.md)."
  (:require [babashka.classpath :as cp]
            [babashka.fs :as fs]
            [babashka.process :as proc]
            [clojure.edn :as edn]
            [clojure.java.io :as io]
            [clojure.pprint :as pp]
            [clojure.string :as str]
            [plisp.runner.checks :as checks]
            [plisp.runner.lint :as lint]
            [plisp.runner.store :as store]))

(def default-cx
  "The default cx (CONTRACT.md §3). A transcript's :cx is merged over it."
  {:now 0 :wall nil :wall-gap? false :saved {}
   :screen {:w 128 :h 64 :depth 1 :layout :tiny}
   :caps {} :prefs {} :device {}
   :power {:source :usb :charging? false :level nil}
   :sound {:volume 50 :output :speaker}
   :services 4})

(defn- format-error
  "Throw a :transcript/format ex-info."
  [msg data]
  (throw (ex-info msg (assoc data :type :transcript/format))))

(defn- check-caps!
  "A :cx whose :caps is not a map is a format error (CADR-0049 rule 3)."
  [cx where]
  (when (and (map? cx) (contains? cx :caps) (not (map? (:caps cx))))
    (format-error (str where ":cx :caps is not a map") {})))

(defn- validate-step!
  "Check one step: exactly one of :init :event :alarm (and :evict with the store double on),
  map :expect and :cx; the store double's step keys only with the double on (CONTRACT.md
  §10.1)."
  [store? i step]
  (let [kinds (if store? [:init :event :alarm :evict] [:init :event :alarm])]
    (when-not (and (map? step) (= 1 (count (filter #(contains? step %) kinds))))
      (format-error (str "step " i ": needs exactly one of " (str/join ", " kinds)) {:step i})))
  (when-not store?
    (doseq [k [:evict :store :expect-store] :when (contains? step k)]
      (format-error (str "step " i ": " k " needs a top-level :store (the store double)") {:step i})))
  (doseq [k [:expect :cx :expect-eval :expect-store :store :evict]
          :when (and (contains? step k) (not (map? (get step k))))]
    (format-error (str "step " i ": " k " is not a map") {:step i}))
  (when (and (contains? (:store step) :refuse)
             (not (or (boolean? (:refuse (:store step))) (keyword? (:refuse (:store step))))))
    (format-error (str "step " i ": :store :refuse is not true, false or a keyword") {:step i}))
  (when (and store? (contains? (:cx step) :saved))
    (format-error (str "step " i ": :cx :saved with the store double (it gives :saved)") {:step i}))
  (check-caps! (:cx step) (str "step " i ": ")))

(defn- validate-order!
  "An :event step needs an earlier :init step, even after an :alarm step. With the store
  double on, it needs a live model: an :evict or :alarm step ends it (CONTRACT.md §10.1)."
  [store? steps]
  (loop [[s & more] steps, i 0, live? false]
    (when s
      (when (and (contains? s :event) (not live?))
        (format-error (str "step " i (if store?
                                       ": :event with no live model (an :init step first)"
                                       ": :event before any :init"))
                      {:step i}))
      (recur more (inc i) (cond (contains? s :init) true
                                (and store? (or (contains? s :alarm) (contains? s :evict))) false
                                :else live?)))))

(defn- validate-top!
  "Check the top-level keys of a transcript."
  [t]
  (when-not (map? t) (format-error "transcript is not a map" {}))
  (when-not (or (map? (:app t)) (qualified-symbol? (:app t)))
    (format-error "transcript :app is not a qualified symbol (or an app map)" {}))
  (when-not (and (vector? (:paths t)) (every? string? (:paths t)))
    (format-error "transcript :paths is not a vector of strings" {}))
  (when-not (and (vector? (:steps t)) (seq (:steps t)))
    (format-error "transcript has no :steps vector" {}))
  (when (and (contains? t :cx) (not (map? (:cx t)))) (format-error ":cx is not a map" {}))
  (check-caps! (:cx t) "")
  (when (and (contains? t :eval) (not (#{:manual :oracle} (:eval t))))
    (format-error ":eval is not :manual or :oracle" {}))
  (when (and (not= :oracle (:eval t)) (some #(contains? % :expect-eval) (filter map? (:steps t))))
    (format-error ":expect-eval needs :eval :oracle" {}))
  (when (and (contains? t :timeout-ms) (not (pos-int? (:timeout-ms t))))
    (format-error ":timeout-ms is not a positive integer" {}))
  (when (and (contains? t :store) (not (map? (:store t))))
    (format-error ":store is not a map" {}))
  (when (and (contains? t :store) (contains? (:cx t) :saved))
    (format-error ":cx :saved with the store double (it gives :saved)" {})))

(defn- validate!
  "Throw :transcript/format unless t is a well-formed transcript (CONTRACT.md §2)."
  [t]
  (validate-top! t)
  (let [store? (contains? t :store)]
    (doseq [[i s] (map-indexed vector (:steps t))] (validate-step! store? i s))
    (validate-order! store? (:steps t)))
  t)

(defn- read-one-map
  "Read exactly one EDN form from text; anything after it is an error."
  [text]
  (with-open [r (java.io.PushbackReader. (java.io.StringReader. text))]
    (let [t (edn/read {:eof ::eof} r)]
      (when (= ::eof t) (throw (ex-info "empty file" {})))
      (when (not= ::eof (edn/read {:eof ::eof} r))
        (throw (ex-info "text after the transcript map" {})))
      t)))

(defn read-transcript
  "Read and validate one transcript file (CONTRACT.md §2, §7)."
  [file]
  (let [t (try (read-one-map (slurp file))
               (catch Exception e
                 (format-error (str "cannot read " file ": " (ex-message e)) {:file file})))]
    (validate! t)))

(defn- error-result
  "An app-error actual value."
  [kind msg]
  {:error kind :message (str msg)})

(defn- missing-ns
  "The namespace a 'Could not locate/find' error names, as a dotted string, or nil."
  [ex]
  (loop [e ex]
    (when e
      (if-let [[_ n] (re-find #"(?i)could not (?:find namespace|locate)[: ]+([\w./-]+?)(?:\.bb|\.clj|\.cljc|__init|,|\.\s|\.$|\s|$)"
                              (str (ex-message e)))]
        (str/replace n "/" ".")
        (recur (ex-cause e))))))

(defn- own-package?
  "True when ns-name is the app's namespace or inside its plisp.<project> package."
  [app ns-name]
  (let [pkg (fn [s] (str/join "." (take 2 (str/split (str/replace s "_" "-") #"\."))))
        app-ns (namespace app)]
    (or (= (str/replace ns-name "_" "-") app-ns) (= (pkg ns-name) (pkg app-ns)))))

(defn- missing-ref?
  "True when ex is a missing plisp.* namespace that is not the app's own (CONTRACT.md §4)."
  [app ex]
  (let [n (missing-ns ex)]
    (boolean (and n (str/starts-with? n "plisp.") (not (own-package? app n))))))

(declare repo-root)

(defn- classpath-dirs
  "Directories added to the classpath: :paths, the doubles, plisp-ref/src if present."
  [paths]
  (let [root (repo-root)
        abs  (fn [p] (str (.resolve (fs/path root) (str p))))]
    (map abs (concat paths ["apps/runner/doubles"]
                     (when (fs/directory? (abs "plisp-ref/src")) ["plisp-ref/src"])))))

(defn- resolve-app
  "Add the classpath, require the app's namespace, deref its var. Returns {:app m} or {:error e}."
  [{:keys [app paths]}]
  (try
    (doseq [p (classpath-dirs paths)] (cp/add-classpath p))
    (require (symbol (namespace app)))
    (let [v (some-> (resolve app) deref)]
      (if (map? v)
        {:app v}
        {:error (error-result :load/failed (str app " does not resolve to a map"))}))
    (catch Throwable e
      {:error (error-result (if (missing-ref? app e) :load/missing-ref :load/failed)
                            (ex-message e))})))

(defn- run-with-timeout
  "Run thunk on a daemon thread; {:ok v}, {:thrown e} or {:hung true} after ms."
  [thunk ms]
  (let [p (promise)
        th (doto (Thread. ^Runnable (fn []
                                      (deliver p (try {:ok (thunk)}
                                                      (catch Throwable e {:thrown e})))))
             (.setDaemon true)
             (.start))
        r  (deref p ms ::timeout)]
    (if (= r ::timeout) {:hung true} r)))

(defn- load-app
  "Resolve the app under the timeout. {:app map} or {:error {...}} (CONTRACT.md §4)."
  [{:keys [app timeout-ms] :as t}]
  (if (map? app)
    {:app app}
    (let [ms (or timeout-ms 2000)
          r  (run-with-timeout #(resolve-app t) ms)]
      (cond (:hung r) {:error (error-result :app/hung (str "loading " app " ran past " ms " ms"))}
            (:thrown r) {:error (error-result :load/failed (ex-message (:thrown r)))}
            :else (:ok r)))))

(defn- pair-ok?
  "True when r is a 2-vector whose second item is a vector."
  [r]
  (and (vector? r) (= 2 (count r)) (vector? (second r))))

(defn- call-handler
  "Call (f) and check its return is a [x effects] pair. Throws ::bad-return."
  [what r]
  (if (pair-ok? r)
    r
    (throw (ex-info (str what " did not return [x effects]: "
                 (binding [*print-length* 20 *print-level* 5] (pr-str r)))
            {::bad-return true}))))

(defn- realize!
  "Fully realize x by printing it to a null writer; returns x. Lazy work counts toward the timeout."
  [x]
  (binding [*out* (java.io.Writer/nullWriter)] (pr x))
  x)

(defn- exec-step
  "Run one step against {:app :cx :model}. Returns {:actual m :model m'}; actual has :error on failure."
  [{:keys [app cx model]} step]
  (realize!
   (let [shown (fn [m] {:subs (if-let [f (:subs app)] (f m) {})
                       :view (when-let [f (:view app)] (f m (:screen cx)))})]
    (cond
      (contains? step :init)
      (let [[m fx] (call-handler "init" ((:init app) cx))]
        (assoc (shown m) :model m :effects fx))
      (contains? step :event)
      (let [[m fx] (call-handler "update" ((:update app) model (:event step) (dissoc cx :saved)))]
        (assoc (shown m) :model m :effects fx))
      :else
      (let [[sv fx] (call-handler "on-alarm" ((:on-alarm app) (:saved cx) cx))]
        {:saved sv :effects fx})))))

(defn- host-check
  "The first host-double error for a realized step result, or nil: effects, then subs, then
  view (CONTRACT.md §4). Runs in the parent, on values that are already realized."
  [app step actual]
  (or (checks/check-effects app (:effects actual))
      (when-not (contains? step :alarm)
        (or (checks/check-subs (:subs actual))
            (when (:view app) (if (map? (:view actual))
                                  (checks/check-calc-view (:view actual))
                                  (checks/check-draw-list (:view actual))))))))

(defn step-outcome
  "Run a step with timeout. Returns {:actual m} or {:actual {:error ..}} plus :model on success."
  [ctx step ms]
  (let [r (run-with-timeout #(exec-step ctx step) ms)]
    (cond
      (:hung r) {:actual (error-result :app/hung (str "handler ran past " ms " ms"))}
      (:thrown r) (let [e (:thrown r)]
                    {:actual (if (::bad-return (ex-data e))
                               (error-result :app/bad-return (ex-message e))
                               (error-result :app/crash (or (ex-message e) (str e))))})
      :else (if-let [e (try (host-check (:app ctx) step (:ok r))
                            (catch Throwable t (error-result :app/crash (str "host check failed: " (ex-message t)))))]
              {:actual (error-result (:error e) (:message e))}
              {:actual (:ok r) :model (get (:ok r) :model (:model ctx))}))))

(defn- compare-step
  "Diff of expected vs actual for each key in the step's :expect."
  [step actual]
  (into {}
        (keep (fn [[k e]]
                (let [a (get actual k)]
                  (when (not= e a) [k {:expected e :actual a}]))))
        (cond-> (:expect step) (contains? (:expect step) :error) (dissoc :message))))

(defn- diff-for
  "The :diff for a step. An unexpected app error always differs."
  [step actual]
  (let [d (compare-step step actual)]
    (if (and (:error actual) (not (contains? (:expect step) :error)))
      (assoc d :error {:expected nil :actual (:error actual)})
      d)))

(defn- skipped
  "Result entry for a step after an app error."
  [i step]
  {:index i :step step :status :skipped})

(def ^:private max-synthetic
  "Most synthetic steps after one transcript step (CONTRACT.md §8.6)."
  16)

(defn- eval-effects
  "Handle `effects` in order with the :eval double. {:dbl d :events [...]} or {:error err}."
  [dbl effects ms]
  (let [handle (requiring-resolve 'plisp.runner.eval/handle)]
    (try (let [[d evs] (reduce (fn [[d evs] e] (let [[d' es] (handle d e {:timeout-ms ms})] [d' (into evs es)]))
                               [dbl []] effects)]
           {:dbl d :events evs})
         (catch clojure.lang.ExceptionInfo e
           (if (= :eval/double (:type (ex-data e)))
             {:error (error-result :eval/double (ex-message e))}
             (throw e))))))

(defn- fail-entry
  "A synthetic entry that ends in the app (or double) error `err`."
  [entry err]
  (assoc entry :actual err :status :fail :diff {:error {:expected nil :actual (:error err)}}))

(defn- store-event?
  "True for the store double's app event `[:store/refused keys reason]` (CONTRACT.md §10.4)."
  [ev]
  (and (vector? ev) (= :store/refused (first ev))))

(defn- store-record
  "`actual` with the store double's record keys (CONTRACT.md §10.9): `:store` and `:carried`
  from `st`, `:notices` and, when refused, `:refused` from the store call result `r`."
  [actual st r]
  (cond-> (assoc actual :store (:store st) :carried (:carried st) :notices (vec (:notices r)))
    (:refused r) (assoc :refused (:refused r))))

(defn- settle*
  "`settle`, with the store double state `st` (nil when it is off) and `first-events`: the
  events delivered first (the store events of the parent, or the held events). Each synthetic
  step's store effects go through `store/handle-call` with no control (CONTRACT.md §10.4,
  §10.9). With `dbl` nil the :eval double is off. Returns settle's map plus :st."
  [{:keys [app cx model]} dbl st first-events effects ms]
  (let [answer (fn [d fx] (if d (eval-effects d fx ms) {:dbl d :events []}))
        r (answer dbl effects)]
    (if (:error r)
      {:dbl dbl :st st :model model :entries [] :events [] :error (:error r)}
      (loop [model model, dbl (:dbl r), st st, queue (into (vec first-events) (:events r))
             entries [], events [], last-actual nil]
        (let [done {:dbl dbl :st st :model model :entries entries :events events :last last-actual}]
          (cond
            (empty? queue) done
            (>= (count entries) max-synthetic)
            (let [err (error-result :eval/double (str "eval loop: more than " max-synthetic " synthetic steps"))]
              (assoc done :entries (conj (pop entries) (fail-entry (peek entries) err)) :error err))
            :else
            (let [ev (first queue)
                  step {:event ev}
                  o (step-outcome {:app app :cx cx :model model} step ms)
                  actual (:actual o)
                  entry {:synthetic (inc (count entries)) :step step :actual actual :status :pass}
                  events' (conj events ev)]
              (if (:error actual)
                (assoc done :entries (conj entries (fail-entry entry actual)) :events events' :error actual
                       :last actual)
                (let [sr (when st (store/handle-call st {:app-id (:id app) :event ev
                                                         :effects (:effects actual) :control nil}))
                      st (if sr (:state sr) st)
                      actual (if sr (store-record actual st sr) actual)
                      entry (assoc entry :actual actual)
                      r (answer dbl (:effects actual))]
                  (if (:error r)
                    (assoc done :st st :entries (conj entries (fail-entry entry (:error r))) :events events'
                           :error (:error r) :last actual)
                    (recur (:model o) (:dbl r) st
                           (-> (vec (:deliver sr)) (into (subvec queue 1)) (into (:events r)))
                           (conj entries entry) events' actual)))))))))))

(defn settle
  "Handle the `:eval/*` effects of a recorded step with the double `dbl`, then deliver the
  answers as synthetic `{:event ev}` steps in order (CONTRACT.md §8.6). `ctx` is
  {:app :cx :model}. Returns {:dbl :model :entries :events :last} where :entries are the
  synthetic step entries (no :index), :events the delivered events, :last the last synthetic
  step's actual; or, when something ends the run, also :error: the error map. When :entries is
  empty the error belongs to the parent step; else the last entry already carries it.
  The hook APR2-T5 adds to the runner; `plisp.runner.spec` uses it too."
  [ctx dbl effects ms]
  (dissoc (settle* ctx dbl nil [] effects ms) :st))

(defn- store-step
  "Run one transcript step with the store double on (CONTRACT.md §10.3-§10.8). `ctx` is
  {:app :cx :model :st :live? :dbl}. Returns {:actual :model :st :live? :dbl :deliver :before}:
  :deliver the store events for the synthetic steps after it, :before the settle result of the
  held events delivered before an `[:app/resume]` step (nil if none). When :before has an
  :error, the step itself did not run (:actual nil)."
  [{:keys [app cx model st live? dbl]} step ms]
  (let [id (:id app)
        control (:store step)
        base {:model model :st st :live? live? :dbl dbl :deliver [] :before nil}]
    (cond
      (contains? step :evict)
      (let [{s :state :keys [notices]} (store/end-model st id control)]
        (assoc base :actual {:store (:store s) :carried (:carried s) :notices notices}
               :model nil :st s :live? false))

      (contains? step :event)
      (let [[st held] (if (= [:app/resume] (:event step)) (store/take-held st) [st []])
            b (when (seq held) (settle* {:app app :cx cx :model model} dbl st held [] ms))
            base (cond-> (assoc base :st st :before b)
                   b (assoc :model (:model b) :st (:st b) :dbl (:dbl b)))]
        (if (:error b)
          (assoc base :actual nil)
          (let [o (step-outcome {:app app :cx cx :model (:model base)} step ms)
                actual (:actual o)]
            (if (:error actual)
              (assoc base :actual actual)
              (let [r (store/handle-call (:st base) {:app-id id :event (:event step)
                                                     :effects (:effects actual) :control control})]
                (assoc base :actual (store-record actual (:state r) r) :model (:model o)
                       :st (:state r) :deliver (:deliver r)))))))

      :else
      (let [e (when live? (store/end-model st id nil))
            st (if e (:state e) st)
            ended (vec (:notices e))
            saved-in (store/saved st app)
            o (step-outcome {:app app :cx (assoc cx :saved saved-in) :model model} step ms)
            actual (:actual o)
            base (assoc base :st st :live? false :model nil)]
        (cond
          (:error actual) (assoc base :actual actual)

          (contains? step :init)
          (let [r (store/handle-call st {:app-id id :event nil :effects (:effects actual) :control control})]
            (assoc base :actual (store-record actual (:state r) (update r :notices #(into ended %)))
                   :model (:model o) :st (:state r) :live? true :deliver (:deliver r)))

          (not (map? (:saved actual)))
          (assoc base :actual (error-result :app/bad-return
                                            (str "on-alarm returned a saved that is not a map: "
                                                 (binding [*print-length* 20 *print-level* 5]
                                                   (pr-str (:saved actual))))))

          :else
          (let [tx (store/alarm-tx saved-in (:saved actual))]
            (if-let [err (checks/check-effects app tx)]
              (assoc base :actual (error-result (:error err) (str "on-alarm saved: " (:message err))))
              (let [r (store/handle-alarm st {:app-id id :saved-in saved-in :saved-out (:saved actual)
                                              :control control})]
                (assoc base :actual (store-record actual (:state r) (update r :notices #(into ended %)))
                       :st (:state r))))))))))

(defn- eval-diff
  "Diff of a step's :expect-eval against the settle result `s`. `:events` are the eval
  answers only (the store double's events are `:expect-store`'s, CONTRACT.md §10.9)."
  [step s]
  (into {}
        (keep (fn [[k e]]
                (let [a (if (= :events k) (vec (remove store-event? (:events s))) (get (:last s) k))]
                  (when (not= e a) [(keyword "eval" (name k)) {:expected e :actual a}]))))
        (:expect-eval step)))

(defn- store-diff
  "Diff of a step's :expect-store against the settle result `s` and the held events delivered
  before it, `before` (CONTRACT.md §10.9)."
  [step s before]
  (into {}
        (keep (fn [[k e]]
                (let [a (case k
                          :events (filterv store-event? (:events s))
                          :before (filterv store-event? before)
                          (get (:last s) k))]
                  (when (not= e a) [(keyword "store" (name k)) {:expected e :actual a}]))))
        (:expect-store step)))

(defn- run-steps
  "Run steps in order, threading cx and model. Stops at the first app error. With
  `:eval :oracle`, a step's `:eval/*` effects are answered by the double and the answers
  delivered as synthetic steps before the next step (CONTRACT.md §8). With a top-level
  `:store`, the store double runs (CONTRACT.md §10): its events come first among the synthetic
  steps after a step, and held events run as `:before` synthetic steps before an
  `[:app/resume]` step."
  [t loaded]
  (let [ms (or (:timeout-ms t) 2000)
        oracle? (= :oracle (:eval t))
        store? (contains? t :store)
        app (:app loaded)]
    (loop [[step & more :as steps] (:steps t), i 0
           cx (merge default-cx (:cx t)), model nil
           dbl (when oracle? ((requiring-resolve 'plisp.runner.eval/new-double)))
           st (when store? (store/new-store (:store t))), live? false, out []]
      (if (empty? steps)
        out
        (let [cx' (merge cx (:cx step))
              o (cond (:error loaded) {:actual (:error loaded) :model model :st st :dbl dbl}
                      store? (store-step {:app app :cx cx' :model model :st st :live? live? :dbl dbl} step ms)
                      :else (assoc (step-outcome {:app app :cx cx' :model model} step ms)
                                   :st st :dbl dbl :deliver []))
              b (:before o)
              before (mapv #(assoc % :index i :before true) (:entries b))
              out (into out before)]
          (if (:error b)
            (into out (map-indexed #(skipped (+ i %1) %2) steps))
            (let [{:keys [actual model]} o
                  s (if (and (not (:error actual))
                             (or (seq (:deliver o)) (and oracle? (seq (:effects actual)))))
                      (settle* {:app app :cx cx' :model model} (:dbl o) (:st o) (:deliver o)
                               (if oracle? (:effects actual) []) ms)
                      {:dbl (:dbl o) :st (:st o) :model model :entries [] :events []})
                  parent-err (when (empty? (:entries s)) (:error s))
                  actual (or parent-err actual)
                  ok? (and (not (:error s)) (not (:error actual)))
                  diff (merge (diff-for step actual)
                              (when (and oracle? (:expect-eval step) ok?) (eval-diff step s))
                              (when (and store? (:expect-store step) (not (:error s)))
                                (store-diff step s (mapv #(get-in % [:step :event]) before))))
                  entry {:index i :step step :actual actual
                         :status (if (empty? diff) :pass :fail)}
                  entry (if (seq diff) (assoc entry :diff diff) entry)
                  out (into (conj out entry) (map #(assoc % :index i)) (:entries s))]
              (if (or (:error actual) (:error s))
                (into out (map-indexed #(skipped (+ i 1 %1) %2) more))
                (recur more (inc i) cx' (:model s) (:dbl s) (:st s) (:live? o) out)))))))))

(defn run-transcript
  "Run a transcript map. Returns {:pass? bool :steps [...]} (CONTRACT.md §7)."
  [t]
  (validate! t)
  (let [steps (run-steps t (load-app t))]
    {:pass? (every? #(not= :fail (:status %)) steps) :steps steps}))

(defn- pp-str
  "pprint x to a string."
  [x]
  (binding [*print-namespace-maps* false] (str/trimr (with-out-str (pp/pprint x)))))

(defn- step-label
  "A step's name in reports: `i`, or `i.n` for a synthetic step."
  [{:keys [index synthetic before]}]
  (cond before (str index ".-" synthetic)
        synthetic (str index "." synthetic)
        :else index))

(defn- report-step
  "Report lines for one failed step."
  [{:keys [diff] :as e}]
  (for [[k {:keys [expected actual]}] diff]
    (str "step " (step-label e) ", " k "\n  expected: " (pp-str expected) "\n  actual:   " (pp-str actual))))

(defn- report-error
  "A line for a step that ended in an app error."
  [{:keys [actual] :as e}]
  (str "step " (step-label e) ", app error " (:error actual) ": " (:message actual)))

(defn report
  "Human-readable report of a run-transcript result (CONTRACT.md §7)."
  [result]
  (let [steps (:steps result)
        fails (filter #(= :fail (:status %)) steps)]
    (str/join "\n"
              (concat [(format "%s: %d steps, %d failed, %d skipped"
                               (if (:pass? result) "PASS" "FAIL") (count steps) (count fails)
                               (count (filter #(= :skipped (:status %)) steps)))]
                      (map report-error (filter #(:error (:actual %)) steps))
                      (mapcat report-step fails)))))

(defn- bless-expect
  "The :expect map for a blessed step: its actual keys (error: kind only)."
  [{:keys [actual]}]
  (if (:error actual)
    {:error (:error actual)}
    (select-keys actual [:model :effects :subs :view :saved :store :carried :refused :notices])))

(defn- events-of
  "The events of synthetic entries."
  [entries]
  (mapv #(get-in % [:step :event]) entries))

(defn- bless-eval
  "The :expect-eval map for a blessed step: the eval answers among its synthetic steps and the
  last one's actual (CONTRACT.md §8.8), or nil when it had no eval answer."
  [entries]
  (let [evs (vec (remove store-event? (events-of entries)))]
    (when (seq evs)
      (assoc (select-keys (:actual (peek entries)) [:model :effects :subs :view]) :events evs))))

(defn- bless-store
  "The :expect-store map for a blessed step: its store events, the held events delivered before
  it and the last synthetic step's actual (CONTRACT.md §10.9), or nil when it had none."
  [before after]
  (let [evs (filterv store-event? (events-of after))
        held (filterv store-event? (events-of before))]
    (when (or (seq evs) (seq held))
      (assoc (select-keys (:actual (peek after))
                          [:model :effects :subs :view :store :carried :refused :notices])
             :events evs :before held))))

(defn- bless!
  "Write t back to file with each run step's :expect set to its actual result."
  [file t result]
  (let [synth (group-by :index (filter :synthetic (:steps result)))
        steps (mapv (fn [s r]
                      (cond (= :skipped (:status r)) s
                            :else (let [s (assoc s :expect (bless-expect r))
                                        es (get synth (:index r))
                                        before (vec (filter :before es))
                                        after (vec (remove :before es))
                                        ee (bless-eval after)
                                        es' (bless-store before after)]
                                    (cond-> (dissoc s :expect-eval :expect-store)
                                      ee (assoc :expect-eval ee)
                                      es' (assoc :expect-store es')))))
                    (:steps t) (remove :synthetic (:steps result)))
        value (assoc t :steps steps)
        text  (str (pp-str value) "\n")]
    (try (when (not= value (read-one-map text)) (throw (ex-info "it reads back differently" {})))
         (catch Exception e
           (throw (ex-info (str "bless: the result is not plain EDN, nothing written ("
                                (ex-message e) ")") {}))))
    (spit file text)))

(defn- run-file
  "Run one file in this process; print the report under `label`; return its exit code (0, 1 or 2)."
  [bless? file label]
  (try
    (let [t (read-transcript file)
          r (run-transcript t)]
      (when bless? (bless! file t r))
      (println (str label ": " (report r)))
      (if (or bless? (:pass? r)) 0 1))
    (catch Exception e
      (println (str label ": " (ex-message e)))
      2)))

(def ^:private result-marker "@@APR1-RESULT")

(defn repo-root
  "The repo root: two levels above apps/runner/src/plisp/runner/core.clj; the cwd if unknown."
  []
  (if-let [r (io/resource "plisp/runner/core.clj")]
    (-> (fs/path (fs/parent (fs/path (fs/file r)))) fs/parent fs/parent fs/parent fs/parent fs/parent str)
    (str (fs/cwd))))

(defn bb-executable
  "The bb executable: $BB if set, else the running interpreter (the current process's command
  path, from ProcessHandle: Linux, macOS and Windows), else \"bb\" from PATH."
  []
  (or (System/getenv "BB")
      (try (let [c (.orElse (.command (.info (java.lang.ProcessHandle/current))) nil)]
             (when (and c (fs/exists? c)) (str c)))
           (catch Throwable _ nil))
      "bb"))

(defn normalize-eol
  "Windows println writes \"\\r\\n\"; turn every \"\\r\\n\" into \"\\n\"."
  [s]
  (str/replace (or s "") "\r\n" "\n"))

(defn- marker-re
  "Regex for the child's own marker line; group 1 is the result code."
  [nonce]
  (re-pattern (str (java.util.regex.Pattern/quote result-marker) " "
                   (java.util.regex.Pattern/quote nonce) " (\\d) [^\r\n]*")))

(defn- child-result
  "The result code from the last marker that carries this run's nonce, or nil."
  [nonce out]
  (some->> (re-seq (marker-re nonce) (normalize-eol out)) last second parse-long))

(defn- strip-marker
  "Remove the child's own marker (nonce match), the newline before it and the one after it.
  Text before it on the same line stays."
  [nonce out]
  (str/replace (normalize-eol out)
               (re-pattern (str "\n?" (.pattern ^java.util.regex.Pattern (marker-re nonce)) "\n?")) ""))

(defn- child-code
  "Normalize a child's exit (CONTRACT.md §2): 0 only if it exits 0 and reports result 0, 2
  stays 2, anything else is 1. Returns [code note-or-nil]."
  [file nonce exit out]
  (cond (and (= 0 exit) (= 0 (child-result nonce out))) [0 nil]
        (= 0 exit) [1 (str file ": child exited 0 without a report line")]
        (= 1 exit) [1 nil]
        (= 2 exit) [2 nil]
        :else [1 (str file ": child exited with code " exit)]))

(defn- new-nonce
  "A random per-run nonce; the app cannot know it (it travels on the child's stdin)."
  []
  (str (java.util.UUID/randomUUID)))

(defn run-isolated
  "Run one transcript file in a fresh bb process in the repo root (CONTRACT.md §2 Isolation).
  `label` is the path shown in reports (default: the file as given). Returns {:exit 0|1|2
  :out s}; a child that fails oddly adds a line naming the file and code."
  ([bless? file] (run-isolated bless? file file))
  ([bless? file label]
   (let [root  (repo-root)
         nonce (new-nonce)]
     (try
       (let [r @(proc/process (concat [(bb-executable) "--config" (str (fs/path root "apps" "bb.edn"))
                                       "ap:run" "--one"]
                                      (when bless? ["--bless"])
                                      ["--label" (str label) (str (fs/absolutize file))])
                              {:in (str nonce "\n") :out :string :err :out :dir root})
             [code note] (child-code label nonce (:exit r) (:out r))]
         {:exit code :out (str (strip-marker nonce (:out r)) (when note (str note "\n")))})
       (catch Exception e
         {:exit 2 :out (str label ": cannot start bb (" (ex-message e) ")\n")})))))

(defn- run-one
  "Child mode: read the nonce from stdin, run the file, print the marker on its own line."
  [bless? file label]
  (let [nonce (str/trim (or (read-line) ""))
        code  (run-file bless? file label)]
    (println (str "\n" result-marker " " nonce " " code " " label))
    (flush)
    code))

;; ------------------------------------------------------------ subset lint

(def supported-file "apps/runner/functions/supported.edn")

(def absent-warning
  "subset lint: WS-RT supported list absent (apps/runner/functions/supported.edn); not checked")

(def no-vars-warning
  "subset lint: WS-RT supported list present but has no :vars (apps/runner/functions/supported.edn); not checked")

(defn- transcript-dirs
  "The :paths source dirs of the readable transcripts in files, as absolute existing dirs."
  [root files]
  (->> files
       (keep #(try (:paths (read-transcript %)) (catch Exception _ nil)))
       (apply concat)
       (map #(str (.resolve (fs/path root) (str %))))
       (filter fs/directory?)
       distinct sort))

(defn lint-run!
  "Subset lint for one run over `files`: print ONE warning (list absent) or the missing vars.
  Never a failure (rt-ap-contract.md Q2 is open). Returns the lint result, or nil on error."
  ([files] (lint-run! files (str (fs/path (repo-root) supported-file))))
  ([files supported-path]
   (try
     (let [required  (lint/required-functions (transcript-dirs (repo-root) files))
           present?  (fs/exists? supported-path)
           supported (when present? (:vars (edn/read-string (slurp supported-path))))
           r         (lint/subset-lint required supported)]
       (cond (and present? (nil? supported)) (println no-vars-warning)
             (:warn? r) (println absent-warning)
             (seq (:missing r))
             (println (str "subset lint: warning, " (count (:missing r))
                           " required var(s) not in the WS-RT supported list: "
                           (str/join " " (:missing r)))))
       (flush)
       r)
     (catch Exception e
       (println (str "subset lint: warning, could not run (" (ex-message e) ")"))
       nil))))

(defn -main
  "ap:run [--bless] <file.edn>... Returns the exit code: CONTRACT.md §1. Each file runs in its
  own bb process; the hidden --one flag runs a file in this process (with --label <shown path>)."
  [& args]
  (let [bless? (some #{"--bless"} args)
        one?   (some #{"--one"} args)
        [label rest-args] (if-let [i (when one? (some->> (map-indexed vector args) (filter #(= "--label" (second %))) ffirst))]
                            [(nth args (inc i) nil) (concat (take i args) (drop (+ i 2) args))]
                            [nil args])
        files  (remove #{"--bless" "--one"} rest-args)]
    (if (empty? files)
      (do (println "usage: ap:run [--bless] <file.edn>...") 2)
      (let [run   (if one?
                    #(run-one bless? % (or label %))
                    (fn [f] (let [{:keys [exit out]} (run-isolated bless? f)]
                              (print out) (flush) exit)))
            codes (mapv run files)]
        (when-not one? (lint-run! files))
        (cond (some #{2} codes) 2 (some #{1} codes) 1 :else 0)))))
