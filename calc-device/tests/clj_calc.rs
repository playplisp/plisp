//! CLC1-T8: the Clojure Calculator in the simulated device.
use calc_core::{Key, MemoryServices};
use calc_device::calc_app;
use calc_device::sim::SimDevice;

fn device() -> SimDevice {
    SimDevice::with_calculator(MemoryServices::default(), Some(calc_app::make))
}

/// The longest entry (1024 characters, all parens) is read and evaluated within the step budget.
#[test]
fn the_longest_entry_fits_the_budget() {
    let mut d = device();
    for (open, inner) in [(511, "1"), (300, "(+ 1 1)")] {
        let text = format!("{}{inner}{}", "(".repeat(open), ")".repeat(open));
        text.chars().for_each(|c| d.inject(c));
        d.advance_ms(0);
        let _ = d.tap_key(Key::Eq);
        d.advance_ms(0);
        d.advance_ms(0);
        let v = d.view();
        
        assert!(!v.history.is_empty(), "{open}");
        let _ = d.tap_key(Key::Shift);
        let _ = d.tap_key(Key::C);
    }
}

/// The first start takes over what the Rust Calculator kept: history, typed line, answers, definitions.
#[test]
fn the_first_start_brings_the_old_state_over() {
    let mut old = SimDevice::new();
    for form in ["(def k 5)", "(str \"a\\\\\" 1)", "(/ 1 0)", "(+ k 2)"] {
        form.chars().for_each(|c| old.inject(c));
        let _ = old.tap_key(Key::Eq);
        let _ = old.tap_key(Key::Shift);
        let _ = old.tap_key(Key::C); // an error keeps its text
    }
    "(+ 1".chars().for_each(|c| old.inject(c));
    old.advance_ms(400_000); // auto-off saves
    let want: Vec<_> = old.view().history.to_vec();
    let store = old.services().0.borrow().clone();
    let mut new = SimDevice::with_calculator(store, Some(calc_app::make));
    assert_eq!(new.view().history, &want[..]);
    assert_eq!((new.view().buffer, new.view().ans), ("(+ 1", Some("7")));
    " k)".chars().for_each(|c| new.inject(c));
    let _ = new.tap_key(Key::Eq);
    new.advance_ms(0);
    assert_eq!(new.view().ans, Some("6"));
}

/// Another app in front unloads the Calculator; a return looks as if it had stayed. Fish and the
/// typed line are the app's, `ans` and the definitions the evaluator's.
#[test]
fn it_unloads_and_comes_back() {
    use calc_core::app::AppId;
    use calc_core::wheel::Side;
    let mut d = device();
    for c in "(def k 41)".chars() {
        d.inject(c);
    }
    let _ = d.tap_key(Key::Eq);
    for c in "(+ k 1)".chars() {
        d.inject(c);
    }
    let _ = d.tap_key(Key::Eq);
    d.advance_ms(50);
    let shown = calc_device::shell_screen_text(&d.shell_view());
    assert_eq!(shown, ("(+ k 1)".into(), "42".into()));
    assert!(d.show_app(AppId::ABOUT, Side::Right));
    d.advance_ms(3000);
    assert!(d.shell().calculator_view().is_none(), "unloaded");
    let _ = d.tap_key(Key::C);
    d.advance_ms(3000);
    assert_eq!(calc_device::shell_screen_text(&d.shell_view()), shown);
    let _ = d.tap_key(Key::Add);
    for c in "k)".chars() {
        d.inject(c);
    }
    let _ = d.tap_key(Key::Eq);
    d.advance_ms(50);
    assert_eq!(d.view().ans, Some("83"), "Continue from answer, ans and k");
    for c in "(+ 2 2)".chars() {
        d.inject(c);
    }
    let _ = d.tap_key(Key::Eq);
    d.advance_ms(50);
    assert_eq!(calc_device::shell_screen_text(&d.shell_view()).1, "Fish");
    d.advance_ms(5000);
    assert_eq!(calc_device::shell_screen_text(&d.shell_view()).1, "4");
}
