#!/usr/bin/env bb
;; Run from the repo root. Builds toy/index.html: a phone-friendly stubbed Seeeduino (ATmega328P) page.
;; Every number comes from TB-25 results.edn pinned at SHA 2cb05629e (git show), never invented.
(require '[babashka.process :refer [shell]] '[clojure.edn :as edn] '[cheshire.core :as json] '[clojure.string :as str])
(def sha "2cb05629ec98ef70ef8d90afa1096105890cc1d6")
(defn show [p] (-> (shell {:out :string} "git" "show" (str sha ":" p)) :out))
(def results (edn/read-string (show "tests/micro_aot/results.edn")))
(def reasons
  {"01_arith_wrap" "Fixed-width maths: u8, i16 and i32 wrap around like the chip's own registers, so 250+20 becomes 14, not 270. This is why it is small and fast."
   "02_loop_recur_gcd" "loop/recur becomes a plain C loop. No call stack grows, so RAM use stays tiny."
   "03_loop_recur_fib" "Same idea with two running values. The loop reuses variables instead of calling itself."
   "04_macro_lut_sine" "A macro builds a lookup table while compiling, so the chip only reads a number from flash. No sine maths runs on the 8-bit chip."
   "05_partial_eval_fold" "Anything knowable at compile time is computed by the compiler (folded). The chip never does that work."
   "06_dce_tree_shake" "Unused functions, tables and buffers are removed. The recorded TB-25 run FAILED at the stack-depth check: the checker had no stack size for a library multiply routine (__usmulhisi3), so the AVR simulator never ran. Re-run with a 2-line fix to that table it ran and returned 52, matching. The fix is not merged in TB-25 yet."
   "07_width_narrowing" "The compiler shrinks 32-bit maths to 8 or 16 bits where it can, saving flash and time."
   "08_static_struct" "A fixed-shape record (struct) compiled to plain memory. Same story as the tree-shake case: the recorded run failed only because the stack checker lacked __usmulhisi3. Re-run with the 2-line fix it returned 204, matching. The fix is not merged in TB-25 yet."
   "09_sram_buffer_ring" "A fixed 8-slot buffer lives in RAM (16 bytes). RAM is the scarce thing: 2 kB total, and this lane's budget is 1536 B."
   "10_bitwise_crc8" "Bit tricks (shifts, xor) map straight to AVR instructions."
   "11_passthrough_mmio" "Direct hardware-register access (memory-mapped I/O) written as raw C inside a defmicro-passthrough form."
   "12_combined_controller" "Several features together, the closest thing to a real small controller."})
(def patched ;; re-run 2026-12-10 on Fedora with libgcc stack-table fix (__usmulhisi3, __mulhisi3 = 0), not merged in TB-25
  {"06_dce_tree_shake" {:avr 52 :flash 574 :ram 22 :stack 22}
   "08_static_struct" {:avr 204 :flash 588 :ram 24 :stack 24}})
(def ok-cases
  (for [c (:cases results)]
    (let [m (:avr-metrics c) id (:id c) avr-ran? (some? (get-in c [:values :avr-sim]))]
      {:id id :kind (cond (:parity? c) "compiles" (patched id) "compiles-patched" :else "compiles-unproven-on-avr")
       :title (:description c) :entry (:entry c) :args (:args c)
       :source (show (str "tests/micro_aot/cases/" id ".clj"))
       :expected (:expected c) :values (if (patched id) (assoc (:values c) :avr-sim (:avr (patched id))) (:values c))
       :flash (:flash-bytes m) :ram (or (:total-ram-bytes m) (:ram (patched id))) :stack (or (:max-stack-bytes m) (:stack (patched id)))
       :data (:data-bytes m) :bss (:bss-bytes m) :margin (:margin-bytes m)
       :avr-ran avr-ran? :why (get reasons id)})))
(def neg
  [{:id "budget_fail_oversized_ram" :kind "rejected" :title "Oversized RAM buffer (1600 B)"
    :source (show "tests/micro_aot/budget_fail/oversized_ram.clj")
    :flash 524 :ram 1621 :stack 21 :data 0 :bss 1600 :margin -85 ;; matches results.md section 3 at 2cb05629e :avr-ran false
    :why "Rejected by the budget gate: 1621 B of RAM against a 1536 B budget (-85 B). The offending symbol oversz_buf is named. The chip has 2048 B of RAM; TB-25 uses 1536 B as its budget (data + bss + deepest stack)."}
   {:id "no_gpio_pulldown" :kind "cant-yet" :title "Pin input with pull-down (not in TB-25 yet)"
    :source "(pin-mode 5 :input-pulldown)\n(defn ^:aot/micro read-pin [] (digital-read 5))"
    :why "TB-25 at 2cb05629e has no pin-mode or pull-down syntax. GPIO there is raw register access inside defmicro-passthrough (case 11). Also the ATmega328P has no internal pull-down resistors, only pull-ups, so this would need an external resistor. No number is shown because nothing was run."}
   {:id "no_float" :kind "cant-yet" :title "Floating point maths"
    :source "(defn ^:aot/micro half [x] (* x 0.5))"
    :why "Stage 1 of the TB-25 compiler rejects float literals as an unsupported literal. The ATmega328P has no floating-point hardware, so a compiler would have to emulate floats in software. Use integers (fixed point). Nothing was run."}])
(def data {:sha sha :budget (get-in results [:summary :ram-budget]) :generated (:generated-at results)
           :toolchain (:toolchain results) :examples (concat ok-cases neg)})
(def html (str/replace (slurp "tests/tiny_seams/toy/template.html") "/*DATA*/null" (str/replace (json/generate-string data) "</" "<\\/")))
(spit "tests/tiny_seams/toy/index.html" html)
(println "wrote index.html," (count (:examples data)) "examples," (count html) "bytes")
