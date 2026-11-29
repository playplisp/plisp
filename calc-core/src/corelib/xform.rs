//! Transducers (CORE-7 batch B7, `docs/workstreams/WS-RT/clojure-core-coverage.md` §2): the
//! transducer arities of `map` `filter` `remove` `take` `drop` `take-while` `drop-while` `keep`
//! `keep-indexed` `map-indexed` `mapcat` `partition-by` `partition-all` `dedupe` `distinct`
//! `interpose` `take-nth` `replace` (`xf`, called by each row when it gets its transducer
//! arity), and `transduce` `completing` `cat` `sequence` `eduction` `halt-when` `ensure-reduced`
//! `unreduced` `iteration`, and `into` with a transducer (`coll.rs`).
//!
//! A transducer is a plain function, as in Clojure: each source below is Clojure 1.12's own,
//! with state in volatiles. `sequence` and `eduction` are eager here: they run the transducer
//! over the whole input at once and give a seq of the result (DIVERGENCES 130).
use super::collmore::call_src;
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Error, Result, Value};

/// The source of the transducer `name` makes, as a function of the row's own arguments.
fn source(name: &str) -> Option<&'static str> {
    Some(match name {
        "map" => {
            "(fn* [f] (fn* [rf] (fn* ([] (rf)) ([r] (rf r)) ([r x] (rf r (f x)))
               ([r x & xs] (rf r (apply f x xs))))))"
        }
        "filter" => "(fn* [p] (fn* [rf] (fn* ([] (rf)) ([r] (rf r)) ([r x] (if (p x) (rf r x) r)))))",
        "remove" => "(fn* [p] (fn* [rf] (fn* ([] (rf)) ([r] (rf r)) ([r x] (if (p x) r (rf r x))))))",
        "take" => {
            "(fn* [n] (fn* [rf] (let [nv (volatile! n)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (let [n @nv nn (vswap! nv dec) r (if (pos? n) (rf r x) r)]
                          (if (not (pos? nn)) (ensure-reduced r) r)))))))"
        }
        "drop" => {
            "(fn* [n] (fn* [rf] (let [nv (volatile! n)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (let [n @nv] (vswap! nv dec) (if (pos? n) r (rf r x))))))))"
        }
        "take-while" => {
            "(fn* [p] (fn* [rf] (fn* ([] (rf)) ([r] (rf r)) ([r x] (if (p x) (rf r x) (reduced r))))))"
        }
        "drop-while" => {
            "(fn* [p] (fn* [rf] (let [dv (volatile! true)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (if (if @dv (p x) false) r (do (vreset! dv false) (rf r x))))))))"
        }
        "keep" => {
            "(fn* [f] (fn* [rf] (fn* ([] (rf)) ([r] (rf r))
               ([r x] (let [v (f x)] (if (nil? v) r (rf r v)))))))"
        }
        "keep-indexed" => {
            "(fn* [f] (fn* [rf] (let [iv (volatile! -1)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (let [v (f (vswap! iv inc) x)] (if (nil? v) r (rf r v))))))))"
        }
        "map-indexed" => {
            "(fn* [f] (fn* [rf] (let [iv (volatile! -1)]
               (fn* ([] (rf)) ([r] (rf r)) ([r x] (rf r (f (vswap! iv inc) x)))))))"
        }
        "mapcat" => "(fn* [f] (comp (map f) cat))",
        "partition-by" => {
            "(fn* [f] (fn* [rf] (let [a (volatile! []) none (volatile! nil) pv (volatile! none)]
               (fn* ([] (rf))
                 ([r] (rf (if (empty? @a) r (let [v @a] (vreset! a []) (unreduced (rf r v))))))
                 ([r x] (let [pval @pv val (f x)]
                          (vreset! pv val)
                          (if (if (identical? pval none) true (= val pval))
                            (do (vswap! a conj x) r)
                            (let [v @a] (vreset! a [])
                              (let [ret (rf r v)] (if (reduced? ret) nil (vswap! a conj x)) ret)))))))))"
        }
        "partition-all" => {
            "(fn* [n] (fn* [rf] (let [a (volatile! [])]
               (fn* ([] (rf))
                 ([r] (rf (if (empty? @a) r (let [v @a] (vreset! a []) (unreduced (rf r v))))))
                 ([r x] (vswap! a conj x)
                        (if (= n (count @a)) (let [v @a] (vreset! a []) (rf r v)) r))))))"
        }
        "dedupe" => {
            "(fn* [] (fn* [rf] (let [none (volatile! nil) pv (volatile! none)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (let [prior @pv] (vreset! pv x)
                          (if (if (identical? prior none) false (= prior x)) r (rf r x))))))))"
        }
        "distinct" => {
            "(fn* [] (fn* [rf] (let [seen (volatile! #{})]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (if (contains? @seen x) r (do (vswap! seen conj x) (rf r x))))))))"
        }
        "interpose" => {
            "(fn* [sep] (fn* [rf] (let [started (volatile! false)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (if @started
                          (let [sepr (rf r sep)] (if (reduced? sepr) sepr (rf sepr x)))
                          (do (vreset! started true) (rf r x))))))))"
        }
        "take-nth" => {
            "(fn* [n] (fn* [rf] (let [iv (volatile! -1)]
               (fn* ([] (rf)) ([r] (rf r))
                 ([r x] (if (zero? (rem (vswap! iv inc) n)) (rf r x) r))))))"
        }
        "replace" => "(fn* [smap] (map (fn* [x] (let [e (find smap x)] (if e (val e) x)))))",
        _ => return None,
    })
}

/// The transducer row `name` gives for `args` (its transducer arity).
pub(super) fn xf(cx: &mut Cx<'_>, name: &str, args: &mut [Value]) -> Result<Value> {
    match source(name) {
        Some(src) => call_src(cx, src, args),
        None => Err(Error::Eval(alloc::format!("{name} has no transducer arity"))),
    }
}

macro_rules! src_row {
    ($name:literal, $min:expr, $max:expr, $src:literal) => {
        CoreFn {
            name: $name,
            f: |cx: &mut Cx<'_>, args: &mut [Value]| -> Result<Value> {
                if !($min..=$max).contains(&args.len()) {
                    return Err(arity_err($name, args.len()));
                }
                call_src(cx, $src, args)
            },
        }
    };
}

const ANY: usize = usize::MAX;

pub const FNS: &[CoreFn] = &[
    src_row!(
        "transduce",
        3,
        4,
        "(fn* ([xform f coll] (let [rf (xform f)] (rf (reduce rf (f) coll))))
              ([xform f init coll] (let [rf (xform f)] (rf (reduce rf init coll)))))"
    ),
    src_row!(
        "completing",
        1,
        2,
        "(fn* ([f] (fn* ([] (f)) ([x] x) ([x y] (f x y))))
              ([f cf] (fn* ([] (f)) ([x] (cf x)) ([x y] (f x y)))))"
    ),
    // `cat` is itself a transducer: called with the reducing function.
    src_row!(
        "cat",
        1,
        1,
        "(fn* [rf]
           (let [rrf (fn* [r x] (let [ret (rf r x)] (if (reduced? ret) (reduced ret) ret)))]
             (fn* ([] (rf)) ([r] (rf r)) ([r x] (reduce rrf r x)))))"
    ),
    src_row!(
        "ensure-reduced",
        1,
        1,
        "(fn* [x] (if (reduced? x) x (reduced x)))"
    ),
    src_row!("unreduced", 1, 1, "(fn* [x] (if (reduced? x) @x x))"),
    src_row!(
        "halt-when",
        1,
        2,
        "(fn* ([p] (halt-when p nil))
              ([p retf]
               (fn* [rf]
                 (fn* ([] (rf))
                   ([r] (if (if (map? r) (contains? r :clojure.core/halt) false)
                          (get r :clojure.core/halt)
                          (rf r)))
                   ([r x] (if (p x)
                            (reduced {:clojure.core/halt (if retf (retf (rf r) x) x)})
                            (rf r x)))))))"
    ),
    // Eager (DIVERGENCES 130): the whole input runs through the transducer at once.
    src_row!(
        "sequence",
        1,
        ANY,
        "(fn* ([coll] (if (seq? coll) coll (or (seq coll) ())))
              ([xform coll] (or (seq (transduce xform conj [] coll)) ()))
              ([xform coll & colls]
               (let [rf (xform conj)]
                 (or (seq (rf (reduce (fn* [acc xs] (apply rf acc xs)) [] (apply map vector coll colls))))
                     ()))))"
    ),
    src_row!(
        "eduction",
        0,
        ANY,
        "(fn* [& xs] (let [coll (last xs) fs (butlast xs)]
           (or (seq (transduce (apply comp fs) conj [] coll)) ())))"
    ),
    src_row!(
        "iteration",
        1,
        ANY,
        "(fn* [step & opts]
           (let [o (apply hash-map opts)
                 somef (get o :somef some?) vf (get o :vf identity) kf (get o :kf identity)]
             ((fn nxt [k]
                (lazy-seq (let [ret (step k)]
                            (if (somef ret)
                              (cons (vf ret) (let [k2 (kf ret)] (if (some? k2) (nxt k2) nil)))
                              nil))))
              (get o :initk))))"
    ),
];
