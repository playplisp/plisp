//! Native modules in the simulator (CADR-0203 task 4, tracer TB-15): a module's wasm build runs
//! behind its Clojure namespace, by the wasm ABI of `docs/plans/tracers/TB-15-native-ray.md`.
//!
//! - Exports: `memory`; `alloc(len) -> ptr`; `call(fn_index, in_ptr, in_len, out_ptr, out_cap) -> i32`,
//!   the output's length, or `-1` (failed: the reason's text at `out_ptr`, its length from
//!   `fail_len()`), or `-2` (the output does not fit: call again with more room).
//! - Imports, module `"plisp"` only: `log(ptr, len)`, `now() -> u32`, `rand() -> u32`. No WASI.
//! - Time: fuel, `:max-ms` × 150,000 units. Out of fuel is a time-out; a trap is a crash.
//!
//! An interpreter (wasmi) on every target, the web build too: one code path, and fuel works the same.
//! Each call gets a fresh instance, so nothing is kept between calls (native-modules.md §1, "State").

use std::collections::BTreeMap;

use wasmi::{Caller, Config, Engine, Linker, Memory, Module, Store, TypedFunc};

/// The calc's instructions a millisecond, at one a cycle (TB-15): `:max-ms` × this is the fuel.
pub const FUEL_PER_MS: u64 = 150_000;
/// The first output room asked for; a `-2` doubles it, up to `MAX_OUT`.
const FIRST_OUT: u32 = 4 * 1024;
/// A module's RAM is at most 32 KB (native-modules.md §1); the output cannot be larger.
const MAX_OUT: u32 = 32 * 1024;

/// Why a call did not give a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// The module said why (`svc 4` on the calc): a reason keyword's text.
    Reason(String),
    /// A trap, a bad export, or a result past `MAX_OUT`.
    Crashed(String),
    /// Out of fuel.
    Timeout,
    /// No module of that name is loaded.
    Missing,
}

/// Host state seen by the imports.
struct Host {
    log: Vec<String>,
    rand: u64,
}

/// One running instance and the buffers it keeps for its input and output.
struct Live {
    store: Store<Host>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    call: TypedFunc<(i32, i32, i32, i32, i32), i32>,
    fail_len: TypedFunc<(), i32>,
    /// (pointer, capacity) of the input and the output buffers, made once and grown when a call needs more.
    input: (i32, u32),
    output: (i32, u32),
}

/// One compiled module: its wasm, its time budget, and its instance.
///
/// The instance is kept from call to call: a module keeps no state (native-modules.md §1; its arena is reset on
/// every call, TB-15-F8), and instantiating one costs about 5 ms a call, as long as a Deep dive frame. A trap, a
/// time-out or a failed call drops it, and the next call starts a fresh one.
pub struct WasmModule {
    engine: Engine,
    module: Module,
    max_ms: u64,
    live: core::cell::RefCell<Option<Live>>,
}

impl WasmModule {
    /// Compile `wasm`; `max_ms` is the function's time budget (`api.edn` `:max-ms`, at most 100).
    pub fn new(wasm: &[u8], max_ms: u64) -> Result<WasmModule, String> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module = Module::new(&engine, wasm).map_err(|e| e.to_string())?;
        Ok(WasmModule { engine, module, max_ms: max_ms.clamp(1, 100), live: Default::default() })
    }

    fn start(&self) -> Result<Live, Fail> {
        let crash = |e: &dyn core::fmt::Display| Fail::Crashed(e.to_string());
        let mut store = Store::new(&self.engine, Host { log: Vec::new(), rand: 0x9E37_79B9_7F4A_7C15 });
        store.set_fuel(self.max_ms * FUEL_PER_MS).map_err(|e| crash(&e))?;
        let mut linker = <Linker<Host>>::new(&self.engine);
        linker
            .func_wrap("plisp", "log", |caller: Caller<'_, Host>, ptr: i32, len: i32| {
                let text = caller
                    .get_export("memory")
                    .and_then(|e| e.into_memory())
                    .and_then(|m| read(&caller, &m, ptr as u32, len as u32))
                    .map(|b| String::from_utf8_lossy(&b).into_owned());
                let mut caller = caller;
                if let Some(t) = text {
                    caller.data_mut().log.push(t);
                }
            })
            .map_err(|e| crash(&e))?;
        linker.func_wrap("plisp", "now", |_: Caller<'_, Host>| -> i32 { 0 }).map_err(|e| crash(&e))?;
        linker
            .func_wrap("plisp", "rand", |mut caller: Caller<'_, Host>| -> i32 {
                // SplitMix64: the same numbers on every run, so a test can repeat a call.
                let h = caller.data_mut();
                h.rand = h.rand.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = h.rand;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                (z ^ (z >> 31)) as i32
            })
            .map_err(|e| crash(&e))?;
        let instance = linker
            .instantiate_and_start(&mut store, &self.module)
            .map_err(|e| fail(&store, &e.to_string()))?;
        let memory = instance.get_memory(&store, "memory").ok_or(Fail::Crashed("no memory export".into()))?;
        let alloc = instance.get_typed_func(&store, "alloc").map_err(|e| crash(&e))?;
        let call = instance.get_typed_func(&store, "call").map_err(|e| crash(&e))?;
        let fail_len = instance.get_typed_func(&store, "fail_len").map_err(|e| crash(&e))?;
        Ok(Live { store, memory, alloc, call, fail_len, input: (0, 0), output: (0, 0) })
    }

    /// Call function `fn_index` with the encoded arguments (codec v1, one vector); the encoded result.
    pub fn call(&self, fn_index: u16, args: &[u8]) -> Result<Vec<u8>, Fail> {
        let mut slot = self.live.borrow_mut();
        let mut live = match slot.take() {
            Some(l) => l,
            None => self.start()?,
        };
        let r = self.run(&mut live, fn_index, args);
        // A module that trapped or ran out of time is not trusted again; one that answered (or said why) is kept.
        if matches!(r, Ok(_) | Err(Fail::Reason(_))) {
            *slot = Some(live);
        }
        r
    }

    fn run(&self, l: &mut Live, fn_index: u16, args: &[u8]) -> Result<Vec<u8>, Fail> {
        let crash = |e: &dyn core::fmt::Display| Fail::Crashed(e.to_string());
        l.store.set_fuel(self.max_ms * FUEL_PER_MS).map_err(|e| crash(&e))?;
        let grow = |l: &mut Live, need: u32, which: bool| -> Result<(i32, u32), Fail> {
            let have = if which { l.input } else { l.output };
            if have.1 >= need && have.1 > 0 {
                return Ok(have);
            }
            let cap = need.max(FIRST_OUT);
            let ptr = l.alloc.call(&mut l.store, cap as i32).map_err(|e| fail(&l.store, &e.to_string()))?;
            Ok((ptr, cap))
        };
        l.input = grow(l, args.len() as u32, true)?;
        l.memory.write(&mut l.store, l.input.0 as u32 as usize, args).map_err(|e| crash(&e))?;
        let mut cap = l.output.1.max(FIRST_OUT);
        loop {
            l.output = grow(l, cap, false)?;
            let n = l
                .call
                .call(&mut l.store, (fn_index as i32, l.input.0, args.len() as i32, l.output.0, l.output.1 as i32))
                .map_err(|e| fail(&l.store, &e.to_string()))?;
            match n {
                n if n >= 0 && (n as u32) <= l.output.1 => {
                    return read(&l.store, &l.memory, l.output.0 as u32, n as u32)
                        .ok_or(Fail::Crashed("output out of memory".into()));
                }
                -1 => {
                    let len = l.fail_len.call(&mut l.store, ()).map_err(|e| crash(&e))?;
                    let why = read(&l.store, &l.memory, l.output.0 as u32, len.max(0) as u32)
                        .ok_or(Fail::Crashed("reason out of memory".into()))?;
                    return Err(Fail::Reason(String::from_utf8_lossy(&why).into_owned()));
                }
                -2 if l.output.1 < MAX_OUT => cap = (l.output.1 * 2).min(MAX_OUT),
                -2 => return Err(Fail::Crashed(format!("output over {MAX_OUT} bytes"))),
                n => return Err(Fail::Crashed(format!("call returned {n}"))),
            }
        }
    }
}

/// A trap: out of fuel is a time-out, anything else a crash.
fn fail(store: &Store<Host>, why: &str) -> Fail {
    if store.get_fuel().is_ok_and(|f| f == 0) {
        Fail::Timeout
    } else {
        Fail::Crashed(why.to_string())
    }
}

/// `len` bytes at `ptr` in `memory`, or `None` past its end.
fn read(ctx: impl wasmi::AsContext, memory: &Memory, ptr: u32, len: u32) -> Option<Vec<u8>> {
    let mut out = vec![0u8; len as usize];
    memory.read(&ctx, ptr as usize, &mut out).ok()?;
    Some(out)
}

/// The modules a simulator has, by namespace suffix (`ray` for `plisp.native.ray`).
#[derive(Default)]
pub struct NativeModules {
    modules: BTreeMap<String, WasmModule>,
}

impl NativeModules {
    pub fn add(&mut self, name: &str, module: WasmModule) {
        self.modules.insert(name.to_string(), module);
    }

    pub fn call(&self, name: &str, fn_index: u16, args: &[u8]) -> Result<Vec<u8>, Fail> {
        self.modules.get(name).ok_or(Fail::Missing)?.call(fn_index, args)
    }
}

/// The ray module as the Library serves it (`web/public/native/ray/`, CADR-0203 decision 8): its wasm build and its
/// `api.edn`. Baked into the simulator until the Library serves builds by hash at run time.
static RAY_WASM: &[u8] = include_bytes!("../../web/public/native/ray/build/ray.wasm");
static RAY_API: &str = include_str!("../../web/public/native/ray/api.edn");

/// The native modules the simulator has: (name, api.edn).
const MODULES: [(&str, &str); 1] = [("ray", RAY_API)];

/// The namespace file of each module the source `files` require (`plisp.native.<name>`), generated from its
/// `api.edn` (`calc_core::native::namespace`), for an install to carry with the app's own files: the app host loads
/// files in require order (CADR-0199), so the namespace loads before the file that needs it.
pub fn namespaces_for(files: &[String]) -> Vec<String> {
    MODULES
        .iter()
        .filter(|(name, _)| {
            let ns = format!("plisp.native.{name}");
            files.iter().any(|f| f.contains(&ns) && !f.contains(&format!("(ns {ns}")))
        })
        .filter_map(|(_, api)| calc_core::native::namespace(api).ok())
        .collect()
}

thread_local! {
    /// Calls on this thread that reached a wasm module (a test checks the fallback did not answer for it).
    static WASM_CALLS: core::cell::Cell<usize> = const { core::cell::Cell::new(0) };
}

/// The calls on this thread that ran a module's wasm build.
pub fn wasm_calls() -> usize {
    WASM_CALLS.with(|c| c.get())
}

/// Make calc-core's `plisp.native/call` run the simulator's modules from their wasm builds
/// (`calc_core::native::set_host`), on the thread that runs the apps, before any app runs. A module that does not load
/// is left out, and its calls fall back to calc-core's own copy (`NativeFail::Missing`).
pub fn install() {
    let mut mods = NativeModules::default();
    if let Ok(m) = WasmModule::new(RAY_WASM, 100) {
        mods.add("ray", m);
    }
    let hook: calc_core::native::NativeHook = calc_core::value::Gc::new(
        move |module: &str, i: u16, args: &[u8]| -> Result<Vec<u8>, calc_core::native::NativeFail> {
            use calc_core::native::NativeFail as F;
            WASM_CALLS.with(|c| c.set(c.get() + 1));
            // The wasm runs outside the evaluator's heap meter: its memory is the module's own.
            calc_core::mem::uncounted(|| mods.call(module, i, args)).map_err(|f| match f {
                Fail::Reason(r) => F::Reason(r),
                Fail::Crashed(_) => F::Crashed,
                Fail::Timeout => F::Timeout,
                Fail::Missing => F::Missing,
            })
        },
    );
    calc_core::native::set_host(Some(hook));
}

/// `install`, once on this thread: calc-core's host is one per thread on std targets (WS-PL, PRs 663 and 667), so
/// every thread that runs apps (each test thread too) installs its own.
pub fn install_once() {
    thread_local!(static DONE: core::cell::Cell<bool> = const { core::cell::Cell::new(false) });
    DONE.with(|d| {
        if !d.replace(true) {
            install();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module by the ABI: fn 0 echoes its input, fn 1 fails with "too-short", fn 2 loops forever,
    /// fn 3 asks for more room than `call` gave, fn 4 traps.
    const WAT: &str = r#"
      (module
        (import "plisp" "rand" (func $rand (result i32)))
        (memory (export "memory") 2)
        (global $top (mut i32) (i32.const 1024))
        (func (export "alloc") (param $n i32) (result i32)
          (local $p i32)
          (local.set $p (global.get $top))
          (global.set $top (i32.add (global.get $top) (local.get $n)))
          (local.get $p))
        (func (export "fail_len") (result i32) (i32.const 9))
        (func (export "call") (param $f i32) (param $in i32) (param $len i32) (param $out i32) (param $cap i32) (result i32)
          (if (i32.eq (local.get $f) (i32.const 0))
            (then (memory.copy (local.get $out) (local.get $in) (local.get $len)) (return (local.get $len))))
          (if (i32.eq (local.get $f) (i32.const 1))
            (then
              (i32.store8 (local.get $out) (i32.const 116)) (i32.store8 offset=1 (local.get $out) (i32.const 111))
              (i32.store8 offset=2 (local.get $out) (i32.const 111)) (i32.store8 offset=3 (local.get $out) (i32.const 45))
              (i32.store8 offset=4 (local.get $out) (i32.const 115)) (i32.store8 offset=5 (local.get $out) (i32.const 104))
              (i32.store8 offset=6 (local.get $out) (i32.const 111)) (i32.store8 offset=7 (local.get $out) (i32.const 114))
              (i32.store8 offset=8 (local.get $out) (i32.const 116))
              (return (i32.const -1))))
          (if (i32.eq (local.get $f) (i32.const 2))
            (then (loop $l (drop (call $rand)) (br $l))))
          (if (i32.eq (local.get $f) (i32.const 3))
            (then (if (i32.lt_u (local.get $cap) (i32.const 8192)) (then (return (i32.const -2))))
                  (return (i32.const 8192))))
          (unreachable)))
    "#;

    fn module() -> WasmModule {
        WasmModule::new(&wat::parse_str(WAT).unwrap(), 10).unwrap()
    }

    #[test]
    fn a_call_gives_its_output() {
        let args = [7u8, 1, 0, 3, 42, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(module().call(0, &args), Ok(args.to_vec()));
    }

    #[test]
    fn failures_map_to_the_seams_kinds() {
        let m = module();
        assert_eq!(m.call(1, &[7, 0, 0]), Err(Fail::Reason("too-short".into())));
        assert_eq!(m.call(2, &[7, 0, 0]), Err(Fail::Timeout), "an endless loop is stopped by the fuel");
        assert!(matches!(m.call(4, &[7, 0, 0]), Err(Fail::Crashed(_))), "a trap");
        assert_eq!(m.call(3, &[7, 0, 0]).map(|v| v.len()), Ok(8192), "-2 asks again with more room");
        let none = NativeModules::default();
        assert_eq!(none.call("ray", 0, &[]), Err(Fail::Missing));
    }

    /// The tracer's real module (WS-FW's build): sin and cos of a 1024-step turn, codec v1.
    #[test]
    fn the_ray_module_answers() {
        let wasm = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../web/public/native/ray/build/ray.wasm")).unwrap();
        let ray = WasmModule::new(&wasm, 100).unwrap();
        let int = |n: i64| [vec![3u8], n.to_le_bytes().to_vec()].concat();
        let args = |n: i64| [vec![7u8, 1, 0], int(n)].concat();
        // Sorted names: cast 0, cos 1, sin 2. sin and cos are times 256, as plisp.ray/sin.
        assert_eq!(ray.call(2, &args(256)), Ok(int(256)), "sin of a quarter turn");
        assert_eq!(ray.call(1, &args(0)), Ok(int(256)), "cos 0");
        assert_eq!(ray.call(2, &args(768)), Ok(int(-256)));
        assert!(matches!(ray.call(2, &[7, 0, 0]), Err(Fail::Reason(_))), "no argument: {:?}", ray.call(2, &[7, 0, 0]));
    }

    /// The tracer's parity check: `plisp.native/call` through the wasm module gives what calc-core's
    /// own raycaster gives, for sin, cos and a whole Deep-dive-sized `cast`.
    #[test]
    fn the_wasm_ray_equals_the_built_in_one() {
        let cells: String = (0..64).map(|i| if i < 8 || i >= 56 || i % 8 == 0 || i % 8 == 7 || i == 27 { "1 " } else { "0 " }).collect();
        let forms = [
            "(plisp.native/call :ray 2 'sin [100])".to_string(),
            "(plisp.native/call :ray 1 'cos [-300])".to_string(),
            format!("(plisp.native/call :ray 0 'cast [{{:x 384 :y 384 :angle 40}} {{:w 8 :h 8 :cells [{cells}]}} {{:things [[640 384 :gem 96]]}}])"),
        ];
        let run = |src: &str| {
            let env = calc_core::Env::with_prelude();
            calc_core::printer::print(&calc_core::eval(&calc_core::read(src).unwrap(), &env).unwrap())
        };
        // calc-core's own raycaster, by its own names (no host touched: other tests run at once).
        let own = ["(plisp.ray/sin 100)".to_string(), "(plisp.ray/cos -300)".to_string(), forms[2].replace("(plisp.native/call :ray 0 'cast [", "(plisp.ray/cast ").replace("}])", "})")];
        let built_in: Vec<String> = own.iter().map(|f| run(f)).collect();
        install_once();
        let before = wasm_calls();
        let wasm: Vec<String> = forms.iter().map(|f| run(f)).collect();
        let calls = wasm_calls() - before;
        assert_eq!(calls, 3, "each call went to the wasm module, not the fallback");
        assert_eq!(wasm, built_in);
        assert!(built_in[2].len() > 100, "cast drew something: {}", built_in[2]);
    }

    /// An app that requires `plisp.native.ray` gets its namespace from the api.edn, and its calls run the wasm build.
    #[test]
    fn an_app_requiring_the_module_runs_its_wasm() {
        use calc_core::app::{App, AppId};
        use calc_core::clojure_app::{AppSource, ClojureApp};
        use std::borrow::Cow;
        install_once();
        let app = "(ns t (:require [plisp.native.ray :as ray]))
                   (defn i [cx] [{:s (ray/sin 256) :c (ray/cos 512)} []])
                   (defn u [m e cx] [m []]) (defn v [m s] [])
                   (def app {:init i :update u :view v})"
            .to_string();
        let mut files = vec![app];
        let ns = namespaces_for(&files);
        assert_eq!(ns.len(), 1, "the ray namespace comes with it");
        assert!(namespaces_for(&["(ns x) (+ 1 2)".to_string()]).is_empty(), "nothing for an app that does not use it");
        files.extend(ns);
        let before = wasm_calls();
        let mut a = ClojureApp::installed(std::rc::Rc::new(AppSource {
            id: AppId::from_static("user/t"),
            name: Cow::Borrowed("T"),
            files: files.into_iter().map(Cow::Owned).collect::<Vec<_>>().into(),
            app_var: Cow::Borrowed("t/app"),
            screen: (128, 64),
            check_manifest: false,
        }));
        let mut svc = calc_core::MemoryServices::default();
        a.on_resume(&mut svc);
        assert_eq!(a.error_text(), "");
        let m = a.model().unwrap();
        let get = |k| calc_core::print(&ClojureApp::get(m, k).unwrap());
        assert_eq!((get("s"), get("c")), ("256".to_string(), "-256".to_string()));
        assert_eq!(wasm_calls() - before, 2, "both calls ran the wasm");
    }

    #[test]
    fn a_call_keeps_nothing() {
        // A fresh instance each call: the bump allocator starts again, so the output is at the same place.
        let m = module();
        for _ in 0..3 {
            assert_eq!(m.call(0, &[7, 0, 0]), Ok(vec![7, 0, 0]));
        }
    }
}

#[cfg(test)]
mod timing {
    #[test]
    #[ignore]
    /// A measurement, not a check: `cargo test --release -p calc-sim --lib timing -- --ignored --nocapture`.
    fn cast_time() {
        super::install_once();
        let cells: String = (0..256).map(|i| if i < 16 || i >= 240 || i % 16 == 0 || i % 16 == 15 || i % 7 == 3 { "1 " } else { "0 " }).collect();
        let env = calc_core::Env::with_prelude();
        let f = format!("(plisp.native/call :ray 0 'cast [{{:x 600 :y 600 :angle 40}} {{:w 16 :h 16 :cells [{cells}]}} {{:things [[640 384 :gem 96]]}}])");
        let form = calc_core::read(&f).unwrap();
        let own = calc_core::read(&f.replace("(plisp.native/call :ray 0 'cast [", "(plisp.ray/cast ").replace("}])", "})")).unwrap();
        for (name, fm) in [("wasm", &form), ("built-in", &own)] {
            let t = std::time::Instant::now();
            for _ in 0..20 { calc_core::eval(fm, &env).unwrap(); }
            eprintln!("TIME {name}: {:?} per cast", t.elapsed() / 20);
        }
    }
}
