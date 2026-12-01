//! LIB1-N4: the whole server, one transcript (`docs/plans/lib1-nrepl.md`, CADR-0231 §6). Signed messages go in
//! through `MemoryTransport`, a fake `Evaluator` answers, and every reply is checked for its signature and its
//! place in the order.
use plisp_nrepl::auth::{self, sign_request, verify_reply};
use plisp_nrepl::bencode::{self, Dict, Value};
use plisp_nrepl::{
    Audit, AuditEvent, AuditKind, Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator,
    FileInfo, MemoryTransport, PeerId, Refusal, Server, SessionError, Stop, Stream, Verdict,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const KEY: [u8; 32] = [0x5a; 32];
const EPOCH: [u8; 16] = [7; 16];

// ---- a fake evaluator ------------------------------------------------------------------------------------------

#[derive(Default)]
struct Fake {
    evals: Rc<Cell<u32>>,
    closed: Rc<Cell<u32>>,
}

impl Evaluator for Fake {
    type Session = u32;

    fn open_session(&mut self) -> Result<u32, SessionError> {
        Ok(0)
    }

    fn clone_session(&mut self, from: &u32) -> Result<u32, SessionError> {
        Ok(*from)
    }

    fn close_session(&mut self, _s: u32) {
        self.closed.set(self.closed.get() + 1);
    }

    fn eval(
        &mut self,
        s: &mut u32,
        code: &str,
        _ns: Option<&str>,
        _file: Option<&FileInfo<'_>>,
        host: &mut dyn EvalHost,
    ) -> EvalOutcome {
        self.evals.set(self.evals.get() + 1);
        *s += 1;
        let out = |values: Vec<&str>, stop| EvalOutcome {
            values: values.into_iter().map(String::from).collect(),
            ns: "user".into(),
            stop,
        };
        match code {
            "(+ 1 2)" => out(vec!["3"], Stop::Done),
            "(println \"hi\")" => {
                host.print(Stream::Out, "hi\n");
                out(vec!["nil"], Stop::Done)
            }
            "(loop [] (recur))" => {
                // The cancel hook polls every 256 steps; this loop polls at once, then gives up after a while.
                for _ in 0..1000 {
                    if host.interrupted() {
                        return out(vec![], Stop::Interrupted);
                    }
                }
                out(vec![], Stop::Steps)
            }
            _ => out(vec![], Stop::Error("Unable to resolve symbol".into())),
        }
    }

    fn completions(&mut self, _s: &u32, prefix: &str, _ns: Option<&str>) -> Vec<Completion> {
        ["inc", "interpose"]
            .into_iter()
            .filter(|c| c.starts_with(prefix))
            .map(|c| Completion {
                candidate: c.into(),
                ns: Some("clojure.core".into()),
                kind: "function".into(),
            })
            .collect()
    }

    fn lookup(&mut self, _s: &u32, _sym: &str, _ns: Option<&str>) -> Option<Vec<(String, String)>> {
        None
    }

    fn versions(&self) -> Vec<(String, String)> {
        vec![("plisp".into(), "0.1.0".into())]
    }
}

/// Records every audit event; refuses evals of `(refuse)`.
#[derive(Default, Clone)]
struct Log(Rc<RefCell<Vec<AuditKind>>>);

impl Audit for Log {
    fn event(&mut self, e: &AuditEvent<'_>) -> Verdict {
        self.0.borrow_mut().push(e.kind);
        if e.kind == AuditKind::Eval && e.len == "(refuse)".len() {
            Verdict::Refuse
        } else {
            Verdict::Allow
        }
    }
}

// ---- a signing client ----------------------------------------------------------------------------------------

struct Client {
    name: &'static str,
    seq: i64,
    epoch: [u8; 16],
}

impl Client {
    fn new(name: &'static str) -> Client {
        Client {
            name,
            seq: 0,
            epoch: EPOCH,
        }
    }

    /// A signed request with the next `seq`.
    fn req(&mut self, fields: &[(&str, &str)]) -> Vec<u8> {
        self.seq += 1;
        self.req_at(self.seq, fields)
    }

    fn req_at(&self, seq: i64, fields: &[(&str, &str)]) -> Vec<u8> {
        let mut d = Dict::new();
        for (k, v) in fields {
            d.insert(k.as_bytes().to_vec(), Value::Bytes(v.as_bytes().to_vec()));
        }
        d.insert(
            b"client".to_vec(),
            Value::Bytes(self.name.as_bytes().to_vec()),
        );
        d.insert(b"epoch".to_vec(), Value::Bytes(self.epoch.to_vec()));
        d.insert(b"seq".to_vec(), Value::Int(seq));
        sign_request(&KEY, &mut d);
        bencode::encode(&d)
    }
}

fn text<'a>(d: &'a Dict, k: &str) -> Option<&'a str> {
    bencode::text(d, k)
}

fn statuses(d: &Dict) -> Vec<String> {
    match d.get(b"status".as_slice()) {
        Some(Value::List(l)) => l
            .iter()
            .filter_map(|v| match v {
                Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

/// Every reply sent, decoded; each must be signed with the key as a reply.
fn replies(t: &mut MemoryTransport) -> Vec<(String, Dict)> {
    t.take_sent()
        .into_iter()
        .map(|(peer, bytes)| {
            let d = bencode::decode(&bytes).expect("a reply is canonical bencode");
            assert!(verify_reply(&KEY, &d), "every reply is signed: {d:?}");
            (peer.0, d)
        })
        .collect()
}

fn server(enabled: bool) -> (Server<Fake, Log>, Log, Rc<Cell<u32>>) {
    let fake = Fake::default();
    let evals = fake.evals.clone();
    let log = Log::default();
    let mut s = Server::new(Config::new(Auth::Mac { key: KEY }), fake, log.clone());
    if enabled {
        s.enable(EPOCH);
    }
    (s, log, evals)
}

fn serve(s: &mut Server<Fake, Log>, t: &mut MemoryTransport) {
    s.serve(t, &mut || 1_000);
}

// ---- the transcript ------------------------------------------------------------------------------------------

#[test]
fn a_session_from_first_contact_to_close() {
    let (mut s, log, evals) = server(false);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");

    // Off: nothing is answered.
    t.push("tcp:1", c.req(&[("op", "clone"), ("id", "1")]));
    serve(&mut s, &mut t);
    assert!(t.take_sent().is_empty());
    assert_eq!(
        log.0.borrow().last(),
        Some(&AuditKind::Refused(Refusal::Disabled))
    );

    // On. A client that does not know the epoch learns it from a signed hint, and nothing runs.
    s.enable(EPOCH);
    c.epoch = [0; 16];
    t.push("tcp:1", c.req(&[("op", "clone"), ("id", "2")]));
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(r.len(), 1);
    assert_eq!(statuses(&r[0].1), ["wrong-epoch", "done"]);
    assert_eq!(
        r[0].1.get(b"epoch".as_slice()),
        Some(&Value::Bytes(EPOCH.to_vec()))
    );
    c.epoch = EPOCH;

    // clone
    t.push("tcp:1", c.req(&[("op", "clone"), ("id", "3")]));
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(r.len(), 1);
    let session = text(&r[0].1, "new-session")
        .expect("new-session")
        .to_string();
    assert_eq!(statuses(&r[0].1), ["done"]);
    assert_eq!(text(&r[0].1, "id"), Some("3"));
    assert_eq!(text(&r[0].1, "client"), Some("alice"));
    assert_eq!(bencode::int(&r[0].1, "seq"), Some(c.seq));

    // eval (+ 1 2): one value, then done; every reply carries id and session.
    let eval_bytes = c.req(&[
        ("op", "eval"),
        ("id", "4"),
        ("session", &session),
        ("code", "(+ 1 2)"),
    ]);
    t.push("tcp:1", eval_bytes.clone());
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!(text(&r[0].1, "value"), Some("3"));
    assert_eq!(text(&r[0].1, "ns"), Some("user"));
    assert_eq!(statuses(&r[1].1), ["done"]);
    for (peer, d) in &r {
        assert_eq!(peer, "tcp:1");
        assert_eq!(text(d, "id"), Some("4"));
        assert_eq!(text(d, "session"), Some(session.as_str()));
    }
    let first_answer: Vec<Vec<u8>> = r.iter().map(|(_, d)| bencode::encode(d)).collect();
    assert_eq!(evals.get(), 1);

    // A QoS-1 redelivery (the same bytes, the same seq) gets the same answer and runs nothing.
    t.push("mqtt:alice", eval_bytes);
    serve(&mut s, &mut t);
    let again = t.take_sent();
    assert_eq!(
        again.iter().map(|(_, b)| b.clone()).collect::<Vec<_>>(),
        first_answer
    );
    assert!(
        again.iter().all(|(p, _)| p.0 == "tcp:1"),
        "the stored answer goes to the first peer"
    );
    assert_eq!(evals.get(), 1);

    // A runaway eval, a describe that arrives while it runs, and the interrupt that stops it.
    t.push(
        "tcp:1",
        c.req(&[
            ("op", "eval"),
            ("id", "5"),
            ("session", &session),
            ("code", "(loop [] (recur))"),
        ]),
    );
    t.push("tcp:1", c.req(&[("op", "describe"), ("id", "6")]));
    t.push(
        "tcp:1",
        c.req(&[
            ("op", "interrupt"),
            ("id", "7"),
            ("session", &session),
            ("interrupt-id", "5"),
        ]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    let ids: Vec<&str> = r.iter().map(|(_, d)| text(d, "id").unwrap_or("")).collect();
    assert_eq!(
        ids,
        ["7", "5", "6"],
        "the interrupt is answered at once, the eval ends, then the describe"
    );
    assert_eq!(statuses(&r[0].1), ["done"]);
    assert_eq!(statuses(&r[1].1), ["done", "interrupted"]);
    assert!(
        matches!(r[2].1.get(b"ops".as_slice()), Some(Value::Dict(ops)) if ops.contains_key(b"eval".as_slice()))
    );

    // Printed output streams before the value.
    t.push(
        "tcp:1",
        c.req(&[
            ("op", "eval"),
            ("id", "8"),
            ("session", &session),
            ("code", "(println \"hi\")"),
        ]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(text(&r[0].1, "out"), Some("hi\n"));
    assert_eq!(text(&r[1].1, "value"), Some("nil"));
    assert_eq!(statuses(&r[2].1), ["done"]);

    // close
    t.push(
        "tcp:1",
        c.req(&[("op", "close"), ("id", "9"), ("session", &session)]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(statuses(&r[0].1), ["done", "session-closed"]);
    assert_eq!(s.sessions(), 0);
}

#[test]
fn strangers_get_silence_and_stale_key_holders_get_one_hint() {
    let (mut s, log, evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    t.push("tcp:1", c.req(&[("op", "describe"), ("id", "1")]));
    t.push("tcp:1", c.req(&[("op", "describe"), ("id", "2")]));
    serve(&mut s, &mut t);
    assert_eq!(replies(&mut t).len(), 2);

    // A bad MAC: a changed body under the old signature.
    let mut forged =
        bencode::decode(&c.req(&[("op", "eval"), ("id", "3"), ("code", "(+ 1 2)")])).unwrap();
    forged.insert(b"code".to_vec(), Value::Bytes(b"(launch)".to_vec()));
    t.push("tcp:2", bencode::encode(&forged));
    // No MAC at all.
    t.push("tcp:2", b"d4:code7:(+ 1 2)2:op4:evale".to_vec());
    // Not bencode.
    t.push("tcp:2", b"GET / HTTP/1.1".to_vec());
    serve(&mut s, &mut t);
    assert!(t.take_sent().is_empty(), "nothing goes back to a stranger");
    let kinds = log.0.borrow().clone();
    assert!(kinds.contains(&AuditKind::Refused(Refusal::BadMac)));
    assert!(kinds.contains(&AuditKind::Refused(Refusal::MissingAuth)));
    assert!(kinds.contains(&AuditKind::Refused(Refusal::Malformed)));

    // A replay of an old seq with a new id: one signed hint, nothing runs.
    t.push(
        "tcp:3",
        c.req_at(1, &[("op", "eval"), ("id", "4"), ("code", "(+ 1 2)")]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(r.len(), 1);
    assert_eq!(statuses(&r[0].1), ["seq-low", "done"]);
    assert_eq!(bencode::int(&r[0].1, auth::SEQ_FLOOR), Some(2));
    assert_eq!(evals.get(), 0);

    // Too big: refused before decoding.
    let big = vec![b'x'; Config::MAX_MESSAGE + 1];
    t.push("tcp:2", big);
    serve(&mut s, &mut t);
    assert!(t.take_sent().is_empty());
    assert_eq!(
        log.0.borrow().last(),
        Some(&AuditKind::Refused(Refusal::TooBig))
    );
}

#[test]
fn a_session_belongs_to_its_client_and_policy_refusals_are_answered() {
    let (mut s, log, evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut alice = Client::new("alice");
    let mut mallory = Client::new("mallory");
    t.push("tcp:1", alice.req(&[("op", "clone"), ("id", "1")]));
    serve(&mut s, &mut t);
    let session = text(&replies(&mut t)[0].1, "new-session")
        .unwrap()
        .to_string();

    // Another client naming alice's session: unknown-session, nothing runs.
    t.push(
        "tcp:9",
        mallory.req(&[
            ("op", "eval"),
            ("id", "1"),
            ("session", &session),
            ("code", "(+ 1 2)"),
        ]),
    );
    t.push("tcp:9", mallory.req(&[("op", "ls-sessions"), ("id", "2")]));
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(statuses(&r[0].1), ["done", "error", "unknown-session"]);
    assert_eq!(
        r[1].1.get(b"sessions".as_slice()),
        Some(&Value::List(vec![]))
    );
    assert_eq!(evals.get(), 0);

    // The audit hook refuses an eval: status refused, audited as such.
    t.push(
        "tcp:1",
        alice.req(&[
            ("op", "eval"),
            ("id", "2"),
            ("session", &session),
            ("code", "(refuse)"),
        ]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(statuses(&r[0].1), ["done", "error", "refused"]);
    assert!(
        log.0
            .borrow()
            .contains(&AuditKind::Refused(Refusal::AuditRefused))
    );
    assert_eq!(evals.get(), 0);
}

#[test]
fn read_only_mode_runs_only_the_allowlist() {
    let fake = Fake::default();
    let evals = fake.evals.clone();
    let mut cfg = Config::new(Auth::Mac { key: KEY });
    cfg.read_only = true;
    cfg.allowlist = vec!["(+ 1 2)".into()];
    let mut s = Server::new(cfg, fake, Log::default());
    s.enable(EPOCH);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    t.push(
        "tcp:1",
        c.req(&[("op", "eval"), ("id", "1"), ("code", "(+ 1 2)")]),
    );
    t.push(
        "tcp:1",
        c.req(&[("op", "eval"), ("id", "2"), ("code", "(println \"hi\")")]),
    );
    t.push(
        "tcp:1",
        c.req(&[("op", "completions"), ("id", "3"), ("prefix", "int")]),
    );
    s.serve(&mut t, &mut || 0);
    let r = replies(&mut t);
    let by_id = |id: &str| -> Vec<&Dict> {
        r.iter()
            .filter(|(_, d)| text(d, "id") == Some(id))
            .map(|(_, d)| d)
            .collect()
    };
    assert_eq!(text(by_id("1")[0], "value"), Some("3"));
    assert_eq!(statuses(by_id("2")[0]), ["done", "error", "refused"]);
    assert!(
        matches!(by_id("3")[0].get(b"completions".as_slice()), Some(Value::List(l)) if l.len() == 1)
    );
    assert_eq!(evals.get(), 1);
}

#[test]
fn loopback_serves_a_stock_editor_and_nothing_else() {
    let mut s = Server::new(Config::new(Auth::Loopback), Fake::default(), Log::default());
    s.enable([1; 16]);
    // CIDER's elisp encoder writes keys in insertion order and signs nothing.
    let cider = b"d2:op4:eval4:code7:(+ 1 2)2:id1:5e".to_vec();
    let mut local = MemoryTransport::loopback();
    local.push("127.0.0.1:50001", cider.clone());
    s.serve(&mut local, &mut || 0);
    let sent = local.take_sent();
    let first = bencode::decode(&sent[0].1).unwrap();
    assert_eq!(text(&first, "value"), Some("3"));
    assert!(
        first.get(b"mac".as_slice()).is_none(),
        "loopback replies are not signed"
    );

    let mut remote = MemoryTransport::new();
    remote.push("203.0.113.9:4242", cider);
    s.serve(&mut remote, &mut || 0);
    assert!(remote.take_sent().is_empty());
}

#[test]
fn idle_sessions_close_on_the_servers_clock() {
    let fake = Fake::default();
    let closed = fake.closed.clone();
    let mut s = Server::new(Config::new(Auth::Mac { key: KEY }), fake, Log::default());
    s.enable(EPOCH);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    t.push("tcp:1", c.req(&[("op", "clone"), ("id", "1")]));
    s.serve(&mut t, &mut || 0);
    assert_eq!(replies(&mut t).len(), 1);
    assert_eq!(s.sessions(), 1);
    s.tick(Config::IDLE_MS - 1);
    assert_eq!(s.sessions(), 1);
    s.tick(Config::IDLE_MS + 1);
    assert_eq!(s.sessions(), 0);
    assert_eq!(closed.get(), 1, "the evaluator is told");
    // The client was idle too: forgotten, so its next message must clear the floor (its last seq).
    t.push("tcp:1", c.req_at(1, &[("op", "describe"), ("id", "2")]));
    s.serve(&mut t, &mut || Config::IDLE_MS + 2);
    let r = replies(&mut t);
    assert_eq!(statuses(&r[0].1), ["seq-low", "done"]);
    assert_eq!(bencode::int(&r[0].1, auth::SEQ_FLOOR), Some(1));
    let _ = PeerId("unused".into());
}

// ---- review findings on LIB1-N4 (each was a wrong answer before the fix) --------------------------------------

/// A fresh clone for `c`; the new session's id.
fn clone_for(
    s: &mut Server<Fake, Log>,
    t: &mut MemoryTransport,
    c: &mut Client,
    id: &str,
) -> String {
    t.push("tcp:1", c.req(&[("op", "clone"), ("id", id)]));
    serve(s, t);
    let r = replies(t);
    text(&r[0].1, "new-session")
        .expect("new-session")
        .to_string()
}

#[test]
fn a_new_epoch_never_gets_the_old_epochs_stored_replies() {
    let (mut s, _log, evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    let session = clone_for(&mut s, &mut t, &mut c, "1");
    t.push(
        "old",
        c.req(&[
            ("op", "eval"),
            ("id", "e"),
            ("session", &session),
            ("code", "(+ 1 2)"),
        ]),
    );
    serve(&mut s, &mut t);
    replies(&mut t);
    assert_eq!(evals.get(), 1);

    s.disable();
    s.enable([8; 16]);
    c.epoch = [8; 16];
    c.seq = 0;
    let session = clone_for(&mut s, &mut t, &mut c, "2");
    t.push(
        "new",
        c.req(&[
            ("op", "eval"),
            ("id", "e"),
            ("session", &session),
            ("code", "(+ 1 2)"),
        ]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(evals.get(), 2, "the new request ran");
    assert!(!r.is_empty() && r.iter().all(|(p, _)| p == "new"), "{r:?}");
}

#[test]
fn requests_without_an_id_are_never_taken_for_each_other() {
    let (mut s, _log, evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    let session = clone_for(&mut s, &mut t, &mut c, "1");
    for _ in 0..2 {
        t.push(
            "tcp:1",
            c.req(&[("op", "eval"), ("session", &session), ("code", "(+ 1 2)")]),
        );
    }
    serve(&mut s, &mut t);
    assert_eq!(evals.get(), 2);
    assert_eq!(replies(&mut t).len(), 4);
}

#[test]
fn a_redelivery_during_its_own_eval_is_dropped_without_a_seq_low_hint() {
    let (mut s, _log, evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    let session = clone_for(&mut s, &mut t, &mut c, "1");
    let run = c.req(&[
        ("op", "eval"),
        ("id", "L"),
        ("session", &session),
        ("code", "(loop [] (recur))"),
    ]);
    t.push("tcp:1", run.clone());
    t.push("mqtt:alice", run);
    t.push(
        "tcp:1",
        c.req(&[
            ("op", "interrupt"),
            ("id", "i"),
            ("session", &session),
            ("interrupt-id", "L"),
        ]),
    );
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    assert_eq!(evals.get(), 1);
    assert!(
        r.iter()
            .all(|(_, d)| !statuses(d).iter().any(|x| x == "seq-low")),
        "{r:?}"
    );
    assert!(
        r.iter()
            .any(|(_, d)| text(d, "id") == Some("L")
                && statuses(d).iter().any(|x| x == "interrupted")),
        "{r:?}"
    );
}

#[test]
fn a_flood_during_an_eval_waits_in_the_transport_and_is_still_answered() {
    let (mut s, _log, _evals) = server(true);
    let mut t = MemoryTransport::new();
    let mut c = Client::new("alice");
    let session = clone_for(&mut s, &mut t, &mut c, "1");
    t.push(
        "tcp:1",
        c.req(&[
            ("op", "eval"),
            ("id", "L"),
            ("session", &session),
            ("code", "(loop [] (recur))"),
        ]),
    );
    for i in 0..(plisp_nrepl::MAX_BACKLOG * 3) {
        let id = format!("d{i}");
        t.push("tcp:1", c.req(&[("op", "describe"), ("id", &id)]));
    }
    serve(&mut s, &mut t);
    let r = replies(&mut t);
    let described = r
        .iter()
        .filter(|(_, d)| text(d, "id").is_some_and(|i| i.starts_with('d')))
        .count();
    assert_eq!(
        described,
        plisp_nrepl::MAX_BACKLOG * 3,
        "every describe answered, in the end"
    );
}
