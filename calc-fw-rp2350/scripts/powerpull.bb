;; FW-1 power-pull log checker: bb calc-fw-rp2350/scripts/powerpull.bb <log> [--min-pulls N]
;; Checks a UART log of power pulls against docs/plans/fw1-prep.md §2 (PPL1-T3).
;; Prints one row per pull and a summary. Exit 0 iff every pull passes AND pulls >= N (default 20);
;; exit 1 otherwise (it says why); exit 2 for a usage error or an unreadable file.
;;
;; Decisions where §2 leaves room (see also the task report):
;; * The first BOOT starts the run. It is not a pull. Its LOAD is reported, and becomes the base.
;; * The acked state `a` and the in-flight `f` are tracked across the whole log, in log order.
;;   After each boot the restored state (the LOAD line) becomes the acked base, and `f` is
;;   cleared, so the next pull is judged against what the firmware restored and then saved.
;;   Without this, a pull that restored `f` would be judged against a stale older SAVE.
;; * `SAVE! n` clears `f` when `f` = n and does not change the acked state.
;; * A line that starts with SAVE or LOAD but does not match §2 exactly (a cut line) is warned
;;   about on stderr and ignored. A line that ends in BOOT after other text is a glued line plus a
;;   BOOT (power returned before the line ended); which prefixes are kept is the "line glued to
;;   BOOT" rule below.
;; * `WEAK <k> <m> <len>` (PPL1-T4) belongs to the boot whose `LOAD <n> <crc>` it follows. It only
;;   fills the weak column and the weak summary line; it never changes a verdict or the exit code.
;;   A missing WEAK after LOAD <n> <crc> is one warning per boot. A WEAK after LOAD none, before
;;   any LOAD, a second one in a boot, or a malformed one is warned about and ignored.
;; * A second LOAD in one boot (no BOOT before it: the BOOT line was lost) starts a pull of its own,
;;   marked "missed BOOT": always a FAIL, with the LOAD comparison reason added (a rollback shows).
;; * A SAVE+ n must be the last SAVE+ n + 1; the first one after a LOAD must be that LOAD's n + 1
;;   (1 after LOAD none). Else FAIL "SAVE+ n after m, expected k" on that boot (exit 1).
;; * A log that does not end in a newline was cut mid-line: the last line is ignored, with a warning.
;; * `!! saved state is not the state of counter <n>` (the firmware's check of the restored state)
;;   after a boot's LOAD <n> <crc> is a FAIL for that boot: "saved state does not match its counter".
;; * A line glued to BOOT (its line end lost): SAVE n <8 hex>, LOAD n <8 hex>, LOAD none are whole
;;   and kept. SAVE+ n is kept only if n is the expected next SAVE+ n, SAVE! n only if n is the
;;   in-flight n (else the number may be cut short). Any other prefix is a cut line (warned, dropped).
;; * A CRASH on boot 1 sets exit 1 (after the erase and re-plug of FW-1.md section 5 it is never stale).
;; * Reason order: missed BOOT, SAVE+ order, CRASH, missing LOAD, then the LOAD comparison.
(require '[clojure.string :as str])

;; ---------------------------------------------------------------------------------------------
;; Parsing
;; ---------------------------------------------------------------------------------------------

(def hex8 "[0-9a-f]{8}")

(defn parse-line
  "One trimmed line -> a vector of events. Event: [:boot] [:crash kind] [:load :none]
  [:load n crc] [:save+ n] [:save n crc] [:save-err n] [:warn msg]. [] for other lines."
  [raw]
  (let [s (str/trim raw)]
    (cond
      (= s "BOOT") [[:boot]]
      (and (str/ends-with? s "BOOT") (re-find #"\S" (subs s 0 (- (count s) 4))))
      ;; "<line>BOOT": power returned before the line ended (cut), or the line was complete and
      ;; only its line end was lost. A complete SAVE, SAVE+, SAVE!, LOAD line is kept as that line.
      (let [prefix (str/trim (subs s 0 (- (count s) 4)))
            evs (parse-line prefix)]
        (cond
          ;; A full 8-hex crc, or "LOAD none", proves the line was whole.
          (and (seq evs) (every? #(#{:save :load} (first %)) evs))
          (into (into [[:warn (str "complete line glued to BOOT, kept as that line, then BOOT: "
                                   (pr-str s))]] evs)
                [[:boot]])
          ;; SAVE+ n and SAVE! n may be a number cut short: `step` keeps them only when n is the
          ;; expected next SAVE+ n, or the in-flight n.
          (and (= 1 (count evs)) (#{:save+ :save-err} (ffirst evs)))
          [[:glued (first evs) s] [:boot]]
          :else
          (into [[:warn (str "cut line before BOOT, treated as BOOT: " (pr-str s))]] [[:boot]])))
      :else
      (if-let [[_ k] (re-matches #"CRASH (\S+)" s)]
        [[:crash k]]
        (if (re-matches #"LOAD none" s)
          [[:load :none]]
          (if-let [[_ n c] (re-matches (re-pattern (str "LOAD (\\d{1,10}) (" hex8 ")")) s)]
            [[:load (parse-long n) c]]
            (if-let [[_ n] (re-matches #"SAVE\+ (\d{1,10})" s)]
              [[:save+ (parse-long n)]]
              (if-let [[_ n c] (re-matches (re-pattern (str "SAVE (\\d{1,10}) (" hex8 ")")) s)]
                [[:save (parse-long n) c]]
                (if-let [[_ n] (re-matches #"SAVE! (\d{1,10})" s)]
                  [[:save-err (parse-long n)]]
                  (if-let [[_ k m l] (re-matches #"WEAK (\d{1,10}) (\d{1,10}) (\d{1,10})" s)]
                    (if (<= (parse-long k) (parse-long m))
                      [[:weak (parse-long k) (parse-long m) (parse-long l)]]
                      [[:warn (str "malformed line ignored: " (pr-str s))]])
                    (if (re-find #"^(SAVE|LOAD|WEAK)" s)
                      [[:warn (str "malformed line ignored: " (pr-str s))]]
                      (if (re-matches #"!! saved state is not the state of counter \d+" s)
                        [[:state-bad]]
                        []))))))))))))

(defn parse-log
  "Text -> events. A text that does not end in a newline was cut (a capture still running, or a
  copy made mid-line): its last line may be a prefix of a longer line, so it is ignored, with a
  warning."
  [text]
  (let [lines (str/split text #"\r\n|\n|\r")
        cut? (and (seq text) (not (re-find #"[\r\n]$" text)))
        lines (if cut? (butlast lines) lines)]
    (concat (mapcat parse-line lines)
            (when (and cut? (not (str/blank? (last (str/split text #"\r\n|\n|\r")))))
              [[:warn (str "last line is cut (no newline at the end), ignored: "
                           (pr-str (str/trim (last (str/split text #"\r\n|\n|\r")))))]]))))

;; ---------------------------------------------------------------------------------------------
;; Judging
;; ---------------------------------------------------------------------------------------------

(defn- judge-load
  "The LOAD comparison, CRASH and missing-LOAD first. -> \"PASS\" or \"FAIL: <reason>\"."
  [{:keys [a f loaded crashes]}]
  (cond
    (seq crashes) (str "FAIL: CRASH " (first crashes))
    (nil? loaded) "FAIL: missing LOAD"
    (= loaded :none) (if a "FAIL: LOAD none after acked" "PASS")
    :else
    (let [{:keys [n crc]} loaded]
      (cond
        (and a (= n (:n a)) (= crc (:crc a))) "PASS"
        (and f (= n f)) "PASS"
        (and a (= n (:n a))) "FAIL: crc mismatch"
        (and a (< n (:n a))) "FAIL: rollback"
        :else "FAIL: newer"))))

(defn judge-pull
  "pull = {:a {:n :crc}|nil :f n|nil :loaded nil|:none|{:n :crc} :crashes [kind] :missed bool
  :seqfail [msg]} -> verdict string. A missed BOOT and a SAVE+ out of order are FAILs too; every
  reason is listed, so a rollback on a missed-BOOT pull still shows."
  [{:keys [missed seqfail] :as pull}]
  (let [base (judge-load pull)
        reasons (cond-> []
                  missed (conj "missed BOOT")
                  (seq seqfail) (into seqfail)
                  (not= base "PASS") (conj (str/replace-first base "FAIL: " "")))]
    (if (empty? reasons) "PASS" (str "FAIL: " (str/join "; " reasons)))))

(defn step [st [kind x y z]]
  (let [{:keys [started target]} st
        idx (when (number? target) target)]
    (case kind
      :warn (update st :warnings conj x)
      :boot (if-not started
              (assoc st :started true :target :first :f nil :expect nil)
              (-> st
                  (update :pulls conj {:a (:acked st) :f (:f st) :loaded nil :crashes [] :seqfail []})
                  (assoc :target (count (:pulls st)) :f nil :expect nil)))
      (if-not started
        st
        (case kind
          :crash (cond idx (update-in st [:pulls idx :crashes] conj x)
                       :else (update st :first-crashes conj x))
          :load (let [loaded (if (= x :none) :none {:n x :crc y})
                      seen? (if idx (some? (get-in st [:pulls idx :loaded])) (some? (:first-load st)))]
                  (if seen?
                    ;; A second LOAD with no BOOT before it: the BOOT line was lost (garbled at
                    ;; power-up). Start a boot here, mark it, and judge it like any pull.
                    (let [st2 (step (update st :warnings conj
                                            (str "second LOAD with no BOOT before it, BOOT line lost: "
                                                 (if (= x :none) "LOAD none" (str "LOAD " x " " y))))
                                    [:boot])
                          st3 (assoc-in st2 [:pulls (dec (count (:pulls st2))) :missed] true)]
                      (step st3 [:load x y]))
                    (cond-> (if idx
                              (assoc-in st [:pulls idx :loaded] loaded)
                              (assoc st :first-load loaded))
                      true (assoc :expect (if (map? loaded) (inc x) 1))
                      (map? loaded) (assoc :acked loaded))))
          :weak (let [loaded (if idx (get-in st [:pulls idx :loaded]) (:first-load st))
                      seen? (if idx (some? (get-in st [:pulls idx :weak])) (some? (:first-weak st)))
                      w {:k x :m y :len z}]
                  (cond
                    (not (map? loaded))
                    (update st :warnings conj
                            (str "WEAK line outside a LOAD <n> <crc> boot, ignored: " (pr-str (str "WEAK " x " " y " " z))))
                    seen?
                    (update st :warnings conj (str "second WEAK line in one boot, ignored: " (pr-str (str "WEAK " x " " y " " z))))
                    idx (assoc-in st [:pulls idx :weak] w)
                    :else (assoc st :first-weak w)))
          :glued (let [[gk gn] x
                       ok? (case gk
                             :save+ (and (:expect st) (= gn (:expect st)))
                             :save-err (= gn (:f st)))]
                   (if ok?
                     (step (update st :warnings conj
                                   (str "complete line glued to BOOT, kept as that line, then BOOT: "
                                        (pr-str y)))
                           x)
                     (update st :warnings conj
                             (str "cut line before BOOT, treated as BOOT: " (pr-str y)))))
          :state-bad (let [loaded (if idx (get-in st [:pulls idx :loaded]) (:first-load st))
                           msg "saved state does not match its counter"]
                       (cond (not (map? loaded)) st
                             idx (update-in st [:pulls idx :seqfail] conj msg)
                             :else (update st :first-seqfail conj msg)))
          :save+ (let [e (:expect st)
                       bad (when (and e (not= x e))
                             (str "SAVE+ " x " out of order, expected " e))
                       st (assoc st :f x :expect (inc x))]
                   (cond (nil? bad) st
                         idx (update-in st [:pulls idx :seqfail] conj bad)
                         :else (update st :first-seqfail conj bad)))
          :save (cond-> (assoc st :acked {:n x :crc y})
                  (= (:f st) x) (assoc :f nil))
          :save-err (cond-> st (= (:f st) x) (assoc :f nil)))))))

(defn judge
  "Log text -> {:first-load :first-crashes :pulls [{:n :a :f :loaded :mid :verdict}] :warnings [...]}."
  [text]
  (let [st (reduce step {:pulls [] :warnings [] :first-crashes [] :first-seqfail [] :started false}
                   (parse-log text))]
    {:first-load (:first-load st)
     :first-weak (:first-weak st)
     :first-crashes (:first-crashes st)
     :first-seqfail (:first-seqfail st)
     :warnings (into (:warnings st)
                     (for [[b l w] (cons [1 (:first-load st) (:first-weak st)]
                                         (map-indexed (fn [i p] [(+ i 2) (:loaded p) (:weak p)]) (:pulls st)))
                           :when (and (map? l) (nil? w))]
                       (str "no WEAK line after LOAD in boot " b " (an older build?)")))
     :pulls (vec (map-indexed (fn [i p]
                                (assoc p :n (inc i) :mid (some? (:f p)) :verdict (judge-pull p)))
                              (:pulls st)))}))

(defn summarize
  "A judge result and N -> {:pulls :passed :failed :mid :min :weak-boots :weak-max :exit :why}.
  The weak count covers every boot with a WEAK line, boot 1 included. It never changes :exit."
  [{:keys [pulls first-weak first-seqfail first-crashes]} min-pulls]
  (let [n (count pulls)
        ks (keep :k (cons first-weak (map :weak pulls)))
        passed (count (filter #(= "PASS" (:verdict %)) pulls))
        failed (- n passed)
        why (cond-> []
              (pos? failed) (conj (str failed " pull(s) failed"))
              (seq first-seqfail) (conj (str "boot 1: " (first first-seqfail)))
              (seq first-crashes) (conj (str "boot 1: CRASH " (str/join "," first-crashes)
                                             ": the run started after a crash; send the log back"))
              (< n min-pulls) (conj (str "only " n " pull(s), need " min-pulls)))]
    {:pulls n :passed passed :failed failed
     :mid (count (filter :mid pulls)) :min min-pulls
     :weak-seen (count ks) :weak-boots (count (filter pos? ks)) :weak-max (reduce max 0 ks)
     :exit (if (empty? why) 0 1) :why why}))

;; ---------------------------------------------------------------------------------------------
;; Output and entry
;; ---------------------------------------------------------------------------------------------

(defn- shown [x] (if (nil? x) "-" (str x)))

(defn- loaded-str [l]
  (cond (nil? l) "missing" (= l :none) "none" :else (str (:n l))))

(defn- weak-str [w] (if w (str (:k w) "/" (:m w)) "-"))

(defn print-report [{:keys [first-load first-weak first-crashes first-seqfail pulls] :as res} summary]
  (println (str "boot 1 (not a pull): LOAD " (loaded-str first-load)
                (when first-weak (str ", weak " (weak-str first-weak)))
                (when (seq first-crashes) (str ", CRASH " (str/join "," first-crashes)))
                (when (seq first-seqfail) (str ", FAIL: " (str/join "; " first-seqfail)))))
  (println (format "%-5s %-8s %-10s %-8s %-9s %-7s %s" "pull" "acked" "in-flight" "loaded" "mid-save" "weak" "verdict"))
  (doseq [{:keys [n a f loaded mid weak verdict]} pulls]
    (println (format "%-5d %-8s %-10s %-8s %-9s %-7s %s" n (shown (:n a)) (shown f)
                     (loaded-str loaded) (if mid "yes" "no") (weak-str weak) verdict)))
  (println (format "pulls %d, passed %d, failed %d, mid-save %d (need %d pulls)"
                   (:pulls summary) (:passed summary) (:failed summary) (:mid summary) (:min summary)))
  (println (if (pos? (:weak-boots summary))
             (format "weak bits: %d boot(s) with k > 0, largest k %d" (:weak-boots summary) (:weak-max summary))
             (if (pos? (:weak-seen summary))
               "weak bits: no weak bits seen"
               "weak bits: not measured (no WEAK lines: an older build?)")))
  (println (if (zero? (:exit summary))
             "RESULT: OK"
             (str "RESULT: NOT OK: " (str/join "; " (:why summary))))))

(defn parse-args [args]
  (loop [as args path nil n 20]
    (cond
      (empty? as) (if path {:path path :min n} {:error "missing log file"})
      (= (first as) "--min-pulls")
      (let [v (some-> (second as) parse-long)]
        (if (and v (>= v 0)) (recur (nnext as) path v) {:error "--min-pulls needs a number >= 0"}))
      (str/starts-with? (first as) "--") {:error (str "unknown option " (first as))}
      path {:error "more than one log file"}
      :else (recur (rest as) (first as) n))))

(defn run
  "Args -> exit code. Prints the report to *out*, warnings and errors to *err*."
  [args]
  (let [{:keys [path min error]} (parse-args args)
        usage "usage: bb powerpull.bb <log> [--min-pulls N]"]
    (if error
      (do (binding [*out* *err*] (println (str error "\n" usage))) 2)
      (let [text (try (slurp path) (catch Exception e
                                     (binding [*out* *err*]
                                       (println (str "cannot read " path ": " (ex-message e))))
                                     nil))]
        (if (nil? text)
          2
          (let [res (judge text)
                summary (summarize res min)]
            (binding [*out* *err*]
              (doseq [w (:warnings res)] (println (str "warning: " w))))
            (print-report res summary)
            (:exit summary)))))))

(when (= *file* (System/getProperty "babashka.file"))
  (System/exit (run *command-line-args*)))
