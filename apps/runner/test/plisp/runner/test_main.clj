(ns plisp.runner.test-main
  "The WS-AP gate (apps/runner/CONTRACT.md §1): unit tests, then every transcript.
  Run from the repo root: bb --config apps/bb.edn ap:test [unit|transcripts]"
  (:require [babashka.fs :as fs]
            [babashka.process :as proc]
            [clojure.test :as t]
            [plisp.runner.core :as core]
            [plisp.runner.lint :as lint]))

(def unit-nses
  "APR1's suites, then APR2's, then CRT1's (CRT1-T0: red until CRT1-T1 … T7 land)."
  '[plisp.resistor-test plisp.runner.core-test plisp.runner.checks-test plisp.runner.lint-test
    plisp.reader-test plisp.runner.eval-test plisp.runner.spec-test plisp.calc.app-test
    plisp.calc.session-test plisp.calc.editor-test plisp.calc.result-test plisp.calc.clock-test
    plisp.rand-test plisp.hash-test plisp.runner.store-test
    plisp.pet.rules-test
    plisp.snake.rules-test plisp.snake.view-test
    plisp.runner-game.rules-test plisp.runner-game.view-test
    plisp.rps.rules-test plisp.rps.view-test
    plisp.pet.menu-test plisp.pet.view-test plisp.pet.app-test
    plisp.tally-test plisp.timer-test plisp.converter-test plisp.bits-test plisp.plot-test plisp.steps-test plisp.beam-test plisp.classic-test plisp.rpn-test plisp.bookreader-test])

(defn transcript-files
  "Every transcript the gate runs, sorted, as absolute paths. Globbed from the repo root, so
  the cwd does not matter."
  []
  (let [apps (str (fs/path (core/repo-root) "apps"))]
    (->> (concat (fs/glob apps "*/test/transcripts/**.edn")
                 (fs/glob apps "*/test/transcripts/*.edn"))
         (map str) distinct sort)))

(defn- at-root?
  "True when the cwd is the repo root (the unit tests use root-relative paths)."
  []
  (= (fs/real-path (fs/cwd)) (fs/real-path (core/repo-root))))

(defn- run-units-in-root
  "Run the unit tests in a child bb whose cwd is the repo root. 0 if they pass, else 1."
  []
  (let [root (core/repo-root)
        r    @(proc/process [(core/bb-executable) "--config" (str (fs/path root "apps" "bb.edn"))
                             "ap:test" "unit"]
                            {:inherit true :dir root})]
    (if (zero? (:exit r)) 0 1)))

(declare run-units-here)

(defn- run-units []
  (if-not (at-root?) (run-units-in-root) (run-units-here)))

(defn- run-units-here []
  (apply require unit-nses)
  (let [{:keys [fail error]} (apply t/run-tests unit-nses)]
    (+ fail error)))

(defn- run-transcripts []
  (let [root  (core/repo-root)
        files (transcript-files)
        shown (fn [f] (str (fs/relativize root f)))
        bad   (reduce (fn [n f]
                        (let [{:keys [exit out]} (core/run-isolated false f (shown f))]
                          (if (zero? exit)
                            (do (println "PASS" (shown f)) n)
                            (do (println "FAIL" (shown f)) (print out) (flush) (inc n)))))
                      0 files)]
    (println (format "transcripts: %d passed, %d failed" (- (count files) bad) bad))
    (core/lint-run! files)
    (if (empty? files)
      (do (println "no transcripts found under apps/*/test/transcripts: that is a failure") 1)
      bad)))

(defn -main
  "Exit code 0 if every unit test and transcript passes, else 1.

  With no argument, the unit tests run in a CHILD bb process, which exits before the
  transcripts start. Some unit tests prove that a hung handler gives :app/hung: their threads
  cannot be stopped on JDK 25 and keep realizing infinite values (`(range)`), so in one process
  they grew the gate to 11 GB over the transcript phase (a build machine, 2026-11-20; docs/ledgers/
  hardware.md §3). `ap:test unit` alone still runs here: that process ends with the tests."
  [& [only]]
  (let [u (case only
            "transcripts" 0
            "unit"        (run-units)
            (run-units-in-root))
        x (if (= only "unit") 0 (run-transcripts))
        a (if (#{"unit" "transcripts"} only) 0 (lint/arity-lint!))]
    (if (zero? (+ u x a)) 0 1)))
