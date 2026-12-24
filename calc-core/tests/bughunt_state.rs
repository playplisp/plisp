//! Bug hunt: definitions that do not survive a restart.
//! Each test passes today only for the control; the marked ones fail on main.
use calc_core::{Editor, Input, MemoryServices, Services};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
struct Shared(Rc<RefCell<MemoryServices>>);
impl Services for Shared {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.0.borrow_mut().load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.0.borrow_mut().save_state(bytes)
    }
    fn now_ms(&mut self) -> u64 {
        self.0.borrow_mut().now_ms()
    }
}

fn enter(e: &mut Editor, src: &str) -> Result<String, String> {
    for c in src.chars() {
        e.input(Input::Text(c));
    }
    e.press(calc_core::Key::Eq);
    e.view().history.last().unwrap().output.clone()
}

fn restart_after(src: &str, probe: &str) -> Result<String, String> {
    let svc = Shared::default();
    let mut e = Editor::with_services(Box::new(svc.clone()));
    enter(&mut e, src).expect("definition accepted");
    e.flush();
    drop(e);
    let mut e = Editor::with_services(Box::new(svc));
    enter(&mut e, probe)
}

#[test]
fn control_defn_survives_a_restart() {
    assert_eq!(restart_after("(defn twice [x] (* 2 x))", "(twice 4)"), Ok("8".into()));
}

#[test]
fn defmulti_survives_a_restart() {
    // BUG: def_name (editor.rs) does not list defmulti, so the multimethod is gone after power-off.
    let r = restart_after("(defmulti area :k)", "(resolve 'area)");
    assert!(matches!(&r, Ok(v) if v != "nil"), "after restart: {r:?}");
}

#[test]
fn defrecord_survives_a_restart() {
    // BUG: same allow-list; the record type is gone after power-off.
    let r = restart_after("(defrecord P [x y])", "(:x (->P 1 2))");
    assert_eq!(r, Ok("1".into()));
}

#[test]
fn defprotocol_survives_a_restart() {
    // BUG: same allow-list in editor.rs def_name.
    let r = restart_after("(defprotocol Q (qq [this]))", "(resolve 'Q)");
    assert!(matches!(&r, Ok(v) if v != "nil"), "after restart: {r:?}");
}

#[test]
fn deftype_survives_a_restart() {
    let r = restart_after("(deftype T [a])", "(resolve (quote ->T))");
    assert!(matches!(&r, Ok(v) if v != "nil"), "after restart: {r:?}");
}

fn saved_bytes() -> (Shared, Vec<u8>) {
    let svc = Shared::default();
    let mut e = Editor::with_services(Box::new(svc.clone()));
    enter(&mut e, "(defn twice [x] (* 2 x))").unwrap();
    enter(&mut e, "(def rate 7)").unwrap();
    enter(&mut e, "(+ 1 2)").unwrap();
    enter(&mut e, "(* 4 5)").unwrap();
    e.flush();
    let bytes = svc.0.borrow().saved.clone().expect("saved");
    (svc, bytes)
}

#[test]
fn a_snapshot_cut_short_never_panics_on_load() {
    let (_svc, bytes) = saved_bytes();
    for cut in 0..bytes.len() {
        let svc = Shared::default();
        svc.0.borrow_mut().save_state(&bytes[..cut]);
        let mut e = Editor::with_services(Box::new(svc));
        let _ = enter(&mut e, "(+ 1 1)");
    }
}
