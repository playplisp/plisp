//! plisp-wasm: p'lisp as a standalone wasm runtime, the module inside the npm package `plisp`
//! (`docs/design/plisp-wasm.md`, CADR-0242).
//!
//! **0.1 runs on the calls TB-20 proved** (`docs/plans/tracers/TB-20-wasm-js.md`): calc-core's `Env`,
//! `plisp-embed`'s `Limits` for the step budget and calc-core's per-instance heap meter for the cap. Host functions
//! ride the native-module hook, and values cross as EDN text, because `plisp_embed::Plisp` (LIB1-T7) and
//! `host::register` (LIB1-T4) are not built yet. The JS API in `npm/plisp.js` stays the same when this file moves
//! onto them (TB-20-F5).
//!
//! The module is a plain C ABI with no wasm-bindgen: the `plisp_wasm_*` exports below and two imports,
//! `plisp_host.call` and `plisp_host.print`. Everything is compiled for `wasm32` only, so a host build of the
//! workspace sees an empty crate.
#![cfg_attr(not(target_arch = "wasm32"), allow(unused))]

#[cfg(target_arch = "wasm32")]
mod wasm {
    use calc_core::mem::{self, Metered};
    use calc_core::native::{self, NativeFail};
    use calc_core::value::Gc;
    use calc_core::{Env, Error};
    use plisp_embed::Status;
    use plisp_embed::limits::Limits;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// The heap meter (CADR-0225): the wasm package installs it itself, so `heap_cap` works per instance.
    #[global_allocator]
    static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

    #[link(wasm_import_module = "plisp_host")]
    unsafe extern "C" {
        /// A script called host function `index` of instance `inst`; `args` is the codec-v1 encoding of one
        /// string, the arguments as EDN. The host answers with `plisp_wasm_host_buf` and returns the length, or a
        /// negative number when it failed outright.
        fn call(inst: u32, index: u32, args: *const u8, len: usize) -> i32;
        /// Text a script printed.
        fn print(inst: u32, ptr: *const u8, len: usize);
    }

    struct Inst {
        env: Env,
        limits: Limits,
        /// The heap meter's share, only when a cap was asked for. calc-core's meter also holds every counted
        /// allocation in the module to the device budget (`mem::HEAP_BUDGET`, 256 KB), so an instance with no
        /// cap is left uncounted rather than held to it.
        heap: Option<mem::Instance>,
    }

    thread_local! {
        static INSTS: RefCell<Vec<Option<Rc<Inst>>>> = const { RefCell::new(Vec::new()) };
        static OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        static HOST_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
        /// The instance whose call is running, so the one native hook routes a host call to the right instance.
        static CURRENT: Cell<u32> = const { Cell::new(0) };
    }

    fn get(id: u32) -> Option<Rc<Inst>> {
        INSTS.with(|t| t.borrow().get(id as usize).cloned().flatten())
    }

    fn set_out(bytes: &[u8]) {
        OUT.with(|o| {
            let mut o = o.borrow_mut();
            o.clear();
            o.extend_from_slice(bytes);
        });
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_alloc(len: usize) -> *mut u8 {
        let mut v = Vec::<u8>::with_capacity(len.max(1));
        let p = v.as_mut_ptr();
        core::mem::forget(v);
        p
    }

    /// # Safety
    /// `ptr` and `len` come from one `plisp_wasm_alloc(len)` call, freed once.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn plisp_wasm_free(ptr: *mut u8, len: usize) {
        drop(unsafe { Vec::from_raw_parts(ptr, 0, len.max(1)) });
    }

    /// The out buffer: the last call's value as EDN, or its error text.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_out_ptr() -> *const u8 {
        OUT.with(|o| o.borrow().as_ptr())
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_out_len() -> usize {
        OUT.with(|o| o.borrow().len())
    }

    /// Room for a host function's answer; the host calls it from inside `plisp_host.call`.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_host_buf(len: usize) -> *mut u8 {
        HOST_BUF.with(|b| {
            let mut b = b.borrow_mut();
            b.clear();
            b.resize(len, 0);
            b.as_mut_ptr()
        })
    }

    /// Route `(plisp.native/call :host i 'name [edn])` to the `plisp_host.call` import. Call once per module.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_init() {
        native::set_host(Some(Gc::new(|module: &str, index: u16, args: &[u8]| {
            if module != "host" {
                return Err(NativeFail::Missing);
            }
            let id = CURRENT.with(|c| c.get());
            let n = unsafe { call(id, index as u32, args.as_ptr(), args.len()) };
            let buf = HOST_BUF.with(|b| core::mem::take(&mut *b.borrow_mut()));
            if n < 0 || n as usize > buf.len() {
                return Err(NativeFail::Crashed);
            }
            Ok(buf[..n as usize].to_vec())
        })));
    }

    /// A new instance (`plisp_open`): its id (1 and up), or 0 when every heap-meter slot is taken.
    /// `steps` and `heap_cap` of 0 mean no limit, as in `plisp_config`.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_open(steps: u32, heap_cap: usize) -> u32 {
        let heap = if heap_cap == 0 {
            None
        } else {
            match mem::Instance::new(heap_cap) {
                Ok(h) => Some(h),
                Err(_) => return 0,
            }
        };
        let env = {
            let _in = heap.as_ref().map(|h| h.enter());
            Env::with_prelude()
        };
        let limits = Limits::new(steps);
        limits.install(&env);
        let id = INSTS.with(|t| {
            let mut t = t.borrow_mut();
            if t.is_empty() {
                t.push(None); // 0 is "no instance"
            }
            t.push(None);
            (t.len() - 1) as u32
        });
        env.set_out(Some(Gc::new(move |s: &str| unsafe { print(id, s.as_ptr(), s.len()) })));
        INSTS.with(|t| t.borrow_mut()[id as usize] = Some(Rc::new(Inst { env, limits, heap })));
        id
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_close(id: u32) {
        let gone = INSTS.with(|t| t.borrow_mut().get_mut(id as usize).and_then(Option::take));
        drop(gone);
    }

    /// `calc_core::rep`, but the value prints whole: the REPL's 1,024-char cap (`printer::MAX_PRINT_CHARS`) is for
    /// people reading a screen, and a host reading the value back (an HTTP body, CADR-0313) needs all of it. Falls back
    /// to the capped print only when the whole text cannot be written (out of memory, an unrealised lazy cell, or
    /// deeper than `MAX_PRINT_DEPTH`) or would pass `WHOLE_CAP`.
    /// The most text one value may print whole: 16 MiB, far above any HTTP body, far below wasm's 4 GiB.
    const WHOLE_CAP: usize = 16 << 20;

    fn eval_print(src: &str, env: &Env) -> Result<String, Error> {
        calc_core::mem::rearm(); // once per top-level entry, before read (CONTRACTS §18.4), as rep does
        let form = calc_core::read(src)?;
        let value = calc_core::eval(&form, env)?;
        Ok(calc_core::printer::print_code_within(&value, WHOLE_CAP).unwrap_or_else(|| calc_core::print(&value)))
    }

    /// Read and evaluate every form in `src` (`plisp_eval`, then `plisp_print_edn`): a `plisp_status`. The out buffer
    /// holds the last value as EDN, or the error text.
    ///
    /// # Safety
    /// `ptr` and `len` name `len` readable bytes in this module's memory.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn plisp_wasm_eval(id: u32, ptr: *const u8, len: usize) -> i32 {
        let Some(inst) = get(id) else {
            set_out(b"no such instance");
            return Status::BadHandle as i32;
        };
        let src = unsafe { core::slice::from_raw_parts(ptr, len) };
        let Ok(src) = core::str::from_utf8(src) else {
            set_out(b"the source is not UTF-8");
            return Status::Error as i32;
        };
        if let Err(s) = inst.limits.begin() {
            set_out(b"cannot start a call");
            return s as i32;
        }
        let prev = CURRENT.with(|c| c.replace(id));
        // Every form: calc_core::rep reads one (TB-20-F3), so the forms go inside one `do`.
        let wrapped = format!("(do {src}\n)");
        let r = {
            let _in = inst.heap.as_ref().map(|h| h.enter());
            eval_print(&wrapped, &inst.env)
        };
        CURRENT.with(|c| c.set(prev));
        match r {
            Ok(text) => {
                set_out(text.as_bytes());
                Status::Ok as i32
            }
            Err(e) => {
                let status = match (inst.limits.take_stop(), &e) {
                    (Some(s), _) => s,
                    (None, Error::OutOfMemory) => Status::NoMem,
                    _ => Status::Error,
                };
                let text = match status {
                    Status::Steps => format!("the step budget ran out ({} steps)", inst.limits.budget()),
                    Status::NoMem => String::from("out of memory: the heap cap was reached"),
                    _ => strip(&e),
                };
                set_out(text.as_bytes());
                status as i32
            }
        }
    }

    /// The error text without calc-core's "eval error: " and "read error: " prefixes.
    fn strip(e: &Error) -> String {
        match e {
            Error::Eval(m) => m.clone(),
            Error::Read(m) => format!("cannot read: {m}"),
            other => format!("{other}"),
        }
    }

    /// Steps the instance's last call used.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_steps_used(id: u32) -> u32 {
        get(id).map(|i| i.limits.used()).unwrap_or(0)
    }

    /// Live heap bytes charged to the instance.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_heap_in_use(id: u32) -> usize {
        get(id).and_then(|i| i.heap.as_ref().map(|h| h.in_use())).unwrap_or(0)
    }

    /// The profile this module was built with (CADR-0237): 1 = full.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_profile() -> u32 {
        1
    }

    /// The trap test only: a panic, which is a wasm trap under `panic = "abort"`.
    #[unsafe(no_mangle)]
    pub extern "C" fn plisp_wasm_test_trap() {
        panic!("plisp-wasm: test trap");
    }
}
