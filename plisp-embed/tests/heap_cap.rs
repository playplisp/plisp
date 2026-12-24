//! PLI-358: on a std host, `heap_cap` is the only memory limit of an instance. The calculator's
//! 256 KB soft limit (`calc_core::mem::SOFT_LIMIT`) does not apply to it.
use calc_core::mem::Metered;
use plisp_embed::{Config, Plisp, Status};

#[global_allocator]
static ALLOC: Metered<std::alloc::System> = Metered::new(std::alloc::System);

const MB: usize = 1024 * 1024;

fn open(heap_cap: usize) -> Plisp {
    Plisp::open(Config { step_budget: 0, heap_cap }).expect("open")
}

fn show(p: &Plisp, src: &str) -> Result<String, Status> {
    p.eval(src).and_then(|v| p.print_edn(v))
}

#[test]
fn a_100000_item_vector_fits_in_64_mb() {
    let p = open(64 * MB);
    assert_eq!(show(&p, "(count (vec (range 100000)))").as_deref(), Ok("100000"));
}

#[test]
fn a_100000_item_vector_fits_without_a_cap() {
    let p = open(0);
    assert_eq!(show(&p, "(count (vec (range 100000)))").as_deref(), Ok("100000"));
}

#[test]
fn a_huge_vector_returns_no_mem_and_the_instance_lives() {
    let p = open(64 * MB);
    assert_eq!(show(&p, "(vec (range 1000000000))"), Err(Status::NoMem));
    assert_eq!(show(&p, "(+ 1 2)").as_deref(), Ok("3"), "usable after the refusal");
    assert_eq!(show(&p, "(count (vec (range 100000)))").as_deref(), Ok("100000"));
    let after = p.heap_in_use();
    drop(p);
    let q = open(64 * MB);
    assert!(after < q.heap_in_use() + MB, "the failed call gave its bytes back ({after})");
}

#[test]
fn a_small_cap_is_the_limit() {
    let p = open(MB);
    assert_eq!(show(&p, "(count (vec (range 1000000)))"), Err(Status::NoMem));
    assert_eq!(show(&p, "(+ 1 2)").as_deref(), Ok("3"));
}

#[test]
fn a_big_instance_does_not_starve_a_scope_user() {
    // The process meter (calculator budget) does not count an instance's bytes.
    let p = open(0);
    assert_eq!(show(&p, "(def big (vec (range 100000)))").is_ok(), true);
    assert!(p.heap_in_use() > 1_000_000);
    let before = calc_core::mem::overshoots();
    let _s = calc_core::mem::Scope::enter();
    calc_core::mem::rearm();
    assert!(!calc_core::mem::low());
    assert!(calc_core::mem::check(1024).is_ok());
    assert_eq!(calc_core::mem::overshoots(), before);
}

#[test]
fn two_instances_have_independent_caps() {
    let small = open(MB);
    let big = open(64 * MB);
    assert_eq!(show(&small, "(count (vec (range 1000000)))"), Err(Status::NoMem));
    assert_eq!(show(&big, "(count (vec (range 100000)))").as_deref(), Ok("100000"));
    assert_eq!(show(&small, "(+ 1 2)").as_deref(), Ok("3"));
}

/// A host function that fills the heap with values until the cap refuses it, then answers `NoMem`.
fn register_hog(p: &Plisp) {
    p.register(
        "t",
        "hog",
        Box::new(|p, _args| {
            let mut keep = Vec::new();
            loop {
                match p.string(&"x".repeat(1 << 20)) {
                    Ok(v) => keep.push(v),
                    Err(s) => return Err(s),
                }
            }
        }),
    )
    .unwrap();
}

#[test]
fn an_instance_recovers_after_a_host_function_hits_the_cap() {
    let p = open(8 * MB);
    register_hog(&p);
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"));
    assert_eq!(show(&p, "(t/hog)"), Err(Status::NoMem));
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"), "usable after the host function's NoMem");
    assert_eq!(show(&p, "(count (vec (range 1000)))").as_deref(), Ok("1000"));
    assert_eq!(show(&p, "(t/hog)"), Err(Status::NoMem), "and it can happen again");
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"));
}

/// A host function that keeps `bytes` of its own memory, as a cache would.
fn register_keeper(p: &Plisp, keep: &std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>) {
    let k = keep.clone();
    p.register(
        "t",
        "keep",
        Box::new(move |_p, _args| {
            k.borrow_mut().push(vec![1u8; 16 * MB]);
            Ok(plisp_embed::Val::NIL)
        }),
    )
    .unwrap();
}

#[test]
fn host_memory_over_the_cap_wedges_the_instance_until_freed_and_says_so() {
    let p = open(8 * MB);
    let keep: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>> = Default::default();
    register_keeper(&p, &keep);
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"));
    assert_eq!(show(&p, "(t/keep)"), Err(Status::NoMem), "16 MB kept under an 8 MB cap");
    // Every call refuses while the host holds the memory, and the message names the cause and the way out.
    assert_eq!(show(&p, "(+ 1 1)"), Err(Status::NoMem));
    let msg = p.error();
    assert!(msg.contains("over its heap cap") && msg.contains("free it") && msg.contains("raise the heap cap"), "{msg}");
    // The host frees it: the instance works again.
    keep.borrow_mut().clear();
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"), "usable once the host freed its memory");
    assert!(p.heap_in_use() < MB, "the freed bytes were credited back ({})", p.heap_in_use());
}

#[test]
fn raising_the_cap_makes_a_wedged_instance_work_again() {
    let p = open(8 * MB);
    let keep: std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>> = Default::default();
    register_keeper(&p, &keep);
    assert_eq!(show(&p, "(t/keep)"), Err(Status::NoMem));
    assert_eq!(show(&p, "(+ 1 1)"), Err(Status::NoMem));
    p.set_heap_cap(64 * MB).unwrap();
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"));
    assert_eq!(show(&p, "(count (vec (range 100000)))").as_deref(), Ok("100000"));
    p.set_heap_cap(0).unwrap();
    assert_eq!(show(&p, "(+ 1 1)").as_deref(), Ok("2"));
}

#[test]
fn a_plain_cap_refusal_names_the_cap() {
    let p = open(MB);
    assert_eq!(show(&p, "(count (vec (range 1000000)))"), Err(Status::NoMem));
    assert!(p.error().contains("the heap cap of"), "{}", p.error());
}

/// A host function that makes `n` handles in one call and keeps none of its own memory (PLI-358 follow-up).
fn register_many(p: &Plisp, n: i64) {
    p.register(
        "h",
        "many",
        Box::new(move |p, _| {
            let mut v = Vec::new();
            for i in 0..n {
                v.push(p.int(i)?);
            }
            p.vector(&v)
        }),
    )
    .unwrap();
}

#[test]
fn a_host_function_that_makes_many_handles_does_not_wedge_the_instance() {
    for n in [1000, 30_000, 50_000, 100_000] {
        let p = open(2 * MB);
        register_many(&p, n);
        let _ = show(&p, "(count (h/many))");
        assert_eq!(show(&p, "(+ 1 2)").as_deref(), Ok("3"), "after a host call with {n} handles");
        assert!(
            p.heap_in_use() < MB,
            "the handle table gave its memory back ({} bytes held after {n} handles)",
            p.heap_in_use()
        );
    }
}

#[test]
fn live_handles_do_not_keep_a_big_spare_table_after_a_host_call() {
    // The host holds 16,384 top-level handles, then a call makes 100,000 more.
    let p = open(2 * MB);
    let held: Vec<_> = (0..16_384).map(|i| p.int(i).unwrap()).collect();
    assert_eq!(held.len(), 16_384);
    register_many(&p, 100_000);
    let _ = show(&p, "(count (h/many))");
    assert_eq!(show(&p, "(+ 1 2)").as_deref(), Ok("3"));
}
