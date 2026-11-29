//! The `lazy-seq` form (CONTRACTS §17.6, §17.7). Lane J4, task CLJ1-T8.
use super::{FormDef, FormFn, Tail};
use crate::eval::{self, Cx};
use crate::value::Locals;
use crate::{Form, Result, Value, mem};
use alloc::vec::Vec;

pub const FORMS: &[FormDef] = &[FormDef {
    name: "lazy-seq",
    f: FormFn::Special(sf_lazy_seq),
    shadowable: true,
    // It evaluates nothing: the body runs later, through `lazy::force` and `cx.call`.
    cost: 0,
}];

/// `(lazy-seq body*)`: an unrealised seq whose thunk is `(fn* [] body*)`, closed over the current
/// locals. Realising it (`lazy::force`) runs the body once, as an implicit `do`, and takes `seq`
/// of the result; `(lazy-seq)` is `()`.
fn sf_lazy_seq<'f>(args: &'f [Form], cx: &mut Cx<'_>, locals: &Locals) -> Result<Tail<'f>> {
    // The `fn*` arguments `[] body*`: a temporary copy of the body, dropped once `make_fn` (which
    // checks and makes its own copy) returns. Refuse before the copy (§18.5).
    mem::check(eval::forms_bytes(args) + core::mem::size_of::<Form>())?;
    let mut fn_args: Vec<Form> = mem::with_capacity(args.len() + 1)?;
    fn_args.push(Form::Vector(Vec::new().into()));
    fn_args.extend_from_slice(args);
    // Made in the current namespace: the body runs there when the seq is realised (CLJ1-NS2).
    let thunk = eval::make_fn(cx.env(), &fn_args, locals)?;
    drop(fn_args);
    Ok(Tail::Value(Value::lazy(thunk, Vec::new())))
}
