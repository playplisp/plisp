//! The calculator's own Clojure: memory as an atom (R§8.2). Contract: docs/CONTRACTS.md §14.4.
//!
//! This is real source, evaluated into every calculator `Env` (`Env::with_prelude`), and also
//! loaded verbatim by the babashka oracle, so H1 compares the same definitions. The text is kept
//! as data so the device can show it (R§8.2 "whose source can be shown"; decision D8 decides how).
//! Lead-owned.

/// One top-level form per line.
pub const PRELUDE: &str = "\
(def m (atom 0))
(defn m+ [x] (swap! m + x) x)
(defn m- [x] (swap! m - x) x)
(defn mc [] (reset! m 0))
";

/// The source line that defines `name` (for D8's "show the source"), if the prelude defines it.
pub fn source_of(name: &str) -> Option<&'static str> {
    PRELUDE.lines().find(|l| {
        let mut words = l.trim_start_matches('(').split_whitespace();
        matches!(words.next(), Some("def" | "defn")) && words.next() == Some(name)
    })
}
