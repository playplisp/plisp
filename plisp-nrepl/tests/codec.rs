//! LIB1-N1: the strict bencode codec and the redelivery ring (`docs/plans/lib1-nrepl.md`).
use plisp_nrepl::PeerId;
use plisp_nrepl::bencode::{self, DecodeError, Dict, MAX_DEPTH, Value};
use plisp_nrepl::dedupe::Dedupe;
use proptest::prelude::*;

fn b(s: &str) -> Value {
    Value::Bytes(s.as_bytes().to_vec())
}

fn dict(pairs: &[(&str, Value)]) -> Dict {
    pairs
        .iter()
        .map(|(k, v)| (k.as_bytes().to_vec(), v.clone()))
        .collect()
}

fn err(s: &[u8]) -> DecodeError {
    bencode::decode(s).expect_err(core::str::from_utf8(s).unwrap_or("<bytes>"))
}

// ---- round trips ---------------------------------------------------------------------------------------------

#[test]
fn a_typical_request_round_trips() {
    let msg = dict(&[
        ("op", b("eval")),
        ("code", b("(+ 1 2)")),
        ("id", b("7")),
        ("seq", Value::Int(42)),
        ("neg", Value::Int(-5)),
        ("zero", Value::Int(0)),
        (
            "list",
            Value::List(vec![b("a"), Value::Int(1), Value::List(vec![])]),
        ),
        ("nested", Value::Dict(dict(&[("k", b(""))]))),
    ]);
    let wire = bencode::encode(&msg);
    assert_eq!(bencode::decode(&wire), Ok(msg.clone()));
    assert_eq!(bencode::text(&msg, "op"), Some("eval"));
    assert_eq!(bencode::int(&msg, "seq"), Some(42));
    assert_eq!(bencode::text(&msg, "seq"), None);
    assert_eq!(bencode::int(&msg, "op"), None);
    assert_eq!(bencode::text(&msg, "absent"), None);
}

#[test]
fn the_encoding_is_canonical_and_matches_bep3() {
    let msg = dict(&[("op", b("clone")), ("id", b("1")), ("seq", Value::Int(-12))]);
    // Keys come out sorted by raw bytes, whatever order they were built in.
    assert_eq!(bencode::encode(&msg), b"d2:id1:12:op5:clone3:seqi-12ee");
    assert_eq!(bencode::encode(&Dict::new()), b"de");
    let mut out = Vec::new();
    bencode::encode_value(&Value::Int(i64::MIN), &mut out);
    assert_eq!(out, b"i-9223372036854775808e");
}

#[test]
fn integer_and_length_limits_round_trip() {
    for i in [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX] {
        let msg = dict(&[("n", Value::Int(i))]);
        assert_eq!(bencode::decode(&bencode::encode(&msg)), Ok(msg), "{i}");
    }
    let bin = Value::Bytes((0u8..=255).collect());
    let msg = dict(&[("bin", bin)]);
    assert_eq!(bencode::decode(&bencode::encode(&msg)), Ok(msg));
}

#[test]
fn text_refuses_invalid_utf8() {
    let msg = dict(&[("bad", Value::Bytes(vec![0xff, 0xfe]))]);
    assert_eq!(bencode::text(&msg, "bad"), None);
}

// ---- refusals ------------------------------------------------------------------------------------------------

#[test]
fn only_one_whole_dict_is_a_message() {
    assert_eq!(err(b""), DecodeError::Truncated);
    assert_eq!(err(b"d"), DecodeError::Truncated);
    assert_eq!(err(b"d2:op"), DecodeError::Truncated);
    assert_eq!(err(b"dee"), DecodeError::Trailing);
    assert_eq!(err(b"de "), DecodeError::Trailing);
    assert_eq!(err(b"i1e"), DecodeError::NotADict);
    assert_eq!(err(b"le"), DecodeError::NotADict);
    assert_eq!(err(b"2:op"), DecodeError::NotADict);
    assert_eq!(err(b"x"), DecodeError::BadByte);
    assert_eq!(err(b"d1:ax"), DecodeError::BadByte);
}

#[test]
fn keys_must_be_sorted_and_unique_strings() {
    assert_eq!(err(b"d1:bi1e1:ai2ee"), DecodeError::KeyOrder);
    assert_eq!(err(b"d1:ai1e1:ai2ee"), DecodeError::KeyOrder);
    // A shorter key that is a prefix sorts first.
    assert!(bencode::decode(b"d1:ai1e2:aai2ee").is_ok());
    assert_eq!(err(b"d2:aai1e1:ai2ee"), DecodeError::KeyOrder);
    assert_eq!(err(b"di1ei2ee"), DecodeError::BadByte);
    assert_eq!(err(b"dl1:ae1:be"), DecodeError::BadByte);
}

#[test]
fn the_lenient_decoder_takes_any_key_order_but_never_a_key_twice() {
    // CIDER's elisp encoder writes keys in insertion order.
    let cider = b"d2:op4:eval4:code7:(+ 1 2)2:id1:5e";
    assert_eq!(bencode::decode(cider), Err(DecodeError::KeyOrder));
    let m = bencode::decode_lenient(cider).unwrap();
    assert_eq!(bencode::text(&m, "code"), Some("(+ 1 2)"));
    assert_eq!(bencode::text(&m, "id"), Some("5"));
    // Nested dicts too.
    assert!(bencode::decode_lenient(b"d1:ad1:bi1e1:ai2eee").is_ok());
    assert_eq!(
        bencode::decode_lenient(b"d1:ai1e1:bi1e1:ai2ee"),
        Err(DecodeError::KeyOrder)
    );
    // Every other rule stays.
    assert_eq!(
        bencode::decode_lenient(b"d1:ai01ee"),
        Err(DecodeError::BadNumber)
    );
    assert_eq!(bencode::decode_lenient(b"dee"), Err(DecodeError::Trailing));
    assert_eq!(bencode::decode_lenient(b"le"), Err(DecodeError::NotADict));
}

#[test]
fn numbers_have_one_spelling() {
    assert_eq!(err(b"d1:ai01ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai-0ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai-01ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:aiee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai-ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai+1ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai1.5ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai9223372036854775808ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:ai-9223372036854775809ee"), DecodeError::BadNumber);
    assert_eq!(
        err(b"d1:ai99999999999999999999999ee"),
        DecodeError::BadNumber
    );
    assert_eq!(err(b"d01:ai1ee"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:a01:xe"), DecodeError::BadNumber);
    // A value that starts with `:` or `-` starts no value at all.
    assert_eq!(err(b"d1:a:xe"), DecodeError::BadByte);
    assert_eq!(err(b"d1:a-1:xe"), DecodeError::BadByte);
}

#[test]
fn a_length_past_the_end_is_truncated_not_a_panic() {
    assert_eq!(err(b"d1:a5:abce"), DecodeError::Truncated);
    assert_eq!(err(b"d1:a1000000:xe"), DecodeError::Truncated);
    // A length so large that the end overflows is a bad number, never an overflow or a panic.
    assert_eq!(err(b"d1:a18446744073709551615:xe"), DecodeError::BadNumber);
    assert_eq!(err(b"d1:a99999999999999999999:xe"), DecodeError::BadNumber);
}

#[test]
fn nesting_stops_at_max_depth() {
    fn nested(n: usize) -> Vec<u8> {
        // The top dict is depth 1; each `l` adds one.
        let mut s = b"d1:a".to_vec();
        s.extend(std::iter::repeat_n(b'l', n));
        s.extend(std::iter::repeat_n(b'e', n));
        s.push(b'e');
        s
    }
    assert!(bencode::decode(&nested(MAX_DEPTH - 1)).is_ok());
    assert_eq!(err(&nested(MAX_DEPTH)), DecodeError::TooDeep);
    assert_eq!(err(&nested(10_000)), DecodeError::TooDeep);
}

// ---- property: decode is the inverse of encode ----------------------------------------------------------------

fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        any::<i64>().prop_map(Value::Int),
        proptest::collection::vec(any::<u8>(), 0..12).prop_map(Value::Bytes),
    ];
    leaf.prop_recursive(6, 48, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6).prop_map(Value::List),
            proptest::collection::btree_map(
                proptest::collection::vec(any::<u8>(), 0..6),
                inner,
                0..6
            )
            .prop_map(Value::Dict),
        ]
    })
}

fn message() -> impl Strategy<Value = Dict> {
    proptest::collection::btree_map(proptest::collection::vec(any::<u8>(), 0..8), value(), 0..8)
}

proptest! {
    #[test]
    fn decode_of_encode_is_the_identity(msg in message()) {
        let wire = bencode::encode(&msg);
        prop_assert_eq!(bencode::decode(&wire), Ok(msg.clone()));
        // Canonical: encoding the decoded message gives the same bytes.
        prop_assert_eq!(bencode::encode(&bencode::decode(&wire).unwrap()), wire);
    }

    #[test]
    fn decode_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = bencode::decode(&bytes);
    }

    #[test]
    fn a_cut_message_never_decodes(msg in message(), cut in 1usize..8) {
        let wire = bencode::encode(&msg);
        let cut = cut.min(wire.len());
        prop_assert!(bencode::decode(&wire[..wire.len() - cut]).is_err());
    }
}

// ---- the redelivery ring -------------------------------------------------------------------------------------

fn peer(p: &str) -> PeerId {
    PeerId(p.into())
}

#[test]
fn a_redelivery_gets_the_first_replies_and_the_first_peer() {
    let mut r = Dedupe::new(4);
    assert!(r.is_empty());
    r.put(
        "alice",
        b"1",
        &peer("tcp:1"),
        vec![b"r1".to_vec(), b"r2".to_vec()],
    );
    let (p, replies) = r.get("alice", b"1").unwrap();
    assert_eq!(p, &peer("tcp:1"));
    assert_eq!(replies, [b"r1".to_vec(), b"r2".to_vec()]);
    // A copy from another peer never changes where the stored replies go.
    r.put("alice", b"1", &peer("attacker"), vec![b"x".to_vec()]);
    assert_eq!(r.get("alice", b"1").unwrap().0, &peer("tcp:1"));
    assert_eq!(r.len(), 1);
}

#[test]
fn the_ring_keys_on_client_and_id_together() {
    let mut r = Dedupe::new(4);
    r.put("alice", b"1", &peer("a"), vec![]);
    assert!(r.get("bob", b"1").is_none());
    assert!(r.get("alice", b"2").is_none());
    assert!(r.get("alice", b"1").is_some());
}

#[test]
fn the_oldest_entry_goes_first() {
    let mut r = Dedupe::new(3);
    for i in 0..5u8 {
        r.put("c", &[i], &peer("p"), vec![vec![i]]);
    }
    assert_eq!(r.len(), 3);
    assert!(r.get("c", &[0]).is_none() && r.get("c", &[1]).is_none());
    for i in 2..5u8 {
        assert_eq!(r.get("c", &[i]).unwrap().1, [vec![i]]);
    }
}

#[test]
fn a_ring_of_zero_keeps_nothing() {
    let mut r = Dedupe::new(0);
    r.put("c", b"1", &peer("p"), vec![b"r".to_vec()]);
    assert!(r.is_empty() && r.get("c", b"1").is_none());
}
