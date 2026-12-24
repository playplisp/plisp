//! LIB1-N2: sessions and the ops, over a fake `Evaluator` (plan `docs/plans/lib1-nrepl.md`).
use plisp_nrepl::bencode::{Dict, Value};
use plisp_nrepl::ops::{OPS, OpHost, Request, dispatch};
use plisp_nrepl::session::{Full, Sessions};
use plisp_nrepl::{
    Completion, EvalHost, EvalOutcome, Evaluator, FileInfo, SessionError, Stop, Stream,
};

// ---- a fake evaluator ----
//
// Code is forms split by whitespace. `out:X` and `err:X` print X; `boom` raises; `spin` polls `interrupted` until it
// says yes (else the step budget stops it); `oom` hits the heap cap; `in-ns:N` moves the session to N; any other form
// is its own value.

#[derive(Debug, Clone, PartialEq)]
struct FakeSession {
    ns: String,
    serial: u32,
}

#[derive(Default)]
struct Fake {
    opened: u32,
    closed: Vec<u32>,
    heap_full: bool,
    last_file: Option<(Option<String>, Option<String>)>,
    polls: u32,
}

impl Evaluator for Fake {
    type Session = FakeSession;

    fn open_session(&mut self) -> Result<FakeSession, SessionError> {
        if self.heap_full {
            return Err(SessionError::NoMem);
        }
        self.opened += 1;
        Ok(FakeSession {
            ns: "user".into(),
            serial: self.opened,
        })
    }

    fn clone_session(&mut self, from: &FakeSession) -> Result<FakeSession, SessionError> {
        let mut s = self.open_session()?;
        s.ns = from.ns.clone();
        Ok(s)
    }

    fn close_session(&mut self, session: FakeSession) {
        self.closed.push(session.serial);
    }

    fn eval(
        &mut self,
        session: &mut FakeSession,
        code: &str,
        ns: Option<&str>,
        file: Option<&FileInfo<'_>>,
        host: &mut dyn EvalHost,
    ) -> EvalOutcome {
        if let Some(f) = file {
            self.last_file = Some((f.name.map(Into::into), f.path.map(Into::into)));
        }
        if let Some(ns) = ns {
            session.ns = ns.into();
        }
        let mut values = Vec::new();
        let mut stop = Stop::Done;
        for form in code.split_whitespace() {
            if let Some(t) = form.strip_prefix("out:") {
                host.print(Stream::Out, t);
                values.push("nil".into());
            } else if let Some(t) = form.strip_prefix("err:") {
                host.print(Stream::Err, t);
                values.push("nil".into());
            } else if let Some(n) = form.strip_prefix("in-ns:") {
                session.ns = n.into();
                values.push(n.into());
            } else if form == "boom" {
                stop = Stop::Error("boom!".into());
                break;
            } else if form == "oom" {
                stop = Stop::NoMem;
                break;
            } else if form == "spin" {
                stop = Stop::Steps;
                for _ in 0..1000 {
                    self.polls += 1;
                    if host.interrupted() {
                        stop = Stop::Interrupted;
                        break;
                    }
                }
                break;
            } else {
                values.push(form.into());
            }
        }
        EvalOutcome {
            values,
            ns: session.ns.clone(),
            stop,
        }
    }

    fn completions(
        &mut self,
        session: &FakeSession,
        prefix: &str,
        ns: Option<&str>,
    ) -> Vec<Completion> {
        ["map", "mapv", "max"]
            .iter()
            .filter(|c| c.starts_with(prefix))
            .map(|c| Completion {
                candidate: (*c).into(),
                ns: Some(ns.unwrap_or(&session.ns).into()),
                kind: "function".into(),
            })
            .collect()
    }

    fn lookup(
        &mut self,
        session: &FakeSession,
        sym: &str,
        _ns: Option<&str>,
    ) -> Option<Vec<(String, String)>> {
        (sym == "map").then(|| {
            vec![
                ("name".into(), "map".into()),
                ("ns".into(), session.ns.clone()),
                ("doc".into(), "Apply f.".into()),
            ]
        })
    }

    fn versions(&self) -> Vec<(String, String)> {
        vec![("plisp".into(), "0.1.0".into())]
    }
}

// ---- a test host ----

#[derive(Default)]
struct Host {
    now: u64,
    out: Vec<Dict>,
    /// `interrupted` says yes on this poll (1-based); never if `None`.
    interrupt_on: Option<u32>,
    polls: u32,
}

impl OpHost for Host {
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn emit(&mut self, reply: Dict) {
        self.out.push(reply);
    }
    fn interrupted(&mut self) -> bool {
        self.polls += 1;
        self.interrupt_on == Some(self.polls)
    }
}

impl Host {
    fn take(&mut self) -> Vec<Dict> {
        core::mem::take(&mut self.out)
    }
}

struct Core {
    sessions: Sessions<FakeSession>,
    eval: Fake,
    host: Host,
}

impl Core {
    fn new(max: usize) -> Core {
        Core {
            sessions: Sessions::new(max, 1000),
            eval: Fake::default(),
            host: Host::default(),
        }
    }

    /// Send `op` from `client` with `fields`; the replies.
    fn send(
        &mut self,
        client: &str,
        op: &str,
        session: Option<&str>,
        fields: &[(&str, &str)],
    ) -> Vec<Dict> {
        let mut msg = Dict::new();
        msg.insert(b"op".to_vec(), b(op));
        for (k, v) in fields {
            msg.insert(k.as_bytes().to_vec(), b(v));
        }
        let req = Request {
            op,
            id: b"1",
            client,
            session,
            msg: &msg,
        };
        dispatch(&mut self.sessions, &mut self.eval, &req, &mut self.host);
        self.host.take()
    }

    fn clone_new(&mut self, client: &str) -> String {
        let r = self.send(client, "clone", None, &[]);
        assert_eq!(r.len(), 1);
        assert_eq!(status(&r[0]), ["done"]);
        text(&r[0], "new-session").to_string()
    }
}

fn b(s: &str) -> Value {
    Value::Bytes(s.as_bytes().to_vec())
}

fn text<'a>(d: &'a Dict, k: &str) -> &'a str {
    match d.get(k.as_bytes()) {
        Some(Value::Bytes(v)) => std::str::from_utf8(v).unwrap(),
        other => panic!("{k}: {other:?} in {d:?}"),
    }
}

fn status(d: &Dict) -> Vec<String> {
    match d.get(&b"status"[..]) {
        Some(Value::List(l)) => l
            .iter()
            .map(|v| match v {
                Value::Bytes(s) => String::from_utf8(s.clone()).unwrap(),
                _ => panic!("status item {v:?}"),
            })
            .collect(),
        None => vec![],
        other => panic!("status {other:?}"),
    }
}

/// Every op ends with exactly one `done` reply, and it is the last one.
fn assert_one_done(r: &[Dict]) {
    let n = r
        .iter()
        .filter(|d| status(d).iter().any(|s| s == "done"))
        .count();
    assert_eq!(n, 1, "{r:?}");
    assert!(status(r.last().unwrap()).iter().any(|s| s == "done"));
}

fn has(d: &Dict, s: &str) -> bool {
    status(d).iter().any(|x| x == s)
}

// ---- Sessions ----

#[test]
fn sessions_are_bound_capped_and_close_when_idle() {
    let mut s: Sessions<u32> = Sessions::new(2, 100);
    assert!(s.is_empty());
    let a = s.open("alice", 1, 0).unwrap();
    let b = s.open("bob", 2, 50).unwrap();
    assert_ne!(a, b);
    assert_eq!(s.open("alice", 3, 50), Err(Full));
    assert_eq!(s.len(), 2);
    // Bound to the client: bob cannot reach alice's session by its id.
    assert!(s.get_mut("bob", &a, 60).is_none());
    assert!(s.close("bob", &a).is_none());
    assert_eq!(s.ids("alice"), std::slice::from_ref(&a));
    assert_eq!(s.ids("bob"), std::slice::from_ref(&b));
    assert!(s.has_client("alice") && !s.has_client("carol"));
    // Use marks a session: alice's at 90, bob's stays at 50.
    *s.get_mut("alice", &a, 90).unwrap() += 10;
    assert!(s.close_idle(149).is_empty());
    assert_eq!(s.close_idle(150), [2]);
    assert_eq!(s.close_idle(190), [11]);
    assert!(s.is_empty());
    // A closed id is never handed out again.
    let c = s.open("alice", 4, 200).unwrap();
    assert!(c != a && c != b);
    assert_eq!(s.close("alice", &c), Some(4));
    assert!(s.close("alice", &c).is_none());
}

// ---- the ops ----

#[test]
fn clone_gives_a_new_session_and_copies_the_source() {
    let mut c = Core::new(4);
    let s1 = c.clone_new("alice");
    c.send("alice", "eval", Some(&s1), &[("code", "in-ns:app.core")]);
    let r = c.send("alice", "clone", Some(&s1), &[]);
    assert_one_done(&r);
    let s2 = text(&r[0], "new-session").to_string();
    assert_ne!(s1, s2);
    let r = c.send("alice", "eval", Some(&s2), &[("code", "x")]);
    assert_eq!(text(&r[0], "ns"), "app.core");
}

#[test]
fn the_session_cap_refuses_a_clone_before_the_host_makes_state() {
    let mut c = Core::new(2);
    let s1 = c.clone_new("alice");
    c.clone_new("bob");
    for src in [None, Some(s1.as_str())] {
        let r = c.send("alice", "clone", src, &[]);
        assert_one_done(&r);
        assert!(has(&r[0], "error") && has(&r[0], "session-limit"), "{r:?}");
    }
    assert_eq!(c.eval.opened, 2);
    assert_eq!(c.sessions.len(), 2);
}

#[test]
fn a_host_with_no_room_says_no_mem() {
    let mut c = Core::new(4);
    c.eval.heap_full = true;
    let r = c.send("alice", "clone", None, &[]);
    assert!(has(&r[0], "error") && has(&r[0], "no-mem"));
    assert!(c.sessions.is_empty());
}

#[test]
fn idle_sessions_close_and_are_then_unknown() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    c.host.now = 500;
    c.send("alice", "eval", Some(&s), &[("code", "1")]);
    // Past `idle_ms` the session is refused even before anyone sweeps it, and the refusal does not revive it.
    c.host.now = 1500;
    let r = c.send("alice", "eval", Some(&s), &[("code", "1")]);
    assert!(has(&r[0], "unknown-session"), "{r:?}");
    let closed = c.sessions.close_idle(1499);
    assert!(closed.is_empty());
    let closed = c.sessions.close_idle(1500);
    assert_eq!(closed.len(), 1);
    let r = c.send("alice", "eval", Some(&s), &[("code", "1")]);
    assert!(has(&r[0], "unknown-session"));
}

#[test]
fn a_foreign_session_id_is_unknown_for_every_op() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    for (op, fields) in [
        ("eval", &[("code", "1")][..]),
        ("load-file", &[("file", "1")][..]),
        ("clone", &[][..]),
        ("close", &[][..]),
        ("interrupt", &[][..]),
        ("completions", &[("prefix", "ma")][..]),
        ("lookup", &[("sym", "map")][..]),
    ] {
        let r = c.send("mallory", op, Some(&s), fields);
        assert_eq!(r.len(), 1, "{op}: {r:?}");
        assert!(
            has(&r[0], "error") && has(&r[0], "unknown-session"),
            "{op}: {r:?}"
        );
    }
    assert!(
        c.send("mallory", "ls-sessions", None, &[])[0]
            .get(&b"sessions"[..])
            .is_some_and(|v| *v == Value::List(vec![]))
    );
    // alice's session is untouched.
    assert_eq!(c.sessions.ids("alice"), [s]);
    assert_eq!(c.eval.opened, 1);
}

#[test]
fn ls_sessions_lists_the_callers_sessions_only() {
    let mut c = Core::new(4);
    let a1 = c.clone_new("alice");
    let _b1 = c.clone_new("bob");
    let a2 = c.clone_new("alice");
    let r = c.send("alice", "ls-sessions", None, &[]);
    assert_one_done(&r);
    assert_eq!(
        r[0].get(&b"sessions"[..]),
        Some(&Value::List(vec![b(&a1), b(&a2)]))
    );
}

#[test]
fn close_answers_session_closed_and_frees_the_state() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send("alice", "close", Some(&s), &[]);
    assert_one_done(&r);
    assert!(has(&r[0], "session-closed"));
    assert_eq!(c.eval.closed, [1]);
    let r = c.send("alice", "close", Some(&s), &[]);
    assert!(has(&r[0], "unknown-session"));
    let r = c.send("alice", "close", None, &[]);
    assert!(has(&r[0], "unknown-session"));
}

#[test]
fn eval_streams_output_then_one_value_per_form_then_done() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send(
        "alice",
        "eval",
        Some(&s),
        &[("code", "out:hi 3 err:oops 4")],
    );
    assert_one_done(&r);
    assert_eq!(r.len(), 7, "{r:?}");
    assert_eq!(text(&r[0], "out"), "hi");
    assert_eq!(text(&r[1], "err"), "oops");
    let values: Vec<_> = r[2..6]
        .iter()
        .map(|d| (text(d, "value"), text(d, "ns")))
        .collect();
    assert_eq!(
        values,
        [
            ("nil", "user"),
            ("3", "user"),
            ("nil", "user"),
            ("4", "user")
        ]
    );
    assert_eq!(status(&r[6]), ["done"]);
}

#[test]
fn eval_honours_ns_and_keeps_it_in_the_session() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send(
        "alice",
        "eval",
        Some(&s),
        &[("code", "1"), ("ns", "calc.app")],
    );
    assert_eq!(text(&r[0], "ns"), "calc.app");
    let r = c.send("alice", "eval", Some(&s), &[("code", "2")]);
    assert_eq!(text(&r[0], "ns"), "calc.app");
}

#[test]
fn an_error_sends_err_then_ex_with_eval_error_then_done() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send("alice", "eval", Some(&s), &[("code", "1 boom 2")]);
    assert_one_done(&r);
    assert_eq!(text(&r[0], "value"), "1");
    assert_eq!(text(&r[1], "err"), "boom!\n");
    assert_eq!(text(&r[2], "ex"), "boom!");
    assert_eq!(status(&r[2]), ["eval-error"]);
    assert_eq!(status(&r[3]), ["done"]);
    assert_eq!(r.len(), 4);
}

#[test]
fn an_interrupt_is_seen_by_a_running_eval() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    c.host.interrupt_on = Some(5);
    let r = c.send("alice", "eval", Some(&s), &[("code", "spin")]);
    assert_one_done(&r);
    assert_eq!(
        c.eval.polls, 5,
        "the eval stopped on the poll that said yes"
    );
    assert_eq!(status(&r[0]), ["done", "interrupted"]);
    assert_eq!(r.len(), 1);
}

#[test]
fn the_step_budget_and_the_heap_cap_have_their_own_status() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send("alice", "eval", Some(&s), &[("code", "spin")]);
    assert_one_done(&r);
    assert!(r.iter().any(|d| has(d, "steps")), "{r:?}");
    let r = c.send("alice", "eval", Some(&s), &[("code", "oom")]);
    assert_one_done(&r);
    assert!(r.iter().any(|d| has(d, "no-mem")), "{r:?}");
}

#[test]
fn interrupt_with_nothing_running_is_session_idle() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send("alice", "interrupt", Some(&s), &[("interrupt-id", "7")]);
    assert_one_done(&r);
    assert!(has(&r[0], "session-idle"));
}

#[test]
fn eval_without_a_session_runs_in_a_fresh_one_that_closes() {
    let mut c = Core::new(4);
    let r = c.send("alice", "eval", None, &[("code", "42")]);
    assert_one_done(&r);
    assert_eq!(text(&r[0], "value"), "42");
    assert!(c.sessions.is_empty());
    assert_eq!(c.eval.closed, [1]);
    let r = c.send("alice", "eval", None, &[]);
    assert!(has(&r[0], "no-code"));
    // Closed however the eval stops.
    c.send("alice", "eval", None, &[("code", "boom")]);
    c.send("alice", "completions", None, &[("prefix", "m")]);
    c.send("alice", "lookup", None, &[("sym", "map")]);
    assert_eq!(c.eval.closed, [1, 2, 3, 4]);
    assert!(c.sessions.is_empty());
}

#[test]
fn load_file_passes_the_file_and_answers_like_eval() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send(
        "alice",
        "load-file",
        Some(&s),
        &[
            ("file", "in-ns:demo 5"),
            ("file-name", "demo.plj"),
            ("file-path", "src/demo.plj"),
        ],
    );
    assert_one_done(&r);
    assert_eq!(text(&r[1], "value"), "5");
    assert_eq!(text(&r[1], "ns"), "demo");
    assert_eq!(
        c.eval.last_file,
        Some((Some("demo.plj".into()), Some("src/demo.plj".into())))
    );
    let r = c.send("alice", "load-file", Some(&s), &[]);
    assert!(has(&r[0], "no-code"));
}

#[test]
fn describe_lists_the_ops_and_versions() {
    let mut c = Core::new(4);
    let r = c.send("alice", "describe", None, &[]);
    assert_one_done(&r);
    let Some(Value::Dict(ops)) = r[0].get(&b"ops"[..]) else {
        panic!("{r:?}")
    };
    let names: Vec<_> = ops
        .keys()
        .map(|k| std::str::from_utf8(k).unwrap())
        .collect();
    assert_eq!(names, OPS);
    let Some(Value::Dict(v)) = r[0].get(&b"versions"[..]) else {
        panic!()
    };
    let Some(Value::Dict(p)) = v.get(&b"plisp"[..]) else {
        panic!()
    };
    assert_eq!(text(p, "version-string"), "0.1.0");
    // Editors check `versions.nrepl`; the core gives it when the host does not.
    let Some(Value::Dict(n)) = v.get(&b"nrepl"[..]) else {
        panic!("{v:?}")
    };
    assert_eq!(text(n, "version-string"), "1.0.0");
    // describe needs no session and makes none.
    assert_eq!(c.eval.opened, 0);
}

#[test]
fn completions_and_lookup() {
    let mut c = Core::new(4);
    let s = c.clone_new("alice");
    let r = c.send("alice", "completions", Some(&s), &[("prefix", "map")]);
    assert_one_done(&r);
    let Some(Value::List(l)) = r[0].get(&b"completions"[..]) else {
        panic!("{r:?}")
    };
    let cands: Vec<_> = l
        .iter()
        .map(|v| match v {
            Value::Dict(d) => (text(d, "candidate"), text(d, "type"), text(d, "ns")),
            _ => panic!(),
        })
        .collect();
    assert_eq!(
        cands,
        [("map", "function", "user"), ("mapv", "function", "user")]
    );

    let r = c.send("alice", "lookup", Some(&s), &[("sym", "map")]);
    assert_one_done(&r);
    assert_eq!(status(&r[0]), ["done"]);
    let Some(Value::Dict(info)) = r[0].get(&b"info"[..]) else {
        panic!()
    };
    assert_eq!(text(info, "doc"), "Apply f.");

    let r = c.send("alice", "lookup", Some(&s), &[("sym", "nope")]);
    assert!(has(&r[0], "no-info"));
    // No `info` key: CIDER takes any dict there, even an empty one, for a symbol it found.
    assert_eq!(r[0].get(&b"info"[..]), None);
    let r = c.send("alice", "lookup", Some(&s), &[]);
    assert!(has(&r[0], "error"));
}

#[test]
fn an_unknown_op_names_itself() {
    let mut c = Core::new(4);
    let r = c.send("alice", "stdin", None, &[]);
    assert_one_done(&r);
    assert!(has(&r[0], "error") && has(&r[0], "unknown-op"));
    assert_eq!(text(&r[0], "op"), "stdin");
}

#[test]
fn classpath_is_empty_because_plisp_has_none() {
    // vim-fireplace asks for the classpath on connect; without this op it evaluates `System/getProperty`.
    let mut c = Core::new(4);
    let r = c.send("alice", "classpath", Some(""), &[]);
    assert_one_done(&r);
    assert_eq!(r[0].get(&b"classpath"[..]), Some(&Value::List(Vec::new())));
}
