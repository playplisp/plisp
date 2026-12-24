//! LIB1-C3: an editor connects to `plisp_nrepl` on 127.0.0.1 and evaluates into the game's instance, while the
//! game calls `plisp_nrepl_poll` once a frame.
use plisp_capi::capi::{Instance, plisp_eval, plisp_free, plisp_open, plisp_to_int};
use plisp_capi::nrepl::{plisp_nrepl, plisp_nrepl_poll, plisp_nrepl_port, plisp_nrepl_start, plisp_nrepl_stop};
use ::plisp_nrepl::bencode::{self, Dict, Value};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn msg(pairs: &[(&str, &str)]) -> Vec<u8> {
    let mut d = Dict::new();
    for (k, v) in pairs {
        d.insert(k.as_bytes().to_vec(), Value::Bytes(v.as_bytes().to_vec()));
    }
    bencode::encode(&d)
}

/// Poll the server (the game's frame loop) until a reply with `status` `done` for `id` arrives; every reply.
fn replies(n: *mut plisp_nrepl, s: &mut TcpStream, id: &str) -> Vec<Dict> {
    let mut buf = Vec::new();
    let mut out = Vec::new();
    for _ in 0..500 {
        assert_eq!(unsafe { plisp_nrepl_poll(n, 1) }, 0);
        let mut chunk = [0u8; 4096];
        if let Ok(k) = s.read(&mut chunk) {
            buf.extend_from_slice(&chunk[..k]);
        }
        while let Some(end) = (1..=buf.len()).find(|&e| bencode::decode_lenient(&buf[..e]).is_ok()) {
            let d = bencode::decode_lenient(&buf[..end]).unwrap();
            buf.drain(..end);
            let done = bencode::text(&d, "id") == Some(id)
                && matches!(d.get(&b"status"[..]), Some(Value::List(l)) if l.contains(&Value::Bytes(b"done".to_vec())));
            out.push(d);
            if done {
                return out;
            }
        }
    }
    panic!("no done for {id}: {out:?}");
}

#[test]
fn an_editor_evaluates_into_the_running_instance() {
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut v = 0u32;
    let src = "(def speed 3)";
    assert_eq!(unsafe { plisp_eval(p, src.as_ptr().cast(), src.len(), &mut v) }, 0);

    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    assert_ne!(port, 0);

    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
    s.write_all(&msg(&[("op", "clone"), ("id", "1")])).unwrap();
    let r = replies(n, &mut s, "1");
    let session = r.iter().find_map(|d| bencode::text(d, "new-session")).expect("new-session").to_string();

    // The editor changes a var the game reads; the game sees it on its next frame.
    s.write_all(&msg(&[("op", "eval"), ("id", "2"), ("session", &session), ("code", "(def speed (* speed 14)) speed")]))
        .unwrap();
    let r = replies(n, &mut s, "2");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("42")), "{r:?}");
    let src = "speed";
    let mut i = 0i64;
    assert_eq!(unsafe { plisp_eval(p, src.as_ptr().cast(), src.len(), &mut v) }, 0);
    assert_eq!(unsafe { plisp_to_int(p, v, &mut i) }, 0);
    assert_eq!(i, 42);

    // An error comes back as an error, and the next eval still works.
    s.write_all(&msg(&[("op", "eval"), ("id", "3"), ("session", &session), ("code", "(nope)")])).unwrap();
    let r = replies(n, &mut s, "3");
    assert!(r.iter().any(|d| bencode::text(d, "err").is_some() || bencode::text(d, "ex").is_some()), "{r:?}");
    s.write_all(&msg(&[("op", "eval"), ("id", "4"), ("session", &session), ("code", "(+ 1 2)")])).unwrap();
    let r = replies(n, &mut s, "4");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("3")), "{r:?}");

    // An eval in another namespace does not move the game's own namespace.
    s.write_all(&msg(&[("op", "eval"), ("id", "5"), ("session", &session), ("ns", "game.ai"), ("code", "(def k 1)")])).unwrap();
    replies(n, &mut s, "5");
    let src = "(str *ns*)";
    assert_eq!(unsafe { plisp_eval(p, src.as_ptr().cast(), src.len(), &mut v) }, 0);
    let mut buf = [0i8; 32];
    let mut len = 0usize;
    assert_eq!(unsafe { plisp_capi::capi::plisp_to_string(p, v, buf.as_mut_ptr().cast(), buf.len(), &mut len) }, 0);
    assert_eq!(&buf[..len].iter().map(|b| *b as u8).collect::<Vec<_>>(), b"user");

    // A frame with nothing to do returns at once.
    let t = std::time::Instant::now();
    assert_eq!(unsafe { plisp_nrepl_poll(n, 0) }, 0);
    assert!(t.elapsed() < Duration::from_millis(50));

    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn editors_that_reconnect_do_not_fill_the_session_cap() {
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);

    // Forty editor connections in a row, two sessions each (CIDER's main and tooling sessions), each closed after use:
    // 80 sessions, more than the adapter's cap of 64. Without `peer_gone` the 33rd connection's `clone` answers `session-limit`.
    for round in 0..40 {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
        for k in 0..2 {
            let id = format!("{round}-{k}");
            s.write_all(&msg(&[("op", "clone"), ("id", &id)])).unwrap();
            let r = replies(n, &mut s, &id);
            assert!(r.iter().any(|d| bencode::text(d, "new-session").is_some()), "round {round}: {r:?}");
        }
        drop(s);
        // The frame loop notices the closed socket.
        for _ in 0..20 {
            assert_eq!(unsafe { plisp_nrepl_poll(n, 1) }, 0);
        }
    }
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn an_editor_gets_printed_output_completions_and_lookup() {
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();

    // `println` arrives as `out`, before the value.
    s.write_all(&msg(&[("op", "eval"), ("id", "1"), ("code", "(println \"hi\") 42")])).unwrap();
    let r = replies(n, &mut s, "1");
    let out_at = r.iter().position(|d| bencode::text(d, "out") == Some("hi\n")).expect("out reply");
    let val_at = r.iter().position(|d| bencode::text(d, "value") == Some("42")).expect("value reply");
    assert!(out_at < val_at, "{r:?}");

    // Completions start with the typed text and name clojure.core vars; a var the editor defined shows too.
    s.write_all(&msg(&[("op", "eval"), ("id", "2"), ("code", "(defn mapzz [a] a)")])).unwrap();
    replies(n, &mut s, "2");
    s.write_all(&msg(&[("op", "completions"), ("id", "3"), ("prefix", "map"), ("ns", "user")])).unwrap();
    let r = replies(n, &mut s, "3");
    let names: Vec<String> = r
        .iter()
        .filter_map(|d| match d.get(&b"completions"[..]) {
            Some(Value::List(l)) => Some(l.iter().filter_map(|c| match c {
                Value::Dict(c) => bencode::text(c, "candidate").map(String::from),
                _ => None,
            }).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(names.iter().all(|c| c.starts_with("map")), "{names:?}");
    for want in ["map", "mapv", "mapcat", "mapzz"] {
        assert!(names.iter().any(|c| c == want), "{want} in {names:?}");
    }

    // Lookup answers name, ns, arglists-str and doc; an unknown symbol answers `no-info`.
    s.write_all(&msg(&[("op", "lookup"), ("id", "4"), ("sym", "map"), ("ns", "user")])).unwrap();
    let r = replies(n, &mut s, "4");
    let info = r.iter().find_map(|d| match d.get(&b"info"[..]) { Some(Value::Dict(i)) => Some(i.clone()), _ => None }).unwrap();
    assert_eq!(bencode::text(&info, "name"), Some("map"));
    assert_eq!(bencode::text(&info, "ns"), Some("clojure.core"));
    assert!(bencode::text(&info, "arglists-str").is_some_and(|a| a.contains("[f coll]")), "{info:?}");
    assert!(bencode::text(&info, "doc").is_some_and(|d| d.contains("Calls f on each item")), "{info:?}");
    s.write_all(&msg(&[("op", "lookup"), ("id", "5"), ("sym", "no-such-sym-zz")])).unwrap();
    let r = replies(n, &mut s, "5");
    assert!(r.iter().any(|d| matches!(d.get(&b"status"[..]), Some(Value::List(l)) if l.contains(&Value::Bytes(b"no-info".to_vec())))), "{r:?}");

    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn every_form_answers_and_a_missing_namespace_is_named() {
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
    let status = |d: &Dict, w: &str| matches!(d.get(&b"status"[..]), Some(Value::List(l)) if l.contains(&Value::Bytes(w.as_bytes().to_vec())));

    // One `value` per form, in order; a failing form ends the eval after the values before it.
    s.write_all(&msg(&[("op", "eval"), ("id", "1"), ("code", "1 2 (+ 1 2)")])).unwrap();
    let r = replies(n, &mut s, "1");
    let vals: Vec<&str> = r.iter().filter_map(|d| bencode::text(d, "value")).collect();
    assert_eq!(vals, ["1", "2", "3"], "{r:?}");
    s.write_all(&msg(&[("op", "eval"), ("id", "2"), ("code", "7 (/ 1 0) 8")])).unwrap();
    let r = replies(n, &mut s, "2");
    let vals: Vec<&str> = r.iter().filter_map(|d| bencode::text(d, "value")).collect();
    assert_eq!(vals, ["7"], "{r:?}");
    assert!(r.iter().any(|d| status(d, "eval-error")), "{r:?}");
    // No forms, no values, and done.
    s.write_all(&msg(&[("op", "eval"), ("id", "3"), ("code", "")])).unwrap();
    let r = replies(n, &mut s, "3");
    assert!(r.iter().all(|d| bencode::text(d, "value").is_none()), "{r:?}");

    // A namespace the request names must exist; `user` and one the editor made do.
    s.write_all(&msg(&[("op", "eval"), ("id", "4"), ("ns", "no.such.ns"), ("code", "(+ 1 2)")])).unwrap();
    let r = replies(n, &mut s, "4");
    assert!(r.iter().any(|d| status(d, "namespace-not-found") && status(d, "error")), "{r:?}");
    assert!(r.iter().all(|d| bencode::text(d, "value").is_none()), "nothing ran: {r:?}");
    s.write_all(&msg(&[("op", "eval"), ("id", "5"), ("code", "(ns made.here)")])).unwrap();
    replies(n, &mut s, "5");
    for (id, ns) in [("6", "user"), ("7", "made.here")] {
        s.write_all(&msg(&[("op", "eval"), ("id", id), ("ns", ns), ("code", "(+ 1 2)")])).unwrap();
        let r = replies(n, &mut s, id);
        assert!(r.iter().any(|d| bencode::text(d, "value") == Some("3")), "{ns}: {r:?}");
    }
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn a_pending_interrupt_stops_the_code_not_a_helper_eval() {
    use plisp_capi::capi::{plisp_interrupter_fire, plisp_interrupter_get, plisp_interrupter_release};
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
    s.write_all(&msg(&[("op", "clone"), ("id", "0")])).unwrap();
    let r = replies(n, &mut s, "0");
    let sess = r.iter().find_map(|d| bencode::text(d, "new-session")).unwrap().to_string();
    s.write_all(&msg(&[("op", "eval"), ("id", "1"), ("session", &sess), ("code", "(ns other.one)")])).unwrap();
    replies(n, &mut s, "1");

    // The interrupt must hit the editor's code, not the namespace helper in front of it.
    let i = unsafe { plisp_interrupter_get(p) };
    unsafe { plisp_interrupter_fire(i) };
    s.write_all(&msg(&[("op", "eval"), ("id", "2"), ("session", &sess), ("ns", "other.one"), ("code", "(def wrong 1)")])).unwrap();
    let r = replies(n, &mut s, "2");
    assert!(
        r.iter().any(|d| matches!(d.get(&b"status"[..]), Some(Value::List(l)) if l.contains(&Value::Bytes(b"interrupted".to_vec())))),
        "{r:?}"
    );
    s.write_all(&msg(&[("op", "eval"), ("id", "3"), ("session", &sess), ("ns", "other.one"), ("code", "(resolve 'wrong)")])).unwrap();
    let r = replies(n, &mut s, "3");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("nil")), "def must not have run: {r:?}");
    unsafe { plisp_interrupter_release(i) };
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn a_stopped_eval_keeps_the_sessions_namespace() {
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(std::ptr::null(), &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
    s.write_all(&msg(&[("op", "clone"), ("id", "0")])).unwrap();
    let r = replies(n, &mut s, "0");
    let sess = r.iter().find_map(|d| bencode::text(d, "new-session")).unwrap().to_string();
    let mut k = 0;
    let mut ev = |s: &mut TcpStream, extra: &[(&str, &str)], code: &str| {
        k += 1;
        let id = format!("e{k}");
        let mut m = vec![("op", "eval"), ("id", id.as_str()), ("session", sess.as_str()), ("code", code)];
        m.extend_from_slice(extra);
        s.write_all(&msg(&m)).unwrap();
        replies(n, s, &id)
    };
    ev(&mut s, &[], "(ns foo.bar)");
    // A read error, a missing namespace and a malformed one: none moves the session, none runs the code.
    ev(&mut s, &[], "(+ 1");
    ev(&mut s, &[("ns", "no.such")], "(def leaked 1)");
    ev(&mut s, &[("ns", "foo(bar")], "(def leaked2 1)");
    let r = ev(&mut s, &[], "(str *ns*)");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("\"foo.bar\"")), "{r:?}");
    let r = ev(&mut s, &[("ns", "user")], "(str (resolve 'leaked) (resolve 'leaked2))");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("\"\"")), "{r:?}");
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}

#[test]
fn an_editor_interrupt_stops_a_running_eval_and_stars_are_kept() {
    use plisp_capi::capi::plisp_config;
    let cfg = plisp_config { step_budget: 5_000_000, heap_cap: 0 };
    let mut p: *mut Instance = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_open(&cfg, &mut p) }, 0);
    let mut n: *mut plisp_nrepl = std::ptr::null_mut();
    assert_eq!(unsafe { plisp_nrepl_start(p, 0, &mut n) }, 0);
    let mut port = 0u16;
    assert_eq!(unsafe { plisp_nrepl_port(n, &mut port) }, 0);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_millis(2))).unwrap();
    s.write_all(&msg(&[("op", "clone"), ("id", "0")])).unwrap();
    let r = replies(n, &mut s, "0");
    let sess = r.iter().find_map(|d| bencode::text(d, "new-session")).unwrap().to_string();
    let has = |d: &Dict, w: &str| matches!(d.get(&b"status"[..]), Some(Value::List(l)) if l.contains(&Value::Bytes(w.as_bytes().to_vec())));

    // The editor sends the runaway eval and then the interrupt; the server only reads the second while it evaluates.
    s.write_all(&msg(&[("op", "eval"), ("id", "1"), ("session", &sess), ("code", "(loop [] (recur))")])).unwrap();
    s.write_all(&msg(&[("op", "interrupt"), ("id", "2"), ("session", &sess), ("interrupt-id", "1")])).unwrap();
    let r = replies(n, &mut s, "1");
    assert!(r.iter().any(|d| has(d, "interrupted")), "{r:?}");
    assert!(!r.iter().any(|d| has(d, "steps")), "the budget did not get there first: {r:?}");
    // The interrupt's own answer comes before the eval's last reply, or just after it.
    let answered = r.iter().any(|d| bencode::text(d, "id") == Some("2") && has(d, "done"));
    assert!(answered || replies(n, &mut s, "2").iter().any(|d| has(d, "done")), "{r:?}");

    // `*1`, `*2`, `*3` and `*e` as a REPL keeps them.
    for (i, code) in ["10", "20", "30"].iter().enumerate() {
        let id = format!("v{i}");
        s.write_all(&msg(&[("op", "eval"), ("id", &id), ("session", &sess), ("code", code)])).unwrap();
        replies(n, &mut s, &id);
    }
    s.write_all(&msg(&[("op", "eval"), ("id", "w"), ("session", &sess), ("code", "[*1 *2 *3]")])).unwrap();
    let r = replies(n, &mut s, "w");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("[30 20 10]")), "{r:?}");
    s.write_all(&msg(&[("op", "eval"), ("id", "x"), ("session", &sess), ("code", "(throw (ex-info \"boom\" {}))")])).unwrap();
    replies(n, &mut s, "x");
    s.write_all(&msg(&[("op", "eval"), ("id", "y"), ("session", &sess), ("code", "(ex-message *e)")])).unwrap();
    let r = replies(n, &mut s, "y");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("\"boom\"")), "{r:?}");
    // A stop by the step budget is not an exception of the code: `*e` stays.
    s.write_all(&msg(&[("op", "eval"), ("id", "z"), ("session", &sess), ("code", "(loop [] (recur))")])).unwrap();
    replies(n, &mut s, "z");
    s.write_all(&msg(&[("op", "eval"), ("id", "z2"), ("session", &sess), ("code", "(ex-message *e)")])).unwrap();
    let r = replies(n, &mut s, "z2");
    assert!(r.iter().any(|d| bencode::text(d, "value") == Some("\"boom\"")), "{r:?}");
    unsafe { plisp_nrepl_stop(n) };
    unsafe { plisp_free(p) };
}
