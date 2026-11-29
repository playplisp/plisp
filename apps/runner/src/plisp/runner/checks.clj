(ns plisp.runner.checks
  "Host-double checks: the closed effect set, subscriptions and draw lists
  (apps/runner/CONTRACT.md §4–§6). Each returns nil, or {:error kind :message s}.")

;; ---------------------------------------------------------------- effects

(def ^:private requirement
  "Effect kind -> what the manifest must grant: a :uses keyword, :always,
  :store (key in :store map)."
  (merge {:store/put :store :store/delete :store
          :alarm/set :alarm :alarm/clear :alarm
          :badge/set :badge :badge/clear :badge
          :link/send :link
          :eval/start :eval :eval/cancel :eval :eval/set-vars :eval
          :clock/set-wall :clock/set
          :log :always}
         (zipmap [:sfx :chip/note :chip/off :chip/song :chip/wave! :sound/play :sound/stop] (repeat :sound))
         (zipmap [:app/launch :app/return :app/end :prefs/set :power/off :input/overlay] (repeat :system))))

(def ^:private link-cap 512)

(defn- err [kind message & {:as extra}]
  (merge {:error kind :message message} extra))

(defn- byte-size
  "UTF-8 byte length of `(pr-str v)`."
  [v]
  (count (.getBytes ^String (pr-str v) "UTF-8")))

(defn- uses-set
  "`:uses` of `manifest` as a set, whatever collection it is (nil is empty)."
  [manifest]
  (let [u (when (map? manifest) (:uses manifest))]
    (if (coll? u) (set u) #{})))

(def ^:private arity
  "Effect kind -> required argument count."
  {:store/put 2 :store/delete 1 :link/send 1})

(defn- allowed?
  "True when `manifest` grants effect `kind` (with first argument `k` for store effects)."
  [manifest kind k]
  (let [need (requirement kind)]
    (case need
      :always true
      :store (let [st (:store manifest)] (and (map? st) (pos-int? (get st k))))
      (contains? (uses-set manifest) need))))

(defn- effect-limit
  "A :effect/limit error for effect `e` of `kind`, or nil."
  [manifest [kind k v :as e]]
  (case kind
    :store/put (let [cap (get (:store manifest) k)]
                 (when (> (byte-size v) cap)
                   (err :effect/limit (str kind " value for " k " is " (byte-size v)
                                           " bytes, over the cap of " cap))))
    :link/send (when (> (byte-size (second e)) link-cap)
                 (err :effect/limit (str kind " payload is " (byte-size (second e))
                                         " bytes, over " link-cap)))
    nil))

(defn- check-effect
  "nil, or the error for the single effect `e`."
  [manifest e]
  (let [kind (when (vector? e) (first e))]
    (cond
      (not (keyword? kind)) (err :effect/malformed (str "effect must be a vector with a keyword first: " (pr-str e)))
      (not (contains? requirement kind)) (err :effect/unknown (str "unknown effect " kind))
      (and (arity kind) (not= (arity kind) (dec (count e))))
      (err :effect/malformed (str "effect " kind " takes " (arity kind) " argument(s)"))
      (not (allowed? manifest kind (second e)))
      (err :effect/not-allowed (str "effect " kind " is not allowed by the manifest"))
      :else (effect-limit manifest e))))

(defn check-effects
  "First bad effect in `effects` against `manifest`, or nil (CONTRACT.md §4, §5)."
  [manifest effects]
  (some #(check-effect manifest %) effects))

;; ---------------------------------------------------------- subscriptions

(defn check-subs
  "nil, or {:error :subs/bad ...} (CONTRACT.md §4)."
  [subs]
  (let [{:keys [frames timer link]} (when (map? subs) subs)
        bad (cond
              (not (map? subs)) "subscriptions must be a map"
              (seq (apply dissoc subs [:frames :timer :link])) "unknown key"
              (and (contains? subs :frames) (not (and (int? frames) (<= 0 frames 20)))) ":frames must be an integer 0-20"
              (and (contains? subs :timer) (some? timer) (not (int? timer))) ":timer must be nil or an integer"
              (and (contains? subs :link) (some? link) (not (keyword? link))) ":link must be nil or a keyword")]
    (when bad (err :subs/bad (str "bad subscriptions: " bad)))))

;; -------------------------------------------------------------- draw list

(def ^:private max-cmds 512)
(def ^:private max-depth 4)
(def ^:private max-text 64)
(def ^:private inks #{:black :white :xor})

(def ^:private four-ints [int? int? int? int?])

(def ^:private specs
  "Draw command -> {:args [pred ...] :min n}; :min defaults to all args."
  {:clear {:args [#{:white :black}] :min 0}
   :rect {:args four-ints} :fill {:args four-ints} :invert {:args four-ints}
   :line {:args four-ints}
   :text {:args [int? int? string?]}
   :sprite {:args [keyword? int? int?]}
   :dither {:args [int? int? int? int? #(and (int? %) (<= 0 % 16))]}})

(defn- bad-args [path cmd why]
  (err :draw/bad-args (str "bad arguments for " (first cmd) ": " why) :path path))

(defn- split-opts
  "[positional-args opts-or-nil]: a trailing map is the options map."
  [args]
  (if (map? (last args)) [(butlast args) (last args)] [args nil]))

(defn- ints? [v n] (and (vector? v) (= n (count v)) (every? int? v)))

(defn- opts-problem
  "Why options map `o` is invalid, or nil."
  [o]
  (cond
    (and (contains? o :ink) (not (contains? inks (:ink o)))) (str "unknown :ink " (pr-str (:ink o)))
    (and (contains? o :at) (not (ints? (:at o) 2))) ":at must be [dx dy] integers"
    (and (contains? o :clip) (not (ints? (:clip o) 4))) ":clip must be [x y w h] integers"))

(defn- leaf-problem
  "Why leaf `cmd` (with `spec`) is invalid, or nil. Text length is :draw/limit, handled by caller."
  [spec cmd]
  (let [[args opts] (split-opts (rest cmd))
        {ps :args mn :min} spec
        mn (or mn (count ps))]
    (cond
      (not (<= mn (count args) (count ps))) (str "expected " (count ps) " arguments, got " (count args))
      (not-every? true? (map #(boolean (%1 %2)) ps args)) "argument of the wrong type or range"
      :else (some-> opts opts-problem))))

(defn- check-leaf [path cmd]
  (let [spec (specs (first cmd))
        text (when (= :text (first cmd)) (nth cmd 3 nil))]
    (if-let [why (leaf-problem spec cmd)]
      (bad-args path cmd why)
      (when (and (string? text) (> (.codePointCount ^String text 0 (count text)) max-text))
        (err :draw/limit (str ":text is " (.codePointCount ^String text 0 (count text)) " characters, over " max-text) :path path)))))

(declare check-node)

(defn- check-group [path depth [_ opts & kids :as cmd]]
  (cond
    (> depth max-depth) (err :draw/limit (str "groups nested deeper than " max-depth) :path path)
    (not (map? opts)) (bad-args path cmd "group needs an options map")
    (opts-problem opts) (bad-args path cmd (opts-problem opts))
    :else (some identity (map-indexed #(check-node (conj path %1) (inc depth) %2) kids))))

(defn- check-node
  "nil, or the first error under `cmd` at `path`; `depth` is the group level it would open."
  [path depth cmd]
  (let [head (when (vector? cmd) (first cmd))]
    (cond
      (= :group head) (check-group path depth cmd)
      (contains? specs head) (check-leaf path cmd)
      :else (err :draw/unknown-command (str "unknown draw command " (pr-str head)) :path path))))

(defn- leaf-count
  "Number of leaf commands under `cmds`, groups flattened and not counted."
  [cmds]
  (reduce + (map #(if (= :group (first %)) (leaf-count (drop 2 %)) 1) cmds)))

(def ^:private calc-view
  "The Calculator view (docs/CONTRACTS.md §20.4): key -> the test its value passes."
  (let [int-or-nil? #(or (nil? %) (int? %))
        str-or-nil? #(or (nil? %) (string? %))]
    {:calc/buffer string? :calc/cursor int? :calc/depth int? :calc/match int-or-nil?
     :calc/hint #(or (nil? %)
                     (contains? #{[:start-with-paren] [:too-long] [:fractions-need-whole]
                                  [:fraction-needs-denominator]} %)
                     (and (vector? %) (= 2 (count %)) (= :extra-close (first %)) (int? (second %))))
     :calc/shift? boolean? :calc/shown #{:nothing :result :error :hint}
     :calc/view-mode #{:exact :decimal :sci} :calc/result-scroll int?
     :calc/history #(and (vector? %) (<= (count %) 50)
                         (every? (fn [e] (and (string? (:input e)) (boolean? (:ok? e)) (string? (:text e))
                                              (boolean? (:approx? e)) (= 4 (count e)))) %))
     :calc/history-pos int-or-nil? :calc/ans str-or-nil?
     :calc/memory-nonzero? #(or (nil? %) (boolean? %)) :calc/approx? boolean? :calc/cue? boolean?
     :calc/result-text str-or-nil?}))

(defn check-calc-view
  "nil, or the first error of a Calculator view: a key missing, unknown or wrong."
  [v]
  (or (some (fn [[k ok?]] (when-not (and (contains? v k) (ok? (get v k)))
                            (err :draw/bad-arg (str "Calculator view: " k " is " (pr-str (get v k))) :path [k])))
            calc-view)
      (when-let [k (first (remove calc-view (keys v)))]
        (err :draw/unknown (str "Calculator view: unknown key " k) :path [k]))))

(defn check-draw-list
  "nil, or the first draw-list error (CONTRACT.md §4, §6)."
  [cmds]
  (if-not (vector? cmds)
    (err :draw/not-a-list "view must return a vector" :path [])
    (or (some identity (map-indexed #(check-node [%1] 1 %2) cmds))
        (when (> (leaf-count cmds) max-cmds)
          (err :draw/limit (str "more than " max-cmds " draw commands") :path [])))))
