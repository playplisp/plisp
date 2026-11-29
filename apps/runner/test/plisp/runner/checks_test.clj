(ns plisp.runner.checks-test
  "APR1-T0 red tests for APR1-T2 (apps/runner/CONTRACT.md §4–§6)."
  (:require [clojure.test :refer [deftest is testing]]
            [plisp.runner.checks :as c]))

(def manifest {:uses #{:sound :alarm} :store {:a/k 16}})

(defn- kind [r] (:error r))

(deftest effects-ok
  (is (nil? (c/check-effects manifest [])))
  (is (nil? (c/check-effects manifest [[:sfx :click] [:alarm/set 10] [:alarm/clear]
                                       [:store/put :a/k 1] [:store/delete :a/k] [:log "x" 1]
                                       [:chip/note 0 60 {}] [:sound/stop]]))))

(deftest effects-errors
  (testing "malformed"
    (is (= :effect/malformed (kind (c/check-effects manifest [:sfx]))))
    (is (= :effect/malformed (kind (c/check-effects manifest [["sfx"]]))))
    (is (= :effect/malformed (kind (c/check-effects manifest [[]])))))
  (testing "unknown"
    (is (= :effect/unknown (kind (c/check-effects manifest [[:no/such]])))))
  (testing "not allowed"
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:badge/set :x]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:link/send {}]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:store/put :b/k 1]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:store/delete :b/k]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:power/off]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:eval/start 1 "(+ 1 2)" {}]]))))
    (is (= :effect/not-allowed (kind (c/check-effects manifest [[:clock/set-wall 0]]))))
    (is (= :effect/not-allowed (kind (c/check-effects {} [[:sfx :click]])))))
  (testing "system apps"
    (is (nil? (c/check-effects {:uses #{:system}} [[:app/launch :x] [:prefs/set :k 1]
                                                   [:input/overlay true] [:power/off]]))))
  (testing "limits"
    (is (= :effect/limit (kind (c/check-effects manifest [[:store/put :a/k (apply str (repeat 20 "x"))]]))))
    (is (nil? (c/check-effects manifest [[:store/put :a/k "1234567890123"]])))   ; 15 bytes with quotes
    (is (= :effect/limit (kind (c/check-effects {:uses #{:link}} [[:link/send (apply str (repeat 600 "x"))]]))))
    (is (nil? (c/check-effects {:uses #{:link}} [[:link/send {:a 1}]]))))
  (testing "first bad effect wins"
    (is (= :effect/unknown (kind (c/check-effects manifest [[:sfx :a] [:zz] [:badge/set 1]])))))
  (testing "error carries a message"
    (is (string? (:message (c/check-effects manifest [[:zz]]))))))

(deftest subs-checks
  (is (nil? (c/check-subs {})))
  (is (nil? (c/check-subs {:frames 0 :timer nil :link nil})))
  (is (nil? (c/check-subs {:frames 20 :timer 1000 :link :pet})))
  (doseq [bad [{:frames 21} {:frames -1} {:frames 1.5} {:timer "x"} {:link "pet"} {:other 1}]]
    (is (= :subs/bad (kind (c/check-subs bad))) (pr-str bad))))

(deftest draw-ok
  (is (nil? (c/check-draw-list [])))
  (is (nil? (c/check-draw-list
             [[:clear] [:clear :white] [:rect 0 0 10 10] [:fill 0 0 1 1 {:pattern :p :ink :xor}]
              [:line 0 0 5 5 {:dash [1 1]}] [:text 1 2 "hi" {:font :lcd5x7 :align :center}]
              [:sprite :pet/child 3 4 {:flip :h}] [:invert 0 0 2 2] [:dither 0 0 4 4 8]
              [:group {:at [1 2] :clip [0 0 10 10]} [:text 0 0 "x"]]]))))

(deftest draw-errors
  (is (= :draw/not-a-list (kind (c/check-draw-list '([:clear])))))
  (is (= :draw/not-a-list (kind (c/check-draw-list nil))))
  (is (= :draw/unknown-command (kind (c/check-draw-list [[:circle 1 1 1]]))))
  (is (= :draw/unknown-command (kind (c/check-draw-list [[:group {} [:circle 1 1 1]]]))))
  (doseq [bad [[:rect 0 0 1] [:rect 0 0 1 1.5] [:text 0 0 :x] [:sprite "id" 0 0]
               [:dither 0 0 1 1 17] [:dither 0 0 1 1 -1] [:fill 0 0 1 1 {:ink :grey}]
               [:clear :grey] [:group {:at [0.5 0]}] [:line 0 0 1]]]
    (is (= :draw/bad-args (kind (c/check-draw-list [bad]))) (pr-str bad)))
  (testing "limits"
    (is (nil? (c/check-draw-list (vec (repeat 512 [:clear])))))
    (is (= :draw/limit (kind (c/check-draw-list (vec (repeat 513 [:clear]))))))
    (is (nil? (c/check-draw-list [(into [:group {}] (repeat 512 [:clear]))])) "group nodes are not counted")
    (is (nil? (c/check-draw-list [[:text 0 0 (apply str (repeat 64 "x"))]])))
    (is (= :draw/limit (kind (c/check-draw-list [[:text 0 0 (apply str (repeat 65 "x"))]]))))
    (let [nest (fn [n] (reduce (fn [inner _] [:group {} inner]) [:clear] (range n)))]
      (is (nil? (c/check-draw-list [(nest 4)])))
      (is (= :draw/limit (kind (c/check-draw-list [(nest 5)])))))))

(deftest review-fixes
  (testing "subs non-map and false values"
    (doseq [bad [[:frames 1] '(1 2) "x" nil 5]]
      (is (= :subs/bad (kind (c/check-subs bad))) (pr-str bad)))
    (is (= :subs/bad (kind (c/check-subs {:timer false}))))
    (is (= :subs/bad (kind (c/check-subs {:link false})))))
  (testing "text counts code points"
    (is (nil? (c/check-draw-list [[:text 0 0 (apply str (repeat 33 "\uD83D\uDE00"))]])))
    (is (= :draw/limit (kind (c/check-draw-list [[:text 0 0 (apply str (repeat 65 "\uD83D\uDE00"))]])))))
  (testing "malformed manifest never throws"
    (is (nil? (c/check-effects {:uses [:sound]} [[:sfx :click]])))
    (is (= :effect/not-allowed (kind (c/check-effects {:store [:a/k]} [[:store/put :a/k 1]]))))
    (is (= :effect/not-allowed (kind (c/check-effects {:store {:a/k "big"}} [[:store/put :a/k 1]]))))
    (is (= :effect/not-allowed (kind (c/check-effects {:uses 5} [[:sfx :click]]))))
    (is (= :effect/not-allowed (kind (c/check-effects nil [[:sfx :click]])))))
  (testing "effect arity"
    (doseq [bad [[:store/put :a/k] [:store/put :a/k 1 2] [:store/delete] [:store/delete :a/k 1]
                 [:link/send] [:link/send 1 2]]]
      (is (= :effect/malformed (kind (c/check-effects {:uses #{:link} :store {:a/k 16}} [bad]))) (pr-str bad)))))

(deftest store-caps-must-be-positive-APR2-T5
  (doseq [cap [0 -1 -100]]
    (is (= :effect/not-allowed (kind (c/check-effects {:store {:a/k cap}} [[:store/put :a/k 1]]))) (str cap))
    (is (= :effect/not-allowed (kind (c/check-effects {:store {:a/k cap}} [[:store/delete :a/k]]))) (str cap)))
  (is (nil? (c/check-effects {:store {:a/k 1}} [[:store/put :a/k 1]]))))
