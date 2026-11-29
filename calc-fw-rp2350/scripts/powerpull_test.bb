;; Tests for powerpull.bb: bb calc-fw-rp2350/scripts/powerpull_test.bb (from any directory).
;; Runs every fixture through judge/summarize and run (exit codes). Exits 1 on any failure.
(require '[clojure.java.io :as io] '[clojure.string :as str])

(def here (-> (System/getProperty "babashka.file") io/file .getCanonicalFile .getParentFile))
(load-file (str (io/file here "powerpull.bb")))
(defn fx [name] (str (io/file here "fixtures" name)))

(def passes (atom 0))
(def fails (atom 0))
(defn check [label expected actual]
  (if (= expected actual)
    (swap! passes inc)
    (do (swap! fails inc)
        (println (str "FAIL " label "\n  expected " (pr-str expected) "\n  actual   " (pr-str actual))))))

(defn nl
  "Output text with Windows line ends (\\r\\n) turned into \\n: bb println writes \\r\\n on Windows."
  [x] (str/replace (str x) "\r\n" "\n"))

(defn run-code [& args]
  (let [err (java.io.StringWriter.)
        out (java.io.StringWriter.)]
    (binding [*out* out *err* err]
      (let [code (run (vec args))]
        {:code code :out (nl out) :err (nl err)}))))

(def P "PASS")
;; [file min-pulls expected-verdicts expected-mid-count expected-exit]
(def cases
  [["pass_22.log" 20 (vec (repeat 22 P)) 11 0]
   ["rollback.log" 3 [P "FAIL: rollback" P] 0 1]
   ["newer.log" 3 [P "FAIL: newer" P] 1 1]
   ["crc_mismatch.log" 3 [P "FAIL: crc mismatch" P] 0 1]
   ["missing_load.log" 3 [P "FAIL: missing LOAD" P] 0 1]
   ["crash.log" 3 [P "FAIL: CRASH watchdog" P] 0 1]
   ["load_none_after_acked.log" 2 ["FAIL: LOAD none after acked" P] 0 1]
   ["load_none_unacked.log" 2 [P P] 1 0]
   ["half_line.log" 2 [P P] 1 0]
   ["fewer_than_20.log" 20 (vec (repeat 5 P)) 1 1]
   ["fewer_than_20.log" 5 (vec (repeat 5 P)) 1 0]
   ["crlf.log" 3 (vec (repeat 3 P)) 1 0]
   ["save_error.log" 3 [P P "FAIL: newer"] 0 1]
   ["weak_zero.log" 3 [P P P] 1 0]
   ["weak_some.log" 3 [P P P] 0 0]
   ["no_weak.log" 2 [P P] 0 0]
   ["weak_malformed.log" 3 [P P P] 0 0]
   ["weak_after_none.log" 3 [P P P] 0 0]
   ["missed.log" 2 ["FAIL: missed BOOT; rollback" P] 1 1]
   ["seq_gap.log" 2 [P P] 0 1]
   ["glued_save.log" 2 ["FAIL: rollback" P] 0 1]
   ["state_mismatch.log" 2 ["FAIL: saved state does not match its counter" P] 0 1]
   ["crash_boot1.log" 2 [P P] 0 1]
   ["glued_plus_cut.log" 2 [P P] 0 0]
   ["glued_plus_whole.log" 2 [P P] 1 0]
   ["glued_load_cut.log" 3 [P "FAIL: missing LOAD" P] 0 1]
   ["seq_after_load.log" 3 [P "FAIL: SAVE+ 5 out of order, expected 4" P] 0 1]])

(doseq [[file n verdicts mid code] cases]
  (let [label (str file " --min-pulls " n)
        res (judge (slurp (fx file)))
        s (summarize res n)
        r (run-code (fx file) "--min-pulls" (str n))]
    (check (str label " verdicts") verdicts (mapv :verdict (:pulls res)))
    (check (str label " mid-save count") mid (:mid s))
    (check (str label " summary exit") code (:exit s))
    (check (str label " run exit") code (:code r))
    (check (str label " report has RESULT") true (boolean (re-find #"RESULT: (OK|NOT OK)" (:out r))))))

;; Specific details
(let [res (judge (slurp (fx "pass_22.log")))]
  (check "pass_22 first boot LOAD none" :none (:first-load res))
  ;; pass_22 is an old-build log: the only warnings are the missing-WEAK ones (one per LOAD <n> <crc> boot)
  (check "pass_22 only missing-WEAK warnings" true
         (every? #(str/starts-with? % "no WEAK line after LOAD in boot") (:warnings res))))

(let [res (judge (slurp (fx "half_line.log")))]
  (check "half_line: one malformed warning (SAVE 3), SA is silent" 1
         (count (remove #(str/starts-with? % "no WEAK line") (:warnings res))))
  (check "half_line: pull 1 mid-save" [true false] (mapv :mid (:pulls res))))

(let [res (judge (slurp (fx "save_error.log")))]
  (check "save_error: pull 1 in-flight cleared by SAVE!" [nil nil nil] (mapv :f (:pulls res)))
  (check "save_error: acked after SAVE!" [1 2 2] (mapv #(get-in % [:a :n]) (:pulls res))))

(let [res (judge (slurp (fx "crlf.log")))
      lf (judge (str/replace (slurp (fx "crlf.log")) "\r\n" "\n"))]
  (check "crlf and lf give the same pulls" (:pulls lf) (:pulls res)))

;; Inline cases
(defn verdicts [text] (mapv :verdict (:pulls (judge text))))
(check "no BOOT: zero pulls" [] (verdicts "SAVE+ 1\nSAVE 1 aaaaaaaa\n"))
(check "empty log exit 1" 1 (:exit (summarize (judge "") 20)))
(check "empty log with --min-pulls 0 exit 0" 0 (:exit (summarize (judge "") 0)))
(check "cut line glued to BOOT counts as a boot"
       [P] (verdicts "BOOT\nLOAD none\nSAVE+ 1\nSAVE 1 aaaaaaaa\nSAVE+ 2\nSAVE 2 9aBOOT\nLOAD 2 bbbbbbbb\n"))
(check "a second LOAD in one boot is a missed BOOT: its own FAIL pull"
       ["FAIL: rollback" "FAIL: missed BOOT; newer"] (verdicts "BOOT\nLOAD none\nSAVE 2 aaaaaaaa\nBOOT\nLOAD 1 11111111\nLOAD 2 aaaaaaaa\n"))
(check "a pull restoring in-flight n is the base of the next"
       [P P] (verdicts (str "BOOT\nLOAD none\nSAVE 1 aaaaaaaa\nSAVE+ 2\n"
                            "BOOT\nLOAD 2 cccccccc\nBOOT\nLOAD 2 cccccccc\n")))
(check "uppercase hex crc is malformed (ignored, warned)"
       1 (count (:warnings (judge "BOOT\nSAVE 1 AAAAAAAA\n"))))
(check "load with no hex crc is malformed, so missing LOAD"
       ["FAIL: missing LOAD"] (verdicts "BOOT\nLOAD none\nBOOT\nLOAD 1\n"))

;; WEAK lines (PPL1-T4)
(defn weak-warnings [res] (filter #(str/includes? % "WEAK") (:warnings res)))
(let [res (judge (slurp (fx "weak_zero.log")))
      s (summarize res 3)]
  (check "weak_zero: no warnings" [] (:warnings res))
  (check "weak_zero: k/m per boot" [{:k 0 :m 8 :len 322} {:k 0 :m 8 :len 322} {:k 0 :m 8 :len 322}]
         (mapv :weak (:pulls res)))
  (check "weak_zero: no boots with k > 0" [0 0] [(:weak-boots s) (:weak-max s)])
  (check "weak_zero: summary line" true
         (str/includes? (:out (run-code (fx "weak_zero.log") "--min-pulls" "3")) "\nweak bits: no weak bits seen\n")))
(let [res (judge (slurp (fx "weak_some.log")))
      s (summarize res 3)
      out (:out (run-code (fx "weak_some.log") "--min-pulls" "3"))]
  (check "weak_some: no warnings" [] (:warnings res))
  (check "weak_some: counted" [1 2] [(:weak-boots s) (:weak-max s)])
  (check "weak_some: row 1 shows 0/8" true (boolean (re-find #"(?m)^1 .* 0/8 +PASS$" out)))
  (check "weak_some: row 2 shows 2/8" true (boolean (re-find #"(?m)^2 .* 2/8 +PASS$" out)))
  (check "weak_some: summary line" true
         (str/includes? out "\nweak bits: 1 boot(s) with k > 0, largest k 2\n"))
  (check "weak_some: RESULT OK" true (str/includes? out "RESULT: OK")))
(let [res (judge (slurp (fx "no_weak.log")))
      out (:out (run-code (fx "no_weak.log") "--min-pulls" "2"))]
  (check "no_weak: one warning per boot with LOAD n crc"
         ["no WEAK line after LOAD in boot 2 (an older build?)"
          "no WEAK line after LOAD in boot 3 (an older build?)"] (:warnings res))
  (check "no_weak: row shows -" true (boolean (re-find #"(?m)^1 .* - +PASS$" out)))
  (check "no_weak: not measured" true
         (str/includes? out "\nweak bits: not measured (no WEAK lines: an older build?)\n"))
  (check "no_weak: never says no weak bits seen" false (str/includes? out "no weak bits seen")))
(check "pass_22 (old fixture): not measured" true
       (str/includes? (:out (run-code (fx "pass_22.log"))) "\nweak bits: not measured (no WEAK lines: an older build?)\n"))
(let [res (judge (slurp (fx "weak_malformed.log")))]
  (check "weak_malformed: two malformed warnings" 2
         (count (filter #(str/starts-with? % "malformed line ignored: \"WEAK") (:warnings res))))
  (check "weak_malformed: ignored, so boots 2 and 3 have no weak" [nil nil {:k 0 :m 8 :len 322}]
         (mapv :weak (:pulls res))))
(let [res (judge (slurp (fx "weak_after_none.log")))
      s (summarize res 3)]
  (check "weak_after_none: warned once" 1 (count (filter #(str/includes? % "outside a LOAD") (:warnings res))))
  (check "weak_after_none: ignored (k = 3 not counted)" [0 0] [(:weak-boots s) (:weak-max s)]))
(let [res (judge "BOOT\nLOAD none\nBOOT\nLOAD 1 aaaaaaaa\nWEAK 0 8 2BOOT\nLOAD 1 aaaaaaaa\nWEAK 0 8 322\n")]
  (check "WEAK glued to BOOT: cut-line warning, then a new boot" 2 (count (:pulls res)))
  (check "WEAK glued to BOOT: boot 2 has no weak, boot 3 has" [nil {:k 0 :m 8 :len 322}] (mapv :weak (:pulls res)))
  (check "WEAK glued to BOOT: a cut-line warning" 1
         (count (filter #(str/starts-with? % "cut line before BOOT") (:warnings res)))))
(check "a WEAK line never changes a verdict"
       (verdicts "BOOT\nLOAD none\nSAVE 1 aaaaaaaa\nBOOT\nLOAD 1 aaaaaaaa\n")
       (verdicts "BOOT\nLOAD none\nSAVE 1 aaaaaaaa\nBOOT\nLOAD 1 aaaaaaaa\nWEAK 8 8 24\n"))

;; Missed BOOT and SAVE+ order (review fix)
(let [res (judge (slurp (fx "missed.log")))
      r (run-code (fx "missed.log") "--min-pulls" "2")]
  (check "missed: a warning names the lost BOOT" 1
         (count (filter #(str/starts-with? % "second LOAD with no BOOT before it") (:warnings res))))
  (check "missed: exit 1 and the row shows the FAIL" [1 true]
         [(:code r) (str/includes? (:out r) "FAIL: missed BOOT; rollback")]))
(let [res (judge (slurp (fx "seq_gap.log")))
      s (summarize res 2)]
  (check "seq_gap: boot 1 has the SAVE+ failure, so exit 1 with no failed pull"
         [1 0 true] [(:exit s) (:failed s) (str/includes? (first (:why s)) "SAVE+ 4 out of order, expected 3")]))
(check "SAVE+ after LOAD none must be 1"
       ["FAIL: SAVE+ 2 out of order, expected 1"]
       (verdicts "BOOT\nLOAD none\nBOOT\nLOAD none\nSAVE+ 2\n"))

;; A log cut mid-line (no newline at the end)
(let [res (judge (slurp (fx "cut_tail.log")))
      s (summarize res 2)]
  (check "cut_tail: PASS, PASS and exit 0" [[P P] 0] [(mapv :verdict (:pulls res)) (:exit s)])
  (check "cut_tail: one warning for the cut last line" 1
         (count (filter #(str/starts-with? % "last line is cut") (:warnings res)))))
(check "text ending in a newline has no cut-line warning" []
       (filter #(str/starts-with? % "last line is cut") (:warnings (judge "BOOT\nLOAD none\nSAVE+ 1\n"))))

;; Review fixes: state check, glued complete line, boot-1 CRASH, Windows line ends
(let [out (:out (run-code (fx "crash_boot1.log") "--min-pulls" "2"))]
  (check "boot-1 CRASH: summary names it" true
         (str/includes? out "boot 1: CRASH watchdog: the run started after a crash; send the log back")))
(check "glued complete SAVE kept, then BOOT: acked 3 -> LOAD 2 is a rollback"
       ["FAIL: rollback"] (verdicts "BOOT\nLOAD none\nSAVE 3 ccccccccBOOT\nLOAD 2 bbbbbbbb\n"))
(check "glued cut SAVE (crc not 8 hex) is still dropped as a cut line"
       [P] (verdicts "BOOT\nLOAD none\nSAVE 3 ccccBOOT\nLOAD none\n"))
(check "the state-bad line before any LOAD is ignored"
       [P] (verdicts "BOOT\nLOAD none\nBOOT\n!! saved state is not the state of counter 4\nLOAD none\n"))
(check "glued SAVE+ cut short is dropped, no out-of-order FAIL"
       true (empty? (filter #(str/includes? % "out of order") (mapcat :seqfail (:pulls (judge (slurp (fx "glued_plus_cut.log"))))))))
(check "glued SAVE! with n = in-flight is kept (clears f)"
       [nil] (mapv :f (:pulls (judge "BOOT\nLOAD none\nSAVE+ 1\nSAVE! 1BOOT\nLOAD none\n"))))
(check "glued SAVE! with another n is dropped as cut (f stays)"
       [1] (mapv :f (:pulls (judge "BOOT\nLOAD none\nSAVE+ 1\nSAVE! 3BOOT\nLOAD none\n"))))
;; Windows: bb println writes \r\n. The same normaliser must make the summary checks work.
(check "nl turns CRLF output into LF, so the summary line check holds"
       true (str/includes? (nl "x\r\nweak bits: no weak bits seen\r\nRESULT: OK\r\n") "\nweak bits: no weak bits seen\n"))

;; CLI exit codes
(check "no args exit 2" 2 (:code (run-code)))
(check "missing file exit 2" 2 (:code (run-code (fx "nope.log"))))
(check "bad --min-pulls exit 2" 2 (:code (run-code (fx "crlf.log") "--min-pulls" "x")))
(check "unknown option exit 2" 2 (:code (run-code (fx "crlf.log") "--bogus")))
(check "default min 20: pass_22 exit 0" 0 (:code (run-code (fx "pass_22.log"))))
(check "default min 20: fewer_than_20 exit 1" 1 (:code (run-code (fx "fewer_than_20.log"))))
(check "half_line warning goes to stderr" true
       (boolean (re-find #"warning" (:err (run-code (fx "half_line.log") "--min-pulls" "2")))))

(println (str @passes " passed, " @fails " failed"))
(System/exit (if (zero? @fails) 0 1))
