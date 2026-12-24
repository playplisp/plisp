(ns plisp.bookreader
  "Reader: page through a book on the screen. Turn the wheel, or press + and -, for a page; press ( and )
  or click for a chapter. It remembers your place. Make a book from an epub on your computer
  (bb tools/book_convert.bb book.epub out) and copy its book.* files into this app's folder."
  (:require [plisp.app :refer [defapp]]
            [clojure.string :as str]
            [plisp.view :as v]))

;; A book is a few small text files: book.idx (title, page count, where each chapter starts) and
;; book.p000, book.p001 ... (each holds per pages, split by a form feed; lines by a newline).

(def save-ms 1500)

(def page-break "The form feed that ends a page in a part file." (str (char 12)))

(defn- file-name [part]
  (str "book.p" (if (< part 10) "00" (if (< part 100) "0" "")) part))

(defn- words [s]
  (loop [s s out []]
    (let [i (str/index-of s " ")]
      (cond (empty? s) out
            (nil? i) (conj out s)
            :else (recur (subs s (inc i)) (if (zero? i) out (conj out (subs s 0 i))))))))

(defn- ints [s] (vec (keep parse-long (words s))))

(defn parse-idx
  "The book's facts from book.idx's text, or nil when it is not a book."
  [text]
  (let [ls (str/split-lines text)
        field (fn [k] (some (fn [l] (when (str/starts-with? l (str k " ")) (subs l (inc (count k))))) ls))
        pages (some-> (field "pages") parse-long)
        per (some-> (field "per") parse-long)
        cols (some-> (field "cols") parse-long)
        rows (some-> (field "rows") parse-long)]
    (when (and (= "plbook 1" (first ls)) pages per cols rows (pos? pages) (pos? per))
      {:title (or (field "title") "") :author (or (field "author") "") :pages pages :per per :cols cols :rows rows
       :chapters (ints (or (field "chapters") "0"))})))

(defn split-pages
  "A part's text as a vector of page strings."
  [text]
  (loop [s text out []]
    (let [i (str/index-of s page-break)]
      (if (nil? i) (conj out s) (recur (subs s (inc i)) (conj out (subs s 0 i)))))))

(defn clamp [n lo hi] (max lo (min hi n)))

(defn- part-of [m page] (quot page (get-in m [:book :per])))

(defn- ready-page
  "The page's lines, or nil while its part is still being read."
  [m]
  (when (= (:part m) (part-of m (:page m)))
    (str/split-lines (nth (:texts m) (rem (:page m) (get-in m [:book :per])) ""))))

(defn- part-tag [n] (keyword (str "p" n)))

(defn- tag-part
  "The part number a file tag names, or nil for any other tag."
  [k]
  (when (and (keyword? k) (str/starts-with? (name k) "p")) (parse-long (subs (name k) 1))))

(defn- want
  "Ask for the part that holds the page, unless it is the one we have or are waiting for."
  [m]
  (let [p (part-of m (:page m))]
    (if (or (= p (:part m)) (= p (:asked m)))
      [m []]
      [(assoc m :asked p) [[:file/read (part-tag p) (file-name p)]]])))

(defn- save [m] [:store/put :reader/pos {:v 1 :title (get-in m [:book :title]) :page (:page m)}])

(defn go-to
  "Move to a page (kept inside the book); the save waits until the reader settles."
  [m page now]
  (if-not (:book m)
    [m []]
    (let [page (clamp page 0 (dec (get-in m [:book :pages])))]
      (if (= page (:page m))
        [m []]
        (want (assoc m :page page :dirty now))))))

(defn chapter-start
  "The first page of the chapter after (dir 1) or before (dir -1) the page."
  [m dir]
  (let [cs (get-in m [:book :chapters]) p (:page m)]
    (if (pos? dir)
      (or (first (filter #(> % p) cs)) p)
      (or (last (filter #(< % p) cs)) 0))))

(defn init [cx]
  [{:phase :start :now (:now cx) :page 0 :saved (get-in cx [:saved :reader/pos]) :part nil :asked nil :texts []}
   [[:file/read :idx "book.idx"]]])

(defn- got-idx [m text now]
  (if-let [book (parse-idx text)]
    (let [s (:saved m)
          page (if (and (map? s) (= 1 (:v s)) (= (:title s) (:title book)) (integer? (:page s)))
                 (clamp (:page s) 0 (dec (:pages book))) 0)]
      (want (assoc m :phase :ready :book book :page page)))
    [(assoc m :phase :bad) []]))

(defn- got-part
  "Text for part n arrived. It is used only if it holds the page now wanted; a late one for a page already left is dropped,
  and the part on screen stays."
  [m n text]
  (let [m (if (= n (:asked m)) (assoc m :asked nil) m)]
    (if (= n (part-of m (:page m)))
      [(assoc m :part n :texts (split-pages text)) []]
      (want m))))

(defn update-fn [m ev cx]
  (let [now (:now cx) m (assoc m :now now) tag (first ev) k (second ev)]
    (cond
      (and (= tag :file/data) (= k :idx)) (got-idx m (nth ev 2) now)
      (and (= tag :file/data) (tag-part k)) (got-part m (tag-part k) (nth ev 2))
      (= tag :file/error) (cond (= k :idx) [(assoc m :phase :missing) []]
                                (= (tag-part k) (part-of m (:page m))) [(assoc m :phase :bad) []]
                                :else [(if (= (tag-part k) (:asked m)) (assoc m :asked nil) m) []])
      (= tag :wheel/turn) (go-to m (+ (:page m) k) now)
      (= tag :wheel/click) (go-to m (chapter-start m 1) now)
      (= tag :timer) (if (and (:dirty m) (>= (- now (:dirty m)) save-ms)) [(dissoc m :dirty) [(save m)]] [m []])
      (= tag :app/suspend) (if (:dirty m) [(dissoc m :dirty) [(save m)]] [m []])
      (= tag :key) (cond (= k :k/add) (go-to m (inc (:page m)) now)
                         (= k :k/sub) (go-to m (dec (:page m)) now)
                         (= k :k/close) (go-to m (chapter-start m 1) now)
                         (= k :k/open) (go-to m (chapter-start m -1) now)
                         :else [m []])
      :else [m []])))

(defn subscriptions [m]
  (if (:dirty m) {:timer (+ (:dirty m) save-ms)} {}))

;; ---- drawing

(def line-h 9)
(def top 3)

(defn- note [scr lines]
  (into [[:clear]]
        (map-indexed (fn [i s] [:text (v/x scr :center 0) (+ 36 (* 12 i)) s {:align :center :font :small}]) lines)))

(defn- footer [m scr]
  (let [{:keys [pages]} (:book m) n (inc (:page m)) y (v/y scr :bottom 7 3)
        w (- (:w scr) 8)]
    [[:fill 4 (- y 4) w 1 {:ink :black}]
     [:fill 4 (- y 5) (max 1 (quot (* w n) pages)) 3 {:ink :black}]
     [:text 4 y (str n "/" pages) {:font :small}]
     [:text (- (:w scr) 4) y (str (quot (* 100 n) pages) "%") {:align :right :font :small}]]))

(defn draw [m scr]
  (let [b (:book m)]
    (cond
      (= :missing (:phase m)) (note scr ["NO BOOK YET" "" "Copy your book files" "into this app's folder."])
      (= :bad (:phase m)) (note scr ["THIS BOOK WILL NOT" "OPEN" "" "Make it again with" "the book converter."])
      (not b) (note scr ["OPENING..."])
      (> (- (* 6 (:cols b)) 1) (- (:w scr) 4)) (note scr ["BOOK TOO WIDE" "FOR THIS SCREEN" "" (str "Make it with --cols " (quot (- (:w scr) 4) 6))])
      :else
      (let [ls (or (ready-page m) [])
            x (quot (- (:w scr) (- (* 6 (:cols b)) 1)) 2)]
        (-> [[:clear]]
            (into (map-indexed (fn [i s] [:text x (+ top (* line-h i)) s {:font :small}]) ls))
            (into (footer m scr)))))))

(defn demo [m cx]
  (when (and (:book m) (zero? (rem (quot (:now cx) 1500) 2))) :k/add))

(defapp reader
  {:id :plisp/reader :name "Reader" :version 1 :demo-every 1500
   :help {:lines ["TURN OR + -  PAGE" "( )  CHAPTER" "CLICK  NEXT CHAPTER" "IT KEEPS YOUR PLACE"] :theme :light}
   :keys {:wheel "page" [:add :sub] "next, last page" [:open :close] "last, next chapter" :click "next chapter"}
   :screen :stretch
   :requires #{:display/at-least-128x32} :input #{:raw} :uses #{:file}
   :store {:reader/pos 160}}
  :init   init
  :update update-fn
  :view   draw
  :demo   demo
  :subs   subscriptions)
