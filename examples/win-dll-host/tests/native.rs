//! Native (host target) check of the same exports the Windows loader calls.
use plisp_mod_dll::*;
use std::ffi::{c_char, c_void, CString};
extern "C" fn quiet(_s: *const c_char, _ud: *mut c_void) {}
#[test]
fn big_values_work_and_a_runaway_loop_stops() {
    assert_eq!(mod_init(Some(quiet), std::ptr::null_mut()), 0);
    let mut out = [0 as c_char; 128];
    let src = CString::new("(count (vec (range 100000)))").unwrap();
    assert_eq!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 0);
    let src = CString::new("(range)").unwrap();
    assert_ne!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 0);
    assert_ne!(out[0], 0, "a non-zero code comes with a message");
    let src = CString::new("(loop [] (recur))").unwrap();
    assert_eq!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 2);
    let src = CString::new("(+ 1 2)").unwrap();
    assert_eq!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 0);
    // The 64 MB heap cap: a script that wants far more gets code 4, and the instance keeps working.
    let src = CString::new("(loop [s \"x\"] (recur (str s s)))").unwrap();
    assert_eq!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 4);
    let src = CString::new("(+ 1 2)").unwrap();
    assert_eq!(unsafe { mod_eval(src.as_ptr(), out.as_mut_ptr(), out.len()) }, 0);
    mod_shutdown();
}
