(ns plisp.runner.store
  "The runner's store double (CADR-0058): committed transactions, refused ones, the carried
  writes, `:saved` from the store. CRT1-T2 implements it and adds the hooks in
  `plisp.runner.core` (`run-steps`, validation, bless). Contract: apps/runner/CONTRACT.md §10.
  Every function here is pure; the docstrings are part of the contract.

  Terms (CONTRACT.md §10.2):
  - an **entry** is `[:store/put k v]` or `[:store/delete k]`;
  - a **transaction** (tx) is a vector of entries with at most one entry per key;
  - the **state** is `{:store {k v} :carried tx :held [event ...]}`;
  - a **control** is the step's `:store` map, `{:refuse true}` or `{:refuse reason}`, or nil.")

(def default-reason
  "The reason a control `{:refuse true}` gives. A keyword control gives itself. The real closed
  list is WS-PL's (CADR-0054 decision 3; CADR-0058 Decision 1)."
  :refused)

(declare merge-tx)

(defn new-store
  "(new-store contents) -> `{:store contents :carried [] :held []}`. `contents` is the
  transcript's top-level `:store` map (CONTRACT.md §10.1)."
  [contents]
  {:store contents :carried [] :held []})

(defn reason
  "(reason control) -> the refusal reason, or nil when the control does not refuse:
  nil or `{}` -> nil; `{:refuse true}` -> `default-reason`; `{:refuse k}` (a keyword) -> k;
  `{:refuse false}` -> nil (CONTRACT.md §10.4)."
  [control]
  (let [r (:refuse control)]
    (cond (true? r) default-reason
          (keyword? r) r
          :else nil)))

(defn call-tx
  "(call-tx effects) -> the call's own transaction: its `:store/put` and `:store/delete` effects
  in their order, one entry per key, a later effect for a key replacing the earlier entry in its
  place; every other effect is ignored (CONTRACT.md §10.3)."
  [effects]
  (merge-tx [] (filterv #(#{:store/put :store/delete} (first %)) effects)))

(defn merge-tx
  "(merge-tx carried tx) -> the transaction tried: `carried`, then each entry of `tx` in order;
  an entry whose key is already present replaces that entry in its place (a later write wins,
  the key keeps its position), any other is appended (CADR-0058 Decision 1 and 4;
  CONTRACT.md §10.3)."
  [carried tx]
  (reduce (fn [acc [_ k :as e]]
            (if-let [i (first (keep-indexed #(when (= k (second %2)) %1) acc))]
              (assoc acc i e)
              (conj acc e)))
          (vec carried) tx))

(defn tx-keys
  "(tx-keys tx) -> the vector of keys of `tx`, in order (CADR-0058 Decision 1: the `keys` of
  `[:store/refused keys reason]`)."
  [tx]
  (mapv second tx))

(defn commit
  "(commit store tx) -> the store map after `tx`: `:store/put` assocs, `:store/delete` dissocs."
  [store tx]
  (reduce (fn [m [op k v]] (if (= :store/put op) (assoc m k v) (dissoc m k))) store tx))

(defn saved
  "(saved state manifest) -> `(select-keys (:store state) (keys (:store manifest)))`: the
  `:saved` that `init` and `on-alarm` get (CONTRACT.md §10.7). A manifest `:store` that is not
  a map gives `{}`."
  [state manifest]
  (let [decl (:store manifest)]
    (if (map? decl) (select-keys (:store state) (keys decl)) {})))

(defn alarm-tx
  "(alarm-tx saved-in saved-out) -> the transaction of an `on-alarm` call: a `:store/put` for
  each key whose value in `saved-out` is new or differs from `saved-in`, a `:store/delete` for
  each key of `saved-in` that `saved-out` lacks; ordered by `(pr-str k)` (CONTRACT.md §10.8;
  the real order is WS-PL's, CADR-0058 Decision 1)."
  [saved-in saved-out]
  (vec (for [k (sort-by pr-str (distinct (concat (keys saved-in) (keys saved-out))))
             :let [in? (contains? saved-in k) out? (contains? saved-out k)]
             :when (or (and out? (or (not in?) (not= (get saved-in k) (get saved-out k))))
                       (and in? (not out?)))]
         (if out? [:store/put k (get saved-out k)] [:store/delete k]))))

(defn handle-call
  "(handle-call state {:app-id id :event ev :effects fx :control c}) -> `{:state s' :refused r
  :notices [...] :deliver [...]}` for one handler call of a live model (`:init`, `:event` or a
  synthetic step; `:event` is nil for `init`). CONTRACT.md §10.3-§10.5:
  - tx := (call-tx fx). If tx is empty: if ev is `[:app/suspend]` or `[:power/sleeping]` and
    :carried is not empty, try the carried writes alone (a **retry**); else no transaction:
    return the state unchanged, `:refused` nil, `:notices []`, `:deliver []`.
  - Else the transaction tried is (merge-tx (:carried state) tx).
  - Not refused ((reason c) is nil): :store := (commit store tried), :carried := [].
  - Refused with reason r: :store unchanged, :carried := tried, `:refused [(tx-keys tried) r]`,
    `:notices [[:sys/store-refused id (tx-keys tried) r]]`. For a handler call that is not a
    retry, the app event `[:store/refused (tx-keys tried) r]` goes in `:deliver`, or, when ev is
    `[:app/suspend]` or `[:power/sleeping]`, is appended to :held instead. A retry gives no app
    event (CADR-0058 Decision 1: the shell event only)."
  [state call]
  (let [{:keys [app-id event effects control]} call
        tx (call-tx effects)
        quiet? (contains? #{[:app/suspend] [:power/sleeping]} event)
        retry? (and (empty? tx) quiet? (seq (:carried state)))]
    (if (and (empty? tx) (not retry?))
      {:state state :refused nil :notices [] :deliver []}
      (let [tried (if retry? (:carried state) (merge-tx (:carried state) tx))]
        (if-let [r (reason control)]
          (let [ks (tx-keys tried)
                ev [:store/refused ks r]
                s (assoc state :carried tried)]
            {:state (if (and (not retry?) quiet?) (update s :held conj ev) s)
             :refused [ks r]
             :notices [[:sys/store-refused app-id ks r]]
             :deliver (if (or retry? quiet?) [] [ev])})
          {:state (assoc state :store (commit (:store state) tried) :carried [])
           :refused nil :notices [] :deliver []})))))

(defn end-model
  "(end-model state app-id control) -> `{:state s' :notices [...]}`: the model ends
  (CONTRACT.md §10.6). :held := []. If :carried is not empty, the last retry: the carried writes
  alone; refused when (reason control) is not nil (then :carried := [] and the notice
  `[:sys/store-refused app-id keys r]`: the writes are dropped), else committed. :carried is []
  after either."
  [state app-id control]
  (let [carried (:carried state)
        state (assoc state :held [] :carried [])]
    (cond (empty? carried) {:state state :notices []}
          (reason control) {:state state
                            :notices [[:sys/store-refused app-id (tx-keys carried) (reason control)]]}
          :else {:state (update state :store commit carried) :notices []})))

(defn handle-alarm
  "(handle-alarm state {:app-id id :saved-in s :saved-out s' :control c}) -> `{:state s'
  :refused r :notices [...]}`. tx := (alarm-tx s s'). Empty: nothing. Not refused: committed.
  Refused: dropped at once (the store and :carried unchanged), `:refused [keys r]`, one notice;
  never an app event (CADR-0058 Decision 4, \"A headless alarm\"; CONTRACT.md §10.8)."
  [state alarm]
  (let [{:keys [app-id saved-in saved-out control]} alarm
        tx (alarm-tx saved-in saved-out)]
    (cond (empty? tx) {:state state :refused nil :notices []}
          (reason control) (let [ks (tx-keys tx) r (reason control)]
                             {:state state :refused [ks r]
                              :notices [[:sys/store-refused app-id ks r]]})
          :else {:state (update state :store commit tx) :refused nil :notices []})))

(defn take-held
  "(take-held state) -> `[state' events]`: the held events in order, and the state with
  `:held []`. The runner calls it before a step whose event is `[:app/resume]`
  (CONTRACT.md §10.5)."
  [state]
  [(assoc state :held []) (vec (:held state))])
