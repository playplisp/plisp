//! User macros on the host (CADR-0171 decisions 2–3; CADR-0074 decision 5).
//!
//! An `Expander` keeps an expander `Env`. A top-level `(defmacro name …)` becomes a function in
//! that `Env` that takes `&form`, `&env` and the unevaluated arguments; it is not sent on. Every
//! call of a known macro outside a quote, at any depth, is replaced by what the function returns,
//! and expanded again, until none is left. `(macroexpand '…)` and `(macroexpand-1 '…)` with a
//! quoted argument are folded here; on the device they return the form unchanged.
//!
//! So that a macro body can call helpers written above it, as in Clojure, the expander also
//! evaluates top-level `ns`, `in-ns`, `def`, `defn`, `defn-`, `defonce` and `declare` forms once
//! it knows a macro. An error there is left for the device to report.
use crate::printer::print_code;
use crate::{Env, Form, Gc, Slice, Text, eval, read_in};
use alloc::rc::Rc;
use core::cell::Cell;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Makes every seq in a macro's result a list, so that it prints whole.
const REALIZE: &str = "(fn [x] (clojure.walk/prewalk (fn [y] (if (seq? y) (apply list y) y)) x))";

/// Expansions allowed for one top-level form before the expander gives up.
const MAX_STEPS: usize = 1000;

/// Definitions kept before the first macro (`Expander::hold`).
const MAX_PENDING: usize = 256;

/// How deep the expander walks into nested forms.
const MAX_DEPTH: usize = 256;

/// A session's user macros: one per file, or one per host REPL.
#[derive(Default)]
pub struct Expander {
    env: Option<Env>,
    /// Qualified names of the macros defined so far (`user/unless`).
    macros: Vec<String>,
    /// The namespace being read: `user` until a top-level `ns` or `in-ns`.
    ns: String,
    steps: usize,
    /// Cancel polls the running evaluation has used; `env()` resets it before every use, so a macro
    /// that never returns ends in an error and does not hang the host (CONTRACTS §18.12).
    polls: Rc<Cell<u32>>,
    /// Definitions read before the first macro, evaluated when it comes.
    pending: Vec<Form>,
}

fn sym(s: &str) -> Form {
    Form::Symbol(s.to_string().into())
}

fn list(items: Vec<Form>) -> Form {
    Form::List(Slice::from(items))
}

fn quote(f: Form) -> Form {
    list(alloc::vec![sym("quote"), f])
}

fn head(f: &Form) -> Option<&str> {
    match f {
        Form::List(v) => match v.first() {
            Some(Form::Symbol(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

fn bare(h: &str) -> &str {
    if h == "/" { h } else { h.rsplit('/').next().unwrap_or(h) }
}

impl Expander {
    pub fn new() -> Self {
        Expander { ns: "user".to_string(), ..Default::default() }
    }

    /// True once a `defmacro` has been seen.
    pub fn knows_macros(&self) -> bool {
        !self.macros.is_empty()
    }

    /// One top-level form: `None` for a `defmacro` (it stays on the host), else the form with
    /// every user macro expanded.
    pub fn top(&mut self, f: Form) -> Result<Option<Form>, String> {
        self.steps = 0;
        self.follow_ns(&f);
        if head(&f).map(bare) == Some("defmacro") {
            for d in core::mem::take(&mut self.pending) {
                let _ = eval(&d, self.env());
            }
            self.defmacro(&f)?;
            return Ok(None);
        }
        let f = if self.macros.is_empty() { f } else { self.walk(f, 0)? };
        let def = matches!(
            head(&f).map(bare),
            Some("ns" | "in-ns" | "def" | "defn" | "defn-" | "defonce" | "declare")
        );
        if def && self.macros.is_empty() {
            self.hold(&f);
        } else if def {
            let _ = eval(&f, self.env());
        }
        Ok(Some(f))
    }

    /// Keep a definition for the first macro: a later one of the same name replaces it, and
    /// at most `MAX_PENDING` are kept (the oldest go first), so a long session stays bounded.
    fn hold(&mut self, f: &Form) {
        let name = |g: &Form| match g {
            Form::List(v) => match (v.first(), v.get(1)) {
                (Some(Form::Symbol(h)), Some(Form::Symbol(n))) => Some((h.clone(), n.clone())),
                _ => None,
            },
            _ => None,
        };
        if let Some(n) = name(f)
            && let Some(at) = self.pending.iter().position(|g| name(g).as_ref() == Some(&n))
        {
            self.pending.remove(at);
        }
        if self.pending.len() >= MAX_PENDING {
            self.pending.remove(0);
        }
        self.pending.push(f.clone());
    }

    fn follow_ns(&mut self, f: &Form) {
        let Form::List(v) = f else { return };
        match &v[..] {
            [Form::Symbol(h), Form::Symbol(x), ..] if &**h == "ns" => self.ns = x.to_string(),
            [Form::Symbol(h), Form::List(q)] if &**h == "in-ns" => {
                if let [Form::Symbol(qh), Form::Symbol(x)] = &q[..]
                    && &**qh == "quote"
                {
                    self.ns = x.to_string();
                }
            }
            _ => {}
        }
    }

    fn env(&mut self) -> &Env {
        self.polls.set(0);
        let (ns, slot, polls) = (&self.ns, &mut self.env, &self.polls);
        slot.get_or_insert_with(|| {
            let env = Env::new();
            // The evaluator polls `cancel` every 256 steps: stop after `STEP_BUDGET`, as an app does.
            let p = polls.clone();
            env.set_hooks(
                Gc::new(move || {
                    p.set(p.get().saturating_add(1));
                    p.get() > crate::clojure_app::STEP_BUDGET / 256
                }),
                Gc::new(|| {}),
            );
            if ns != "user" {
                let _ = eval(&list(alloc::vec![sym("in-ns"), quote(sym(ns))]), &env);
            }
            env
        })
    }

    /// `(defmacro name doc? attrs? [params] body…)` or with arities `([params] body…)…`:
    /// evaluated as a `defn` whose every arity takes `&form` and `&env` first.
    fn defmacro(&mut self, f: &Form) -> Result<(), String> {
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Form::List(v) = f else { unreachable!() };
        let Some(Form::Symbol(name)) = v.get(1) else {
            return Err("defmacro needs a name".to_string());
        };
        let mut out = alloc::vec![sym("defn"), Form::Symbol(name.clone())];
        let mut rest = v[2..].iter().peekable();
        while let Some(x) = rest.next_if(|x| matches!(x, Form::Str(_) | Form::Map(_))) {
            out.push(x.clone());
        }
        let with_env = |p: &Slice<Form>| {
            let mut ps = alloc::vec![sym("&form"), sym("&env")];
            ps.extend(p.iter().cloned());
            Form::Vector(Slice::from(ps))
        };
        match rest.peek() {
            Some(Form::Vector(p)) => {
                out.push(with_env(p));
                rest.next();
                out.extend(rest.cloned());
            }
            Some(Form::List(_)) => {
                for arity in rest {
                    let Form::List(a) = arity else {
                        return Err(format!("defmacro {name}: an arity must be a list"));
                    };
                    let Some(Form::Vector(p)) = a.first() else {
                        return Err(format!("defmacro {name}: an arity needs a parameter vector"));
                    };
                    let mut items = alloc::vec![with_env(p)];
                    items.extend(a[1..].iter().cloned());
                    out.push(list(items));
                }
            }
            _ => return Err(format!("defmacro {name} needs a parameter vector")),
        }
        // A macro body may call macros defined above it.
        let out = self.walk(list(out), 0)?;
        eval(&out, self.env()).map_err(|e| format!("defmacro {name}: {e}"))?;
        let q = format!("{}/{}", self.ns, name);
        if !self.macros.contains(&q) {
            self.macros.push(q);
        }
        Ok(())
    }

    /// The qualified name of the macro a call's head names, if it is one.
    fn macro_of(&self, h: &str) -> Option<String> {
        let q = if h != "/" && h.contains('/') { h.to_string() } else { format!("{}/{h}", self.ns) };
        self.macros.contains(&q).then_some(q)
    }

    /// One step: the call `f` of macro `m`, replaced by what the macro returns.
    fn expand_1(&mut self, m: &str, f: &Form) -> Result<Form, String> {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            return Err(format!("{m}: more than {MAX_STEPS} macro expansions in one form"));
        }
        #[allow(clippy::unreachable, reason = "audited: the case is ruled out just above")]
        let Form::List(v) = f else { unreachable!() };
        let mut call = alloc::vec![sym(m), quote(f.clone()), Form::Nil];
        call.extend(v[1..].iter().cloned().map(quote));
        // Every seq in the result is made whole first, so the printer sees no lazy cell.
        let realize = read_in(REALIZE, &"user".into()).map_err(|e| e.to_string())?;
        let call = list(alloc::vec![realize, list(call)]);
        let ns: Text = self.ns.as_str().into();
        let out = eval(&call, self.env()).map_err(|e| format!("{m}: {e}"))?;
        // The result is data: print it and read it back as code, on the line of the call.
        let text = print_code(&out).ok_or_else(|| format!("{m} returned code too big or too deep to use"))?;
        let back = read_in(&text, &ns).map_err(|e| format!("{m} returned code that does not read: {e}"))?;
        Ok(match back {
            Form::List(b) => Form::List(b.at_line(v.line())),
            other => other,
        })
    }

    /// Expand the head of `f` while it is a macro call (`macroexpand`), or once.
    fn expand_head(&mut self, mut f: Form, once: bool) -> Result<Form, String> {
        while let Some(m) = head(&f).and_then(|h| self.macro_of(h)) {
            f = self.expand_1(&m, &f)?;
            if once {
                break;
            }
        }
        Ok(f)
    }

    fn walk(&mut self, f: Form, depth: usize) -> Result<Form, String> {
        if depth > MAX_DEPTH {
            return Err("code nested too deep to expand".to_string());
        }
        let f = self.expand_head(f, false)?;
        match head(&f).map(|h| (bare(h), h != "/" && h.contains('/'))) {
            Some(("quote", _)) => return Ok(f),
            Some((name @ ("macroexpand" | "macroexpand-1"), _)) => {
                if let Form::List(v) = &f
                    && let [_, arg] = &v[..]
                    && let Form::List(q) = arg
                    && let [Form::Symbol(qh), inner] = &q[..]
                    && &**qh == "quote"
                {
                    let once = name == "macroexpand-1";
                    return Ok(quote(self.expand_head(inner.clone(), once)?));
                }
            }
            _ => {}
        }
        let mut w = |x: Form| self.walk(x, depth + 1);
        Ok(match f {
            Form::List(v) => {
                let line = v.line();
                let items = v.into_iter().map(&mut w).collect::<Result<Vec<_>, _>>()?;
                Form::List(Slice::from(items).at_line(line))
            }
            Form::Vector(v) => Form::Vector(Slice::from(v.into_iter().map(&mut w).collect::<Result<Vec<_>, _>>()?)),
            Form::Set(v) => Form::Set(Slice::from(v.into_iter().map(&mut w).collect::<Result<Vec<_>, _>>()?)),
            Form::Map(v) => Form::Map(Slice::from(
                v.into_iter().map(|(k, x)| Ok((w(k)?, w(x)?))).collect::<Result<Vec<_>, String>>()?,
            )),
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::read;

    #[test]
    fn a_long_session_keeps_few_definitions() {
        let mut ex = Expander::new();
        for i in 0..2000 {
            ex.top(read(&format!("(def x {i})")).unwrap()).unwrap();
        }
        assert_eq!(ex.pending.len(), 1, "a redefinition replaces the old one");
        for i in 0..2000 {
            ex.top(read(&format!("(defn f{i} [] {i})")).unwrap()).unwrap();
        }
        assert_eq!(ex.pending.len(), MAX_PENDING);
        // The newest are kept: a macro may call a helper defined just before it.
        ex.top(read("(defmacro m [] (f1999))").unwrap()).unwrap();
        assert!(ex.pending.is_empty());
        assert_eq!(ex.top(read("(m)").unwrap()).unwrap(), Some(Form::Int(1999)));
    }
}
