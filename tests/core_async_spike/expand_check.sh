#!/bin/sh
# P7: the host expands the go blocks; the result is saved as plain source with no macro in it,
# and that source runs on its own (this is what `plisp device` would upload).
set -e
d=$(cd "$(dirname "$0")" && pwd)
exp="$d/_gen_expand.clj"; plain="$d/_gen_plain.clj"
trap 'rm -f "$exp" "$plain"' EXIT
cat "$d/prelude.clj" "$d/go_macro.clj" > "$exp"
cat >> "$exp" <<'CLJ'
(println (pr-str (macroexpand '(go-loop! [i 0] (when (< i 3) (>! c1 i) (swap! log conj [:put i]) (recur (inc i)))))))
(println (pr-str (macroexpand '(go-loop! [] (let [v (<! c1)] (when (some? v) (swap! log conj [:take v]) (recur)))))))
CLJ
${PLISP:-plisp} --quiet "$exp" > "$d/_expanded.txt"
{ cat "$d/prelude.clj"
  echo '(def log (atom [])) (def c1 (chan))'
  cat "$d/_expanded.txt"
  echo '(run!)'
  echo '(println @log)'
  echo '(when-not (= @log [[:put 0] [:take 0] [:put 1] [:take 1] [:put 2] [:take 2]]) (throw (ex-info "P7 FAIL" {})))'
  echo '(println "P7 PASS: expanded source runs with no macro in the file")'; } > "$plain"
grep -c "go-loop\|defmacro" "$plain" | sed 's/^/macro mentions in plain file: /' || true
${PLISP:-plisp} --quiet "$plain"
rm -f "$d/_expanded.txt"
