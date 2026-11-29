//! CLC1-T2: the person's evaluator and an app's `:eval` (`docs/CONTRACTS.md` §20.2).

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use calc_core::MemoryServices;
use calc_core::app::{App, AppId, EvalAnswer, EvalRequest};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::eval_service::Evaluator;
use calc_core::keys::{Input, Key};
use calc_core::value::Gc;

fn evaluator() -> Evaluator {
    Evaluator::new(Gc::new(|| false), Gc::new(|| {}))
}

fn done(printed: &str, ans: Option<&str>, m: bool) -> EvalAnswer {
    EvalAnswer::Done {
        printed: printed.into(),
        approx: false,
        ans: ans.map(Into::into),
        memory_nonzero: Some(m),
    }
}

#[test]
fn it_binds_the_answer_and_the_older_ones() {
    let mut e = evaluator();
    assert_eq!((e.ans(), e.memory_nonzero()), (None, Some(false)));
    assert_eq!(e.run("(+ 1 2)", true, 0), done("3", Some("3"), false));
    assert_eq!(e.run("(+ ans 1)", true, 0), done("4", Some("4"), false));
    assert_eq!(e.run("5", true, 0), done("5", Some("5"), false));
    assert_eq!(e.run("[*1 *2 *3 ans]", false, 0), done("[5 4 3 5]", Some("5"), false));
    // `:bind? false` (MC) leaves them; M+ shows in `memory_nonzero`.
    assert_eq!(e.run("(m+ 2)", false, 0), done("2", Some("5"), true));
    assert_eq!(e.run("(mc)", false, 0), done("0", Some("5"), false));
    assert_eq!(e.run("ans", false, 0), done("5", Some("5"), false));
}

#[test]
fn an_error_has_the_text_and_binds_nothing() {
    let mut e = evaluator();
    e.run("7", true, 0);
    assert_eq!(
        e.run("(/ 1 0)", true, 0),
        EvalAnswer::Error("eval error: ÷ by zero".into())
    );
    assert!(matches!(e.run("(+ 1", true, 0), EvalAnswer::Error(t) if t.starts_with("read error")));
    assert_eq!(e.ans(), Some("7"));
    let EvalAnswer::Done { approx, .. } = e.run("(sqrt 2)", true, 0) else {
        panic!()
    };
    assert!(approx);
}

#[test]
fn a_cancel_stops_it_and_a_long_one_is_busy() {
    let (stop, busy) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let (s, b) = (stop.clone(), busy.clone());
    let mut e = Evaluator::new(
        Gc::new(move || s.get()),
        Gc::new(move || b.set(b.get() + 1)),
    );
    e.run("(def f (fn [n] (if (zero? n) 1 (recur (dec n)))))", false, 0);
    assert_eq!(e.run("(f 100000)", true, 0), done("1", Some("1"), false));
    assert_eq!(busy.get(), 1);
    stop.set(true);
    assert_eq!(e.run("(f 100000000)", true, 0), EvalAnswer::Cancelled);
    stop.set(false);
    // It goes on, and an error after a cancel is an error.
    assert_eq!(e.run("ans", false, 0), done("1", Some("1"), false));
    assert!(matches!(e.run("nope", true, 0), EvalAnswer::Error(_)));
}

#[test]
fn the_session_comes_back() {
    let mut e = evaluator();
    for src in ["(def x 41)", "(defn f [n] (* n 2))", "(m+ 7)", "(f x)"] {
        assert!(matches!(e.run(src, src == "(f x)", 0), EvalAnswer::Done { .. }));
    }
    let bytes = e.save_session(20 * 1024).unwrap();
    let mut e = evaluator();
    assert!(!e.restore_session(b"not a session"));
    assert!(e.restore_session(&bytes));
    assert_eq!((e.ans(), e.memory_nonzero()), (Some("82"), Some(true)));
    assert_eq!(e.run("(+ ans (f x) @m)", true, 0), done("171", Some("171"), true));
    // Its cancel hook is still the host's: an evaluation ends as before.
    assert!(matches!(e.run("nope", true, 0), EvalAnswer::Error(_)));
}

fn app(uses: &str) -> ClojureApp {
    let text = format!(
        "(ns t)
         (defn init [cx] [{{:first (:eval cx) :seen [] :last nil}} [[:eval/start 0 \"1\"]]])
         (defn upd [m e cx]
           [(assoc (update-in m [:seen] conj e) :last (:eval cx))
            (get {{:k/d1 [[:eval/start 1 \"(+ 1 2)\" {{}}] [:eval/start 2 \"(mc)\" {{:bind? false}}]]
                  :k/d2 [[:eval/cancel 1]]
                  :k/d3 [[:eval/start \"x\" \"1\"]]}} (second e) [])])
         (defn view [m screen] [])
         (defapp app {{:id :user/t :name \"T\" :uses {uses} :input #{{:raw}}}}
           :init init :update upd :view view)"
    );
    ClojureApp::installed(Rc::new(AppSource {
        id: AppId::from_static("user/t"),
        name: Cow::Borrowed("T"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("t/app"),
        screen: (128, 64),
        check_manifest: true,
    }))
}

fn model(a: &ClojureApp, key: &str) -> String {
    assert_eq!(a.error_text(), "");
    calc_core::printer::print(&ClojureApp::get(a.model().unwrap(), key).unwrap())
}

#[test]
fn an_app_asks_and_hears() {
    let mut svc = MemoryServices::default();
    let mut a = app("#{:eval}");
    a.set_eval_vars(Some("9"), Some(true));
    a.on_resume(&mut svc);
    assert_eq!(model(&a, "first"), "{:ans \"9\", :m-nonzero? true}");
    let start = |id, src: &str, bind| EvalRequest::Start { id, src: src.into(), bind };
    assert_eq!(a.take_eval(), Some(start(0, "1", true)));
    for k in [1, 2, 3] {
        a.on_key(Input::Key(Key::Digit(k)), &mut svc);
    }
    assert_eq!(a.take_eval(), Some(start(1, "(+ 1 2)", true)));
    assert_eq!(a.take_eval(), Some(start(2, "(mc)", false)));
    assert_eq!(a.take_eval(), Some(EvalRequest::Cancel { id: 1 }));
    assert_eq!(a.take_eval(), None);
    assert_eq!(a.store_log(), ":eval/start: wrong arguments");
    a.on_eval(1, done("3", Some("3"), false), &mut svc);
    assert_eq!(model(&a, "last"), "{:ans \"3\", :m-nonzero? false}");
    a.on_eval(2, EvalAnswer::Error("eval error: x".into()), &mut svc);
    a.on_eval(3, EvalAnswer::Cancelled, &mut svc);
    a.on_key(Input::Text('é'), &mut svc);
    let seen = model(&a, "seen");
    assert!(
        seen.ends_with(
            "[:eval/done 1 {:printed \"3\", :approx? false, :vars {:ans \"3\", :m-nonzero? false}}] \
             [:eval/error 2 {:message \"eval error: x\"}] [:eval/cancelled 3] [:input/text \"é\"]]"
        ),
        "{seen}"
    );
    assert_eq!(model(&a, "last"), "{:ans \"3\", :m-nonzero? false}");
}

#[test]
fn an_app_that_does_not_declare_it_asks_for_nothing() {
    let mut svc = MemoryServices::default();
    let mut a = app("#{}");
    a.on_resume(&mut svc);
    assert_eq!(model(&a, "first"), "nil");
    assert_eq!(a.take_eval(), None);
    assert_eq!(a.store_log(), ":eval/start: no :uses #{:eval}");
    a.on_key(Input::Text('x'), &mut svc);
    assert_eq!(model(&a, "seen"), "[]");
}
