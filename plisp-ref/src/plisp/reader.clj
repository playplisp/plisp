(ns plisp.reader
  "WS-PL's reference for the `reader` pure service (docs/design/clojure-apps.md §3.7, §6;
  contract requests docs/plans/contract-requests/WS-PL-5.md and WS-PL-14.md, both answered and
  adopted here). Adopted byte for byte from WS-AP's double (apps/runner/doubles/plisp/reader.clj);
  only docstrings differ. Contract: apps/calc/CONTRACT.md §5.

  Decided (WS-PL-5), rules 1-3:
  1. Words follow Rust's word rule (calc-core `is_delim`): `\\ ^ ~` backtick and `# ' :` do not
     end a word that has started; they are :invalid only where a token starts.
  2. There is no `:literal` kind: `nil`, `true`, `false` lex as :symbol.
  3. Offsets are Unicode code points (equal to `count` for the Basic Multilingual Plane).

  Current behaviour, kept from the double, not yet decided, rules 4-6:
  4. Whitespace is calc-core `is_sep`: ASCII space, tab, newline, form feed, return, and `,`.
     Vertical tab is a word character.
  5. A comment ends before the newline; the newline is its own :space token.
  6. Bad input continues: `tokens` is total and never throws.")

(defn- space?
  "calc-core `is_sep`: ASCII whitespace (space, tab, newline, form feed, return; not vertical tab)
  or `,`."
  [c]
  (case (int c) (32 9 10 12 13 44) true false))

(defn- word-end?
  "calc-core `is_delim`: the chars that end a word once it has started."
  [c]
  (or (space? c) (case (int c) (40 41 91 93 123 125 64 34 59) true false)))

(defn- invalid-start?
  "The one-char :invalid tokens other than `#`: `\\ ^ ~` backtick."
  [c]
  (case (int c) (92 94 126 96) true false))

(defn- digit? [c] (<= 48 (int c) 57))

(defn- scan
  "The first index >= i (up to n) whose code point fails `ok?`."
  [^ints cps n i ok?]
  (loop [j i] (if (and (< j n) (ok? (aget cps j))) (recur (inc j)) j)))

(defn- string-end
  "The index after the closing `\"` of the string that opens at i, or nil when it is unterminated."
  [^ints cps n i]
  (loop [j (inc i)]
    (when (< j n)
      (case (int (aget cps j))
        34 (inc j)
        92 (recur (+ j 2))
        (recur (inc j))))))

(defn- word-kind [^ints cps n s]
  (let [c (aget cps s)]
    (cond
      (= c 58) :keyword
      (digit? c) :number
      (and (or (= c 43) (= c 45)) (< (inc s) n) (digit? (aget cps (inc s)))) :number
      :else :symbol)))

(defn- token-at
  "[kind end] for the token that starts at s (< n)."
  [^ints cps n s]
  (let [c (aget cps s)]
    (cond
      (space? c) [:space (scan cps n s space?)]
      (= c 40) [:open (inc s)]
      (= c 41) [:close (inc s)]
      (= c 91) [:open-vector (inc s)]
      (= c 93) [:close-vector (inc s)]
      (= c 123) [:open-map (inc s)]
      (= c 125) [:close-map (inc s)]
      (= c 35) (if (and (< (inc s) n) (= 123 (aget cps (inc s))))
                 [:open-set (+ s 2)]
                 [:invalid (inc s)])
      (= c 34) (if-let [e (string-end cps n s)]
                 [:string e]
                 [:unterminated-string n])
      (= c 59) [:comment (scan cps n s #(not= 10 (int %)))]
      (= c 39) [:quote (inc s)]
      (= c 64) [:deref (inc s)]
      (invalid-start? c) [:invalid (inc s)]
      :else [(word-kind cps n s) (scan cps n (inc s) (complement word-end?))])))

(defn tokens
  "(tokens src) -> [kind start kind start ...], one flat vector (docs/CONTRACTS.md §20.3).

  A lexer over the CONTRACTS.md §17.2 reader syntax. Total: it never throws, on any string, and
  it does not validate (a read error such as `3/` or `::a` still lexes). The tokens tile `src`:
  the first starts at 0, each ends where the next one starts, the last at the length of
  `src`; `[]` for \"\". A start is a character offset (Unicode code points; equal
  to `count` for the Basic Multilingual Plane).

  At each position, the first rule that matches makes one token:

  | Text | :kind |
  |---|---|
  | a maximal run of whitespace and `,` | :space |
  | `(` / `)` | :open / :close |
  | `[` / `]` | :open-vector / :close-vector |
  | `{` / `}` | :open-map / :close-map (`}` also closes a set) |
  | `#{` (two chars) | :open-set |
  | `\"` to the next unescaped `\"` (a `\\` escapes the next char, any char) | :string |
  | `\"` with no closing quote: to the end of `src` | :unterminated-string |
  | `;` up to (not including) the next newline, or to the end | :comment |
  | `'` | :quote |
  | `@` | :deref |
  | `#` not followed by `{`, and each of `\\` `^` `~` backtick (one char) | :invalid |
  | a word: a char not matched above, then a maximal run of chars that are not whitespace, `,`,
  |   `( ) [ ] { } \" ; @` (calc-core `is_delim`) | below |

  Whitespace is calc-core's `is_sep`: ASCII space, tab, newline, form feed, return (not vertical
  tab, not non-ASCII spaces). Inside a word, `'`, `#`, `:`, `\\`, `^`, `~` and backtick do not end
  it (calc-core reads `a\\b` and `a^b` as one bad token); they are :invalid only where a token
  starts.

  A word that starts with `:` is :keyword; one that starts with a digit, or with `+`/`-` and
  then a digit, is :number; any other word is :symbol (`nil`, `true`, `false`, `/`, `a/b`,
  `+'`, `ans`, `sqrt` are all :symbol)."
  [src]
  (let [cps (.toArray (.codePoints ^String (str src)))
        n (alength cps)]
    (loop [s 0 out []]
      (if (< s n)
        (let [[kind e] (token-at cps n s)]
          (recur e (conj out kind s)))
        out))))
