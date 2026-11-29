(ns plisp.runner.lint
  "The required-functions list and the subset lint (apps/runner/CONTRACT.md §7;
  docs/integration-contracts/rt-ap-contract.md §2, §4).

  `required-functions` reads app sources with edamame (bundled in bb; no clj-kondo) and walks
  each form with the file's `ns` form in scope. A symbol resolves, in this order, to: a special
  form (bare symbol); a local (dropped); a `:refer`red var; a var the namespace defines itself
  (dropped); a public `clojure.core` var (bb's `clojure.core`), unless `:refer-clojure :exclude`d.
  A qualified symbol resolves through the `:as` aliases. Anything that lands in a `plisp.*`
  namespace, or in a namespace the sources define, is dropped.

  Locals are tracked through let/loop/when-let/if-let/when-some/if-some/when-first/with-open/
  dotimes/doseq/for (with :let), fn/fn*/defn/defn-/defmacro/defmethod params (all arities,
  named fns), letfn, as->, catch, and destructuring (vectors with & and :as; maps with :keys/:strs/:syms,
  qualified :ns/keys, :as and :or). `binding` names are vars, not locals. `case` constants,
  `quote`d forms, `comment` bodies and the body of `ns` are not walked.

  Not handled (a symbol there may be listed wrongly, or missed):
  - macros other than the clojure.core ones named above are walked as ordinary calls, so a
    local a macro introduces (e.g. a user macro, or reify/deftype/defrecord/proxy method
    params, extend-type, defprotocol) may be listed as a core var of the same name, and the
    macro's internal expansion is not listed;
  - in particular, vars used only inside the expansion of plisp.app/defapp (merge, hash-map,
    ...) are not listed: defapp is WS-PL's macro, and its expansion is WS-PL's concern;
  - syntax-quote is read as its expansion (clojure.core/seq, concat, list, ...), which is what
    bb would run, so those vars are listed;
  - interop is listed as written, so the subset lint sees it (rt-ap-contract.md §3):
    `.toUpperCase`, `String.`, a class name (`Math`, `String`, `java.util.Date`, a `catch`
    class), and a qualified symbol whose namespace is not an alias (`Math/abs`). A class is
    recognised by its capital first letter or its dotted lower-case package, so a capitalised
    var from `:refer :all` would be listed as interop;
  - the arity lint (`arity-hits`) is a syntactic check on the resolved head of a call. It does not
    see indirection: `(def m map) (m inc)`, `(apply map f)` and `(partial map f)` are missed. A
    threaded child gets one more argument than it shows, so `(->> xs (map f))` is legal and
    `(->> odd? (filter))` and `(-> inc (map))` are hits; `doto` counts as a threading macro;
  - other unqualified symbols that resolve to nothing (a typo, `:refer :all`, `:use`) are
    dropped;
  - `:refer-clojure :rename`, `:require-macros`, reader conditionals other than :clj, and
    `require`/`alias` called at run time.")

(require '[clojure.java.io :as io]
         '[clojure.string :as str]
         '[edamame.core :as e])

(def ^:private special-forms
  "Clojure's special forms. Listed bare. `catch` and `finally` are part of `try`, not forms of
  their own, so they are not listed."
  '#{if do let* fn* loop* recur quote def letfn* try throw var new . set!
     monitor-enter monitor-exit case* deftype* reify* import*})

(def ^:private core-publics
  "Public vars of bb's clojure.core, by name."
  (set (keys (ns-publics 'clojure.core))))

;; ---------------------------------------------------------------- reading

(defn- source-files
  "Every .clj and .cljc file under `dirs`, sorted by path."
  [dirs]
  (->> dirs
       (mapcat #(file-seq (io/file %)))
       (filter #(and (.isFile %) (re-find #"\.cljc?$" (.getName %))))
       (sort-by str)))

(defn- read-forms
  "All top-level forms of `file`, read as bb's reader would (:clj branch of reader
  conditionals; auto-resolved keywords and tagged literals become plain data)."
  [file]
  (e/parse-string-all (slurp file)
                      {:all true :read-cond :allow :features #{:clj}
                       :auto-resolve (constantly 'plisp.lint.autoresolved)
                       :readers (constantly identity)}))

;; ---------------------------------------------------------------- the ns form

(defn- libspecs
  "Flatten a :require clause into [lib & opts] vectors, expanding prefix lists\n  (`(clojure set)`, `[clojure [string :as s]]`)."
  [specs]
  (mapcat (fn [s]
            (cond (symbol? s) [[s]]
                  (and (vector? s) (or (= 1 (count s)) (keyword? (second s)))) [s]
                  (sequential? s) (let [[prefix & subs] s]
                             (for [sub subs
                                   :let [[lib & opts] (if (vector? sub) sub [sub])]]
                               (into [(symbol (str prefix "." lib))] opts)))
                  :else []))
          specs))

(defn- require-info
  "{:aliases {alias lib} :refers {sym lib/sym}} from a :require clause."
  [specs]
  (reduce (fn [acc [lib & opts]]
            (let [{as :as as-alias :as-alias refer :refer} (apply hash-map opts)
                  alias (or as as-alias)]
              (cond-> acc
                alias (assoc-in [:aliases alias] lib)
                (sequential? refer)
                (update :refers merge (zipmap refer (map #(symbol (str lib) (name %)) refer))))))
          {:aliases {} :refers {}}
          (libspecs specs)))

(defn- ns-info
  "{:ns sym :aliases {} :refers {} :exclude #{}} from an `(ns ...)` form, or for `user`."
  [form]
  (let [[_ ns-sym & clauses] (when (and (seq? form) (= 'ns (first form))) form)
        clauses (filter seq? clauses)
        clause (fn [k] (mapcat rest (filter #(= k (first %)) clauses)))
        excl (:exclude (apply hash-map (clause :refer-clojure)))]
    (merge {:ns (or ns-sym 'user) :exclude (set excl)}
           (require-info (clause :require)))))

(defn- defined-names
  "Names the top-level `def...` forms in `forms` define (def, defn, defapp, ...), plus every
  name in a `declare`."
  [forms]
  (set (mapcat (fn [f]
                 (when (and (seq? f) (symbol? (first f)) (symbol? (second f)))
                   (cond (= 'declare (first f)) (filter symbol? (rest f))
                         (str/starts-with? (name (first f)) "def") [(second f)])))
               forms)))

;; ---------------------------------------------------------------- resolution

(defn- interop?
  "True for an unqualified symbol that can only be Java interop: `.method`, `Class.`, or a
  class name (`String`, `java.util.Date`). rt-ap-contract.md §3 forbids interop, so the
  subset lint must see it."
  [s]
  (let [n (name s)]
    (boolean (and (not= "." n) (not= ".." n)
                  (or (str/starts-with? n ".") (str/ends-with? n ".")
                      (re-find #"^[A-Z]" n) (re-find #"^[a-z][\w$]*(\.[\w$]+)+$" n))))))

(defn- resolve-sym
  "The var or special form `s` names in `env`, or nil (a local, an own var, unknown)."
  [{:keys [info locals own]} s]
  (let [{:keys [aliases refers exclude ns]} info
        sns (namespace s)]
    (cond sns (symbol (str (get aliases (symbol sns) sns)) (name s))
          (special-forms s) s
          (locals s) nil
          (refers s) (refers s)
          (own s) (symbol (str ns) (name s))
          (and (core-publics s) (not (exclude s))) (symbol "clojure.core" (name s))
          (interop? s) s
          :else nil)))

;; ---------------------------------------------------------------- destructuring

(declare analyze binding-syms)

(defn- map-binding-syms
  "Locals a map binding form introduces, and the expressions it evaluates (`:or` defaults,
  lookup keys)."
  [m]
  (reduce-kv
   (fn [acc k v]
     (cond (and (keyword? k) (#{"keys" "strs" "syms"} (name k)))
           (update acc :locals into (map #(symbol (name %)) v))
           (= :as k) (update acc :locals conj v)
           (= :or k) (update acc :exprs into (vals v))
           :else (let [{:keys [locals exprs]} (binding-syms k)]
                   (-> acc (update :locals into locals)
                       (update :exprs into (cons v exprs))))))
   {:locals #{} :exprs []}
   m))

(defn- binding-syms
  "{:locals #{sym} :exprs [form]} for a destructuring binding form."
  [b]
  (cond (symbol? b) {:locals #{b} :exprs []}
        (vector? b) (reduce (fn [acc x]
                              (let [r (binding-syms x)]
                                (-> acc (update :locals into (:locals r))
                                    (update :exprs into (:exprs r)))))
                            {:locals #{} :exprs []}
                            (remove #{'& :as} b))
        (map? b) (map-binding-syms b)
        :else {:locals #{} :exprs []}))

(defn- bind
  "env with the locals of binding form `b` added."
  [env b]
  (update env :locals into (:locals (binding-syms b))))

(defn- analyze-all
  "Union of `analyze` over `forms` in `env`."
  [env forms]
  (reduce #(into %1 (analyze env %2)) #{} forms))

;; ---------------------------------------------------------------- binding forms

(defn- analyze-bindings
  "[syms env'] for a let-style binding vector, bound left to right. In `for`/`doseq`
  vectors, :let, :when and :while are handled."
  [env bvec]
  (reduce (fn [[syms env] [b init]]
            (case b
              :let (let [[s env'] (analyze-bindings env init)] [(into syms s) env'])
              (:when :while) [(into syms (analyze env init)) env]
              [(-> syms (into (analyze env init))
                   (into (analyze-all (bind env b) (:exprs (binding-syms b)))))
               (bind env b)]))
          [#{} env]
          (partition 2 bvec)))

(defn- analyze-let
  "(let [bindings] body...) and the other let-shaped forms."
  [env [bvec & body]]
  (let [[syms env'] (analyze-bindings env (if (vector? bvec) bvec []))]
    (into syms (analyze-all env' body))))

(defn- analyze-arity
  "One fn arity: ([params] body...)."
  [env [params & body]]
  (let [env' (reduce bind env (remove #{'&} params))]
    (into (analyze-all env' (mapcat #(:exprs (binding-syms %)) params))
          (analyze-all env' body))))

(defn- analyze-fn-tail
  "The arities of a fn after its name: [params] body..., or ([params] body...)+."
  [env tail]
  (if (vector? (first tail))
    (analyze-arity env tail)
    (reduce #(into %1 (analyze-arity env %2)) #{} (filter seq? tail))))

(defn- analyze-fn
  "(fn name? arities...) and (fn* ...)."
  [env args]
  (if (symbol? (first args))
    (analyze-fn-tail (bind env (first args)) (rest args))
    (analyze-fn-tail env args)))

(defn- analyze-defn
  "(defn name doc? attr-map? arities...)."
  [env [_name & more]]
  (analyze-fn-tail env (drop-while #(or (string? %) (map? %)) more)))

(defn- analyze-letfn
  "(letfn [(f [x] ...) ...] body...): every name is in scope in every fn."
  [env [specs & body]]
  (let [env' (reduce bind env (map first specs))]
    (into (reduce #(into %1 (analyze-fn-tail env' (rest %2))) #{} specs)
          (analyze-all env' body))))

(defn- analyze-case
  "(case e test result ... default?): tests are constants and are not walked."
  [env [e & clauses]]
  (into (analyze env e)
        (analyze-all env (concat (map second (partition 2 clauses))
                                 (when (odd? (count clauses)) [(last clauses)])))))

(defn- analyze-try
  "(try body... (catch Class e body...)... (finally body...))."
  [env body]
  (reduce (fn [syms f]
            (let [hd (when (seq? f) (first f))]
              (into syms
                    (case hd
                      catch (let [[_ class e & cbody] f]
                              (into (analyze env class) (analyze-all (bind env e) cbody)))
                      finally (analyze-all env (rest f))
                      (analyze env f)))))
          #{} body))

;; ---------------------------------------------------------------- the arity lint

(def ^:dynamic *arity-hits*
  "nil, or an atom collecting {:file :form} for each transducer-arity call the walk meets."
  nil)

(def ^:dynamic *file* nil)

(def ^:private transducer-arity-fns
  "clojure.core fns whose transducer arity p'lisp lacks (docs/DIVERGENCES.md row 50), with
  the argument count that IS the transducer call (`:any`: every call is a hit)."
  {'clojure.core/map 1 'clojure.core/filter 1 'clojure.core/remove 1 'clojure.core/keep 1
   'clojure.core/take 1 'clojure.core/drop 1 'clojure.core/mapcat 1
   'clojure.core/partition-all 1 'clojure.core/map-indexed 1 'clojure.core/keep-indexed 1
   'clojure.core/take-while 1 'clojure.core/drop-while 1 'clojure.core/interpose 1
   'clojure.core/partition-by 1 'clojure.core/take-nth 1 'clojure.core/random-sample 1
   'clojure.core/replace 1 'clojure.core/halt-when 1 'clojure.core/completing 1
   'clojure.core/dedupe 0 'clojure.core/distinct 0
   ;; transducer consumers: flagged in any arity (the device has none)
   'clojure.core/sequence :any 'clojure.core/transduce :any 'clojure.core/eduction :any})

(def ^:private threading
  "Threading macros: the forms after the first are called with one more argument."
  '#{clojure.core/-> clojure.core/->> clojure.core/some-> clojure.core/some->>
     clojure.core/cond-> clojure.core/cond->> clojure.core/doto})

(defn- note-hit! [form]
  (when *arity-hits*
    (swap! *arity-hits* conj {:file (some-> *file* str) :form form})))

(defn- check-arity!
  "Record `form` when it calls a transducer arity. `hd` is the resolved head."
  [hd [_ & args :as form] extra]
  (let [want (get transducer-arity-fns hd)]
    (when (and want (or (= :any want) (= want (+ extra (count args)))))
      (note-hit! form))))

;; ---------------------------------------------------------------- the walker

(def ^:private let-like
  "Forms whose first argument is a let-style binding vector."
  '#{let* clojure.core/let loop* clojure.core/loop clojure.core/when-let clojure.core/if-let
     clojure.core/when-some clojure.core/if-some clojure.core/when-first
     clojure.core/with-open clojure.core/dotimes clojure.core/doseq clojure.core/for})

(defn- analyze-call
  "Vars used by the list `form` whose head resolves to `hd` (nil when unknown or local)."
  [env hd [_ & args :as form]]
  (let [used (fn [syms] (cond-> syms hd (conj hd)))
        threaded? (:thread-child env)
        env (dissoc env :thread-child)]
    (check-arity! hd form (if threaded? 1 0))
    (cond
      (threading hd)
      (let [cond? ('#{clojure.core/cond-> clojure.core/cond->>} hd)
            [x & forms] args
            child (fn [f] (if (seq? f)
                            (analyze (assoc env :thread-child true) f)
                            (do (when-let [r (and (symbol? f) (resolve-sym env f))]
                                  (when (= 1 (get transducer-arity-fns r)) (note-hit! f)))
                                (analyze env f))))]
        (used (into (analyze env x)
                    (mapcat (fn [[a b]] (if cond? (into (analyze env a) (child b)) (child a))))
                    (if cond? (partition 2 forms) (map vector forms)))))
      (= 'quote hd) #{'quote}
      (= 'var hd) (used (set (keep #(resolve-sym env %) (filter symbol? args))))
      (let-like hd) (used (analyze-let env args))
      ('#{fn* clojure.core/fn} hd) (used (analyze-fn env args))
      ('#{clojure.core/defn clojure.core/defn- clojure.core/defmacro} hd)
      (used (analyze-defn env args))
      (= 'def hd) (used (analyze-all env (if (= 3 (count args)) (drop 2 args) (rest args))))
      (= 'clojure.core/defmethod hd) (let [[mm dispatch & tail] args]
                                       (used (-> (analyze env mm) (into (analyze env dispatch))
                                                 (into (analyze-fn env tail)))))
      (= 'clojure.core/letfn hd) (used (analyze-letfn env args))
      (= 'clojure.core/case hd) (used (analyze-case env args))
      (= 'try hd) (used (analyze-try env args))
      (= 'clojure.core/as-> hd) (let [[x nm & forms] args]
                                  (used (into (analyze env x) (analyze-all (bind env nm) forms))))
      ('#{clojure.core/ns clojure.core/comment} hd) (used #{})
      :else (used (analyze-all env (if (symbol? (first form)) args form))))))

(defn analyze
  "Set of vars and special forms that `form` uses, in `env`
  ({:info ns-info :locals #{} :own #{names defined in this ns}})."
  [env form]
  (cond (symbol? form) (if-let [r (resolve-sym env form)]
                         (do (when (= 'clojure.core/cat r) (note-hit! form)) #{r})
                         #{})
        (seq? form) (if (seq form)
                      (analyze-call env (when (symbol? (first form)) (resolve-sym env (first form)))
                                    form)
                      #{})
        (map? form) (analyze-all env (concat (keys form) (vals form)))
        (coll? form) (analyze-all env form)
        :else #{}))

;; ---------------------------------------------------------------- the API

(defn- analyze-file
  "{:ns sym :used #{sym}} for one source file."
  [file]
  (let [forms (read-forms file)
        info (ns-info (first forms))
        env {:info info :locals #{} :own (defined-names forms)}]
    (binding [*file* file]
      {:ns (:ns info) :used (analyze-all env forms)})))

(defn- app-sym?
  "True when `s` names a var in a plisp.* namespace or one of `own-nses`."
  [own-nses s]
  (when-let [n (namespace s)]
    (or (str/starts-with? n "plisp.") (own-nses (symbol n)))))

(defn required-functions
  "Sorted vector of fully qualified vars (and bare special forms) used by the .clj files
  under `dirs`."
  [dirs]
  (let [results (map analyze-file (source-files dirs))
        own-nses (set (map :ns results))]
    (->> (mapcat :used results)
         (remove #(app-sym? own-nses %))
         distinct
         (sort-by str)
         vec)))

(defn arity-hits
  "Vector of {:file :form} for each call of a transducer arity (one-argument map, filter,
  remove, keep, take, drop, mapcat, partition-all, map-indexed, keep-indexed, take-while,
  drop-while, interpose; zero-argument dedupe, distinct; the var `cat`) in the .clj files
  under `dirs`. p'lisp has no transducers (docs/DIVERGENCES.md row 50). A threaded call,
  `(->> xs (map f))`, is not a hit."
  [dirs]
  (let [hits (atom [])]
    (binding [*arity-hits* hits]
      (doseq [f (source-files dirs)] (analyze-file f)))
    @hits))

(defn subset-lint
  "{:missing [syms] :warn? bool}. `supported` nil means WS-RT's list is absent."
  [required supported]
  (if (nil? supported)
    {:missing [] :warn? true}
    {:missing (vec (remove (set supported) required)) :warn? false}))

(declare app-src-dirs)

(defn arity-lint!
  "Run `arity-hits` over apps/*/src (apps/runner excluded); print each hit with its file and
  form. Returns the number of hits (the gate fails when it is not 0)."
  []
  (let [dirs (app-src-dirs)
        _ (when (empty? dirs)
            (println "arity lint: no apps/*/src directory found: that is a failure"))
        hits (arity-hits dirs)]
    (doseq [{:keys [file form]} hits]
      (println (str "arity lint: " file ": transducer arity (p'lisp has none): " (pr-str form))))
    (println (str "arity lint: " (count hits) " hit(s) in " (count dirs) " apps/*/src dirs"))
    (if (empty? dirs) 1 (count hits))))

(defn- repo-root
  "The repo root, as a File: five directories above this file's own directory
  (apps/runner/src/plisp/runner/lint.clj); the cwd if the file is not a resource."
  []
  (if-let [r (io/resource "plisp/runner/lint.clj")]
    (nth (iterate #(.getParentFile %) (io/file (.getPath r))) 6)
    (io/file ".")))

(defn- required-file [] (io/file (repo-root) "apps/runner/functions/required.edn"))

(defn- app-src-dirs
  "apps/*/src under the repo root (not the cwd), apps/runner excluded, sorted."
  []
  (->> (.listFiles (io/file (repo-root) "apps"))
       (remove #(= "runner" (.getName %)))
       (map #(io/file % "src"))
       (filter #(.isDirectory %))
       (map str)
       sort))

(defn- edn-text
  "{:vars [...]} with one symbol per line, for readable diffs."
  [vars]
  (if (empty? vars)
    "{:vars []}\n"
    (str "{:vars [" (str/join "\n        " (map pr-str vars)) "]}\n")))

(defn -main
  "ap:required: write apps/runner/functions/required.edn from apps/*/src. Returns the exit code."
  [& _]
  (let [vars (required-functions (app-src-dirs))]
    (io/make-parents (required-file))
    (spit (required-file) (edn-text vars))
    (println (str "ap:required: " (count vars) " vars -> " (required-file)))
    0))
