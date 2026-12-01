//! LIB1-T5: typed value handles with an EDN fallback (`docs/plans/lib1-1.md`, CADR-0223, CADR-0225 §1).
use calc_core::Value;
use plisp_embed::val::{Handles, MAX_SLOTS};
use plisp_embed::{Kind, Status, Val};

// ---- round trips per kind ------------------------------------------------------------------------------------

#[test]
fn every_typed_kind_round_trips() {
    let mut h = Handles::new();
    assert_eq!(h.kind_of(Val::NIL), Ok(Kind::Nil));

    let t = h.bool(true).unwrap();
    assert_eq!((h.kind_of(t), h.to_bool(t)), (Ok(Kind::Bool), Ok(true)));
    let f = h.bool(false).unwrap();
    assert_eq!(h.to_bool(f), Ok(false));

    for i in [0, -1, 42, i64::MIN, i64::MAX] {
        let v = h.int(i).unwrap();
        assert_eq!((h.kind_of(v), h.to_int(v)), (Ok(Kind::Int), Ok(i)));
    }

    let s = h.string("héllo, \"world\"\n").unwrap();
    assert_eq!(h.kind_of(s), Ok(Kind::String));
    assert_eq!(h.to_string(s).as_deref(), Ok("héllo, \"world\"\n"));

    let k = h.keyword("ns/key").unwrap();
    assert_eq!(
        (h.kind_of(k), h.to_name(k).as_deref()),
        (Ok(Kind::Keyword), Ok("ns/key"))
    );
    let y = h.symbol("inc").unwrap();
    assert_eq!(
        (h.kind_of(y), h.to_name(y).as_deref()),
        (Ok(Kind::Symbol), Ok("inc"))
    );

    let one = h.int(1).unwrap();
    let vec = h.vector(&[one, s, Val::NIL, k]).unwrap();
    assert_eq!((h.kind_of(vec), h.count(vec)), (Ok(Kind::Vector), Ok(4)));
    let item = h.nth(vec, 1).unwrap();
    assert_eq!(h.to_string(item).as_deref(), Ok("héllo, \"world\"\n"));
    assert_eq!(h.nth(vec, 2), Ok(Val::NIL));
    assert_eq!(h.nth(vec, 4), Err(Status::Error));
    assert_eq!(
        h.print_edn(vec).as_deref(),
        Ok("[1 \"héllo, \\\"world\\\"\\n\" nil :ns/key]")
    );

    let map = h.map(&[(k, one), (y, vec)]).unwrap();
    assert_eq!((h.kind_of(map), h.count(map)), (Ok(Kind::Map), Ok(2)));
    let got = h.map_get(map, k).unwrap();
    assert_eq!(h.to_int(got), Ok(1));
    let absent = h.keyword("nope").unwrap();
    assert_eq!(h.map_get(map, absent), Ok(Val::NIL));
    let (ek, ev) = h.entry(map, 1).unwrap();
    assert_eq!(h.to_name(ek).as_deref(), Ok("inc"));
    assert_eq!(h.count(ev), Ok(4));
    assert_eq!(h.entry(map, 2), Err(Status::Error));
}

#[test]
fn a_map_lookup_uses_equality_not_identity() {
    let mut h = Handles::new();
    let k1 = h.keyword("a").unwrap();
    let one = h.int(1).unwrap();
    let map = h.map(&[(k1, one)]).unwrap();
    let k2 = h.keyword("a").unwrap(); // another handle, an equal value
    let got = h.map_get(map, k2).unwrap();
    assert_eq!(h.to_int(got), Ok(1));
}

#[test]
fn a_later_duplicate_key_wins_in_the_earlier_place() {
    let mut h = Handles::new();
    let (a, b) = (h.keyword("a").unwrap(), h.keyword("b").unwrap());
    let (one, two, three) = (h.int(1).unwrap(), h.int(2).unwrap(), h.int(3).unwrap());
    let a2 = h.keyword("a").unwrap();
    let map = h.map(&[(a, one), (b, two), (a2, three)]).unwrap();
    assert_eq!(h.count(map), Ok(2));
    assert_eq!(h.print_edn(map).as_deref(), Ok("{:a 3, :b 2}"));
}

#[test]
fn the_wrong_kind_is_bad_handle_never_a_crash() {
    let mut h = Handles::new();
    let i = h.int(7).unwrap();
    let s = h.string("x").unwrap();
    assert_eq!(h.to_bool(i), Err(Status::BadHandle));
    assert_eq!(h.to_string(i), Err(Status::BadHandle));
    assert_eq!(h.to_name(s), Err(Status::BadHandle));
    assert_eq!(h.to_int(s), Err(Status::BadHandle));
    assert_eq!(h.count(i), Err(Status::BadHandle));
    assert_eq!(h.nth(s, 0), Err(Status::BadHandle));
    assert_eq!(h.map_get(i, s), Err(Status::BadHandle));
    assert_eq!(h.entry(s, 0), Err(Status::BadHandle));
    assert_eq!(h.to_int(Val::NIL), Err(Status::BadHandle));
    assert_eq!(h.keyword(""), Err(Status::Error));
    assert_eq!(h.symbol(""), Err(Status::Error));
}

// ---- EDN for every other kind --------------------------------------------------------------------------------

#[test]
fn the_other_kinds_round_trip_through_edn() {
    let mut h = Handles::new();
    for text in [
        "1/3",
        "-7/2",
        // A big integer prints with Clojure's `N` suffix and reads back (CADR-0232).
        "99999999999999999999999",
        "1.25",
        "0.1",
        "#{1 2 3}",
        "(1 (2 3) [4])",
        "{:a [1 2] \"b\" #{:c}}",
        "\\a",
        "nil",
        "true",
        "[1 2.5 3/4]",
    ] {
        let v = h.read_edn(text).unwrap_or_else(|s| panic!("{text}: {s:?}"));
        let printed = h.print_edn(v).unwrap();
        let again = h
            .read_edn(&printed)
            .unwrap_or_else(|s| panic!("{text} printed as {printed}: {s:?}"));
        assert_eq!(
            h.print_edn(again).as_deref(),
            Ok(printed.as_str()),
            "{text}"
        );
    }
}

/// A big integer prints with Clojure's `N` suffix, and the reader takes it back (CADR-0232; this was the LIB1-T5
/// known gap).
#[test]
fn a_big_integer_prints_with_n_and_reads_back() {
    let mut h = Handles::new();
    let v = h.read_edn("99999999999999999999999").unwrap();
    let printed = h.print_edn(v).unwrap();
    assert_eq!(printed, "99999999999999999999999N");
    let again = h.read_edn(&printed).unwrap();
    assert_eq!(h.print_edn(again).as_deref(), Ok(printed.as_str()));
}

#[test]
fn edn_kinds_report_other_where_no_typed_call_fits() {
    let mut h = Handles::new();
    for (text, kind) in [
        ("1/3", Kind::Other),
        ("1.5", Kind::Other),
        ("#{1}", Kind::Other),
        ("(1 2)", Kind::Other),
        ("99999999999999999999999", Kind::Other),
        ("[1]", Kind::Vector),
        ("{:a 1}", Kind::Map),
        ("sym", Kind::Symbol),
    ] {
        let v = h.read_edn(text).unwrap();
        assert_eq!(h.kind_of(v), Ok(kind), "{text}");
    }
}

#[test]
fn a_big_integer_that_fits_is_an_int() {
    // BigInt is contagious: (+ 1N 1) stays a BigInt in p'lisp, but its value fits i64.
    let mut h = Handles::new();
    let v = h.push(Value::BigInt(2.into())).unwrap();
    assert_eq!((h.kind_of(v), h.to_int(v)), (Ok(Kind::Int), Ok(2)));
}

#[test]
fn read_edn_does_not_evaluate_and_refuses_bad_text() {
    let mut h = Handles::new();
    let v = h.read_edn("(+ 1 2)").unwrap();
    assert_eq!(h.print_edn(v).as_deref(), Ok("(+ 1 2)"));
    assert_eq!(h.read_edn("(1 2"), Err(Status::Error));
    assert_eq!(h.read_edn("1 2"), Err(Status::Error));
    assert_eq!(h.read_edn(""), Err(Status::Error));
}

#[test]
fn print_edn_is_never_cut() {
    // calc-core's REPL printer cuts at 1024 bytes; the EDN path must not.
    let mut h = Handles::new();
    let long = "x".repeat(5000);
    let s = h.string(&long).unwrap();
    let printed = h.print_edn(s).unwrap();
    assert_eq!(printed.len(), 5002);
    let back = h.read_edn(&printed).unwrap();
    assert_eq!(h.to_string(back).unwrap(), long);
}

// ---- frames and stale handles ----------------------------------------------------------------------------------

#[test]
fn a_frame_releases_every_handle_made_since() {
    let mut h = Handles::new();
    let keep = h.int(1).unwrap();
    let f = h.mark().unwrap();
    let a = h.int(2).unwrap();
    let b = h.string("b").unwrap();
    assert_eq!(h.len(), 3);
    h.release(f).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(h.to_int(keep), Ok(1));
    assert_eq!(h.to_int(a), Err(Status::BadHandle));
    assert_eq!(h.to_string(b), Err(Status::BadHandle));
    // Released twice is not live.
    assert_eq!(h.release(f), Err(Status::BadHandle));
}

#[test]
fn a_reused_slot_refuses_its_old_handle() {
    let mut h = Handles::new();
    let f = h.mark().unwrap();
    let old = h.int(1).unwrap();
    h.release(f).unwrap();
    let new = h.int(2).unwrap(); // the same slot index
    assert_ne!(old, new);
    assert_eq!(h.to_int(old), Err(Status::BadHandle));
    assert_eq!(h.to_int(new), Ok(2));
}

#[test]
fn popping_an_outer_frame_pops_the_inner_ones() {
    let mut h = Handles::new();
    let outer = h.mark().unwrap();
    let x = h.int(1).unwrap();
    let inner = h.mark().unwrap();
    let y = h.int(2).unwrap();
    h.release(outer).unwrap();
    assert!(h.is_empty());
    assert_eq!(h.release(inner), Err(Status::BadHandle));
    assert_eq!(
        (h.to_int(x), h.to_int(y)),
        (Err(Status::BadHandle), Err(Status::BadHandle))
    );
    // A new frame at the same depth is not the old one.
    let again = h.mark().unwrap();
    assert_ne!(again, outer);
    assert_eq!(h.release(outer), Err(Status::BadHandle));
    h.release(again).unwrap();
}

#[test]
fn a_handle_from_another_instance_is_refused() {
    let mut a = Handles::new();
    let mut b = Handles::new();
    let ha = a.int(1).unwrap();
    let hb = b.int(2).unwrap();
    assert_ne!(ha, hb);
    assert_eq!(b.to_int(ha), Err(Status::BadHandle));
    assert_eq!(a.to_int(hb), Err(Status::BadHandle));
    assert_eq!(a.vector(&[hb]), Err(Status::BadHandle));
    let fb = b.mark().unwrap();
    assert_eq!(a.release(fb), Err(Status::BadHandle));
    // Nil is everyone's.
    assert_eq!(a.kind_of(Val::NIL), b.kind_of(Val::NIL));
}

#[test]
fn made_up_handles_are_refused() {
    let mut h = Handles::new();
    let real = h.int(1).unwrap();
    // (Clearing the tag of slot 0 would give 0, which is nil and valid, so no case does that.)
    for bits in [
        1u32,
        0xffff_ffff,
        real.0 ^ 0x0001_0000,
        real.0 + 1,
        real.0 ^ 0x0100_0000,
    ] {
        assert_eq!(h.get(Val(bits)).err(), Some(Status::BadHandle), "{bits:#x}");
    }
    assert_eq!(h.release(plisp_embed::Frame(0)), Err(Status::BadHandle));
    assert_eq!(
        h.release(plisp_embed::Frame(0xffff_ffff)),
        Err(Status::BadHandle)
    );
}

// ---- host calls ------------------------------------------------------------------------------------------------

#[test]
fn a_host_call_keeps_only_its_result() {
    let mut h = Handles::new();
    let arg = h.int(20).unwrap();
    let call = h.begin_call().unwrap();
    let tmp = h.int(1).unwrap();
    let result = h.vector(&[arg, tmp]).unwrap();
    let kept = h.end_call(call, result).unwrap();
    assert_eq!(h.len(), 2); // arg and the result
    assert_eq!(h.to_int(tmp), Err(Status::BadHandle));
    assert_eq!(h.print_edn(kept).as_deref(), Ok("[20 1]"));
    assert_eq!(h.to_int(arg), Ok(20));
}

#[test]
fn a_host_function_cannot_pop_below_its_call() {
    let mut h = Handles::new();
    let outer = h.mark().unwrap();
    let call = h.begin_call().unwrap();
    assert_eq!(h.release(outer), Err(Status::BadHandle));
    assert_eq!(h.release(call), Err(Status::BadHandle));
    // Its own frames are fine.
    let own = h.mark().unwrap();
    let _ = h.int(1).unwrap();
    h.release(own).unwrap();
    assert_eq!(h.end_call(call, Val::NIL), Ok(Val::NIL));
    // After the call the outer frame pops again.
    h.release(outer).unwrap();
}

// ---- liveness ----------------------------------------------------------------------------------------------------

#[test]
fn a_handle_keeps_its_value_alive_after_every_other_owner_drops_it() {
    // calc-core counts references (`Gc` is `Rc`): a value is freed when its last owner drops it. The table owns
    // one, so a value made by the evaluator outlives the environment that made it.
    let mut h = Handles::new();
    let held = {
        let env = calc_core::Env::with_prelude();
        let v = calc_core::eval(
            &calc_core::read("(def big (vec (range 1000)))").unwrap(),
            &env,
        )
        .unwrap();
        let _ = v;
        let big = calc_core::eval(&calc_core::read("big").unwrap(), &env).unwrap();
        let held = h.push(big).unwrap();
        calc_core::rep("(def big nil)", &env).unwrap();
        for _ in 0..50 {
            calc_core::rep("(count (vec (range 2000)))", &env).unwrap();
        }
        held
    }; // the environment is gone here
    assert_eq!(h.count(held), Ok(1000));
    let last = h.nth(held, 999).unwrap();
    assert_eq!(h.to_int(last), Ok(999));
}

#[test]
fn the_table_has_a_hard_size_limit() {
    let mut h = Handles::new();
    let f = h.mark().unwrap();
    for i in 0..MAX_SLOTS {
        h.int(i as i64).unwrap();
    }
    assert_eq!(h.int(0), Err(Status::NoMem));
    assert_eq!(h.push(Value::Nil), Ok(Val::NIL)); // nil takes no slot
    h.release(f).unwrap();
    assert!(h.is_empty());
}

#[test]
fn report_the_cost_per_entry() {
    // One slot is a `Value` plus a one-byte generation (kept for every index ever used).
    let per = core::mem::size_of::<Value>() + 1;
    eprintln!(
        "handle table: {} bytes per entry on this target (Value {} + generation 1), plus the value's own heap",
        per,
        core::mem::size_of::<Value>()
    );
    assert!(per <= 64);
}

// ---- doubles (LIB1-C2, CADR-0243) ----------------------------------------------------------------------------

#[test]
fn a_double_round_trips_and_an_integer_widens() {
    let mut h = Handles::new();
    for d in [0.0, -0.0, 1.5, -1e300, f64::INFINITY, f64::MIN_POSITIVE] {
        let v = h.double(d).unwrap();
        assert_eq!(h.kind_of(v), Ok(Kind::Double));
        assert_eq!(h.to_double(v).map(f64::to_bits), Ok(d.to_bits()));
    }
    let nan = h.double(f64::NAN).unwrap();
    assert!(h.to_double(nan).unwrap().is_nan());
    let i = h.int(-7).unwrap();
    assert_eq!(h.to_double(i), Ok(-7.0));
    let s = h.string("1.5").unwrap();
    assert_eq!(h.to_double(s), Err(Status::BadHandle));
    let d = h.double(2.5).unwrap();
    assert_eq!(h.to_int(d), Err(Status::BadHandle), "a double does not narrow");
    assert_eq!(h.print_edn(d).as_deref(), Ok("2.5"));
}

#[test]
fn a_vector3_goes_each_way_in_one_call() {
    let mut h = Handles::new();
    let v = h.doubles(&[1.0, 2.5, -3.0]).unwrap();
    assert_eq!((h.kind_of(v), h.count(v)), (Ok(Kind::Vector), Ok(3)));
    assert_eq!(h.print_edn(v).as_deref(), Ok("[1.0 2.5 -3.0]"));
    let mut buf = [0.0; 4];
    assert_eq!(h.to_doubles(v, &mut buf), Ok(3));
    assert_eq!(&buf[..3], &[1.0, 2.5, -3.0]);

    // Integers widen; a short buffer is an error and leaves the buffer alone.
    let mixed = h.read_edn("[1 2 3]").unwrap();
    let mut out = [9.0; 3];
    assert_eq!(h.to_doubles(mixed, &mut out), Ok(3));
    assert_eq!(out, [1.0, 2.0, 3.0]);
    let mut short = [9.0; 2];
    assert_eq!(h.to_doubles(v, &mut short), Err(Status::Error));
    assert_eq!(short, [9.0; 2]);
    let bad = h.read_edn("[1 \"x\"]").unwrap();
    assert_eq!(h.to_doubles(bad, &mut out), Err(Status::BadHandle));
    let not_vec = h.int(1).unwrap();
    assert_eq!(h.to_doubles(not_vec, &mut out), Err(Status::BadHandle));
}
