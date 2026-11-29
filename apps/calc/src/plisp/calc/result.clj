(ns plisp.calc.result
  "What line 2 says of a printed value (CLC1-T6): the Exact, Decimal and Scientific views, with the
  BigInt `N` hidden. A port of calc-core/src/views.rs; docs/CONTRACTS.md §14.6, §14.9. Pure, whole
  numbers only. No character literals, no interop (TB-14-F1)."
  (:require [clojure.string :as str]))

(def result-cols
  "calc-core editor.rs `RESULT_COLS`."
  21)

(def approx-digits
  "calc-core value.rs `APPROX_DIGITS`."
  12)

(def ^:private digit-of
  {"0" 0 "1" 1 "2" 2 "3" 3 "4" 4 "5" 5 "6" 6 "7" 7 "8" 8 "9" 9})

(defn- at [s i] (subs s i (inc i)))

(def ^:private digit-chars (set "0123456789"))

(defn- digits?
  "One ASCII digit or more, and nothing else. One native call: a result may be 4900 digits long."
  [s]
  (and (not= "" s) (every? digit-chars s)))

(defn- index-of
  "The first index >= i of the one-character string `c` in `s`, or nil."
  [s c i]
  (let [n (if (str/includes? s c) (count s) 0)]
    (loop [i i]
      (cond (>= i n) nil
            (= c (at s i)) i
            :else (recur (inc i))))))

;; --- the hidden N ----------------------------------------------------------------------------

(def ^:private delims (set (map str " ()[]{},\"\n\t")))

(defn- token-end [s i]
  (let [n (count s)]
    (loop [j i] (if (and (< j n) (not (contains? delims (at s j)))) (recur (inc j)) j))))

(defn- string-end
  "The index after the string literal that opens at `i`."
  [s i]
  (let [n (count s)]
    (loop [j (inc i)]
      (cond (>= j n) n
            (= "\\" (at s j)) (recur (+ j 2))
            (= "\"" (at s j)) (inc j)
            :else (recur (inc j))))))

(defn- without-n
  "A token without its BigInt `N`."
  [t]
  (if (str/ends-with? t "N")
    (let [body (subs t 0 (dec (count t)))
          ds   (if (or (str/starts-with? body "-") (str/starts-with? body "+")) (subs body 1) body)]
      (if (digits? ds) body t))
    t))

(defn strip-bigint-n
  "(strip-bigint-n printed) -> printed without the `N` of its number tokens; strings, symbols,
  keywords and characters are left alone."
  [printed]
  (cond
    (not (str/includes? printed "N")) printed
    ;; a plain whole number, the usual case
    (not= printed (without-n printed)) (without-n printed)
    :else
    (let [n (count printed)]
      (loop [i 0 out []]
        (if (>= i n)
          (apply str out)
          (let [c (at printed i)]
            (cond
              (= "\"" c)
              (let [e (min n (string-end printed i))] (recur e (conj out (subs printed i e))))

              (contains? delims c)
              (recur (inc i) (conj out c))

              ;; a character such as \N or \" : the next char belongs to it
              (= "\\" c)
              (let [e (token-end printed (min n (+ i 2)))] (recur e (conj out (subs printed i e))))

              :else
              (let [e (token-end printed i)]
                (recur e (conj out (without-n (subs printed i e))))))))))))

;; --- numbers ---------------------------------------------------------------------------------

(defn- lead-zeros [s]
  (let [n (count s)]
    (loop [i 0] (if (and (< i n) (= "0" (at s i))) (recur (inc i)) i))))

(defn- pow10 [n] (loop [n n b 10 acc 1]
                   (if (zero? n)
                     acc
                     (recur (quot n 2)
                            (if (= 1 n) b (*' b b))
                            (if (odd? n) (*' acc b) acc)))))

(defn- small [s] (reduce (fn [acc i] (+ (* 10 acc) (digit-of (at s i)))) 0 (range (count s))))

(defn- whole
  "The whole number a digit string names, 15 digits at a time."
  [s]
  (let [n (count s) r (rem n 15)]
    (loop [i r acc (small (subs s 0 r))]
      (if (>= i n)
        acc
        (recur (+ i 15) (+' (*' acc 1000000000000000) (small (subs s i (+ i 15)))))))))

(defn- text
  "A whole number's digits."
  [n]
  (let [s (str n)] (if (str/ends-with? s "N") (subs s 0 (dec (count s))) s)))

(defn- parse
  "{:neg b :int digits :frac digits}, {:neg b :p n :q n :lp count :lq count}, or nil."
  [s]
  (let [neg   (str/starts-with? s "-")
        s     (if neg (subs s 1) s)
        slash (index-of s "/" 0)
        dot   (index-of s "." 0)]
    (cond
      slash
      (let [p (subs s 0 slash) q (subs s (inc slash))]
        (when (and (digits? p) (digits? q) (< (lead-zeros q) (count q)))
          {:neg neg :p (whole p) :q (whole q)
           :lp (- (count p) (lead-zeros p)) :lq (- (count q) (lead-zeros q))}))

      dot
      (let [i (subs s 0 dot) f (subs s (inc dot))]
        (when (and (digits? i) (digits? f)) {:neg neg :int i :frac f}))

      :else
      (let [i (if (str/ends-with? s "N") (subs s 0 (dec (count s))) s)]
        (when (digits? i) {:neg neg :int i :frac ""})))))

(defn- quotient
  "p / q to at least `want` significant digits: {:digits s :exp e :tail? more-follows}."
  [{:keys [p q lp lq]} want whole-int?]
  (if (zero? p)
    {:digits "" :exp 0 :tail? false}
    (let [s   (+ (- want (- lp lq)) 1)
          s   (if whole-int? (max 0 s) s)
          num (if (neg? s) p (*' p (pow10 s)))
          den (if (neg? s) (*' q (pow10 (- s))) q)
          t   (text (quot num den))]
      {:digits t :exp (- (count t) 1 s) :tail? (not (zero? (rem num den)))})))

(defn- some-nonzero? [s] (< (lead-zeros s) (count s)))

(defn- trim-zeros
  "Without trailing zeros, but at least `least` digits."
  [s least]
  (loop [n (count s)]
    (if (and (> n least) (= "0" (at s (dec n)))) (recur (dec n)) (subs s 0 n))))

(defn- zeros [n] (apply str (repeat n "0")))

(defn decimal-view
  "A ratio as a decimal, cut (never rounded) to 12 significant digits, `…` when more follow.
  Anything else as it is."
  [shown]
  (let [r (parse shown)]
    (if-not (:q r)
      shown
      (let [{:keys [digits exp tail?]} (quotient r (inc approx-digits) true)]
        (if (= "" digits)
          "0"
          (let [k    (inc exp)
                big? (>= exp 0)
                f    (max 0 (- approx-digits k))
                int  (if big? (subs digits 0 k) "0")
                frac (if big?
                       (subs digits k (+ k f))
                       (str (zeros (- (inc exp))) (subs digits 0 approx-digits)))
                kept (if big? (+ k f) approx-digits)
                inexact? (or tail? (some-nonzero? (subs digits (min kept (count digits)))))
                frac (if inexact? frac (trim-zeros frac 0))]
            (str (when (:neg r) "-") int (when (not= "" frac) (str "." frac))
                 (when inexact? "…"))))))))

(defn- round-up
  "[digits carry?]: the digit string plus one in its last place; a carry out gives \"1\"."
  [ds]
  (loop [i (dec (count ds)) tail ""]
    (cond
      (neg? i) ["1" true]
      (= "9" (at ds i)) (recur (dec i) (str "0" tail))
      :else [(str (subs ds 0 i) (inc (digit-of (at ds i))) tail) false])))

(defn- mantissa [ds] (if (> (count ds) 1) (str (subs ds 0 1) "." (subs ds 1)) ds))

(defn- sci-format
  "views.rs `sci_format` for a plain number: rounded half up at the last digit that fits."
  [neg ds exp]
  (let [fixed (+ (if neg 1 0) 1 (count (str exp)))
        room  (max 0 (- result-cols fixed))
        n     (if (<= room 1) 1 (dec room))
        up?   (and (< n (count ds)) (>= (digit-of (at ds n)) 5))
        cut   (subs ds 0 (min n (count ds)))
        [cut carry?] (if up? (round-up cut) [cut false])]
    (str (when neg "-") (mantissa (trim-zeros cut 1)) "E" (if carry? (inc exp) exp))))

(defn scientific-view
  "`<mantissa>E<exp>`, at most `result-cols` wide; a ratio is cut like the decimal view."
  [shown]
  (let [{:keys [neg int frac q] :as r} (parse shown)]
    (cond
      (nil? r) shown

      q
      (let [{:keys [digits exp tail?]} (quotient r (inc approx-digits) false)]
        (if (= "" digits)
          "0"
          (let [n (min approx-digits (count digits))]
            (str (when neg "-") (mantissa (trim-zeros (subs digits 0 n) 1))
                 (when (or tail? (some-nonzero? (subs digits n))) "…")
                 "E" exp))))

      (some-nonzero? int)
      (let [i (subs int (lead-zeros int))] (sci-format neg (str i frac) (dec (count i))))

      (some-nonzero? frac)
      (let [z (lead-zeros frac)] (sci-format neg (subs frac z) (- (inc z))))

      :else "0")))

(defn line2
  "(line2 printed mode) -> the text of line 2; mode is :exact, :decimal or :sci."
  [printed mode]
  (let [shown (strip-bigint-n printed)]
    (case mode
      :decimal (decimal-view shown)
      :sci     (scientific-view shown)
      shown)))
