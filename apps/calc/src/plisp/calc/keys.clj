(ns plisp.calc.keys
  "Raw key and wheel events -> intents; the SHIFT latch (APR2-T1).

  Contract: apps/calc/CONTRACT.md §2 (model keys), §3 (intents), §4.1 (key names). Source:
  calc-core/src/keys.rs (`primary`, `SHIFT_PAIRS`), docs/CONTRACTS.md §12.3 rule 5, §12.8 #11.
  APR2-T0 stub: `initial` and `key-names` are contract data; `intents` is APR2-T1's.")

(def initial
  "The keys namespace's part of the model (CONTRACT.md §2.1)."
  {:keys/shift? false})

(def key-names
  "The 26 keycaps in calc-core keys.rs `ALL_KEYS` order (CONTRACT.md §4.1). Data, frozen."
  [:k/shift :k/c :k/del :k/mr :k/mplus :k/sqrt
   :k/d7 :k/d8 :k/d9 :k/open :k/close
   :k/d4 :k/d5 :k/d6 :k/mul :k/div
   :k/d1 :k/d2 :k/d3 :k/add :k/sub
   :k/d0 :k/dot :k/spc :k/ans :k/eq])

(defn- primary
  "keys.rs `primary`: the intent of a key with no SHIFT, or nil for an unknown key."
  [k]
  (case k
    :k/c [:c]
    :k/del [:del]
    :k/mr [:insert "@m"]
    :k/mplus [:m+]
    :k/sqrt [:insert "sqrt "]
    :k/d0 [:insert "0"]
    :k/d1 [:insert "1"]
    :k/d2 [:insert "2"]
    :k/d3 [:insert "3"]
    :k/d4 [:insert "4"]
    :k/d5 [:insert "5"]
    :k/d6 [:insert "6"]
    :k/d7 [:insert "7"]
    :k/d8 [:insert "8"]
    :k/d9 [:insert "9"]
    :k/dot [:insert "."]
    :k/open [:insert "("]
    :k/close [:insert ")"]
    :k/mul [:op "*"]
    :k/div [:op "/"]
    :k/add [:op "+"]
    :k/sub [:op "-"]
    :k/spc [:spc]
    :k/ans [:insert "ans"]
    :k/eq [:eval]
    nil))

(defn- shifted
  "keys.rs `SHIFT_PAIRS` (12 pairs): the intent of a key under SHIFT, else nil."
  [k]
  (case k
    :k/c [:ac]
    :k/del [:undo]
    :k/mr [:mc]
    :k/mplus [:m-]
    :k/ans [:replay]
    :k/eq [:next-view]
    :k/sub [:insert "-"]
    :k/sqrt [:insert "sq "]
    :k/mul [:insert "pow "]
    :k/div [:insert "% "]
    :k/dot [:exponent]
    ;; the shell mutes; the app gets the key only so that the latch is used up
    :k/d0 [:mute]
    nil))

(defn intents
  "(intents model event) -> [model intents].

  `event` is any event the app receives (docs/design/clojure-apps.md §3.4). `intents` is a
  vector (possibly empty) of key-level intents (CONTRACT.md §3.1) and pass-through events:

  - `[:key k]`: `:k/shift` toggles `:keys/shift?` and gives `[]`. Any other key of
    `key-names` gives one intent: its shifted action if `:keys/shift?` is set and the key has a
    SHIFT pair, else its primary action; the latch is cleared either way. An unknown `k` gives
    `[]` and leaves the latch alone.
  - `[:wheel/turn n]` -> `[[:turn n]]`, `[:wheel/click]` -> `[[:click]]`,
    `[:wheel/double-click]` -> `[[:next-view]]`. The latch is NOT consumed.
  - `[:power/sleeping]`, `[:app/resume]`: the latch is cleared; the event passes through
    (`[event]`).
  - Every other event passes through unchanged: `[model [event]]`.

  Touches only `:keys/*` keys of `model`; every other key is returned as it came."
 [model event]
  (case (when (vector? event) (first event))
    :key
    (let [k (second event)]
      (if (= k :k/shift)
        [(assoc model :keys/shift? (not (:keys/shift? model))) []]
        (if-let [intent (if (:keys/shift? model)
                          (or (shifted k) (primary k))
                          (primary k))]
          [(assoc model :keys/shift? false) [intent]]
          [model []])))

    :wheel/turn [model [[:turn (second event)]]]
    :wheel/click [model [[:click]]]
    :wheel/double-click [model [[:next-view]]]

    ;; serial text (calc-core `Input::Text`); the event's name waits for CLC1-T0
    :input/text [model [[:type (second event)]]]

    (:power/sleeping :app/resume) [(assoc model :keys/shift? false) [event]]

    [model [event]]))
