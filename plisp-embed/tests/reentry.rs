//! LIB1 batch 2 review fixes: a host function's nested eval, a refused loader, a full handle table.
use plisp_embed::{Config, Plisp, Status};

fn show(p: &Plisp, src: &str) -> Result<String, Status> {
    p.eval(src).and_then(|v| p.print_edn(v))
}

#[test]
fn a_nested_eval_with_an_ns_form_leaves_its_caller_where_it_was() {
    let p = Plisp::open(Config::default()).unwrap();
    p.register("host.l", "load", Box::new(|p, _| p.eval("(ns t.b) (def q 1)"))).unwrap();
    let r = show(&p, "(ns t.a) (def z (atom 1)) (defn g [] (host.l/load) @z) (ns user) (t.a/g)");
    assert_eq!(r.as_deref(), Ok("1"), "{}", p.error());
    assert_eq!(show(&p, "(str *ns*)").as_deref(), Ok("\"user\""));
    assert_eq!(show(&p, "t.b/q").as_deref(), Ok("1"), "the nested load still defined its vars");
}

#[test]
fn a_loader_that_refuses_names_why() {
    let p = Plisp::open(Config::default()).unwrap();
    p.set_loader(Some(Box::new(|_, _| Err("LOADER-SAYS-NO".into())))).unwrap();
    assert_eq!(p.eval("(require 'game.vec)").err(), Some(Status::Error));
    assert_eq!(p.error(), "LOADER-SAYS-NO");
    assert_eq!(show(&p, "(+ 1 2)").as_deref(), Ok("3"));
}

#[test]
fn an_editor_eval_in_its_namespace_leaves_the_host_namespace_alone() {
    let p = Plisp::open(Config::default()).unwrap();
    let (r, after) = p.eval_in_ns(Some("game.a"), "(def k 5) k");
    assert!(r.is_ok(), "{}", p.error());
    assert_eq!(after, "game.a");
    assert_eq!(show(&p, "(str *ns*)").as_deref(), Ok("\"user\""));
    assert_eq!(show(&p, "game.a/k").as_deref(), Ok("5"));
}

#[test]
fn a_full_handle_table_during_a_host_call_leaves_the_instance_usable() {
    let p = Plisp::open(Config::default()).unwrap();
    p.register("h", "f", Box::new(|p, _| p.int(1))).unwrap();
    let outer = p.frame_push();
    let mut n = 0;
    while p.int(n).is_ok() {
        n += 1;
    }
    assert_eq!(p.eval("(h/f 1 2 3)").err(), Some(Status::NoMem));
    assert_eq!(p.frame_pop(outer), Ok(()));
    assert_eq!(show(&p, "(h/f 1 2 3)").as_deref(), Ok("1"));
}
