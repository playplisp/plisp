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
