//! `pow`'s `room` estimate must be an upper bound of the real allocation peak of the call
//! (docs/CONTRACTS.md §18.5: reserve/check BEFORE allocating). This binary installs
//! `Metered<System>`, so the peak is the meter's own count (`block_size` of every live block).
//! Run with `-- --nocapture` to see the table (worst case per base). `POW_ROOM_VERBOSE=1`
//! prints every row.
//!
//! The device (thumbv8m) has u32 digits, and num-bigint picks its multiply by digit count, so
//! the device's peak cannot be measured here directly. A host (u64 digits) pow with the
//! exponent DOUBLED has the same digit counts as the device with the original exponent, so
//! its peak in bytes is twice the device's: `device_equivalent_*` checks the estimate as the
//! 32-bit target computes it (`pow_room_bits_dw(.., 32)`) against half of that.
use calc_core::{Value, mem, numbers};
use num_bigint::BigInt;
use std::alloc::System;
use std::sync::{Mutex, MutexGuard, PoisonError};

#[global_allocator]
static G: mem::Metered<System> = mem::Metered::new(System);

/// The meter is process-global (§18.10): every test holds this for its whole body.
static METER: Mutex<()> = Mutex::new(());

fn start() -> MutexGuard<'static, ()> {
    let g = METER.lock().unwrap_or_else(PoisonError::into_inner);
    mem::rearm();
    assert_eq!(mem::in_use(), 0, "an earlier test leaked counted bytes");
    g
}

/// Peak counted bytes of `f` above the bytes live before it (arguments are built outside the
/// scope, so they are not counted).
fn peak_in(f: impl FnOnce()) -> usize {
    mem::reset_peak();
    let before = mem::in_use();
    mem::scoped(f);
    mem::peak() - before
}

/// Peak counted bytes of `(pow base exp)`.
fn peak_of(base: &Value, exp: Value) -> usize {
    let args = [base.clone(), exp];
    peak_in(|| drop(numbers::apply("pow", &args)))
}

fn verbose() -> bool {
    std::env::var_os("POW_ROOM_VERBOSE").is_some()
}

fn parts(v: &Value) -> (BigInt, BigInt) {
    match v {
        Value::Int(i) => (BigInt::from(*i), BigInt::from(1)),
        Value::BigInt(b) => (b.clone(), BigInt::from(1)),
        Value::Ratio(r) => (r.num.clone(), r.den.clone()),
        _ => unreachable!(),
    }
}

fn ratio(n: i64, d: i64) -> Value {
    Value::ratio(BigInt::from(n), BigInt::from(d)).unwrap()
}

fn bases() -> Vec<(&'static str, Value)> {
    let big100 = (BigInt::from(1) << 100u32) + 7;
    let big200 = (BigInt::from(1) << 200u32) - 1;
    vec![
        ("2", Value::Int(2)),
        ("-2", Value::Int(-2)),
        ("4", Value::Int(4)),
        ("1024", Value::Int(1024)),
        ("2^64", Value::BigInt(BigInt::from(1) << 64u32)),
        ("2^100", Value::BigInt(BigInt::from(1) << 100u32)),
        ("1/2", ratio(1, 2)),
        ("1/3", ratio(1, 3)),
        ("3", Value::Int(3)),
        ("5", Value::Int(5)),
        ("7", Value::Int(7)),
        ("10", Value::Int(10)),
        ("255", Value::Int(255)),
        ("-7", Value::Int(-7)),
        ("-255", Value::Int(-255)),
        ("2^100+7", Value::BigInt(big100)),
        ("2^200-1", Value::BigInt(big200)),
        ("7/3", ratio(7, 3)),
        ("-7/3", ratio(-7, 3)),
        ("255/256", ratio(255, 256)),
    ]
}

/// Exponents to try for a base whose widest part has `widest` = bits - 1: result sizes from
/// ~1 Kbit up to the cap (`lo` <= MAX_BIGINT_BITS, as `pow` allows), with powers of two,
/// all-ones and mixed exponents (the shape of m decides the peak), plus a deterministic scatter.
fn exponents(widest: u64) -> Vec<u64> {
    let mut ms = Vec::new();
    for target in [1024u64, 2048, 4096, 8192, 12000, 16000] {
        ms.push((target / widest).max(2));
    }
    let top = (numbers::MAX_BIGINT_BITS / widest).max(2);
    let mut p = 2u64;
    while p <= top {
        ms.extend([p, p + 1, p - 1, p + p / 2]);
        p *= 2;
    }
    let mut s = 12345u64;
    for _ in 0..12 {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ms.push(2 + (s >> 33) % (top - 1));
    }
    // Results of at least ~1 Kbit: below that the fixed cost of the call (the parts copied by
    // `to_q`, the exponent, the result record) is a few dozen bytes the `+ 32` of `room` does
    // not claim to cover, and the sizes are too small to matter against the ceiling.
    ms.retain(|&m| m >= 2 && m <= top && m * widest >= 1000);
    ms.sort_unstable();
    ms.dedup();
    ms
}

fn widest_of(bn: &BigInt, bd: &BigInt) -> u64 {
    bn.bits().max(bd.bits()).saturating_sub(1).max(1)
}

/// The four exponent forms: +m, -m, +m.0, -m.0 (a decimal exponent builds the result through
/// `decimal_or_ratio`). Returns (label, value, negative, decimal).
fn exp_forms(m: u64) -> Vec<(&'static str, Value, bool, bool)> {
    let dec = |n: i64| Value::decimal(BigInt::from(n), 0, false).unwrap();
    vec![
        ("+", Value::Int(m as i64), false, false),
        ("-", Value::Int(-(m as i64)), true, false),
        ("+.0", dec(m as i64), false, true),
        ("-.0", dec(-(m as i64)), true, true),
    ]
}

#[test]
fn pow_room_covers_the_measured_peak() {
    let _g = start();
    let mut bad = Vec::new();
    for (name, v) in bases() {
        let (bn, bd) = parts(&v);
        let widest = widest_of(&bn, &bd);
        let (mut worst, mut large) = ((i64::MAX, String::new()), (f64::MAX, f64::MIN));
        for m in exponents(widest) {
            for (label, exp, neg, dec) in exp_forms(m) {
                // A negative or decimal exponent runs more code after the powers, so those
                // forms are swept at fewer sizes (it is the same estimate plus a term).
                if (label != "+") && m % 3 != 0 && m * widest < 12000 {
                    continue;
                }
                let est = numbers::room_bytes(numbers::pow_room_bits(&bn, &bd, m, dec, neg));
                let peak = peak_of(&v, exp);
                let slack = (est as f64 / peak as f64 - 1.0) * 100.0;
                if verbose() {
                    println!("{name:>10} {label:>3}{m:<6} {peak:>8} {est:>8} {slack:>7.1}");
                }
                if (est as i64 - peak as i64) < worst.0 {
                    worst = (est as i64 - peak as i64, format!("{label}{m}"));
                }
                if label == "+" && m * widest >= 12000 {
                    large = (large.0.min(slack), large.1.max(slack));
                }
                if est < peak {
                    bad.push(format!(
                        "(pow {name} {label}{m}): estimate {est} < peak {peak}"
                    ));
                }
            }
        }
        println!(
            "{name:>10}: tightest diff {} B at {}; slack at >= 12 Kbit {:.0}%..{:.0}%",
            worst.0, worst.1, large.0, large.1
        );
    }
    assert!(
        bad.is_empty(),
        "estimate below the measured peak:\n{}",
        bad.join("\n")
    );
}

/// The device's estimate (u32 digits) against the host peak at the doubled exponent (same digit
/// counts, twice the bytes per digit), for the powers `pow` computes (numerator, then
/// denominator unless whole).
#[test]
fn device_equivalent_estimate_covers_the_peak() {
    use num_traits::Signed;
    let _g = start();
    let mut bad = Vec::new();
    for (name, v) in bases() {
        let (bn, bd) = parts(&v);
        let whole = bd.bits() == 1 && !bd.is_negative();
        let widest = widest_of(&bn, &bd);
        let (mut worst, mut worst_m) = (i64::MAX, 0u64);
        for m in exponents(widest) {
            let est = numbers::room_bytes(numbers::pow_room_bits_dw(&bn, &bd, m, false, false, 32));
            let (hn, hd) = (bn.clone(), bd.clone());
            let hm = (2 * m) as usize;
            let peak2 = peak_in(|| {
                let pn = num_traits::pow(hn, hm);
                if !whole {
                    let pd = num_traits::pow(hd, hm);
                    drop(pd);
                }
                drop(pn);
            });
            let dev_peak = peak2 / 2;
            if (est as i64 - dev_peak as i64) < worst {
                worst = est as i64 - dev_peak as i64;
                worst_m = m;
            }
            if verbose() {
                println!("{name:>10} dev {m:<6} {dev_peak:>8} {est:>8}");
            }
            if est < dev_peak {
                bad.push(format!(
                    "device (pow {name} {m}): estimate {est} < peak {dev_peak}"
                ));
            }
        }
        println!("{name:>10}: device tightest diff {worst} B at m={worst_m}");
    }
    assert!(
        bad.is_empty(),
        "device estimate below the equivalent peak:\n{}",
        bad.join("\n")
    );
}

/// Exact decimal bases, positive and negative exponents: the `pow_decimal` estimate.
#[test]
fn pow_decimal_room_covers_the_measured_peak() {
    let _g = start();
    let mut bad = Vec::new();
    for (u, scale) in [
        (15i64, 1i64),
        (12345, 3),
        (999_999_999_999, 12),
        (7, 2),
        (1, 1),
        (125, 3),
        (16, 1),
        (4096, 3),
        // scale-0 bases with a factor 2 or 5 (2.0, 5.0, 20.0 normalizes to 2e1)
        (2, 0),
        (5, 0),
        (20, 0),
        // negative scales (2E20, 2E300, 125E300): the denominator is `pu * 10^ps`
        (2, -20),
        (2, -300),
        (125, -300),
    ] {
        let v = Value::decimal(BigInt::from(u), scale, false).unwrap();
        // The value's own parts: `Value::decimal` strips trailing zeros (20.0 is 2e1).
        let Value::Decimal(d) = &v else {
            unreachable!()
        };
        let (u, scale) = (d.unscaled.clone(), d.scale);
        let ub = u.clone();
        let cap =
            (numbers::MAX_BIGINT_BITS / ub.bits().saturating_sub(1).max(1)).min(if scale == 0 {
                4096
            } else {
                4096 / scale.unsigned_abs()
            });
        for m in [
            cap / 64,
            cap / 16,
            cap / 8,
            cap / 4,
            cap / 2,
            cap * 3 / 4,
            cap * 7 / 8,
            cap,
        ] {
            // Results of at least ~1 Kbit (as in the `pow` sweep).
            if m < 2 || m * (scale.unsigned_abs() * 3).max(ub.bits().saturating_sub(1)) < 1000 {
                continue;
            }
            for neg in [false, true] {
                if u == BigInt::from(1) && !neg {
                    continue; // 0.1^m is a 1-digit number: only the fixed call cost remains
                }
                let est = numbers::room_bytes(numbers::pow_decimal_room_bits(&ub, scale, m, neg));
                let exp = Value::Int(if neg { -(m as i64) } else { m as i64 });
                let peak = peak_of(&v, exp);
                if verbose() {
                    println!(
                        "dec {u}e-{scale} m={}{m}: peak {peak} est {est}",
                        if neg { "-" } else { "" }
                    );
                }
                if est < peak {
                    bad.push(format!(
                        "(pow {u}e-{scale} {}{m}): estimate {est} < peak {peak}",
                        if neg { "-" } else { "" }
                    ));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "estimate below the measured peak:\n{}",
        bad.join("\n")
    );
}

#[test]
fn pow_room_for_7_to_5800_is_not_below_the_peak() {
    let _g = start();
    let v = Value::Int(7);
    let (bn, bd) = parts(&v);
    let est = numbers::room_bytes(numbers::pow_room_bits(&bn, &bd, 5800, false, false));
    let peak = peak_of(&v, Value::Int(5800));
    assert!(
        est >= peak,
        "(pow 7 5800): estimate {est} B < measured peak {peak} B"
    );
}

/// A decimal exponent's 10^k is not built before the check: `(pow 3 1E4096)` is "too big" and
/// allocates next to nothing; 0 and +-1 bases keep their results.
#[test]
fn a_huge_decimal_exponent_allocates_nothing_before_the_check() {
    let _g = start();
    let e = |u: i64, s: i64| Value::decimal(BigInt::from(u), s, false).unwrap();
    let args = [Value::Int(3), e(1, -4096)];
    let mut r = None;
    let peak = peak_in(|| r = Some(numbers::apply("pow", &args)));
    assert!(matches!(&r, Some(Err(calc_core::Error::Eval(m))) if m.contains("too big")));
    assert!(peak < 256, "peak {peak} B for a refused huge exponent");
    for (base, ex, want) in [
        (1, e(1, -4096), "1"),
        (0, e(1, -4096), "0"),
        (-1, e(1, -4096), "1"),
        (-1, e(-1, -4096), "1"),
    ] {
        let r = numbers::apply("pow", &[Value::Int(base), ex]).unwrap();
        assert_eq!(calc_core::printer::print(&r).trim_end_matches(".0"), want);
    }
    assert!(numbers::apply("pow", &[Value::Int(0), e(-1, -4096)]).is_err());
}

/// PLI-14: the decimal zero-strip. `Value::decimal` used to build `10^c` for c as large as the
/// number's binary trailing zeros (a power of two has as many as it has bits), then halve and
/// build it again, so `(pow 2 16384.0)` peaked at 30,976 B and the estimate asked for 55,888 B
/// for a 2,050 B result. A number with no factor 5 is now left alone and a strip divides by at
/// most 10^128 at a time. These fail on the old code (peak, then estimate).
#[test]
fn a_power_of_two_decimal_does_not_build_a_huge_ten() {
    let _g = start();
    let dec = |n: i64| Value::decimal(BigInt::from(n), 0, false).unwrap();
    // 2^16384 is the cap: 16,384 bits, so the exponent forms 16384 and 16384.0 both reach it.
    let v = Value::Int(2);
    let (bn, bd) = parts(&v);
    for (exp, label) in [(dec(16384), "16384.0"), (dec(8192), "8192.0")] {
        let m = if label == "16384.0" { 16384 } else { 8192 };
        let peak = peak_of(&v, exp);
        let est = numbers::room_bytes(numbers::pow_room_bits(&bn, &bd, m, true, false));
        assert!(
            peak <= 5 * m as usize / 8 * 2,
            "(pow 2 {label}) peak {peak} B (the power's own bytes are {})",
            m / 8
        );
        assert!(est >= peak, "(pow 2 {label}): estimate {est} < peak {peak}");
        assert!(
            est <= 10 * m as usize / 8 * 2,
            "(pow 2 {label}) estimate {est} B is an over-reserve"
        );
    }
}

/// A decimal base with a binary zero run and no factor 5 (1.6, 4.096) hits the same strip. The
/// result of `(pow 1.6 4096)` is about 2,100 bytes; the old peak was 30,976 B and the estimate
/// 55,888 B. Now they are at most 6,000 B and 8,000 B (measured 4,152 and 7,086; 4.096^1365: 5,696 and 6,500 against 33,536 and 46,931).
#[test]
fn decimal_base_with_binary_zeros_is_estimated_tightly() {
    let _g = start();
    for (u, scale, m, peak_cap, est_cap) in [
        (16i64, 1i64, 4096u64, 6000usize, 8000usize),
        (4096, 3, 1365, 7000, 8000),
    ] {
        let v = Value::decimal(BigInt::from(u), scale, false).unwrap();
        let Value::Decimal(d) = &v else {
            unreachable!()
        };
        let est = numbers::room_bytes(numbers::pow_decimal_room_bits(
            &d.unscaled,
            d.scale,
            m,
            false,
        ));
        let peak = peak_of(&v, Value::Int(m as i64));
        assert!(est >= peak, "est {est} < peak {peak}");
        assert!(
            peak <= peak_cap,
            "(pow {u}e-{scale} {m}): peak {peak} B > {peak_cap}"
        );
        assert!(
            est <= est_cap,
            "(pow {u}e-{scale} {m}): est {est} B > {est_cap}"
        );
    }
}

/// The strip still strips: values with real trailing zeros come out normalized.
#[test]
fn strip_still_normalizes_long_zero_runs() {
    let _g = start();
    // 5^300 * 2^300 = 10^300: unscaled 1, scale -300 (a run longer than one chunk)
    let u = num_traits::pow(BigInt::from(10), 300);
    let Value::Decimal(d) = Value::decimal(u, 0, false).unwrap() else {
        unreachable!()
    };
    assert_eq!((d.unscaled.clone(), d.scale), (BigInt::from(1), -300));
    let u = BigInt::from(1250) * num_traits::pow(BigInt::from(10), 200);
    let Value::Decimal(d) = Value::decimal(u, 5, false).unwrap() else {
        unreachable!()
    };
    assert_eq!((d.unscaled.clone(), d.scale), (BigInt::from(125), -196));
}
