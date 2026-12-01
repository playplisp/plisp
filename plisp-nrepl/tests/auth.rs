//! LIB1-N3: the gate of CADR-0231 (authentication, epoch, seq, forgetting, read-only, signing, hints).
//!
//! The test builds and MACs messages with its own encoder and the `hmac` crate, so a mistake in the gate's encoder
//! cannot hide behind the same mistake here.
use hmac::{Hmac, Mac};
use plisp_nrepl::auth::{self, Admitted, Gate, PeerFacts};
use plisp_nrepl::bencode::{Dict, Value};
use plisp_nrepl::config::{Auth, Config, Refusal};
use plisp_nrepl::transport::PeerId;
use sha2::Sha256;

const KEY: [u8; 32] = [0x42; 32];
const EPOCH: [u8; 16] = [0x5e; 16];

// ---------------------------------------------------------------- helpers

fn enc_value(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Int(i) => out.extend_from_slice(format!("i{i}e").as_bytes()),
        Value::Bytes(b) => {
            out.extend_from_slice(format!("{}:", b.len()).as_bytes());
            out.extend_from_slice(b);
        }
        Value::List(l) => {
            out.push(b'l');
            for x in l {
                enc_value(x, out);
            }
            out.push(b'e');
        }
        Value::Dict(d) => enc_dict(d, out),
    }
}

fn enc_dict(d: &Dict, out: &mut Vec<u8>) {
    out.push(b'd');
    for (k, v) in d {
        out.extend_from_slice(format!("{}:", k.len()).as_bytes());
        out.extend_from_slice(k);
        enc_value(v, out);
    }
    out.push(b'e');
}

fn mac_of(tag: &[u8], d: &Dict) -> Vec<u8> {
    let mut body = d.clone();
    body.remove(&b"mac"[..]);
    let mut bytes = Vec::new();
    enc_dict(&body, &mut bytes);
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(&KEY).unwrap();
    m.update(tag);
    m.update(&bytes);
    m.finalize().into_bytes().to_vec()
}

fn b(s: &str) -> Value {
    Value::Bytes(s.as_bytes().to_vec())
}

fn put(d: &mut Dict, k: &str, v: Value) {
    d.insert(k.as_bytes().to_vec(), v);
}

fn get<'a>(d: &'a Dict, k: &str) -> Option<&'a Value> {
    d.get(k.as_bytes())
}

/// An unsigned eval request from `client` with `seq` in `epoch`.
fn body(client: &str, seq: i64, epoch: [u8; 16]) -> Dict {
    let mut d = Dict::new();
    put(&mut d, "op", b("eval"));
    put(&mut d, "id", b("m1"));
    put(&mut d, "code", b("(+ 1 2)"));
    put(&mut d, "client", b(client));
    put(&mut d, "epoch", Value::Bytes(epoch.to_vec()));
    put(&mut d, "seq", Value::Int(seq));
    d
}

/// The same, signed with the request tag by the test's own encoder.
fn signed(client: &str, seq: i64, epoch: [u8; 16]) -> Dict {
    let mut d = body(client, seq, epoch);
    let m = mac_of(auth::REQ_TAG, &d);
    put(&mut d, "mac", Value::Bytes(m));
    d
}

fn mac_cfg() -> Config {
    let mut c = Config::new(Auth::Mac { key: KEY });
    c.epoch = EPOCH;
    c
}

fn peer(p: &str) -> PeerId {
    PeerId(p.into())
}

const REMOTE: PeerFacts = PeerFacts {
    loopback: false,
    secure: false,
};

fn status(d: &Dict) -> Vec<String> {
    match get(d, "status") {
        Some(Value::List(l)) => l
            .iter()
            .map(|v| match v {
                Value::Bytes(b) => String::from_utf8(b.clone()).unwrap(),
                other => panic!("status entry {other:?}"),
            })
            .collect(),
        other => panic!("status {other:?}"),
    }
}

fn no_session(_: &str) -> bool {
    false
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

// ---------------------------------------------------------------- HMAC-SHA256 (RFC 4231)

#[test]
fn hmac_sha256_meets_the_rfc_4231_vectors() {
    let aa131 = vec![0xaa; 131];
    let key4: Vec<u8> = (1..=25).collect();
    let cases: [(&[u8], &[u8], &str); 6] = [
        (
            &[0x0b; 20],
            b"Hi There",
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ),
        (
            b"Jefe",
            b"what do ya want for nothing?",
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        ),
        (
            &[0xaa; 20],
            &[0xdd; 50],
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe",
        ),
        (
            &key4,
            &[0xcd; 50],
            "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b",
        ),
        (
            &aa131,
            b"Test Using Larger Than Block-Size Key - Hash Key First",
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
        ),
        (
            &aa131,
            b"This is a test using a larger than block-size key and a larger than block-size data. \
The key needs to be hashed before being used by the HMAC algorithm.",
            "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2",
        ),
    ];
    for (i, (key, data, want)) in cases.iter().enumerate() {
        assert_eq!(
            auth::hmac_sha256(key, &[data]).to_vec(),
            hex(want),
            "case {i}"
        );
        // Split input gives the same MAC (the gate feeds tag and body in pieces).
        let (a, z) = data.split_at(data.len() / 2);
        assert_eq!(
            auth::hmac_sha256(key, &[a, z]).to_vec(),
            hex(want),
            "case {i} split"
        );
    }
}

// ---------------------------------------------------------------- Auth::Mac

#[test]
fn a_good_mac_is_admitted_with_its_signed_client_and_seq() {
    let g = Gate::new();
    let got = g.authenticate(
        &mac_cfg(),
        &peer("tcp:1"),
        &signed("bridge", 7, EPOCH),
        REMOTE,
    );
    assert_eq!(
        got,
        Ok(Admitted {
            client: "bridge".into(),
            seq: Some(7)
        })
    );
}

#[test]
fn sign_request_matches_an_independent_mac() {
    let mut d = body("bridge", 7, EPOCH);
    auth::sign_request(&KEY, &mut d);
    assert_eq!(
        get(&d, "mac"),
        Some(&Value::Bytes(mac_of(auth::REQ_TAG, &d)))
    );
    assert_eq!(d, signed("bridge", 7, EPOCH));
}

#[test]
fn a_wrong_mac_is_refused_silently() {
    let g = Gate::new();
    let mut d = signed("bridge", 7, EPOCH);
    if let Some(Value::Bytes(m)) = d.get_mut(&b"mac"[..]) {
        m[0] ^= 1;
    }
    let r = g.authenticate(&mac_cfg(), &peer("p"), &d, REMOTE);
    assert_eq!(r, Err(Refusal::BadMac));
    assert!(!Refusal::BadMac.answered());
}

#[test]
fn a_mac_of_the_wrong_length_or_type_is_refused() {
    let g = Gate::new();
    for bad in [
        Value::Bytes(vec![0; 31]),
        Value::Bytes(vec![]),
        Value::Int(3),
    ] {
        let mut d = signed("bridge", 7, EPOCH);
        put(&mut d, "mac", bad.clone());
        assert_eq!(
            g.authenticate(&mac_cfg(), &peer("p"), &d, REMOTE),
            Err(Refusal::BadMac),
            "{bad:?}"
        );
    }
}

#[test]
fn a_changed_body_breaks_the_mac() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let changes: [(&str, Value); 5] = [
        ("code", b("(launch-missiles)")),
        ("client", b("other")),
        ("seq", Value::Int(8)),
        ("session", b("s1")),
        ("epoch", Value::Bytes([0x5f; 16].to_vec())),
    ];
    for (k, v) in changes {
        let mut d = signed("bridge", 7, EPOCH);
        put(&mut d, k, v);
        assert_eq!(
            g.authenticate(&cfg, &peer("p"), &d, REMOTE),
            Err(Refusal::BadMac),
            "{k}"
        );
    }
    // A key that is not ours.
    let mut d = body("bridge", 7, EPOCH);
    auth::sign_request(&[0x43; 32], &mut d);
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &d, REMOTE),
        Err(Refusal::BadMac)
    );
}

#[test]
fn a_missing_auth_field_is_refused() {
    let g = Gate::new();
    let cfg = mac_cfg();
    for k in ["mac", "client", "epoch", "seq"] {
        let mut d = signed("bridge", 7, EPOCH);
        d.remove(k.as_bytes());
        assert_eq!(
            g.authenticate(&cfg, &peer("p"), &d, REMOTE),
            Err(Refusal::MissingAuth),
            "{k}"
        );
    }
    // Present but unusable: a non-text client, a short epoch, a text seq (MAC'd correctly, so only the shape fails).
    let shapes: [(&str, Value); 3] = [
        ("client", Value::Bytes(vec![0xff, 0xfe])),
        ("epoch", Value::Bytes(vec![1; 15])),
        ("seq", b("7")),
    ];
    for (k, v) in shapes {
        let mut d = body("bridge", 7, EPOCH);
        put(&mut d, k, v);
        auth::sign_request(&KEY, &mut d);
        assert_eq!(
            g.authenticate(&cfg, &peer("p"), &d, REMOTE),
            Err(Refusal::MissingAuth),
            "{k}"
        );
    }
}

#[test]
fn a_reply_mac_never_passes_as_a_request() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let req = Admitted {
        client: "bridge".into(),
        seq: Some(7),
    };
    // A reply that carries every field a request needs, signed by the server.
    let mut reply = body("bridge", 7, EPOCH);
    g.sign(&cfg, &req, &mut reply);
    assert!(auth::verify_reply(&KEY, &reply));
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &reply, REMOTE),
        Err(Refusal::BadMac)
    );
    // And a request never passes as a reply.
    assert!(!auth::verify_reply(&KEY, &signed("bridge", 7, EPOCH)));
}

#[test]
fn a_wrong_epoch_gets_a_signed_hint_with_the_current_epoch() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let d = signed("bridge", 1, [0; 16]);
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &d, REMOTE),
        Err(Refusal::WrongEpoch)
    );
    let h = g.hint(&cfg, &d, Refusal::WrongEpoch);
    assert!(auth::verify_reply(&KEY, &h));
    assert_eq!(get(&h, "id"), Some(&b("m1")));
    assert!(status(&h).contains(&"wrong-epoch".to_string()));
    assert_eq!(get(&h, "epoch"), Some(&Value::Bytes(EPOCH.to_vec())));
    assert_eq!(get(&h, "client"), Some(&b("bridge")));
    assert_eq!(get(&h, "seq"), Some(&Value::Int(1)));
    assert_eq!(get(&h, "seq-floor"), None);
    // The client learns the epoch from the hint and is then admitted.
    let e = match get(&h, "epoch") {
        Some(Value::Bytes(e)) => <[u8; 16]>::try_from(e.as_slice()).unwrap(),
        other => panic!("{other:?}"),
    };
    assert!(
        g.authenticate(&cfg, &peer("p"), &signed("bridge", 2, e), REMOTE)
            .is_ok()
    );
}

#[test]
fn a_client_id_longer_than_the_cap_is_refused() {
    let g = Gate::new();
    let at_cap = "c".repeat(auth::MAX_CLIENT_LEN);
    assert!(
        g.authenticate(&mac_cfg(), &peer("p"), &signed(&at_cap, 1, EPOCH), REMOTE)
            .is_ok()
    );
    let over = "c".repeat(auth::MAX_CLIENT_LEN + 1);
    assert_eq!(
        g.authenticate(&mac_cfg(), &peer("p"), &signed(&over, 1, EPOCH), REMOTE),
        Err(Refusal::MissingAuth)
    );
}

#[test]
fn a_hint_echoes_only_a_scalar_id() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let mut d = body("bridge", 1, [0; 16]);
    put(&mut d, "id", Value::List(vec![b("big"); 100]));
    let h = g.hint(&cfg, &d, Refusal::WrongEpoch);
    assert_eq!(get(&h, "id"), None);
    assert!(auth::verify_reply(&KEY, &h));
}

#[test]
fn a_bad_mac_in_a_wrong_epoch_is_silent_not_a_hint() {
    let g = Gate::new();
    let mut d = signed("bridge", 1, [0; 16]);
    put(&mut d, "code", b("changed"));
    assert_eq!(
        g.authenticate(&mac_cfg(), &peer("p"), &d, REMOTE),
        Err(Refusal::BadMac)
    );
}

#[test]
fn authenticate_ignores_the_peer_facts_under_mac() {
    let g = Gate::new();
    let facts = PeerFacts {
        loopback: true,
        secure: true,
    };
    let mut d = signed("bridge", 1, EPOCH);
    d.remove(&b"mac"[..]);
    assert_eq!(
        g.authenticate(&mac_cfg(), &peer("p"), &d, facts),
        Err(Refusal::MissingAuth)
    );
}

// ---------------------------------------------------------------- seq

#[test]
fn a_replayed_seq_is_refused() {
    let mut g = Gate::new();
    let cfg = mac_cfg();
    assert_eq!(g.check_seq(&cfg, "c", 1, 10, &no_session), Ok(()));
    assert_eq!(
        g.check_seq(&cfg, "c", 1, 11, &no_session),
        Err(Refusal::Replay)
    );
    assert_eq!(g.check_seq(&cfg, "c", 2, 12, &no_session), Ok(()));
    assert_eq!(
        g.check_seq(&cfg, "c", 1, 13, &no_session),
        Err(Refusal::Replay)
    );
    assert_eq!(g.check_seq(&cfg, "c", 5, 14, &no_session), Ok(()));
    assert_eq!(g.seq_floor("c"), 5);
    // Each client has its own counter.
    assert_eq!(g.check_seq(&cfg, "d", 1, 15, &no_session), Ok(()));
}

#[test]
fn seq_must_be_in_one_to_two_to_the_53() {
    let mut g = Gate::new();
    let cfg = mac_cfg();
    for s in [0, -1, i64::MIN, Config::MAX_SEQ + 1, i64::MAX] {
        assert_eq!(
            g.check_seq(&cfg, "c", s, 1, &no_session),
            Err(Refusal::Replay),
            "{s}"
        );
    }
    assert_eq!(
        g.check_seq(&cfg, "c", Config::MAX_SEQ, 1, &no_session),
        Ok(())
    );
    assert_eq!(g.seq_floor("c"), Config::MAX_SEQ);
}

#[test]
fn a_lost_counter_recovers_from_the_seq_low_hint() {
    let mut g = Gate::new();
    let cfg = mac_cfg();
    assert_eq!(g.check_seq(&cfg, "bridge", 40, 1, &no_session), Ok(()));
    // The bridge restarted and counts from 1 again.
    let d = signed("bridge", 1, EPOCH);
    let a = g.authenticate(&cfg, &peer("p"), &d, REMOTE).unwrap();
    assert_eq!(
        g.check_seq(&cfg, &a.client, a.seq.unwrap(), 2, &no_session),
        Err(Refusal::Replay)
    );
    let h = g.hint(&cfg, &d, Refusal::Replay);
    assert!(auth::verify_reply(&KEY, &h));
    assert!(status(&h).contains(&"seq-low".to_string()));
    assert_eq!(get(&h, "seq-floor"), Some(&Value::Int(40)));
    assert_eq!(get(&h, "epoch"), Some(&Value::Bytes(EPOCH.to_vec())));
    assert_eq!(get(&h, "seq"), Some(&Value::Int(1)));
    assert_eq!(get(&h, "client"), Some(&b("bridge")));
    assert_eq!(get(&h, "id"), Some(&b("m1")));
    // It takes the floor and goes on.
    assert_eq!(g.check_seq(&cfg, "bridge", 41, 3, &no_session), Ok(()));
}

#[test]
fn a_forgotten_client_raises_the_floor() {
    let mut g = Gate::new();
    let mut cfg = mac_cfg();
    cfg.max_clients = 2;
    assert_eq!(g.check_seq(&cfg, "a", 50, 1, &no_session), Ok(()));
    assert_eq!(g.check_seq(&cfg, "b", 5, 2, &no_session), Ok(()));
    // A third client: "a" is the least recently used, so it is forgotten and the floor rises to 50.
    assert_eq!(g.check_seq(&cfg, "c", 1, 3, &no_session), Ok(()));
    assert_eq!(g.seq_floor("a"), 50);
    assert_eq!(g.seq_floor("zzz"), 50);
    // "a"'s old messages stay refused.
    assert_eq!(
        g.check_seq(&cfg, "a", 50, 4, &no_session),
        Err(Refusal::Replay)
    );
    assert_eq!(
        g.check_seq(&cfg, "a", 3, 4, &no_session),
        Err(Refusal::Replay)
    );
    // "b" and "c" are still known by their own counters.
    assert_eq!(g.seq_floor("b"), 5);
    assert_eq!(g.seq_floor("c"), 1);
    // Above the floor, "a" comes back (forgetting "b", the LRU now).
    assert_eq!(g.check_seq(&cfg, "a", 51, 5, &no_session), Ok(()));
    assert_eq!(g.seq_floor("b"), 50); // "b" forgotten (last 5): the floor stays 50
    assert_eq!(
        g.check_seq(&cfg, "b", 5, 6, &no_session),
        Err(Refusal::Replay)
    );
}

#[test]
fn the_lru_client_with_a_session_is_kept() {
    let mut g = Gate::new();
    let mut cfg = mac_cfg();
    cfg.max_clients = 2;
    let a_has = |c: &str| c == "a";
    assert_eq!(g.check_seq(&cfg, "a", 9, 1, &a_has), Ok(()));
    assert_eq!(g.check_seq(&cfg, "b", 3, 2, &a_has), Ok(()));
    assert_eq!(g.check_seq(&cfg, "c", 1, 3, &a_has), Ok(()));
    // "b" went, not "a".
    assert_eq!(g.seq_floor("a"), 9);
    assert_eq!(g.seq_floor("b"), 3);
    assert_eq!(g.check_seq(&cfg, "a", 10, 4, &a_has), Ok(()));
}

#[test]
fn too_many_clients_when_every_client_has_a_session() {
    let mut g = Gate::new();
    let mut cfg = mac_cfg();
    cfg.max_clients = 2;
    let all = |_: &str| true;
    assert_eq!(g.check_seq(&cfg, "a", 1, 1, &all), Ok(()));
    assert_eq!(g.check_seq(&cfg, "b", 1, 2, &all), Ok(()));
    assert_eq!(
        g.check_seq(&cfg, "c", 1, 3, &all),
        Err(Refusal::TooManyClients)
    );
    // Nothing changed: no floor raised, the known clients go on.
    assert_eq!(g.seq_floor("c"), 0);
    assert_eq!(g.check_seq(&cfg, "a", 2, 4, &all), Ok(()));
    // A replay from a new client is a Replay, not TooManyClients (the seq is checked first).
    assert_eq!(g.check_seq(&cfg, "c", 0, 5, &all), Err(Refusal::Replay));
}

#[test]
fn forget_idle_drops_idle_clients_without_a_session() {
    let mut g = Gate::new();
    let mut cfg = mac_cfg();
    cfg.idle_ms = 1000;
    let s_has = |c: &str| c == "s";
    assert_eq!(g.check_seq(&cfg, "idle", 30, 0, &s_has), Ok(()));
    assert_eq!(g.check_seq(&cfg, "s", 70, 0, &s_has), Ok(()));
    assert_eq!(g.check_seq(&cfg, "fresh", 20, 900, &s_has), Ok(()));
    g.forget_idle(&cfg, 999, &s_has);
    assert_eq!(g.seq_floor("idle"), 30); // still known (999 ms idle)
    assert_eq!(g.seq_floor("nobody"), 0);
    g.forget_idle(&cfg, 1000, &s_has);
    // "idle" went and raised the floor; "s" has a session; "fresh" is recent.
    assert_eq!(g.seq_floor("nobody"), 30);
    assert_eq!(g.seq_floor("s"), 70);
    assert_eq!(g.seq_floor("fresh"), 20);
    assert_eq!(
        g.check_seq(&cfg, "idle", 30, 1001, &s_has),
        Err(Refusal::Replay)
    );
    assert_eq!(g.check_seq(&cfg, "idle", 31, 1001, &s_has), Ok(()));
    // A clock that went back does not forget anyone.
    g.forget_idle(&cfg, 0, &|_: &str| false);
    assert_eq!(g.seq_floor("fresh"), 20);
}

#[test]
fn reset_forgets_every_client_and_the_floor() {
    let mut g = Gate::new();
    let mut cfg = mac_cfg();
    cfg.max_clients = 1;
    assert_eq!(g.check_seq(&cfg, "a", 90, 1, &no_session), Ok(()));
    assert_eq!(g.check_seq(&cfg, "b", 1, 2, &no_session), Ok(()));
    assert_eq!(g.seq_floor("x"), 90);
    g.reset();
    assert_eq!(g.seq_floor("a"), 0);
    assert_eq!(g.seq_floor("x"), 0);
    assert_eq!(g.check_seq(&cfg, "a", 1, 3, &no_session), Ok(()));
}

// ---------------------------------------------------------------- Auth::Token

fn token_msg(tok: &[u8]) -> Dict {
    let mut d = Dict::new();
    put(&mut d, "op", b("describe"));
    put(&mut d, "id", b("1"));
    put(&mut d, "token", Value::Bytes(tok.to_vec()));
    put(&mut d, "client", b("spoofed"));
    d
}

#[test]
fn a_token_is_admitted_only_on_a_secure_peer() {
    let g = Gate::new();
    let cfg = Config::new(Auth::Token {
        token: b"correct horse".to_vec(),
    });
    let secure = PeerFacts {
        loopback: false,
        secure: true,
    };
    let loop_only = PeerFacts {
        loopback: true,
        secure: false,
    };
    // Secure peer, right token: the client is the peer, never the `client` field.
    assert_eq!(
        g.authenticate(&cfg, &peer("tls:9"), &token_msg(b"correct horse"), secure),
        Ok(Admitted {
            client: "tls:9".into(),
            seq: None
        })
    );
    // Insecure peer: refused even with the right token (loopback is not secure).
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &token_msg(b"correct horse"), REMOTE),
        Err(Refusal::NotSecure)
    );
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &token_msg(b"correct horse"), loop_only),
        Err(Refusal::NotSecure)
    );
    // Wrong token, a prefix, a longer one, an empty one.
    for t in [&b"wrong horse"[..], b"correct", b"correct horse!", b""] {
        assert_eq!(
            g.authenticate(&cfg, &peer("p"), &token_msg(t), secure),
            Err(Refusal::BadToken),
            "{t:?}"
        );
    }
    // No token, or a token that is not a byte string.
    let mut d = token_msg(b"x");
    d.remove(&b"token"[..]);
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &d, secure),
        Err(Refusal::MissingAuth)
    );
    put(&mut d, "token", Value::Int(1));
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &d, secure),
        Err(Refusal::MissingAuth)
    );
}

// ---------------------------------------------------------------- Auth::Loopback

#[test]
fn loopback_is_admitted_only_from_this_machine() {
    let g = Gate::new();
    let cfg = Config::new(Auth::Loopback);
    let local = PeerFacts {
        loopback: true,
        secure: false,
    };
    let mut d = Dict::new();
    put(&mut d, "op", b("describe"));
    put(&mut d, "client", b("spoofed"));
    assert_eq!(
        g.authenticate(&cfg, &peer("127.0.0.1:5555"), &d, local),
        Ok(Admitted {
            client: "127.0.0.1:5555".into(),
            seq: None
        })
    );
    assert_eq!(
        g.authenticate(&cfg, &peer("10.0.0.9:5555"), &d, REMOTE),
        Err(Refusal::NotLoopback)
    );
    // Secure is not loopback.
    let secure = PeerFacts {
        loopback: false,
        secure: true,
    };
    assert_eq!(
        g.authenticate(&cfg, &peer("x"), &d, secure),
        Err(Refusal::NotLoopback)
    );
}

#[test]
fn sign_and_hint_do_nothing_outside_mac() {
    let g = Gate::new();
    for cfg in [
        Config::new(Auth::Loopback),
        Config::new(Auth::Token {
            token: b"t".to_vec(),
        }),
    ] {
        let req = Admitted {
            client: "p".into(),
            seq: None,
        };
        let mut r = Dict::new();
        put(&mut r, "value", b("3"));
        let before = r.clone();
        g.sign(&cfg, &req, &mut r);
        assert_eq!(r, before);
        assert!(g.hint(&cfg, &token_msg(b"t"), Refusal::Replay).is_empty());
    }
}

// ---------------------------------------------------------------- signing replies

#[test]
fn a_signed_reply_carries_epoch_client_seq_and_a_reply_mac() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let req = Admitted {
        client: "bridge".into(),
        seq: Some(12),
    };
    let mut r = Dict::new();
    put(&mut r, "id", b("m1"));
    put(&mut r, "value", b("3"));
    // A reply that already holds a stray `mac`, `client` or `seq` gets the right ones.
    put(&mut r, "mac", Value::Bytes(vec![0; 32]));
    put(&mut r, "client", b("someone-else"));
    put(&mut r, "seq", Value::Int(1));
    g.sign(&cfg, &req, &mut r);
    assert_eq!(get(&r, "epoch"), Some(&Value::Bytes(EPOCH.to_vec())));
    assert_eq!(get(&r, "client"), Some(&b("bridge")));
    assert_eq!(get(&r, "seq"), Some(&Value::Int(12)));
    assert_eq!(
        get(&r, "mac"),
        Some(&Value::Bytes(mac_of(auth::REP_TAG, &r)))
    );
    assert!(auth::verify_reply(&KEY, &r));
    // Any change is caught.
    let mut t = r.clone();
    put(&mut t, "value", b("4"));
    assert!(!auth::verify_reply(&KEY, &t));
    let mut t = r.clone();
    put(&mut t, "seq", Value::Int(13));
    assert!(!auth::verify_reply(&KEY, &t));
    let mut t = r.clone();
    t.remove(&b"mac"[..]);
    assert!(!auth::verify_reply(&KEY, &t));
    assert!(!auth::verify_reply(&[0; 32], &r));
}

#[test]
fn nested_values_are_covered_by_the_mac() {
    // Lists and dicts inside a message (status lists, nested data) are part of the MAC input.
    let g = Gate::new();
    let cfg = mac_cfg();
    let mut d = body("bridge", 3, EPOCH);
    let mut inner = Dict::new();
    put(&mut inner, "k", Value::List(vec![Value::Int(-5), b("x")]));
    put(&mut d, "nested", Value::Dict(inner));
    let m = mac_of(auth::REQ_TAG, &d);
    put(&mut d, "mac", Value::Bytes(m));
    assert!(g.authenticate(&cfg, &peer("p"), &d, REMOTE).is_ok());
    if let Some(Value::Dict(inner)) = d.get_mut(&b"nested"[..]) {
        put(inner, "k", Value::List(vec![Value::Int(-6), b("x")]));
    }
    assert_eq!(
        g.authenticate(&cfg, &peer("p"), &d, REMOTE),
        Err(Refusal::BadMac)
    );
}

// ---------------------------------------------------------------- read-only

#[test]
fn read_only_allows_lookups_session_ops_and_allowlisted_code() {
    let g = Gate::new();
    let mut cfg = mac_cfg();
    // Off: anything goes.
    assert_eq!(g.allow_op(&cfg, "eval", Some("(boom)")), Ok(()));
    assert_eq!(g.allow_op(&cfg, "stdin", None), Ok(()));
    cfg.read_only = true;
    cfg.allowlist = vec!["(status)".into(), "(battery)".into()];
    for op in [
        "describe",
        "lookup",
        "completions",
        "ls-sessions",
        "clone",
        "close",
        "interrupt",
    ] {
        assert_eq!(g.allow_op(&cfg, op, None), Ok(()), "{op}");
    }
    assert_eq!(g.allow_op(&cfg, "eval", Some("(status)")), Ok(()));
    assert_eq!(g.allow_op(&cfg, "load-file", Some("(battery)")), Ok(()));
    for (op, code) in [
        ("eval", Some("(boom)")),
        ("eval", Some("(status) ")),
        ("eval", Some(" (status)")),
        ("eval", Some("(STATUS)")),
        ("eval", None),
        ("load-file", Some("(boom)")),
        ("load-file", None),
        ("stdin", None),
        ("add-middleware", None),
        ("", None),
    ] {
        assert_eq!(
            g.allow_op(&cfg, op, code),
            Err(Refusal::ReadOnly),
            "{op} {code:?}"
        );
    }
    // An empty allowlist allows no eval at all.
    cfg.allowlist.clear();
    assert_eq!(g.allow_op(&cfg, "eval", Some("")), Err(Refusal::ReadOnly));
}

// ---------------------------------------------------------------- cost

/// The cost of one MAC check. Run with
/// `cargo test -p plisp-nrepl --release --test auth -- --ignored --nocapture mac_cost`.
#[test]
#[ignore]
fn mac_cost() {
    let g = Gate::new();
    let cfg = mac_cfg();
    let d = signed("bridge", 7, EPOCH);
    let n = 20_000;
    let t = std::time::Instant::now();
    for _ in 0..n {
        assert!(g.authenticate(&cfg, &peer("p"), &d, REMOTE).is_ok());
    }
    let per = t.elapsed() / n;
    println!("one MAC check on a {}-byte request: {per:?}", {
        let mut v = Vec::new();
        enc_dict(&d, &mut v);
        v.len()
    });
}
