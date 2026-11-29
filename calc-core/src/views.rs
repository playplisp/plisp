//! Line-2 view formatting (docs/CONTRACTS.md §14.6): Exact / Decimal / Scientific of a printed
//! value. Pure, no_std, no floating point; ratios use one big-integer division per call.
//!
//! - Exact: the printed text as is.
//! - Decimal: a ratio `p/q` becomes a decimal, **truncated** (never rounded): the integer part in
//!   full, then fraction digits up to `APPROX_DIGITS` significant digits in total, and `…` when the
//!   ratio does not terminate there (so `…` always means "more digits follow"). Integers,
//!   decimals and anything else are unchanged.
//! - Scientific: `<mantissa>E<exp>` (capital E, no `+`), at most `RESULT_COLS` wide, mantissa
//!   rounded half-up at the last digit that fits (true digits, a carry bumps the exponent) and its
//!   trailing zeros stripped. A ratio is cut like the decimal view: `APPROX_DIGITS` significant
//!   digits, truncated (never rounded), trailing zeros stripped, with `…` after the mantissa when
//!   digits were cut (`1/3` → `3.33333333333…E-1`; `1/4` → `2.5E-1`). Zero is `0`.
use crate::editor::{RESULT_COLS, ViewMode};
use crate::value::APPROX_DIGITS;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use num_bigint::BigUint;
use num_traits::Zero;

/// The printed value as shown on line 2 in `mode`. The one place a result becomes screen text:
/// the BigInt `N` suffix is hidden here (§14.6); the value and the printer are unchanged.
pub fn line2(printed: &str, mode: ViewMode) -> String {
    let shown = strip_bigint_n(printed);
    match mode {
        ViewMode::Exact => shown,
        ViewMode::Decimal => decimal_view(&shown),
        ViewMode::Scientific => scientific_view(&shown),
    }
}

/// Drop the `N` of every number token (`[+-]digits` + `N`, delimited by whitespace, brackets,
/// `,` or `"`). Never touches string literals (escapes honoured), symbols, keywords or chars.
pub fn strip_bigint_n(printed: &str) -> String {
    let is_delim =
        |c: char| c.is_whitespace() || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ',' | '"');
    let mut out = String::with_capacity(printed.len());
    let mut chars = printed.chars().peekable();
    let mut in_str = false;
    let mut at_boundary = true;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
                at_boundary = true;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            continue;
        }
        if is_delim(c) {
            out.push(c);
            at_boundary = true;
            continue;
        }
        if !at_boundary {
            out.push(c);
            continue;
        }
        let mut tok = String::new();
        tok.push(c);
        if c == '\\' {
            // A char literal such as `\N` or `\"`: keep as is (a `\"` must not open a string).
            if let Some(n) = chars.next() {
                tok.push(n);
            }
        }
        // A token starts here: collect it up to the next delimiter.
        while let Some(&n) = chars.peek() {
            if is_delim(n) {
                break;
            }
            tok.push(n);
            chars.next();
        }
        if c == '\\' {
            out.push_str(&tok);
            at_boundary = false;
            continue;
        }
        let body = tok
            .strip_suffix('N')
            .and_then(|b| b.strip_prefix(['-', '+']).or(Some(b)));
        match body {
            Some(b) if !b.is_empty() && b.bytes().all(|x| x.is_ascii_digit()) => {
                out.push_str(&tok[..tok.len() - 1])
            }
            _ => out.push_str(&tok),
        }
        at_boundary = false;
    }
    out
}

enum Num {
    /// `int` / `frac` are digit values 0-9 (`frac` may be empty).
    Plain {
        neg: bool,
        int: Vec<u8>,
        frac: Vec<u8>,
    },
    Ratio {
        neg: bool,
        p: BigUint,
        q: BigUint,
        /// Decimal digit counts of `p` and `q` (without leading zeros).
        lp: i64,
        lq: i64,
    },
}

fn digits_of(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(s.bytes().map(|b| b - b'0').collect())
}

fn big_of(s: &str) -> Option<(BigUint, i64)> {
    digits_of(s)?;
    let t = s.trim_start_matches('0');
    let n = BigUint::parse_bytes(s.as_bytes(), 10)?;
    Some((n, t.len() as i64))
}

fn parse(s: &str) -> Option<Num> {
    let (neg, rest) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    if let Some((p, q)) = rest.split_once('/') {
        let ((p, lp), (q, lq)) = (big_of(p)?, big_of(q)?);
        if q.is_zero() {
            return None;
        }
        return Some(Num::Ratio { neg, p, q, lp, lq });
    }
    if let Some((i, f)) = rest.split_once('.') {
        return Some(Num::Plain {
            neg,
            int: digits_of(i)?,
            frac: digits_of(f)?,
        });
    }
    // `N` (a bigint suffix) is accepted only at the end of a plain integer.
    let rest = rest.strip_suffix('N').unwrap_or(rest);
    Some(Num::Plain {
        neg,
        int: digits_of(rest)?,
        frac: Vec::new(),
    })
}

fn pow10(n: u64) -> BigUint {
    BigUint::from(10u32).pow(n as u32)
}

struct Quot {
    /// Significant digits of `floor(p / q * 10^s)`, no leading zero (empty = zero).
    digits: Vec<u8>,
    /// Decimal exponent of `digits[0]`.
    exp: i64,
    /// Is the true value more than `digits` (a non-zero remainder)?
    tail: bool,
}

/// `p / q` with at least `want` significant digits (at least the whole integer part with
/// `whole_int`): one scaling and one `div_rem`.
fn quotient(p: &BigUint, q: &BigUint, lp: i64, lq: i64, want: i64, whole_int: bool) -> Quot {
    if p.is_zero() {
        return Quot {
            digits: Vec::new(),
            exp: 0,
            tail: false,
        };
    }
    // p/q lies in [10^(lp-lq-1), 10^(lp-lq+1)); N = p*10^s/q then has more than `want` digits.
    let mut s = want - (lp - lq) + 1;
    if whole_int {
        s = s.max(0);
    }
    let (num, den) = if s >= 0 {
        (p * pow10(s as u64), q.clone())
    } else {
        (p.clone(), q * pow10((-s) as u64))
    };
    let n = &num / &den;
    let rem = &num - &n * &den;
    let text = n.to_string();
    Quot {
        exp: text.len() as i64 - 1 - s,
        digits: text.bytes().map(|b| b - b'0').collect(),
        tail: !rem.is_zero(),
    }
}

fn push_digits(out: &mut String, ds: &[u8]) {
    out.extend(ds.iter().map(|&d| (b'0' + d) as char));
}

/// Decimal view: see the module docs.
pub fn decimal_view(printed: &str) -> String {
    let Some(Num::Ratio { neg, p, q, lp, lq }) = parse(printed) else {
        return String::from(printed);
    };
    let qt = quotient(&p, &q, lp, lq, APPROX_DIGITS as i64 + 1, true);
    if qt.digits.is_empty() {
        return String::from("0");
    }
    // Digits kept: the integer part, then up to APPROX_DIGITS significant digits in all.
    let (int, mut frac): (Vec<u8>, Vec<u8>) = if qt.exp >= 0 {
        let k = qt.exp as usize + 1;
        let f = APPROX_DIGITS.saturating_sub(k);
        (qt.digits[..k].to_vec(), qt.digits[k..k + f].to_vec())
    } else {
        let z = (-qt.exp - 1) as usize;
        let mut f = alloc::vec![0u8; z];
        f.extend_from_slice(&qt.digits[..APPROX_DIGITS]);
        (alloc::vec![0u8], f)
    };
    let kept = if qt.exp >= 0 {
        int.len() + frac.len()
    } else {
        APPROX_DIGITS
    };
    let inexact = qt.tail
        || qt.digits[kept.min(qt.digits.len())..]
            .iter()
            .any(|&d| d != 0);
    if !inexact {
        while frac.last() == Some(&0) {
            frac.pop();
        }
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    push_digits(&mut out, &int);
    if !frac.is_empty() {
        out.push('.');
        push_digits(&mut out, &frac);
    }
    if inexact {
        out.push('…');
    }
    out
}

/// `<mantissa>E<exp>` in at most `RESULT_COLS` columns. `digits` are the true leading digits
/// (starting at a non-zero one, trailing zeros allowed), `tail` says more follows them.
fn sci_format(neg: bool, mut digits: Vec<u8>, mut exp: i64, tail: bool, mark: bool) -> String {
    let fixed = neg as usize + 1 + exp.to_string().len();
    // Digits that fit when `extra` columns are reserved: `n` digits take `n` (+1 for the point).
    let fit = |extra: usize| -> usize {
        let b = RESULT_COLS.saturating_sub(fixed + extra);
        if b <= 1 { 1 } else { b - 1 }
    };
    let dropped = |n: usize, d: &[u8]| tail || d.iter().skip(n).any(|&x| x != 0);
    let mut n = fit(0);
    if mark && dropped(n, &digits) {
        n = fit(1);
    }
    let inexact = dropped(n, &digits);
    let round = digits.get(n).copied().unwrap_or(0) >= 5;
    digits.truncate(n);
    if round {
        // Round half-up on the true digit after the cut; a carry out of the front bumps `exp`.
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.clear();
                digits.push(1);
                exp += 1;
                break;
            }
            i -= 1;
            if digits[i] == 9 {
                digits[i] = 0;
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    push_digits(&mut out, &digits[..1]);
    if digits.len() > 1 {
        out.push('.');
        push_digits(&mut out, &digits[1..]);
    }
    out.push('E');
    out.push_str(&exp.to_string());
    if mark && inexact {
        out.push('…');
    }
    out
}

/// Scientific view: see the module docs.
pub fn scientific_view(printed: &str) -> String {
    match parse(printed) {
        None => String::from(printed),
        Some(Num::Plain { neg, int, frac }) => {
            let lead = int.iter().take_while(|&&d| d == 0).count();
            let int = &int[lead..];
            let (digits, exp): (Vec<u8>, i64) = if !int.is_empty() {
                let mut d = int.to_vec();
                d.extend_from_slice(&frac);
                (d, int.len() as i64 - 1)
            } else {
                let z = frac.iter().take_while(|&&d| d == 0).count();
                if z == frac.len() {
                    return String::from("0");
                }
                (frac[z..].to_vec(), -(z as i64) - 1)
            };
            sci_format(neg, digits, exp, false, false)
        }
        Some(Num::Ratio { neg, p, q, lp, lq }) => {
            // Same significant digits as the decimal view: APPROX_DIGITS, truncated (never
            // rounded), with `…` after the mantissa when more digits follow.
            let qt = quotient(&p, &q, lp, lq, APPROX_DIGITS as i64 + 1, false);
            if qt.digits.is_empty() {
                return String::from("0");
            }
            let n = APPROX_DIGITS.min(qt.digits.len());
            let inexact = qt.tail || qt.digits[n..].iter().any(|&d| d != 0);
            let mut kept = qt.digits[..n].to_vec();
            while kept.len() > 1 && kept.last() == Some(&0) {
                kept.pop();
            }
            let mut out = String::new();
            if neg {
                out.push('-');
            }
            push_digits(&mut out, &kept[..1]);
            if kept.len() > 1 {
                out.push('.');
                push_digits(&mut out, &kept[1..]);
            }
            if inexact {
                out.push('…');
            }
            out.push('E');
            out.push_str(&qt.exp.to_string());
            out
        }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    fn d(s: &str) -> String {
        line2(s, ViewMode::Decimal)
    }
    fn s(s: &str) -> String {
        line2(s, ViewMode::Scientific)
    }
    const FACT: &str = "265252859812191058636308480000000N";

    #[test]
    fn decimal_truncates_never_rounds() {
        assert_eq!(d("1/3"), "0.333333333333…");
        assert_eq!(d("1/4"), "0.25");
        assert_eq!(d("7/4"), "1.75");
        assert_eq!(d("-2/3"), "-0.666666666666…");
        assert_eq!(d("2/3"), "0.666666666666…");
        assert_eq!(d("1/8"), "0.125");
        assert_eq!(d("1/7"), "0.142857142857…");
        assert_eq!(d("22/7"), "3.14285714285…");
        assert_eq!(d("1/300"), "0.00333333333333…");
        assert_eq!(d("1/1000"), "0.001");
        assert_eq!(d("-7/2"), "-3.5");
        assert_eq!(d("5/9"), "0.555555555555…");
        assert_eq!(d("99999999999999/100000000000000"), "0.999999999999…");
        assert_eq!(d("9999999999999/10000000000000"), "0.999999999999…");
        assert_eq!(d("0/5"), "0");
        assert_eq!(d("1000000000000000000001/3"), "333333333333333333333…");
        assert_eq!(d("1000000000000000000000/3"), "333333333333333333333…");
        // Terminating exactly at 12 significant digits: no `…`.
        assert_eq!(d("123456789012/1000"), "123456789.012");
        assert_eq!(d("1234567890123/1000000"), "1234567.89012…");
        // A terminating ratio whose digits are cut still shows `…` (more digits follow).
        assert_eq!(d("10000000000001/10000000000000"), "1.00000000000…");
        assert_eq!(d("1000000000000/1000000000000"), "1");
        // Unchanged: integers, decimals, text, a zero denominator.
        for x in ["42", "-7", "2.49", "0.5", "(1 2)", "1/0"] {
            assert_eq!(d(x), x);
        }
        // A bignum shows without its `N` (§14.6).
        assert_eq!(d(FACT), FACT.trim_end_matches('N'));
        assert_eq!(line2("1/3", ViewMode::Exact), "1/3");
    }

    #[test]
    fn bigint_n_is_hidden_on_every_view() {
        for m in [ViewMode::Exact, ViewMode::Decimal] {
            assert_eq!(line2("12N", m), "12");
            assert_eq!(line2("-12N", m), "-12");
            assert_eq!(line2(FACT, m), "265252859812191058636308480000000");
        }
        assert_eq!(s("12N"), "1.2E1");
        assert_eq!(s(FACT), "2.6525285981219106E32");
    }

    #[test]
    fn strip_bigint_n_edge_cases() {
        let t = strip_bigint_n;
        assert_eq!(t("12N"), "12");
        assert_eq!(t("-12N"), "-12");
        assert_eq!(t("+5N"), "+5");
        assert_eq!(t("[1N 2]"), "[1 2]");
        assert_eq!(t("(1N,2N)"), "(1,2)");
        assert_eq!(t("{:a 1N}"), "{:a 1}");
        assert_eq!(t("[1N [2N]]"), "[1 [2]]");
        // Not number tokens: symbols, keywords, chars, bare N.
        assert_eq!(t("aN"), "aN");
        assert_eq!(t("a1N"), "a1N");
        assert_eq!(t(":5N"), ":5N");
        assert_eq!(t("N"), "N");
        assert_eq!(t("-N"), "-N");
        assert_eq!(t("\\N"), "\\N");
        assert_eq!(t("12N3"), "12N3");
        // Strings keep everything, escapes included.
        assert_eq!(t("\"12N\""), "\"12N\"");
        assert_eq!(t("\"a\\\"12N\" 7N"), "\"a\\\"12N\" 7");
        assert_eq!(t("[\"1N\" 1N]"), "[\"1N\" 1]");
        assert_eq!(t("\\\" 5N"), "\\\" 5");
        // Never lengthens.
        assert_eq!(t(""), "");
    }

    #[test]
    fn scientific_examples() {
        assert_eq!(s("1204400000000000000000000"), "1.2044E24");
        assert_eq!(s("0.005"), "5E-3");
        assert_eq!(s("-450"), "-4.5E2");
        assert_eq!(s("0"), "0");
        assert_eq!(s("0.0"), "0");
        assert_eq!(s("7"), "7E0");
        assert_eq!(s("1000"), "1E3");
        assert_eq!(s("12.5"), "1.25E1");
        assert_eq!(s("0.000123456"), "1.23456E-4");
        assert_eq!(s("-0.5"), "-5E-1");
        assert_eq!(s("1/4"), "2.5E-1");
        assert_eq!(s("1/3"), "3.33333333333…E-1");
        assert_eq!(s("2/3"), "6.66666666666…E-1");
        assert_eq!(s("-2/3"), "-6.66666666666…E-1");
        assert_eq!(s("3/2"), "1.5E0");
        assert_eq!(s("1/1000"), "1E-3");
        assert_eq!(s("(1 2)"), "(1 2)");
        assert_eq!(s("42N"), "4.2E1");
        assert_eq!(s("(1N 2)"), "(1 2)");
        for x in ["1/3", "-2/3", "-1/7", "22/7", "-1/3000000000", FACT] {
            assert!(s(x).chars().count() <= 21, "{x} -> {}", s(x));
        }
    }

    #[test]
    fn scientific_ratio_rounds_on_the_true_digit() {
        // Truncated at 12 digits, never rounded; `…` follows the mantissa when true digits were
        // cut (a non-zero digit after the cut is real data, not a stripped zero).
        assert_eq!(s("10000000000000000000007/10000000000000000000000"), "1…E0");
        assert_eq!(
            s("-10000000000000000000007/10000000000000000000000"),
            "-1…E0"
        );
        assert_eq!(
            s("15000000000000000000007/10000000000000000000000"),
            "1.5…E0"
        );
        assert_eq!(
            s("-15000000000000000000007/10000000000000000000000"),
            "-1.5…E0"
        );
        assert_eq!(
            s("15000000000000000000000/10000000000000000000000"),
            "1.5E0"
        );
        // A ratio close to a power of ten does not carry: it is cut.
        assert_eq!(
            s("99999999999999999999999/100000000000000000000000"),
            "9.99999999999…E-1"
        );
    }

    #[test]
    fn scientific_huge_tiny_and_carries() {
        let huge: String = core::iter::once('1')
            .chain(core::iter::repeat_n('0', 4899))
            .collect();
        assert_eq!(s(&huge), "1E4899");
        let mut nines: String = core::iter::repeat_n('9', 4900).collect();
        assert_eq!(s(&nines), "1E4900");
        nines.insert(0, '-');
        assert_eq!(s(&nines), "-1E4900");
        let tiny = std::format!("0.{}1234", "0".repeat(30));
        assert_eq!(s(&tiny), "1.234E-31");
        assert_eq!(s("99999999999999999999999999"), "1E26");
        assert_eq!(s("-99999999999999999999999999N"), "-1E26");
        assert_eq!(s("1999999999999999999999"), "2E21");
        assert_eq!(s("99999999999999999999999999999.5"), "1E29");
        assert_eq!(s("0.99999999999999999999999999"), "1E0");
        assert_eq!(s("9999999999999995999999999"), "9.999999999999996E24");
        assert_eq!(
            s("1234567890123456789012345678901234567"),
            "1.2345678901234568E36"
        );
        assert_eq!(
            s("1234567890123454999999999999999999999"),
            "1.234567890123455E36"
        );
        assert_eq!(s(FACT), "2.6525285981219106E32");
    }

    #[test]
    fn huge_ratio_is_fast() {
        let p: String = core::iter::once('7')
            .chain(core::iter::repeat_n('3', 4931))
            .collect();
        let q: String = core::iter::once('9')
            .chain(core::iter::repeat_n('1', 2465))
            .collect();
        let r = std::format!("{p}/{q}");
        let t = std::time::Instant::now();
        let a = d(&r);
        let b = s(&r);
        let ms = t.elapsed().as_millis();
        assert!(a.ends_with('…') && b.contains('…'));
        assert!(b.chars().count() <= 21);
        assert!(
            ms < 50,
            "decimal+scientific of 4932/2466 digits took {ms} ms"
        );
        std::eprintln!("views: decimal+scientific of a 4932/2466-digit ratio: {ms} ms");
    }
}
