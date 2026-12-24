//! The `unbranded` feature (PLI-75), end to end in the simulator (the same shell and screen code the
//! firmware runs; no hardware): a cold boot and every About page show no "p'lisp".
//! Run with `cargo test -p calc-device --features unbranded --test unbranded`.
#![cfg(feature = "unbranded")]

use calc_core::app::AppId;
use calc_core::view::ShellView;
use calc_core::wheel::Side;
use calc_device::shell_text::shell_screen_text;
use calc_device::sim::SimDevice as Sim;

fn no_brand(what: &str, a: &str, b: &str) {
    for t in [a, b] {
        assert!(!t.to_lowercase().contains("p'lisp"), "{what}: {t:?}");
    }
}

#[test]
fn cold_boot_names_the_model_neutrally() {
    let mut sim = Sim::new();
    sim.power_cycle();
    sim.set_boot_art(3);
    sim.cold_boot();
    let mut saw_boot = false;
    for _ in 0..80 {
        if let ShellView::Boot { name, .. } = sim.shell_view() {
            saw_boot = true;
            assert_eq!(name, "Calculator");
            let (a, b) = shell_screen_text(&sim.shell_view());
            no_brand("boot", &a, &b);
        }
        sim.advance_ms(40);
    }
    assert!(saw_boot, "a cold start runs the boot animation");
}

#[test]
fn every_about_page_is_neutral() {
    let mut sim = Sim::new();
    assert!(sim.show_app(AppId::ABOUT, Side::Right));
    let mut pages = Vec::new();
    for _ in 0..6 {
        let (a, b) = shell_screen_text(&sim.shell_view());
        no_brand("about", &a, &b);
        pages.push((a, b));
        sim.press_encoder();
        sim.advance_ms(40);
    }
    assert_eq!(pages[0].0, "Model Calculator");
    assert_eq!(
        pages[5],
        ("Licences".to_string(), "see LICENSES.txt".to_string())
    );
}
