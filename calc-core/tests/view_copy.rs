//! `plisp.view` has one source, `calc-core/src/plisp/view.clj` (it ships inside the crate). The bb app runner
//! loads `plisp-ref/src/plisp/view.clj`, a plain copy: a symlink would turn into a text file on Windows
//! checkouts without developer mode. The two must stay byte-identical.
use std::path::Path;

#[test]
fn plisp_ref_view_is_a_copy_of_the_crate_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let copy = root.join("../plisp-ref/src/plisp/view.clj");
    if !root.join("../plisp-ref").exists() {
        return; // the packaged crate has no plisp-ref/ next to it
    }
    let src = std::fs::read(root.join("src/plisp/view.clj")).expect("crate source");
    let other = std::fs::read(&copy).expect("plisp-ref copy");
    assert_eq!(src, other, "copy calc-core/src/plisp/view.clj over plisp-ref/src/plisp/view.clj");
}
