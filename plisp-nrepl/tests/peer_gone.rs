//! A connection that goes away takes its sessions with it (found by tools/nrepl-conformance/probe.py: three editor
//! connections that opened two sessions each and closed filled `max_sessions` for `idle_ms`, and the next editor's
//! `clone` answered `session-limit`).
use plisp_nrepl::bencode::{self, Dict, Value};
use plisp_nrepl::{
    Auth, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, MemoryTransport, NoAudit, PeerId, Server,
    SessionError, Stop,
};

struct E {
    closed: u32,
}

impl Evaluator for E {
    type Session = ();
    fn open_session(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
    fn clone_session(&mut self, _: &()) -> Result<(), SessionError> {
        Ok(())
    }
    fn close_session(&mut self, _: ()) {
        self.closed += 1;
    }
    fn eval(&mut self, _: &mut (), _: &str, _: Option<&str>, _: Option<&FileInfo<'_>>, _: &mut dyn EvalHost) -> EvalOutcome {
        EvalOutcome { values: vec![], ns: "user".into(), stop: Stop::Done }
    }
    fn completions(&mut self, _: &(), _: &str, _: Option<&str>) -> Vec<plisp_nrepl::Completion> {
        vec![]
    }
    fn lookup(&mut self, _: &(), _: &str, _: Option<&str>) -> Option<Vec<(String, String)>> {
        None
    }
    fn versions(&self) -> Vec<(String, String)> {
        vec![]
    }
}

fn clone_msg(id: &str) -> Vec<u8> {
    let mut d = Dict::new();
    d.insert(b"op".to_vec(), Value::Bytes(b"clone".to_vec()));
    d.insert(b"id".to_vec(), Value::Bytes(id.as_bytes().to_vec()));
    bencode::encode(&d)
}

fn clone_ok(s: &mut Server<E, NoAudit>, t: &mut MemoryTransport, peer: &str, now: u64) -> bool {
    // A fresh id each time: a repeated (client, id) is a redelivery and gets the stored reply.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string();
    s.handle(Incoming { peer: PeerId(peer.into()), bytes: clone_msg(&id) }, t, now);
    let sent = t.take_sent();
    sent.iter().any(|(_, b)| {
        let d = bencode::decode_lenient(b).unwrap();
        bencode::text(&d, "new-session").is_some()
    })
}

#[test]
fn a_closed_loopback_connection_frees_its_sessions() {
    let mut s = Server::new(Config::new(Auth::Loopback), E { closed: 0 }, NoAudit);
    s.enable([7; 16]);
    let mut t = MemoryTransport::loopback();
    // Two editors, two sessions each, fill the default cap of 4.
    for p in ["tcp:1", "tcp:2"] {
        assert!(clone_ok(&mut s, &mut t, p, 10));
        assert!(clone_ok(&mut s, &mut t, p, 10));
    }
    assert_eq!(s.sessions(), 4);
    assert!(!clone_ok(&mut s, &mut t, "tcp:3", 20), "cap reached");
    s.peer_gone(&PeerId("tcp:1".into()));
    assert_eq!(s.sessions(), 2);
    assert_eq!(s.evaluator().closed, 2, "the evaluator is told");
    assert!(clone_ok(&mut s, &mut t, "tcp:3", 30), "room again at once, not after idle_ms");
    // The other editor keeps its sessions.
    s.peer_gone(&PeerId("never-connected".into()));
    assert_eq!(s.sessions(), 3);
}

#[test]
fn a_mac_client_keeps_its_sessions_across_a_reconnect() {
    let mut s = Server::new(Config::new(Auth::Mac { key: [1; 32] }), E { closed: 0 }, NoAudit);
    s.enable([7; 16]);
    // The client id is the signed `client` field, not the peer; a Mac server cannot know whose sessions a peer held.
    s.handle(Incoming { peer: PeerId("tcp:1".into()), bytes: clone_msg("x") }, &mut MemoryTransport::new(), 1);
    s.peer_gone(&PeerId("tcp:1".into()));
    assert_eq!(s.evaluator().closed, 0);
}
