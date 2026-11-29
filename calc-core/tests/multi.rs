//! CORE-7 batch B10 (CADR-0150): multimethods and hierarchies agree in the tree evaluator and in
//! the VM. The REPL results are in `tests/transcripts/clj-core7-b10.toml`, compared with Babashka
//! by `lab run h1`. `MODE` is process-wide, so this file has one test.
use calc_core::vm::{ALL, IMAGES, MODE, OFF};
use calc_core::{Env, eval, print, read};
use std::sync::atomic::Ordering::Relaxed;

fn run(env: &Env, src: &str) -> String {
    match read(src).and_then(|f| eval(&f, env)) {
        Ok(v) => print(&v),
        Err(e) => format!("!! {e}"),
    }
}

const LINES: &[&str] = &[
    "(defmulti area :shape)",
    "(defmethod area :square [{:keys [s]}] (* s s))",
    "(defmethod area :rect [{:keys [w h]}] (* w h))",
    "[(area {:shape :square :s 3}) (area {:shape :rect :w 2 :h 5})]",
    "(area {:shape :circle})",
    "(defmethod area :default [_] :unknown)",
    "(area {:shape :circle})",
    "(defmulti area :kind)",
    "(area {:shape :square :s 4})",
    "(defn f [m] (area m))",
    "(f {:shape :rect :w 3 :h 3})",
    "(sort (keys (methods area)))",
    "((get-method area :square) {:s 5})",
    "(get-method area :nope)",
    "(do (remove-method area :default) (area {:shape :circle}))",
    "(def h (-> (make-hierarchy) (derive :dog :animal) (derive :cat :animal) (derive :animal :thing)))",
    "[(isa? h :dog :animal) (isa? h :dog :thing) (isa? h :thing :dog) (isa? h [:dog :cat] [:animal :thing]) (isa? h 1 1)]",
    "[(parents h :dog) (ancestors h :dog) (sort (descendants h :animal)) (parents h :thing)]",
    "(:parents (underive h :dog :animal))",
    "(derive h :dog :dog)",
    "(derive h :thing :dog)",
    "[(derive :dog :animal) (isa? :dog :animal)]",
    "(derive :user/dog :user/animal)",
    "[(isa? :user/dog :user/animal) (parents :user/dog)]",
    "(defmulti speak (fn [x] x) :hierarchy (atom h))",
    "(defmethod speak :animal [_] :generic)",
    "(defmethod speak :thing [_] :thing)",
    "[(speak :dog) (speak :animal) (speak :thing)]",
    "(defmulti both identity)",
    "(do (derive :user/a :user/p) (derive :user/a :user/q))",
    "(defmethod both :user/p [_] :p)",
    "(defmethod both :user/q [_] :q)",
    "(both :user/a)",
    "(prefer-method both :user/p :user/q)",
    "[(both :user/a) (prefers both)]",
    "(prefer-method both :user/q :user/p)",
    "(defmulti n2 (fn [a b] [a b]))",
    "(defmethod n2 [1 2] [a b] (+ a b))",
    "(defmethod n2 :default [a b] :other)",
    "[(n2 1 2) (n2 2 1)]",
    "(do (remove-all-methods n2) (methods n2))",
    "(methods inc)",
    "(defmulti dl (fn ([x] :one) ([x y] :two)))",
    "(defmethod dl :one ([x] [:one x]))",
    "(defmethod dl :two f2 [x y] [:two x y])",
    "[(dl 1) (dl 1 2)]",
    "(def x1 1)",
    "(defmulti x1 identity)",
    "(do (defmethod x1 1 [_] :b) (x1 1))",
    "(defmulti hh identity :hierarchy {})",
    "(defmulti fact identity)",
    "(defmethod fact 0 [_] 1)",
    "(defmethod fact :default [n] (* n (fact (dec n))))",
    "(fact 20)",
];

#[test]
fn b10_multimethods_agree_in_the_vm_and_the_tree() {
    let go = |mode| {
        MODE.store(mode, Relaxed);
        let env = Env::with_prelude();
        LINES.iter().map(|l| run(&env, l)).collect::<Vec<_>>()
    };
    let (tree, vm) = (go(OFF), go(ALL));
    MODE.store(IMAGES, Relaxed);
    for ((l, a), b) in LINES.iter().zip(&tree).zip(&vm) {
        assert_eq!(a, b, "{l}");
    }
    let want = [
        (3, "[9 10]"),
        (6, ":unknown"),
        (7, "nil"),
        (8, "16"),
        (10, "9"),
        (16, "[true true false true true]"),
        (27, "[:generic :generic :thing]"),
        (34, "[:p {:user/p #{:user/q}}]"),
        (39, "[3 :other]"),
        (45, "[[:one 1] [:two 1 2]]"),
        (48, ":b"),
        (53, "2432902008176640000"),
    ];
    for (i, w) in want {
        assert_eq!(tree[i], w, "{}", LINES[i]);
    }
}
