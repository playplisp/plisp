(ns plisp.bookreader-test
  "Reader: reading the book's index, asking for parts, turning pages, chapters, and keeping your place."
  (:require [clojure.test :refer [deftest is]]
            [plisp.bookreader :as r]))

(def idx "plbook 1\ntitle Tiny Tale\nauthor A. Writer\ncols 32\nrows 11\npages 7\nper 3\nchapters 0 2 5\n")
(def part0 "one\nlines\f two\f three")
(def part1 "four\f five\f six")
(def part2 "seven")

(defn- step [[m _] ev] (r/update-fn m ev {:now (or (:at (meta ev)) 0)}))
(defn- run [m & evs] (reduce step [m []] evs))
(defn- open
  ([] (open nil))
  ([saved]
   (let [[m fx] (r/init {:now 0 :saved {:reader/pos saved}})]
     (is (= [[:file/read :idx "book.idx"]] fx))
     (first (run m [:file/data :idx idx])))))
(defn- loaded [m n text] (first (run m [:file/data (keyword (str "p" n)) text])))

(deftest reads-the-index
  (is (= {:title "Tiny Tale" :author "A. Writer" :pages 7 :per 3 :cols 32 :rows 11 :chapters [0 2 5]} (r/parse-idx idx)))
  (is (nil? (r/parse-idx "junk")))
  (is (nil? (r/parse-idx "plbook 2\npages 1\n")) "a book of another kind")
  (is (nil? (r/parse-idx "plbook 1\ntitle x\ncols 32\nrows 11\nper 3\n")) "no page count"))

(deftest splits-a-part-into-pages
  (is (= ["one\nlines" " two" " three"] (r/split-pages part0)))
  (is (= ["seven"] (r/split-pages part2))))

(deftest opening-asks-for-the-first-part
  (let [[m fx] (run (first (r/init {:now 0})) [:file/data :idx idx])]
    (is (= :ready (:phase m)))
    (is (= [[:file/read :p0 "book.p000"]] fx))
    ))

(deftest turning-across-a-part-asks-for-the-next
  (let [m (loaded (open) 0 part0)
        [m fx] (run m [:wheel/turn 2]) 
        [m2 fx2] (run m [:key :k/add])]
    (is (= 2 (:page m)))
    (is (= [] fx) "same part: no read")
    (is (= 3 (:page m2)))
    (is (= [[:file/read :p1 "book.p001"]] fx2))
    (let [m3 (loaded m2 1 part1)]
      (is (= 1 (:part m3)))
      (is (= ["four"] (#'r/ready-page m3))))))

(deftest stays-inside-the-book
  (let [m (open)]
    (is (= 0 (:page (first (run m [:key :k/sub])))))
    (is (= 6 (:page (first (run m [:wheel/turn 99])))))
    (is (= 0 (:page (first (run m [:wheel/turn -99])))))))

(deftest chapters
  (let [m (open)]
    (is (= 2 (:page (first (run m [:key :k/close])))))
    (is (= 5 (:page (first (run m [:key :k/close] [:key :k/close])))))
    (is (= 5 (:page (first (run m [:key :k/close] [:key :k/close] [:key :k/close])))) "no chapter after the last")
    (is (= 2 (:page (first (run m [:key :k/close] [:key :k/close] [:key :k/open])))))
    (is (= 0 (:page (first (run m [:key :k/close] [:key :k/open])))))
    (is (= 2 (:page (first (run m [:wheel/click])))))))

(deftest keeps-your-place
  (let [m (first (run (open) [:wheel/turn 4]))]
    (is (= {:timer 1500} (r/subscriptions m)) "the save waits for you to settle")
    (let [[m2 fx] (r/update-fn m [:timer 1500] {:now 1500})]
      (is (= [[:store/put :reader/pos {:v 1 :title "Tiny Tale" :page 4}]] fx))
      (is (= {} (r/subscriptions m2))))
    (is (= [] (second (r/update-fn m [:timer 100] {:now 100}))) "too soon")
    (is (= [[:store/put :reader/pos {:v 1 :title "Tiny Tale" :page 4}]] (second (r/update-fn m [:app/suspend] {:now 5}))) "closing saves")))

(deftest comes-back-to-the-saved-page
  (let [m (open {:v 1 :title "Tiny Tale" :page 4})]
    (is (= 4 (:page m)))
    (is (= [[:file/read :p1 "book.p001"]] (second (run (first (r/init {:now 0 :saved {:reader/pos {:v 1 :title "Tiny Tale" :page 4}}})) [:file/data :idx idx])))))
  (is (= 0 (:page (open {:v 1 :title "Another Book" :page 4}))) "a different book starts at the top")
  (is (= 0 (:page (open "junk"))))
  (is (= 6 (:page (open {:v 1 :title "Tiny Tale" :page 99}))) "a page past the end is pulled back"))

(deftest says-what-went-wrong
  (let [[m _] (r/init {:now 0})]
    (is (= :missing (:phase (first (run m [:file/error :idx :no-such])))))
    (is (= :bad (:phase (first (run m [:file/data :idx "junk"])))))
    (is (= :bad (:phase (first (run (open) [:file/error :p0 :failed])))))))

(def scr {:w 200 :h 120})
(defn- says [cmds t] (some #(and (= :text (first %)) (= t (nth % 3))) cmds))

(deftest draws-the-page-and-the-place
  (let [m (loaded (open) 0 part0)
        cmds (r/draw m scr)
        texts (filter #(= :text (first %)) cmds)]
    (is (= [:clear] (first cmds)))
    (is (= "one" (nth (first texts) 3)))
    (is (some #(= "1/7" (nth % 3)) texts))
    (is (some #(= "14%" (nth % 3)) texts))
    (is (every? #(<= 2 (nth % 1) 197) texts) "the margin")
    (is (every? #(<= 2 (nth % 2) 117) texts))))

(deftest draws-a-note-before-the-book-is-ready
  (is (says (r/draw (first (r/init {:now 0})) scr) "OPENING..."))
  (is (says (r/draw (first (run (first (r/init {:now 0})) [:file/error :idx :no-such])) scr) "NO BOOK YET")))

(deftest a-book-too-wide-for-the-screen-says-so
  (let [m (open)]
    (is (says (r/draw m {:w 160 :h 120}) "BOOK TOO WIDE"))
    (is (says (r/draw m {:w 160 :h 120}) "Make it with --cols 26"))))

(deftest a-late-part-does-not-show-the-wrong-page
  ;; asked for part 1 (page 3), then went back to page 0 before it arrived
  (let [m (loaded (open) 0 part0)
        m (first (run m [:wheel/turn 3]))
        m (first (run m [:wheel/turn -3]))
        [m fx] (run m [:file/data :p1 part1])]
    (is (= 0 (:page m)))
    (is (= ["one" "lines"] (#'r/ready-page m)) "part 0 stays on screen")
    (is (= [] fx) "no new read needed")
    (is (nil? (:asked m)))))

(deftest a-late-part-is-asked-for-again-when-it-is-the-one-needed
  (let [m (loaded (open) 0 part0)
        m (first (run m [:wheel/turn 3]))
        [m fx] (run m [:wheel/turn 3])]
    (is (= 6 (:page m)))
    (is (= [[:file/read :p2 "book.p002"]] fx))
    (let [[m2 fx2] (run m [:file/data :p1 part1])]
      (is (nil? (#'r/ready-page m2)) "part 1 is not page 6")
      (is (= [] fx2) "part 2 is already asked for"))
    (is (= ["seven"] (#'r/ready-page (first (run m [:file/data :p2 part2])))))))

(deftest an-error-on-a-part-nobody-wants-is-ignored
  (let [m (loaded (open) 0 part0)
        m (first (run m [:wheel/turn 3]))
        m (first (run m [:wheel/turn -3]))
        m (first (run m [:file/error :p1 :failed]))]
    (is (= :ready (:phase m)))
    (is (nil? (:asked m)))))
