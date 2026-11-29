(ns plisp.calc.session
  "Evaluation, history, results and the wheel on an empty entry (APR2-T4).

  Contract: apps/calc/CONTRACT.md §2.3 (model keys), §6 (the rules: `=`, repeat `=`, Continue
  from answer, M+ M- MC, REPLAY, history, busy after 250 ms, C cancels), from
  calc-core/src/editor.rs and docs/CONTRACTS.md §12.3, §14.5, §14.9, §14.10. It drives the
  editor only through `plisp.calc.editor/apply` and reads it only through the `:editor/*` keys
  and `editor/hint` (§7).
  `initial` and the constants are contract data (APR2-T0); the functions are APR2-T4's. Pure:
  no atoms, no clock but `(:now cx)`; effects are returned, never performed."
  (:require [clojure.string :as str]
            [plisp.calc.editor :as editor]
            [plisp.calc.result :as result]))

(def history-limit
  "calc-core editor.rs `HISTORY_LIMIT`."
  50)

(def history-bytes
  "calc-core editor.rs `HISTORY_BYTES`: the oldest entries go while the history's text (input
  plus :text, in UTF-8 bytes) is over this; the newest entry always stays."
  8192)

(def result-cols
  "calc-core editor.rs `RESULT_COLS`: a shown result longer than this scrolls with the wheel."
  21)

(def busy-ms
  "An evaluation still pending this long after it started shows busy (`:timer`)."
  250)

(def initial
  "The session's part of the model (CONTRACT.md §2.3)."
  {:session/history            []
   :session/shown              nil
   :session/history-pos        nil
   :session/replay-pos         nil
   :session/view-mode          :exact
   :session/result-scroll      0
   :session/continue?          false
   :session/just-continued?    false
   :session/pre-continue-shown nil
   :session/vars               {}
   :session/next-id            1
   :session/pending            nil
   :session/busy?              false
   :session/queue              []
   ;; line 2 of the shown or browsed result in the view mode, and what it was made from
   :session/result-text        nil
   :session/result-key         nil})

;; ---------------------------------------------------------------------------------------------
;; The implementation (APR2-T4). Rules: CONTRACT.md §6; source: calc-core editor.rs.

(def ^:private begun-keys
  "The \"first key since\" state each key-level intent takes (calc-core `begin`)."
  [:session/continue? :session/just-continued? :session/replay-pos])

(defn- begin
  "calc-core `begin`: returns [model' begun], with the begun state cleared in `model'`."
  [m]
  [(assoc m :session/continue? false :session/just-continued? false :session/replay-pos nil)
   (select-keys m begun-keys)])

(defn- put-back
  "calc-core `ignore`: restore everything `begin` took."
  [m begun]
  (merge m begun))

(defn- ed
  "Call the editor with `intent`, then the edit reset of CONTRACT.md §6.1."
  [m intent]
  (let [m' (editor/apply m intent)]
    (cond-> m'
      (not= (:editor/rev m) (:editor/rev m'))
      (assoc :session/shown nil :session/history-pos nil :session/result-scroll 0)

      (and (some? (:editor/hint m')) (not (#{:cursor :jump} (first intent))))
      (assoc :session/shown nil :session/result-scroll 0))))

(defn- cue? [m] (true? (:editor/cue? m)))

(defn- forward
  "Forward `intent` to the editor; an ignored key (the cue) puts the begun state back."
  [m begun intent]
  (let [m (ed m intent)]
    (if (cue? m) (put-back m begun) m)))

(defn- text [m] (:editor/text m))

(defn- blank? [s] (str/blank? s))

;; --- start and answers -----------------------------------------------------------------------

(defn- start
  "Start evaluating `input`: [model [[:eval/start id input opts]]] (CONTRACT.md §6.4)."
  [m input own-buffer? bind? cx]
  (let [id (:session/next-id m)]
    [(assoc m
            :session/next-id (inc id)
            :session/pending {:id id :input input :own-buffer? own-buffer? :bind? bind?
                              :started-at (:now cx 0) :cancelling? false}
            :session/busy? false)
     [[:eval/start id input (if bind? {} {:bind? false})]]]))

(defn- utf8-count
  "The UTF-8 length of `s` in bytes, without interop: a surrogate pair is 2 + 2."
  [s]
  (reduce (fn [n c]
            (let [i (int c)]
              (+ n (cond (< i 0x80) 1
                         (< i 0x800) 2
                         (<= 0xD800 i 0xDFFF) 2
                         :else 3))))
          0
          (str s)))

(defn- entry-bytes [e] (+ (utf8-count (:input e)) (utf8-count (:text e))))

(defn trim-history
  "calc-core `trim_history`: at most `history-limit` entries, then the oldest go while the
  history's text is over `history-bytes`, but the newest always stays. The kept entries are
  copied into a new vector, so the dropped ones are freed (a `subvec` would keep them alive)."
  [h]
  (let [n     (count h)
        start (max 0 (- n history-limit))
        k     (loop [k start total (reduce + 0 (map entry-bytes (subvec h start)))]
                (if (and (< k (dec n)) (> total history-bytes))
                  (recur (inc k) (- total (entry-bytes (nth h k))))
                  k))]
    (if (zero? k) h (into [] (subvec h k)))))

(def low-memory-keep
  "After \"out of memory\" the history keeps this many entries: the rest is room for the person's
  next form, which may free something (CADR-0146)."
  10)

(defn- shed
  "Room for one more entry, so `trim-history` has few to count when memory is lowest."
  [m]
  (update m :session/history
          (fn [h] (let [h (vec h) k (- (count h) (dec low-memory-keep))]
                    (if (pos? k) (into [] (subvec h k)) h)))))

(defn- push-entry [m entry]
  (update m :session/history #(trim-history (conj (vec %) entry))))

(defn- pending-id? [m id]
  (and (:session/pending m) (= id (:id (:session/pending m)))))

(defn- settled
  "The evaluation is over: no pending, no busy."
  [m]
  (assoc m :session/pending nil :session/busy? false))

(declare step)

(defn- run-queue
  "Step the queued intents in order, effects concatenated; once one of them starts an
  evaluation, the rest go back into the queue (CONTRACT.md §6.7)."
  [[m effects] cx]
  (loop [queue (vec (:session/queue m)) m (assoc m :session/queue []) effects effects]
    (cond
      (empty? queue)          [m effects]
      (:session/pending m)    [(update m :session/queue into queue) effects]
      :else                   (let [[m' fx] (step m (first queue) cx)]
                                (recur (subvec queue 1) m' (into effects fx))))))

(defn- done [m {:keys [printed vars approx?]} cx]
  (let [{:keys [input own-buffer? bind?]} (:session/pending m)
        m (-> m
              (push-entry {:input input :ok? true :text printed :approx? (boolean approx?)})
              (update :session/vars merge vars))
        m (if own-buffer? (ed m [:set-text ""]) m)]
    (run-queue [(-> m
                    (assoc :session/shown :result :session/history-pos nil
                           :session/result-scroll 0 :session/continue?
                           ;; the evaluator may refuse to keep a huge number: `ans` is then the old one
                           (and (boolean bind?) (= printed (:ans vars))))
                    settled)
                []]
               cx)))

(defn- failed [m message cx]
  (let [{:keys [input]} (:session/pending m)]
    (run-queue [(-> m
                    (cond-> (= message "out of memory") shed)
                    (push-entry {:input input :ok? false :text message :approx? false})
                    (assoc :session/shown :error :session/history-pos nil
                           :session/result-scroll 0 :session/continue? false)
                    settled)
                []]
               cx)))

;; --- `=`, M+, M-, MC -------------------------------------------------------------------------

(defn- unwrap-mem
  "§14.9 #3: a repeat after M+ / M- re-evaluates the inner entry."
  [s]
  (if (and (or (str/starts-with? s "(m+ ") (str/starts-with? s "(m- "))
           (str/ends-with? s ")"))
    (subs s 4 (dec (count s)))
    s))

(defn- close
  "The `=` preparation. Returns the model, and whether the entry may be evaluated."
  [m begun]
  (let [m (ed m [:close])]
    (cond
      (cue? m)             [(put-back m begun) false]
      (:editor/hint m)     [m false]
      :else                [m true])))

(defn- eval-key [m begun cx]
  (let [h (:session/history m)]
    (cond
      (and (= "" (text m)) (:session/continue? begun) (seq h))
      (let [input (unwrap-mem (:input (peek h)))]
        (start (ed m [:set-text input]) input true true cx))

      (blank? (text m)) [m []]

      :else
      (let [[m ok?] (close m begun)]
        (if ok? (start m (text m) true true cx) [m []])))))

(defn- mem-key [m begun nm cx]
  (let [[m entry] (if (blank? (text m))
                    [m (when (and (= "" (text m)) (:session/continue? begun)) "ans")]
                    (let [[m ok?] (close m begun)]
                      [m (when ok? (str/trim (text m)))]))]
    (if-not entry
      [m []]
      (let [input (if (or (str/starts-with? entry "(m+ ") (str/starts-with? entry "(m- "))
                    (str "(" nm " " (subs entry 4))
                    (str "(" nm " " entry ")"))
            m (ed m [:set-text input])]
        (if (= [:too-long] (:editor/hint m))
          [m []]
          (start m input true true cx))))))

;; --- Continue, DEL, C ------------------------------------------------------------------------

(defn- back-out
  "DEL (or C) right after a Continue insertion: the exact previous state (§12.8 #9)."
  [m]
  (-> (ed m [:ac])
      (assoc :session/shown (:session/pre-continue-shown m) :session/continue? true)))

(defn- op-key [m begun s]
  (if (and (:session/continue? begun) (= "" (text m)))
    (-> m
        (assoc :session/pre-continue-shown (:session/shown m))
        (ed [:set-text (str "(" s " ans ")])
        (assoc :session/just-continued? true))
    (forward m begun [:op s])))

(defn- c-key [m begun]
  (cond
    (:session/just-continued? begun) (back-out m)
    (= "" (text m)) (if (or (:session/shown m) (:editor/hint m) (:session/continue? begun))
                      (ed m [:ac])
                      (forward m begun [:c]))
    :else (forward m begun [:c])))

;; --- REPLAY, the view, the wheel -------------------------------------------------------------

(defn- replay [m begun]
  (let [h (:session/history m)]
    (if (empty? h)
      m
      (let [prev (:session/replay-pos begun)
            idx  (if prev (max 0 (dec prev)) (dec (count h)))]
        (-> (ed m [:recall (:input (nth h idx))])
            (assoc :session/replay-pos idx))))))

(def ^:private next-mode {:exact :decimal :decimal :sci :sci :exact})

(defn- shown-index
  "calc-core `shown_index`: the entry whose result line 2 shows, the browsed one first."
  [m]
  (let [n (count (:session/history m)) pos (:session/history-pos m)]
    (cond
      (and pos (< pos n))                               pos
      (and (nil? pos) (= :result (:session/shown m)) (pos? n)) (dec n)
      :else                                             nil)))

(defn- shown-printed [m]
  (when-let [i (shown-index m)]
    (let [e (nth (:session/history m) i)]
      (when (:ok? e) (:text e)))))

(defn sync-text
  "calc-core `sync_text`: line 2's text, made again only when what it shows changed."
  [m]
  (let [p (shown-printed m)
        k (when p [p (:session/view-mode m)])]
    (if (= k (:session/result-key m))
      m
      (assoc m :session/result-key k
               :session/result-text (when p (result/line2 p (:session/view-mode m)))))))

(defn- step-view-mode
  "calc-core `step_view_mode`: the next view that looks different from this one (§14.9 #5)."
  [m]
  (let [mode (:session/view-mode m)
        one  (next-mode mode :exact)
        two  (next-mode one)
        p    (shown-printed m)
        cur  (when p (result/line2 p mode))
        m    (assoc m :session/result-scroll 0)
        to   (fn [mode txt] (assoc m :session/view-mode mode
                                   :session/result-key [p mode] :session/result-text txt))]
    (if (nil? p)
      (assoc m :session/view-mode one)
      (let [a (result/line2 p one)]
        (if (not= a cur)
          (to one a)
          (let [b (result/line2 p two)]
            (if (not= b cur) (to two b) m)))))))

(defn- scrolls?
  "A long shown result on an empty entry: the wheel scrolls it."
  [m]
  (and (= "" (text m)) (= :result (:session/shown m)) (nil? (:session/history-pos m))
       (> (count (:session/result-text m)) result-cols)))

(defn- wheel-step
  "One detent: `older?` true for a `+` turn (the old `Ccw`). calc-core `encoder`."
  [m older?]
  (let [[m {cont :session/continue?}] (begin m)]
    (cond
      (not= "" (text m))
      (ed m [:cursor (if older? -1 1)])

      (scrolls? m)
      (let [len (count (:session/result-text m))
            s   (:session/result-scroll m)]
        (assoc m
               :session/result-scroll (if older? (max 0 (dec s)) (min (- len result-cols) (inc s)))
               :session/continue? cont))

      :else
      (let [n   (count (:session/history m))
            pos (:session/history-pos m)
            base (if (= :result (:session/shown m)) (dec n) n)]
        (cond
          (zero? n) m
          older?    (let [cur (or pos base)]
                      (if (pos? cur) (assoc m :session/history-pos (dec cur)) m))
          pos       (assoc m :session/history-pos (if (>= (inc pos) base) nil (inc pos)))
          :else     m)))))

(defn- click [m]
  (if (not= "" (text m))
    (ed m [:jump])
    (let [h    (:session/history m)
          pick (or (:session/history-pos m)
                   (when (and (= :result (:session/shown m)) (seq h)) (dec (count h))))]
      (if pick (ed m [:set-text (:input (nth h pick))]) m))))

;; --- dispatch --------------------------------------------------------------------------------

(defn- control? [c] (let [i (int c)] (or (< i 32) (<= 127 i 159))))

(defn- type-text
  "Serial text: what fits of it goes in as one edit; one character more shows the refusal, as Rust
  refuses the characters one by one."
  [m s]
  (let [room (- editor/max-entry-chars (count (text m)))
        fit  (apply str (take (inc room) (remove control? s)))]
    (cond
      (= "" fit)             m
      (<= (count fit) room)  (ed m [:type fit])
      :else                  (-> (if (pos? room) (ed m [:type (subs fit 0 room)]) m)
                                 (ed [:type (subs fit room)])))))

(def ^:private key-intents
  #{:insert :type :mute :op :spc :eval :del :c :ac :undo :m+ :m- :mc :replay :next-view :exponent :turn
    :click})

(defn- key-intent
  "A key-level intent while no evaluation is pending."
  [m [tag arg :as intent] cx]
  (if (= :turn tag)
    [(reduce (fn [m _] (wheel-step m (pos? arg))) m (range (abs arg))) []]
    (let [[m begun] (begin m)]
      (case tag
        (:insert :spc :exponent :undo) [(forward m begun intent) []]
        :op        [(op-key m begun arg) []]
        :del       [(if (:session/just-continued? begun) (back-out m) (forward m begun [:del])) []]
        :c         [(c-key m begun) []]
        :ac        [(ed m [:ac]) []]
        :eval      (eval-key m begun cx)
        :m+        (mem-key m begun "m+" cx)
        :m-        (mem-key m begun "m-" cx)
        :mc        (start (ed m [:touch]) "(mc)" false false cx)
        :replay    [(replay m begun) []]
        :next-view [(assoc (step-view-mode m) :session/continue? (:session/continue? begun)) []]
        :mute      [(assoc m :session/continue? (:session/continue? begun)) []]
        :type      [(type-text m arg) []]
        :click     [(click m) []]))))

(defn- while-pending
  "A key-level intent while an evaluation is pending (CONTRACT.md §6.7)."
  [m [tag :as intent]]
  (let [{:keys [id cancelling?]} (:session/pending m)]
    (case tag
      (:c :ac) (if cancelling?
                 [m []]
                 [(assoc-in m [:session/pending :cancelling?] true) [[:eval/cancel id]]])
      [(update m :session/queue (fnil conj []) intent) []])))

(defn- step*
  "`step`, before line 2's text is brought up to date.

  `intent-or-event` is a key-level intent (CONTRACT.md §3.1) or a pass-through event from
  `plisp.calc.keys/intents`: `[:eval/done id result]`, `[:eval/error id err]`,
  `[:eval/cancelled id]`, `[:timer]`, `[:power/sleeping]`, `[:app/resume]`, or any other event
  (ignored: `[model []]`). Reads `(:now cx)` only. Effects are `[:eval/start id src opts]` and
  `[:eval/cancel id]` (CONTRACT.md §6)."
  [model intent-or-event cx]
  (let [[tag a b] intent-or-event]
    (case tag
      :eval/done      (if (pending-id? model a) (done model b cx) [model []])
      :eval/error     (if (pending-id? model a) (failed model (:message b) cx) [model []])
      :eval/cancelled (if (pending-id? model a) (failed model "cancelled" cx) [model []])
      :timer          (let [{:keys [started-at]} (:session/pending model)]
                        (if (and started-at (not (:session/busy? model))
                                 (>= (:now cx 0) (+ started-at busy-ms)))
                          [(assoc model :session/busy? true) []]
                          [model []]))
      (if (contains? key-intents tag)
        (if (:session/pending model)
          (while-pending model intent-or-event)
          (key-intent model intent-or-event cx))
        [model []]))))

(defn step
  "(step model intent-or-event cx) -> [model effects]: see `step*`."
  [model intent-or-event cx]
  (let [[m effects] (step* model intent-or-event cx)]
    [(sync-text m) effects]))

(defn subscriptions
  "(subscriptions model) -> subscription map: `{:timer t}` while an evaluation is pending and
  busy is not yet shown (`t` = its start time + `busy-ms`), else `{}`."
  [model]
  (let [p (:session/pending model)]
    (if (and p (not (:session/busy? model)))
      {:timer (+ (:started-at p) busy-ms)}
      {})))
