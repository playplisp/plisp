//! `delay` (CORE-7 batch B5): `(delay & body)` → `(plisp.state/delay (clojure.core/fn [] & body))`.
//! The delay itself is `corelib::state`.
use super::{FormDef, FormFn};
use crate::{Form, Result};
use alloc::string::ToString;
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[FormDef {
    name: "delay",
    f: FormFn::Macro(expand_delay),
    shadowable: true,
    cost: COST_MACRO,
}];

/// As `forms::multi::COST_MACRO`: a small expander that calls nothing deep.
const COST_MACRO: usize = 9;

fn expand_delay(args: &[Form]) -> Result<Form> {
    let mut f = Vec::with_capacity(args.len() + 2);
    f.push(Form::Symbol("clojure.core/fn".to_string().into()));
    f.push(Form::Vector(Vec::new().into()));
    f.extend(args.iter().cloned());
    Ok(Form::List(alloc::vec![Form::Symbol("plisp.state/delay".to_string().into()), Form::List(f.into())].into()))
}
