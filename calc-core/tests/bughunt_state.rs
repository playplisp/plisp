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
