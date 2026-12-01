//! Native modules from Clojure (CADR-0203; `docs/design/native-modules.md` §3; TB-15): the value codec, the host's
//! hook, and the builtin `plisp.native/call` that a generated `plisp.native.<name>` namespace calls.
//!
//! **The seam.** A host that runs modules (calc-sim with wasm, the calc with fenced slots) sets one hook with
//! `set_host`. A call is `(module, fn_index, args)`: the module's name (`"ray"`), the position of the function's
//! name among the sorted names of its `api.edn` `:fns`, and the arguments as one codec vector. The hook answers one
//! codec value, or why not. `NativeFail::Missing` (no such module here) falls back to a module built into calc-core,
//! while one is moved out (the raycaster, `corelib/ray.rs`).
//!
//! **Codec v1**, little-endian, one value: a tag byte and its body. `00` nil, `01` false, `02` true, `03` an
//! integer (i64, 8 bytes), `04` a float (f64, 8 bytes), `05` a string and `06` a keyword (u16 byte length, then
//! UTF-8; a keyword without its colon, namespace included), `07` a vector and `08` a map (u16 count, then the items;
//! a map as key, value pairs), `09` a vector of floats (u16 count, then f32 each). A list goes as a vector. Anything
//! else is refused before the call. Decoding refuses trailing bytes, a count larger than the bytes left, and nesting
//! deeper than 32. p'lisp has no binary floats yet, so `04` and `09` are refused both ways until WS-RT maps them.
use crate::eval::Cx;
use crate::value::Gc;
use crate::{Error, Result, Value};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// Why a module call gave no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeFail {
    /// The module said why (`Err(Reason::TooShort)` is `"too-short"`).
    Reason(String),
    /// It faulted.
    Crashed,
    /// It ran over its time.
    Timeout,
    /// This host has no such module.
    Missing,
}

/// The host's way to run a module: `(module, fn_index, args)` to one encoded value.
pub type NativeHook = Gc<dyn Fn(&str, u16, &[u8]) -> core::result::Result<Vec<u8>, NativeFail>>;

/// The deepest nesting the codec carries.
pub const MAX_DEPTH: usize = 32;

// One host per thread where there are threads (every target with std: calc-sim, desktop hosts and every test, whose
// threads run apps at once and whose hooks are not `Send`); one per program on the calc (bare metal, one thread).
#[cfg(target_os = "none")]
mod slot {
    use super::NativeHook;
    use core::cell::RefCell;
    pub struct Host(pub RefCell<Option<NativeHook>>);
    // SAFETY: on bare metal the evaluator runs on one thread, the calc's main loop (no interrupt evaluates); the host
    // is set before an app runs and read during its calls.
    unsafe impl Sync for Host {}
    pub static HOST: Host = Host(RefCell::new(None));
    pub fn with<R>(f: impl FnOnce(&RefCell<Option<NativeHook>>) -> R) -> R {
        f(&HOST.0)
    }
}
#[cfg(not(target_os = "none"))]
mod slot {
    use super::NativeHook;
    use core::cell::RefCell;
    std::thread_local! {
        static HOST: RefCell<Option<NativeHook>> = const { RefCell::new(None) };
    }
    pub fn with<R>(f: impl FnOnce(&RefCell<Option<NativeHook>>) -> R) -> R {
        HOST.with(f)
    }
}

/// Set (or remove) the host's module runner, before an app runs: for this thread where there are threads, so a
/// host sets it on the thread that runs its apps.
pub fn set_host(hook: Option<NativeHook>) {
    slot::with(|h| *h.borrow_mut() = hook);
}

fn host() -> Option<NativeHook> {
    slot::with(|h| h.borrow().clone())
}

fn items(v: &Value) -> Option<&[Value]> {
    match v {
        Value::Vector(s) | Value::List(s) => Some(s.items()),
        _ => None,
    }
}

// ---- the codec ---------------------------------------------------------------------------------------------------

fn bad(what: &str) -> Error {
    Error::Eval(format!("native: {what}"))
}

fn len16(n: usize, out: &mut Vec<u8>) -> Result<()> {
    let n = u16::try_from(n).map_err(|_| bad("too long"))?;
    out.extend_from_slice(&n.to_le_bytes());
    Ok(())
}

/// Append `v` to `out`. A value the codec does not carry is an error.
pub fn encode(v: &Value, out: &mut Vec<u8>) -> Result<()> {
    encode_at(v, out, 0)
}

fn encode_at(v: &Value, out: &mut Vec<u8>, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(bad("nested too deep"));
    }
    crate::mem::reserve(out, 16)?;
    match v {
        Value::Nil => out.push(0),
        Value::Bool(false) => out.push(1),
        Value::Bool(true) => out.push(2),
        Value::Int(n) => {
            out.push(3);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Str(_) | Value::Keyword(_) => {
            let s = v.name_str().unwrap_or("");
            out.push(if matches!(v, Value::Str(_)) { 5 } else { 6 });
            len16(s.len(), out)?;
            crate::mem::reserve(out, s.len())?;
            out.extend_from_slice(s.as_bytes());
        }
        Value::Vector(_) | Value::List(_) => {
            let items = items(v).ok_or_else(|| bad("not a vector"))?;
            out.push(7);
            len16(items.len(), out)?;
            for x in items.iter() {
                encode_at(x, out, depth + 1)?;
            }
        }
        Value::Map(m) => {
            let e = m.entries();
            out.push(8);
            len16(e.len(), out)?;
            for (k, x) in e.iter() {
                encode_at(k, out, depth + 1)?;
                encode_at(x, out, depth + 1)?;
            }
        }
        _ => return Err(bad(&format!("{} does not cross", crate::seq::type_name(v)))),
    }
    Ok(())
}

/// The one value in `bytes`.
pub fn decode(bytes: &[u8]) -> Result<Value> {
    let mut at = 0;
    let v = decode_at(bytes, &mut at, 0)?;
    if at != bytes.len() {
        return Err(bad("trailing bytes"));
    }
    Ok(v)
}

fn take<'a>(b: &'a [u8], at: &mut usize, n: usize) -> Result<&'a [u8]> {
    let s = b
        .get(*at..at.saturating_add(n))
        .ok_or_else(|| bad("too short"))?;
    *at += n;
    Ok(s)
}

fn u16_at(b: &[u8], at: &mut usize) -> Result<usize> {
    let s = take(b, at, 2)?;
    Ok(u16::from_le_bytes([s[0], s[1]]) as usize)
}

fn decode_at(b: &[u8], at: &mut usize, depth: usize) -> Result<Value> {
    if depth > MAX_DEPTH {
        return Err(bad("nested too deep"));
    }
    let tag = take(b, at, 1)?[0];
    Ok(match tag {
        0 => Value::Nil,
        1 => Value::Bool(false),
        2 => Value::Bool(true),
        3 => {
            let s = take(b, at, 8)?;
            let mut a = [0u8; 8];
            a.copy_from_slice(s);
            Value::Int(i64::from_le_bytes(a))
        }
        5 | 6 => {
            let n = u16_at(b, at)?;
            let s = core::str::from_utf8(take(b, at, n)?).map_err(|_| bad("not UTF-8"))?;
            crate::mem::check(n)?;
            if tag == 5 {
                Value::string(s)
            } else {
                Value::keyword(s)
            }
        }
        7 | 8 => {
            let n = u16_at(b, at)?;
            // Each item is at least one byte: a count past what is left is refused before any allocation.
            let per = if tag == 7 { 1 } else { 2 };
            if n.saturating_mul(per) > b.len() - *at {
                return Err(bad("count past the end"));
            }
            if tag == 7 {
                let mut v = Vec::new();
                crate::mem::reserve(&mut v, n)?;
                for _ in 0..n {
                    v.push(decode_at(b, at, depth + 1)?);
                }
                Value::vector(v)?
            } else {
                let mut v = Vec::new();
                crate::mem::reserve(&mut v, n)?;
                // Each key's bytes, to refuse a key given twice (`Value::map` keeps what it is given).
                let mut keys: Vec<(usize, usize)> = Vec::new();
                crate::mem::reserve(&mut keys, n)?;
                for _ in 0..n {
                    let from = *at;
                    let k = decode_at(b, at, depth + 1)?;
                    if keys.iter().any(|(f, t)| b[*f..*t] == b[from..*at]) {
                        return Err(bad("a key given twice"));
                    }
                    keys.push((from, *at));
                    v.push((k, decode_at(b, at, depth + 1)?));
                }
                Value::map(v)?
            }
        }
        4 | 9 => return Err(bad("floats do not cross yet")),
        t => return Err(bad(&format!("unknown tag {t}"))),
    })
}

// ---- the call ----------------------------------------------------------------------------------------------------

/// Modules built into calc-core while they move out: module name, then its functions by sorted name.
const BUILT_IN: &[(&str, &[&str])] =
    &[("ray", &["plisp.ray/cast", "plisp.ray/cos", "plisp.ray/sin"])];

pub const FNS: &[crate::corelib::CoreFn] = &[crate::corelib::CoreFn {
    name: "plisp.native/call",
    f: call,
}];

/// `(plisp.native/call :module fn-index 'fn [args])`: run one module function (the generated namespaces call it;
/// the name is for errors).
fn call(cx: &mut Cx<'_>, args: &mut [Value]) -> Result<Value> {
    let [
        Value::Keyword(module),
        Value::Int(i),
        Value::Symbol(name),
        argv,
    ] = args
    else {
        return Err(crate::corelib::arity_err("plisp.native/call", args.len()));
    };
    let module = module.to_string();
    let name = name.to_string();
    let i = u16::try_from(*i).map_err(|_| bad("fn index"))?;
    let Some(argv) = items(argv) else {
        return Err(module_error(cx, &module, &name, "bad-arg"));
    };
    let argv = Value::vector(argv.to_vec())?;
    let fail = match host() {
        Some(h) => {
            let mut bytes = Vec::new();
            if encode(&argv, &mut bytes).is_err() {
                return Err(module_error(cx, &module, &name, "bad-arg"));
            }
            match h(&module, i, &bytes) {
                Ok(out) => {
                    return decode(&out)
                        .map_err(|_| module_error(cx, &module, &name, "bad-result"));
                }
                Err(f) => f,
            }
        }
        None => NativeFail::Missing,
    };
    if fail == NativeFail::Missing
        && let Some(f) = built_in(&module, i, &name)
    {
        let mut items: Vec<Value> = items(&argv).map(|s| s.to_vec()).unwrap_or_default();
        return f(cx, &mut items);
    }
    let reason = match fail {
        NativeFail::Reason(r) => r,
        NativeFail::Crashed => "crashed".to_string(),
        NativeFail::Timeout => "timeout".to_string(),
        NativeFail::Missing => "missing".to_string(),
    };
    Err(module_error(cx, &module, &name, &reason))
}

/// calc-core's own copy of `module`'s function `i`, if its name is `name` (an api.edn whose names differ from it never
/// runs the wrong function).
fn built_in(module: &str, i: u16, name: &str) -> Option<crate::corelib::NativeFn> {
    let (_, names) = BUILT_IN.iter().find(|(m, _)| *m == module)?;
    let full = names.get(i as usize)?;
    if full.rsplit('/').next() != Some(name) {
        return None;
    }
    crate::corelib::by_builtin(full).map(|r| r.f)
}

/// `(ex-info "ray/cast: :reason" {:module :ray :fn 'cast :reason :reason})`, thrown (`native-modules.md` §3.3).
pub fn module_error(cx: &mut Cx<'_>, module: &str, name: &str, reason: &str) -> Error {
    let data = Value::map(alloc::vec![
        (Value::keyword_static("module"), Value::keyword(module)),
        (Value::keyword_static("fn"), Value::symbol(name)),
        (Value::keyword_static("reason"), Value::keyword(reason)),
    ]);
    let Ok(data) = data else {
        return Error::OutOfMemory;
    };
    let msg = Value::string(&format!("{module}/{name}: :{reason}"));
    let Some(ex) = crate::corelib::core("ex-info") else {
        return bad(reason);
    };
    match (ex.f)(cx, &mut [msg, data]) {
        Ok(v) => crate::corelib::errors::throw_value(cx.env(), v),
        Err(e) => e,
    }
}

// ---- the namespace from api.edn ----------------------------------------------------------------------------------

/// The Clojure namespace of a module, from its `api.edn` text:
///
/// ```clojure
/// {:ns plisp.native.ray  :abi 1  :ram-kb 16  :doc "..."
///  :fns {cast {:args [[cam :map] [cave :map] [opts :map :opt]] :ret :vector :max-ms 50 :doc "..."}}}
/// ```
///
/// Each function checks its arguments (`:int`, `:string`, `:keyword`, `:vector`, `:map`, `:any`; `:opt` may be left
/// out or nil) and calls `plisp.native/call` with its index among the sorted names. A wrong argument is
/// `(ex-info "<module>/<fn>: :bad-arg" {... :arg 'name})`.
pub fn namespace(api_edn: &str) -> core::result::Result<String, String> {
    use crate::value::Form;
    let form = crate::reader::read(api_edn).map_err(|e| format!("api.edn: {e}"))?;
    let Form::Map(top) = form else {
        return Err("api.edn: not a map".into());
    };
    let get = |k: &str| {
        top.iter()
            .find(|(kk, _)| matches!(kk, Form::Keyword(t) if &**t == k))
            .map(|(_, v)| v)
    };
    let Some(Form::Symbol(ns)) = get("ns") else {
        return Err("api.edn: no :ns symbol".into());
    };
    let module = ns
        .strip_prefix("plisp.native.")
        .ok_or("api.edn: :ns is not plisp.native.<name>")?;
    let doc = match get("doc") {
        Some(Form::Str(d)) => d.to_string(),
        _ => String::new(),
    };
    let Some(Form::Map(fns)) = get("fns") else {
        return Err("api.edn: no :fns map".into());
    };
    let mut names: Vec<(String, &Form)> = Vec::new();
    for (k, v) in fns.iter() {
        let Form::Symbol(n) = k else {
            return Err("api.edn: a :fns key is not a symbol".into());
        };
        names.push((n.to_string(), v));
    }
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = format!(
        ";; @generated from api.edn by calc_core::native::namespace (CADR-0203). Do not edit: change api.edn.\n\
         (ns {ns}\n  {})\n",
        quote(&doc)
    );
    for (i, (name, spec)) in names.iter().enumerate() {
        let Form::Map(spec) = spec else {
            return Err(format!("api.edn: {name} is not a map"));
        };
        let sget = |k: &str| {
            spec.iter()
                .find(|(kk, _)| matches!(kk, Form::Keyword(t) if &**t == k))
                .map(|(_, v)| v)
        };
        let fdoc = match sget("doc") {
            Some(Form::Str(d)) => d.to_string(),
            _ => String::new(),
        };
        let Some(Form::Vector(args)) = sget("args") else {
            return Err(format!("api.edn: {name} has no :args"));
        };
        let mut req = Vec::new();
        let mut opt = Vec::new();
        let mut checks = String::new();
        for a in args.iter() {
            let Form::Vector(a) = a else {
                return Err(format!("api.edn: {name}: an arg is not [name type]"));
            };
            let (Some(Form::Symbol(an)), Some(Form::Keyword(ty))) = (a.first(), a.get(1)) else {
                return Err(format!("api.edn: {name}: an arg is not [name type]"));
            };
            let optional = matches!(a.get(2), Some(Form::Keyword(k)) if &**k == "opt");
            if !optional && !opt.is_empty() {
                return Err(format!(
                    "api.edn: {name}: {an} comes after an :opt argument"
                ));
            }
            let test = match &**ty {
                "int" => "int?",
                "string" => "string?",
                "keyword" => "keyword?",
                "vector" => "vector?",
                "map" => "map?",
                "any" => "any?",
                t => return Err(format!("api.edn: {name}: unknown type :{t}")),
            };
            if test != "any?" {
                let cond = if optional {
                    format!("(or (nil? {an}) ({test} {an}))")
                } else {
                    format!("({test} {an})")
                };
                checks += &format!(
                    "\n  (when-not {cond}\n    (throw (ex-info \"{module}/{name}: :bad-arg\" {{:module :{module} :fn '{name} :reason :bad-arg :arg '{an}}})))"
                );
            }
            if optional {
                opt.push(an.to_string())
            } else {
                req.push(an.to_string())
            }
        }
        let all: Vec<String> = req.iter().chain(opt.iter()).cloned().collect();
        let call = format!(
            "(plisp.native/call :{module} {i} '{name} [{}])",
            all.join(" ")
        );
        if opt.is_empty() {
            out += &format!(
                "\n(defn {name}\n  {}\n  [{}]{checks}\n  {call})\n",
                quote(&fdoc),
                req.join(" ")
            );
        } else {
            // Each shorter arity passes nil for what it leaves out.
            let mut arities = String::new();
            for k in 0..opt.len() {
                let given: Vec<String> = req.iter().chain(opt[..k].iter()).cloned().collect();
                let filled: Vec<String> = given
                    .iter()
                    .cloned()
                    .chain(core::iter::repeat_n("nil".to_string(), opt.len() - k))
                    .collect();
                arities += &format!("\n  ([{}] ({name} {}))", given.join(" "), filled.join(" "));
            }
            out += &format!(
                "\n(defn {name}\n  {}{arities}\n  ([{}]{}\n   {call}))\n",
                quote(&fdoc),
                all.join(" "),
                checks.replace("\n  ", "\n   ")
            );
        }
    }
    Ok(out)
}

fn quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o += "\\\"",
            '\\' => o += "\\\\",
            '\n' => o += "\\n",
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer::print;

    fn round(src: &str) -> String {
        let env = crate::env::Env::with_prelude();
        let v = crate::eval(&crate::reader::read(src).unwrap(), &env).unwrap();
        let mut b = Vec::new();
        encode(&v, &mut b).unwrap();
        print(&decode(&b).unwrap())
    }

    #[test]
    fn values_cross_and_come_back() {
        assert_eq!(
            round("[nil true false -5 9223372036854775807 \"é\" :a/b {:x [1 2]} '(1 2)]"),
            "[nil true false -5 9223372036854775807 \"é\" :a/b {:x [1 2]} [1 2]]"
        );
        let mut b = Vec::new();
        encode(&Value::Int(1), &mut b).unwrap();
        assert_eq!(b, [3, 1, 0, 0, 0, 0, 0, 0, 0]);
    }

    const API: &str = "{:ns plisp.native.demo :abi 1 :doc \"A demo.\"
      :fns {twice {:args [[n :int]] :ret :int :doc \"n times 2\"}
            add {:args [[a :int] [b :int :opt]] :ret :int}}}";

    #[test]
    fn a_namespace_from_api_edn_checks_and_calls_by_sorted_index() {
        let ns = namespace(API).unwrap();
        assert!(ns.contains("(ns plisp.native.demo\n  \"A demo.\")"), "{ns}");
        assert!(
            ns.contains("(plisp.native/call :demo 0 'add [a b])"),
            "{ns}"
        );
        assert!(
            ns.contains("(plisp.native/call :demo 1 'twice [n])"),
            "{ns}"
        );
        // It reads, and a bad argument is the module's ex-info.
        let env = crate::env::Env::with_prelude();
        let src = format!("(do {ns} (try (twice :x) (catch Exception e (ex-data e))))");
        let r = crate::reader::read(&src).and_then(|f| crate::eval(&f, &env));
        let printed = r.map(|v| print(&v)).unwrap_or_else(|e| format!("{e}"));
        assert!(printed.contains(":reason :bad-arg"), "{printed}");
        assert!(namespace("{:ns other.ns :fns {}}").is_err());
        assert!(
            namespace("{:ns plisp.native.x :fns {f {:args [[a :int :opt] [b :int]]}}}").is_err()
        );
    }

    fn run(src: &str) -> String {
        let env = crate::env::Env::with_prelude();
        let r = crate::reader::read(src).and_then(|f| crate::eval(&f, &env));
        r.map(|v| print(&v)).unwrap_or_else(|e| format!("{e}"))
    }

    /// The only test that sets a host (it is per process).
    #[test]
    fn a_call_goes_to_the_host_or_to_the_built_in_module() {
        let sin = "(plisp.native/call :ray 2 'sin [256])";
        assert_eq!(
            run(sin),
            "256",
            "no host: the built-in raycaster, sin of a quarter turn"
        );
        set_host(Some(Gc::new(|m: &str, i: u16, args: &[u8]| match (m, i) {
            ("ray", 2) => {
                assert_eq!(decode(args).map(|v| print(&v)).as_deref(), Ok("[256]"));
                let mut out = Vec::new();
                encode(&Value::Int(7), &mut out).unwrap();
                Ok(out)
            }
            ("ray", _) => Err(NativeFail::Missing),
            _ => Err(NativeFail::Reason("too-short".into())),
        })));
        let got = (
            run(sin),
            run("(plisp.native/call :ray 1 'cos [0])"),
            run(
                "(try (plisp.native/call :audio 0 'spectrum [[]]) (catch Exception e [(ex-message e) (ex-data e)]))",
            ),
        );
        set_host(None);
        assert_eq!(got.0, "7", "the host's answer");
        assert_eq!(got.1, "256", "missing in the host: the built-in one");
        assert_eq!(
            got.2,
            "[\"audio/spectrum: :too-short\" {:module :audio, :fn spectrum, :reason :too-short}]"
        );
    }

    /// The shared test vectors of codec v1: the module SDK (`packages/native/plisp-module`) checks the same bytes.
    pub const VECTORS: &[(&str, &[u8])] = &[
        ("nil", &[0]),
        ("false", &[1]),
        ("true", &[2]),
        ("-2", &[3, 0xfe, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
        ("\"é\"", &[5, 2, 0, 0xc3, 0xa9]),
        (":a/b", &[6, 3, 0, b'a', b'/', b'b']),
        ("[1 nil]", &[7, 2, 0, 3, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ("{:x 7}", &[8, 1, 0, 6, 1, 0, b'x', 3, 7, 0, 0, 0, 0, 0, 0, 0]),
        ("[]", &[7, 0, 0]),
    ];

    #[test]
    fn the_shared_vectors_encode_and_decode() {
        let env = crate::env::Env::with_prelude();
        for (src, bytes) in VECTORS {
            let v = crate::eval(&crate::reader::read(src).unwrap(), &env).unwrap();
            let mut b = Vec::new();
            encode(&v, &mut b).unwrap();
            assert_eq!(&b, bytes, "{src}");
            assert_eq!(print(&decode(bytes).unwrap()), print(&v), "{src}");
        }
    }

    #[test]
    fn bad_bytes_are_refused() {
        assert!(decode(&[3, 1]).is_err(), "short");
        assert!(decode(&[0, 0]).is_err(), "trailing");
        assert!(decode(&[7, 0xff, 0xff]).is_err(), "a count past the end");
        assert!(
            decode(&[4, 0, 0, 0, 0, 0, 0, 0, 0]).is_err(),
            "no floats yet"
        );
        assert!(decode(&[8, 2, 0, 0, 0, 0, 1]).is_err(), "a key given twice");
        let mut deep = alloc::vec![7u8, 1, 0];
        for _ in 0..MAX_DEPTH {
            deep.extend_from_slice(&[7, 1, 0]);
        }
        deep.push(0);
        assert!(decode(&deep).is_err(), "too deep");
    }
}
