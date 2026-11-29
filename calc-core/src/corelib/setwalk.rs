//! `clojure.set` and `clojure.walk` (CORE-7 extras, `docs/workstreams/WS-RT/clojure-core-coverage.md`
//! §2 "Extras"), two native namespaces whose rows are small Clojure sources (as `collmore`): the
//! same code as Clojure's, without metadata or records. Each row checks its own arity first.
use super::collmore::call_src;
use super::{CoreFn, arity_err};
use crate::eval::Cx;
use crate::{Result, Value};

/// One row: its name, its arities (`min`, `max`; `usize::MAX` for any), and its source.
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

pub const SET_FNS: &[CoreFn] = &[
    // The bigger set first, so the result is a set when one argument is nil.
    src_row!(
        "clojure.set/union",
        0,
        ANY,
        "(fn* [& sets]
           (if (empty? sets) #{}
             (reduce (fn* [a b] (if (< (count a) (count b)) (reduce conj b a) (reduce conj a b)))
                     sets)))"
    ),
    src_row!(
        "clojure.set/intersection",
        1,
        ANY,
        "(fn* [s & sets]
           (reduce (fn* [a b]
                     (let [[small big] (if (< (count b) (count a)) [b a] [a b])]
                       (reduce (fn* [r x] (if (contains? big x) r (disj r x))) small small)))
                   s sets))"
    ),
    src_row!(
        "clojure.set/difference",
        1,
        ANY,
        "(fn* [s & sets] (reduce (fn* [a b] (reduce disj a b)) s sets))"
    ),
    src_row!(
        "clojure.set/subset?",
        2,
        2,
        "(fn* [a b] (and (<= (count a) (count b)) (every? (fn* [x] (contains? b x)) a)))"
    ),
    src_row!(
        "clojure.set/superset?",
        2,
        2,
        "(fn* [a b] (and (>= (count a) (count b)) (every? (fn* [x] (contains? a x)) b)))"
    ),
    src_row!(
        "clojure.set/select",
        2,
        2,
        "(fn* [pred xset] (reduce (fn* [s k] (if (pred k) s (disj s k))) xset xset))"
    ),
    src_row!(
        "clojure.set/project",
        2,
        2,
        "(fn* [xrel ks] (set (map (fn* [m] (select-keys m ks)) xrel)))"
    ),
    src_row!(
        "clojure.set/rename-keys",
        2,
        2,
        "(fn* [m kmap]
           (reduce (fn* [acc e] (let [o (key e) n (val e)] (if (contains? m o) (assoc acc n (get m o)) acc)))
                   (apply dissoc m (keys kmap)) kmap))"
    ),
    src_row!(
        "clojure.set/rename",
        2,
        2,
        "(fn* [xrel kmap] (set (map (fn* [m] (clojure.set/rename-keys m kmap)) xrel)))"
    ),
    src_row!(
        "clojure.set/map-invert",
        1,
        1,
        "(fn* [m] (reduce (fn* [acc e] (assoc acc (val e) (key e))) {} m))"
    ),
    src_row!(
        "clojure.set/index",
        2,
        2,
        "(fn* [xrel ks]
           (reduce (fn* [m x] (let [ik (select-keys x ks)] (assoc m ik (conj (get m ik #{}) x)))) {} xrel))"
    ),
    src_row!(
        "clojure.set/join",
        2,
        3,
        "(fn ([xrel yrel]
              (if (and (seq xrel) (seq yrel))
                (let [ks (clojure.set/intersection (set (keys (first xrel))) (set (keys (first yrel))))
                      [r s] (if (<= (count xrel) (count yrel)) [xrel yrel] [yrel xrel])
                      idx (clojure.set/index r ks)]
                  (reduce (fn [ret x]
                            (let [found (get idx (select-keys x ks))]
                              (if found (reduce (fn [acc y] (conj acc (merge y x))) ret found) ret)))
                          #{} s))
                #{}))
             ([xrel yrel km]
              (let [[r s k] (if (<= (count xrel) (count yrel))
                              [xrel yrel (clojure.set/map-invert km)]
                              [yrel xrel km])
                    idx (clojure.set/index r (vals k))]
                (reduce (fn [ret x]
                          (let [found (get idx (clojure.set/rename-keys (select-keys x (keys k)) k))]
                            (if found (reduce (fn [acc y] (conj acc (merge y x))) ret found) ret)))
                        #{} s))))"
    ),
];

pub const WALK_FNS: &[CoreFn] = &[
    src_row!(
        "clojure.walk/walk",
        3,
        3,
        "(fn* [inner outer form]
           (cond (list? form) (outer (apply list (map inner form)))
                 (seq? form) (outer (doall (map inner form)))
                 (coll? form) (outer (into (empty form) (map inner form)))
                 :else (outer form)))"
    ),
    // One parse a call: the walk is a local recursive fn, not a call back into this row.
    src_row!(
        "clojure.walk/postwalk",
        2,
        2,
        "(fn* [f form]
           ((fn pw [x]
              (f (cond (list? x) (apply list (map pw x))
                       (seq? x) (doall (map pw x))
                       (coll? x) (into (empty x) (map pw x))
                       :else x)))
            form))"
    ),
    src_row!(
        "clojure.walk/prewalk",
        2,
        2,
        "(fn* [f form]
           ((fn pw [x]
              (let [y (f x)]
                (cond (list? y) (apply list (map pw y))
                      (seq? y) (doall (map pw y))
                      (coll? y) (into (empty y) (map pw y))
                      :else y)))
            form))"
    ),
    src_row!(
        "clojure.walk/prewalk-replace",
        2,
        2,
        "(fn* [smap form] (clojure.walk/prewalk (fn* [x] (if (contains? smap x) (get smap x) x)) form))"
    ),
    src_row!(
        "clojure.walk/postwalk-replace",
        2,
        2,
        "(fn* [smap form] (clojure.walk/postwalk (fn* [x] (if (contains? smap x) (get smap x) x)) form))"
    ),
    src_row!(
        "clojure.walk/keywordize-keys",
        1,
        1,
        "(fn* [m]
           (clojure.walk/postwalk
             (fn* [x] (if (map? x)
                        (into {} (map (fn* [e] (let [k (key e)] [(if (string? k) (keyword k) k) (val e)])) x))
                        x))
             m))"
    ),
    src_row!(
        "clojure.walk/stringify-keys",
        1,
        1,
        "(fn* [m]
           (clojure.walk/postwalk
             (fn* [x] (if (map? x)
                        (into {} (map (fn* [e] (let [k (key e)] [(if (keyword? k) (name k) k) (val e)])) x))
                        x))
             m))"
    ),
];
