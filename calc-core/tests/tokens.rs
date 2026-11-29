//! CLC1-T5: `plisp.reader/tokens` gives the answers of `plisp-ref/src/plisp/reader.clj`.
use calc_core::tokens::{Token, tokens};
use calc_core::{Env, mem, rep};
use std::alloc::System;

#[global_allocator]
static G: mem::Metered<System> = mem::Metered::new(System);

const ALPHABET: &str = "0123456789abcxyzAEZ()[]{}#\";'@\\./-+ \n,:^~`\t\u{b}\u{e9}\u{d7}\u{3bb}\u{a0}\u{2003}\u{1F600}";

/// The strings of `tokens_gen.clj`.
struct Rnd(u32);

impl Rnd {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % n
    }
    fn text(&mut self) -> String {
        let chars: Vec<char> = ALPHABET.chars().collect();
        let n = self.below(41);
        (0..n).map(|_| chars[self.below(chars.len())]).collect()
    }
}

fn toks(s: &str) -> Vec<(&str, usize, usize)> {
    tokens(s)
        .map(|Token { kind, start, end }| (kind, start, end))
        .collect()
}

#[test]
fn the_same_answers_as_the_reference_on_10_000_random_strings() {
    let golden: Vec<u32> = include_str!("tokens_golden.txt")
        .lines()
        .map(|l| l.trim().parse().unwrap())
        .collect();
    assert_eq!(golden.len(), 20);
    let mut r = Rnd(20261124);
    for (i, want) in golden.iter().enumerate() {
        let mut h: u32 = 2166136261;
        for _ in 0..500 {
            let src = r.text();
            let mut text: String = toks(&src)
                .iter()
                .map(|(k, s, e)| format!("{k} {s} {e}\n"))
                .collect();
            text.push('\n');
            for b in text.bytes() {
                h = (h ^ b as u32).wrapping_mul(16777619);
            }
        }
        assert_eq!(h, *want, "strings {}..{}", i * 500, i * 500 + 500);
    }
}

#[test]
fn the_tokens_tile_the_text() {
    let mut r = Rnd(7);
    for _ in 0..10_000 {
        let src = r.text();
        let mut at = 0;
        for t in tokens(&src) {
            assert!(t.start == at && t.end > at, "{src:?}");
            at = t.end;
        }
        assert_eq!(at, src.chars().count(), "{src:?}");
    }
}

#[test]
fn the_cases_of_the_reference() {
    assert_eq!(toks(""), []);
    assert_eq!(
        toks("a\\b a^b ^b"),
        [
            ("symbol", 0, 3),
            ("space", 3, 4),
            ("symbol", 4, 7),
            ("space", 7, 8),
            ("invalid", 8, 9),
            ("symbol", 9, 10)
        ]
    );
    assert_eq!(toks("\"\\"), [("unterminated-string", 0, 2)]);
    assert_eq!(
        toks("a\"b\";c\n1"),
        [
            ("symbol", 0, 1),
            ("string", 1, 4),
            ("comment", 4, 6),
            ("space", 6, 7),
            ("number", 7, 8)
        ]
    );
    assert_eq!(
        toks("(\u{1F600})"),
        [("open", 0, 1), ("symbol", 1, 2), ("close", 2, 3)]
    );
    assert_eq!(toks("+'"), [("symbol", 0, 2)]);
    assert_eq!(toks("#{"), [("open-set", 0, 2)]);
}

#[test]
fn apps_call_it() {
    let env = Env::with_prelude();
    let is = |src: &str, want: &str| assert_eq!(rep(src, &env).unwrap(), want, "{src}");
    is(
        r#"(plisp.reader/tokens "(+ 12")"#,
        "[:open 0 :symbol 1 :space 2 :number 3]",
    );
    is(r#"(plisp.reader/tokens "")"#, "[]");
    is(r#"(require (quote [plisp.reader :as reader])) "#, "nil");
    is(r##"(count (reader/tokens "#{1 2}"))"##, "10");
    // All the 17 kinds at once.
    assert_eq!(toks("( ) [ ] { } #{ \"a\" ;c
' @ ~ :k 1 s \"x").len(), 31);
    assert!(rep("(plisp.reader/tokens 1)", &env).is_err());
    assert!(rep("(plisp.reader/tokens)", &env).is_err());
}

#[test]
fn the_longest_entry_fits_the_heap() {
    // 1024 chars is `MAX_ENTRY_CHARS`, and a token a char is the worst.
    mem::scoped(|| {
        let env = Env::with_prelude();
        rep(r#"(def s (apply str (repeat 1024 "(")))"#, &env).unwrap();
        let before = mem::in_use();
        mem::reset_peak();
        let n = rep("(count (plisp.reader/tokens s))", &env).unwrap();
        assert_eq!(n, "2048");
        let used = mem::peak() - before;
        println!("1024 tokens: {used} bytes at the peak");
        assert!(used < 80 * 1024, "{used}");
        assert!(mem::in_use() <= before + 512, "given back");
    });
}
