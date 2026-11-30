(ns rig.s3-double
  "A throwaway S3 station app: the harness's double for WS-FK's real one (WS-FK-1), which will
  live in hw/factory/station/. It runs one unit through the rig's Linux capabilities
  (CADR-0215): read the cradle and pogo lines, flash F with the :flash tool, ask the unit (+ 1 1)
  on its :unit port, keep the hash-chained log, the yield sheet and the signed head in its own
  files and export them, and on a pass offer the OTP write, which the host's guard allows only
  for the chip it flashed in this seating, with both hold buttons down.
  Chinese first, English second (factory-test.md §13). START is :k/eq, Retry :k/del,
  Call :k/ans, 中文/EN :k/mr. STOP comes as :k/c after the host has already cut the unit's power,
  let go of the arm and killed any running tool: mid-run the unit is logged as not tested (not a
  fail), and the station waits for the unit to come out. If the arm still reads closed 2.5 s
  after STOP (the host pulsed its release twice), the station logs the fault X0-11.
  Codes, their texts and actions come from the host's read-only file \"codes\" (WS-FK's
  hw/factory/codes.toml, never a copy): retry (a second fail goes to NG), again (the station is at
  fault: never NG, the third time call), ng, call; the same code on three units in a row is X0-06.
  Without the file the station fails closed: no START. The host's file \"host\" says :public in a
  public build (the website), where the line's cheers stay off the screen."
  (:require [clojure.string :as s]))

(def lamp {:green 17 :amber 27 :red 22})
;; The cradle's input lines (the stub pin map): seated, arm, two pogo pins.
(def inputs {:seated 26 :arm 16 :p0 20 :p1 21})
;; The station's files are named for its dim sum (calc_linux::stations): S3 is cha_siu_bao, one
;; set a day (cx's :today, the station's own date): cha_siu_bao-2026-11-29.log, .csv, .sig.
(def stem "cha_siu_bao")

(defn fname [m ext]
  (str stem (if (:day m) (str "-" (:day m)) "") ext))
(def genesis "0000000000000000000000000000000000000000000000000000000000000000")

(def words
  {:put    ["放入设备,压下测试臂" "Seat the unit, close the arm"]
   :start  ["按 开始" "Press START"]
   :pogo   ["检测接触..." "Checking contact..."]
   :flash  ["烧录中..." "Flashing..."]
   :ask    ["串口测试..." "Serial test..."]
   :pass   ["合格" "PASS"]
   :ng     ["不良" "FAIL"]
   :otp    ["双手按住两侧按钮,再按开始" "Hold both side buttons, press START"]
   :fusing ["写入熔丝..." "Writing OTP..."]
   :fused  ["熔丝已写入" "OTP written"]
   :retry  ["按 重试" "Press RETRY"]
   :stopped ["已停止 · 未测试" "Stopped · not tested"]
   :remove ["取出设备,按开始" "Remove the unit, press START"]
   :wait   ["日志读取中" "Reading the log"]
   :nocodes ["无故障代码表,请呼叫组长" "No code table: call the line lead"]})

;; A code's [zh en action]; a code the file lacks is shown as itself, and calls the line lead.
(defn text-of [m code] (get-in m [:codes :codes code] [code code :call]))
(defn action-of [m code] (nth (text-of m code) 2))
(def fails #{:retry :again :ng :call})

;; For the people on the line: a cheer under each PASS, in turn, and a thank-you every 100th unit.
;; 加油 reads in Mandarin (jiāyóu) and Cantonese (gaa yau); 搞掂 and 多谢 are Cantonese.
(def cheers ["加油!" "搞掂!" "好嘢!" "漂亮!" "稳!" "顺利!"])

(defn cheer [m]
  (let [n (:passes m 0)]
    (if (and (pos? n) (zero? (mod n 100)))
      (str "第" n "台 · 辛苦了!")
      (nth cheers (mod (dec n) (count cheers))))))

;; The tower light follows the station's state, as the rig manual's table says (factory-test.md
;; §13, 50-rig-manual.md "The rig at a glance"): a set of lamps, steady or blinking with a half
;; period in ms. Green slow: ready. Amber steady: testing. Amber blinking: waiting for the
;; operator. Green steady: OK. Red flashing: NG. Red and amber flashing: the rig's own fault.
(def slow 1000)
(def blink 500)
(def flash 300)

(defn x-code? [code] (and (string? code) (s/starts-with? code "X")))

(defn pattern [m]
  (let [step (:step m)]
    (cond
      (:nocodes m) [#{:red :amber} flash]
      (= step :idle) [#{:green} slow]
      (contains? #{:boot :pogo :flash :ask :fusing} step) [#{:amber} nil]
      (contains? #{:pass :fused} step) [#{:green} nil]
      (contains? #{:again :stopped} step) [#{:amber} blink]
      (and (= step :call) (x-code? (:code m))) [#{:red :amber} flash]
      (contains? #{:retry :ng :call} step) [#{:red} flash]
      :else [#{} nil])))

(defn lamps [lit]
  (mapv (fn [[k pin]] [:io/write pin (if (contains? lit k) 1 0)]) lamp))

;; After each event: a new pattern starts lit; a blinking one turns over when its time comes.
;; Writes go out only when the lit set changes.
(defn light [m now timer?]
  (let [[on half :as p] (pattern m)
        m (cond
            (not= p (:pat m)) (assoc m :pat p :phase true :blink-at (when half (+ now half)))
            (and half timer? (>= now (:blink-at m)))
            (assoc m :phase (not (:phase m)) :blink-at (+ now half))
            :else m)
        lit (if (or (nil? half) (:phase m)) on #{})]
    (if (= lit (:lit m))
      [m []]
      [(assoc m :lit lit) (lamps lit)])))

(defn init-from-log [m cx]
  [m
   (-> (mapv (fn [[_ pin]] [:io/pin pin :out]) lamp)
       (conj [:serial/open :u :unit] [:file/read :codes "codes"] [:file/read :host "host"]
             [:file/read :log (fname {:day (:today cx)} ".log")]))])

;; The chain's head is kept in the store after each record, so a restart goes on without reading a
;; day's log back (a file over 16 KB can't be read). With no saved head for today, the log is read.
(defn init* [cx]
  (let [saved (get-in cx [:saved :rig/chain])
        m {:step :boot :zh true :chip nil :code nil :head nil :n 0 :got {} :day (:today cx)}]
    (if (and saved (= (:day saved) (:today cx)) (:head saved))
      [(assoc m :step :idle :head (:head saved) :n (:n saved) :passes (:passes saved 0))
       (-> (mapv (fn [[_ pin]] [:io/pin pin :out]) lamp)
           (conj [:serial/open :u :unit] [:file/read :codes "codes"] [:file/read :host "host"]))]
      (init-from-log m cx))))

(defn init [cx]
  (let [[m fx] (init* cx)
        [m2 fx2] (light m (:now cx 0) false)]
    [m2 (into fx fx2)]))

(defn chip-of [out]
  (some (fn [l] (let [l (s/trim l)]
                  (when (s/starts-with? l "chipid:") (s/trim (subs l 7)))))
        (s/split-lines out)))

;; One log record: appended with the head it follows, then hashed for the next. The yield
;; sheet gets a row, and the signed head and all three files go to the export folder.
(defn record [m result code]
  (let [n (inc (:n m))
        line (pr-str {:n n :prev (:head m) :station "S3" :chip (:chip m)
                      :result result :code code})]
    [(assoc m :n n :head nil)
     [[:file/append :log (fname m ".log") line]
      [:file/append :csv (fname m ".csv") (str n "," (:chip m) "," (name result) "," (or code ""))]
      [:sha256 :head line]]]))

(defn finish [m ok code]
  (if ok
    (let [m (assoc (update m :passes (fnil inc 0)) :step :pass :code nil :tries 0 :agains 0)
          [m2 fx] (record m :pass nil)]
      [m2 fx])
    (let [act (action-of m code)
          ;; retry: a second fail is NG. again: the station's fault, never NG; the third is call.
          act (cond (and (= act :retry) (pos? (:tries m 0))) :ng
                    (and (= act :again) (>= (:agains m 0) 2)) :call
                    :else act)
          streak (if (and (= act :ng) (= code (:last-code m))) (inc (:streak m 0)) 1)
          [act code] (if (and (= act :ng) (>= streak 3)) [:call "X0-06"] [act code])
          m (assoc m :step act :code code
                   :tries (if (= act :retry) 1 0)
                   :agains (if (= act :again) (inc (:agains m 0)) 0)
                   :last-code (if (= act :ng) code (:last-code m))
                   :streak (if (= act :ng) streak (:streak m 0))
                   :called (or (:called m) (= act :call)))
          [m2 fx] (record m act code)]
      [m2 fx])))

(defn contact [m]
  (let [g (:got m)]
    (cond
      (not= 1 (:seated g)) (finish m false "X0-03")
      (not= 1 (:arm g))    (finish m false "X0-02")
      (not (and (= 1 (:p0 g)) (= 1 (:p1 g)))) (finish m false "U3-03")
      :else [(assoc m :step :flash) [[:tool/run :f :flash {:image "F"}]]])))

(defn on-head [m h]
  ;; A new head: sign it and export the day's files (the stick and the gadget drive read them).
  [(assoc m :head h)
   [[:sign :sig h]
    [:store/put :rig/chain {:day (:day m) :n (:n m) :head h :passes (:passes m 0)}]]])

;; A new day starts new files, each its own chain from the genesis head.
(defn new-day [m cx]
  (if (= (:today cx) (:day m))
    m
    (assoc m :day (:today cx) :head genesis :n 0 :passes 0)))

(defn upd* [m e cx]
  (case (first e)
    :file/data
    (case (second e)
      :codes [(assoc m :codes (read-string (nth e 2))) []]
      :host [(assoc m :public (:public (read-string (nth e 2)))) []]
      :log
      (let [ls (remove s/blank? (s/split-lines (nth e 2)))]
        (if (empty? ls)
          [(assoc m :step :idle :head genesis) []]
          [(assoc m :step :idle :n (count ls)) [[:sha256 :head (last ls)]]]))
      [m []])
    :file/error
    (cond
      (= (second e) :codes) [(assoc m :nocodes true) []]
      (= (second e) :host) [m []]
      (and (= (second e) :log) (= (nth e 2) :no-such)) [(assoc m :step :idle :head genesis) []]
      :else [(assoc m :step :call :code "X0-12" :called true) []])
    :sign/done
    (case (second e)
      :head (on-head m (nth e 2))
      :sig  [m [[:file/append :sig (fname m ".sig") (pr-str {:n (:n m) :head (:head m) :sig (nth e 2)})]
                [:file/export :x (fname m ".log")] [:file/export :x (fname m ".csv")]
                [:file/export :x (fname m ".sig")]]]
      [m []])
    :sign/error [(assoc m :step :call :code "X0-12" :called true) []]
    :timer
    ;; The arm check is due: it is spent either way, so a stale one never holds the timer.
    (if (and (:arm-check m) (>= (:now cx) (:arm-check m)))
      [(dissoc m :arm-check)
       (if (= (:step m) :stopped) [[:io/read :arm-check (:arm inputs)]] [])]
      [m []])
    :io/data
    (if (= (second e) :arm-check)
      (if (and (= (:step m) :stopped) (= 1 (nth e 2)))
        (record (assoc m :step :call :code "X0-11" :called true) :station-fault "X0-11")
        [m []])
    (if (= (:step m) :pogo)
      (let [m2 (assoc-in m [:got (second e)] (nth e 2))]
        (if (= (count (:got m2)) (count inputs)) (contact m2) [m2 []]))
      [m []]))
    :tool/done
    (let [[_ tag r] e]
      (cond
        (and (= tag :f) (= (:step m) :flash))
        (if (:ok r)
          [(assoc m :step :ask :chip (chip-of (:out r))) [[:serial/send :u "(+ 1 1)"]]]
          (finish m false "F3-08"))
        (and (= tag :o) (= (:step m) :fusing))
        (if (:ok r)
          (let [[m2 fx] (record (assoc m :step :fused) :fused nil)] [m2 fx])
          (let [[m2 fx] (record (assoc m :step :pass :code "F3-10") :otp-ng "F3-10")] [m2 fx]))
        :else [m []]))
    :tool/error
    (let [[_ tag why] e]
      (cond
        (= tag :o) [(assoc m :step :pass :code "F3-10") []]
        (= tag :f) (finish m false "F3-08")
        :else [m []]))
    :serial/line
    (if (= (:step m) :ask)
      (if (= "2" (s/trim (nth e 2))) (finish m true nil) (finish m false "U3-02"))
      [m []])
    :serial/error
    (if (= (:step m) :ask) (finish m false "U3-02") [m []])
    :key
    (let [k (second e)]
      (cond
        ;; STOP mid-run: the unit is not tested, which is not a fail (no code, not in the passes).
        (and (= k :k/c) (contains? #{:pogo :flash :ask :fusing} (:step m)))
        (record (assoc m :step :stopped :code nil :arm-check (+ (:now cx) 2500)) :not-tested nil)
        (= k :k/mr) [(assoc m :zh (not (:zh m))) []]
        (= k :k/ans) [(assoc m :called true) []]
        (and (= k :k/eq) (contains? #{:idle :stopped :retry :again} (:step m)) (:head m) (:codes m))
        [(assoc (new-day m cx) :step :pogo :got {} :chip nil :code nil)
         (mapv (fn [[t pin]] [:io/read t pin]) inputs)]
        (and (= k :k/eq) (= (:step m) :pass) (:chip m))
        [(assoc m :step :fusing :code nil) [[:tool/run :o :otp {:chip (:chip m)}]]]
        (and (= k :k/del) (contains? (into fails #{:pass :fused}) (:step m)) (:head m))
        [(assoc m :step :idle :chip nil :code nil) []]
        :else [m []]))
    [m []]))

(defn upd [m e cx]
  (let [[m2 fx] (upd* m e cx)
        [m3 fx2] (light m2 (:now cx 0) (= (first e) :timer))]
    [m3 (into fx fx2)]))

(defn say [m k] (get words k ["" ""]))

(defn lines-for [m]
  (cond
    (and (:nocodes m) (not= (:step m) :boot)) (say m :nocodes)
    (fails (:step m)) (let [[zh en] (text-of m (:code m))] [zh en])
    :else
  (case (:step m)
    :boot  (say m :wait)
    :idle  (say m :put)
    :pogo  (say m :pogo)
    :flash (say m :flash)
    :ask   (say m :ask)
    :pass  (say m :pass)
    :ng    (say m :ng)
    :fusing (say m :fusing)
    :fused (say m :fused)
    :stopped (say m :stopped)
    ["" ""])))

;; An action's words: 重试 and the English up to its first colon or full stop.
(defn action-words [m act]
  (let [[zh en] (get-in m [:codes :actions act] ["" ""])]
    [zh (first (s/split en #"[:.]"))]))

(defn view [m size]
  (let [[zh en] (lines-for m)
        [a b] (if (:zh m) [zh en] [en zh])
        hint (cond (= (:step m) :idle) (say m :start)
                   (= (:step m) :pass) (say m :otp)
                   (fails (:step m)) (action-words m (:step m))
                   (= (:step m) :fused) (say m :retry)
                   (= (:step m) :stopped) (say m :remove)
                   :else ["" ""])
        h1 (if (:zh m) (first hint) (second hint))]
    (into
     [[:clear]
      [:fill 0 0 240 20 {:ink :black}]
      [:text 4 2 "S3 成品测试 Final test" {:ink :white}]
      [:text 120 36 a {:align :center}]
      [:text 120 60 b {:align :center}]
      [:text 120 80 (if (and (= (:step m) :pass) (not (:public m))) (cheer m) "") {:align :center :ink :forest}]
      [:text 120 100 h1 {:align :center}]
      [:text 4 140 (str "ID " (or (:chip m) "-") (if (:code m) (str "  " (:code m)) "")) {}]]
     (if (:called m) [[:text 236 140 "呼叫" {:align :right}]] []))))

(defn subscriptions [m]
  (let [ts (remove nil? [(:arm-check m) (:blink-at m)])]
    (if (seq ts) {:timer (apply min ts)} {})))

(def app
  {:init init :update upd :view view :subs subscriptions
   :input #{:raw} :uses #{:io :serial :file :tool :sign} :screen :stretch
   :store {:rig/chain 200}})
