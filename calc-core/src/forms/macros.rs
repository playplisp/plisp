//! `defmacro` on the device (CADR-0171 decision 4): user macros expand on the host
//! (`crate::user_macros`), so a `defmacro` that reaches the evaluator is refused with a message
//! that says where to send the code from, as the game macros are (CADR-0074).
use super::{FormDef, FormFn, err};
use crate::{Form, Result};

pub const FORMS: &[FormDef] = &[FormDef {
    name: "defmacro",
    f: FormFn::Macro(refuse),
    shadowable: true,
    cost: 1,
}];

/// The message, shared with the host expander's tests.
pub const ON_DEVICE: &str = "defmacro runs on your computer. Send this code from the workbench or plisp.";

fn refuse(_args: &[Form]) -> Result<Form> {
    err(ON_DEVICE)
}
