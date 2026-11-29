//! Protocols where Babashka and Clojure on the JVM differ (CADR-0172): these follow the JVM.
use calc_core::{Env, Form, eval, print, read};

fn run(src: &str) -> String {
    let env = Env::new();
    let Form::List(v) = read(&format!("(do {src}\n)")).expect("reads") else { panic!() };
    let mut last = String::from("nil");
    for f in v.iter().skip(1) {
        last = match eval(f, &env) {
            Ok(v) => print(&v),
            Err(e) => format!("!! {e}"),
        };
    }
    last
}

#[test]
fn no_implementation_is_clojures_error() {
    assert_eq!(
        run("(defprotocol P (m [x])) (try (m 1) (catch Exception e (ex-message e)))"),
        "\"No implementation of method: :m of protocol: #'user/P found for class: java.lang.Long\""
    );
}

#[test]
fn nil_does_not_take_the_object_method() {
    assert_eq!(
        run("(defprotocol P (m [x])) (extend-type Object P (m [x] :o)) [(m 1) (try (m nil) (catch Exception e :none))]"),
        "[:o :none]"
    );
}

#[test]
fn extends_and_extenders_take_type_names() {
    let src = "(defprotocol P (m [x])) (extend-protocol P String (m [_] 1) nil (m [_] 2))
[(extends? P 'String) (extends? P (type \"a\")) (extends? P 'Long) (extends? P nil) (set (extenders P))]";
    assert_eq!(run(src), "[true true false true #{java.lang.String nil}]");
}

#[test]
fn signatures_are_checked() {
    assert!(run("(defprotocol P (m []))").contains("at least one parameter"));
    assert!(run("(defprotocol P (m [x & more]))").contains("& args"));
    assert!(run("(defprotocol P (m [x])) (m 1 2)").contains("Wrong number of args"));
}
