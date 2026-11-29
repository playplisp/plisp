;; The answers `tokens.rs` checks against, from the reference: run from the repo root
;;   bb -cp plisp-ref/src calc-core/tests/tokens_gen.clj > calc-core/tests/tokens_golden.txt
;; One line per 500 strings: an FNV-1a (32 bit) hash of their tokens as `kind start end` lines.
(require '[plisp.reader :as reader])

(def alphabet
  (mapv #(String. (Character/toChars (int %)))
        (concat (map int "0123456789abcxyzAEZ()[]{}#\";'@\\./-+ \n,:^~`\t")
                [11 0xe9 0xd7 0x3bb 0xa0 0x2003 0x1F600])))

(def seed (atom 20261124))

(defn rnd
  "xorshift32."
  [n]
  (let [m 0xffffffff
        x @seed
        x (bit-xor x (bit-and m (bit-shift-left x 13)))
        x (bit-xor x (bit-shift-right x 17))
        x (bit-xor x (bit-and m (bit-shift-left x 5)))]
    (reset! seed x)
    (mod x n)))

(defn fnv [h ^String s]
  (reduce (fn [h b] (bit-and 0xffffffff (* 16777619 (bit-xor h b)))) h (map int s)))

;; The reference gives maps, or the flat vector of CLC1-T5; the hash is the same.
(defn lines [^String src]
  (let [ts (reader/tokens src)
        ks (if (map? (first ts)) (map (juxt :kind :start) ts) (partition 2 ts))
        ends (concat (map second (rest ks)) [(.codePointCount src 0 (count src))])]
    (apply str (concat (map (fn [[k s] e] (str (name k) " " s " " e "\n")) ks ends) ["\n"]))))

(dotimes [_ 20]
  (println
   (loop [i 0 h 2166136261]
     (if (= i 500)
       h
       (let [n (rnd 41)
             src (apply str (doall (repeatedly n #(alphabet (rnd (count alphabet))))))]
         (recur (inc i)
                (fnv h (lines src))))))))
