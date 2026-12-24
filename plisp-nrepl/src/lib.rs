//! plisp-nrepl: the shared nREPL core of p'lisp (LIB1 nREPL batch; CADR-0224, CADR-0231;
//! `docs/design/embed-nrepl.md`; plan `docs/plans/lib1-nrepl.md`).
//!
//! The core takes one whole bencode message and sends zero or more replies. It owns no socket and no thread: a
//! [`Transport`] moves messages, an [`Evaluator`] runs code, and the host decides both. The same core serves
//! `plisp-embed`, `plisp nrepl-server` and later the device.
//!
//! **One message, in this order** (CADR-0231 §6): size limit → decode → enabled → [`auth::Gate::authenticate`]
//! (MAC or token or loopback, then epoch) → the redelivery ring on `(client, id)` (a redelivery gets its stored
//! replies, sent to the peer that got them first) → [`auth::Gate::check_seq`] (replay) → read-only and the audit
//! hook → [`ops::dispatch`] → sign → store in the ring → send. A refusal before the message is shown genuine sends
//! nothing; a genuine but stale one (`WrongEpoch`, `Replay`) gets one signed hint.
//!
//! **During an eval** a message taken by `Transport::poll_interrupt` goes through the same order up to `check_seq`
//! at once, so `seq` is checked in arrival order; an `interrupt` for the running session stops it, and every other
//! admitted message waits in the backlog until the eval returns.
//!
//! **One limit.** While an eval runs, `ops::dispatch` holds the sessions, so the gate cannot ask which clients have
//! one: a message from a client the gate does not know yet, arriving while the client table is full, is refused
//! (`TooManyClients`) instead of making room. Every other message is handled as when no eval runs.
//!
//! Owners: `eval.rs`, `transport.rs`, `config.rs` LIB1-N0 (frozen); `bencode.rs` and `dedupe.rs` LIB1-N1;
//! `session.rs` and `ops.rs` LIB1-N2; `auth.rs` LIB1-N3; this file LIB1-N4.
#![no_std]

extern crate alloc;

pub mod auth;
pub mod bencode;
pub mod config;
pub mod dedupe;
pub mod eval;
pub mod ops;
pub mod session;
pub mod transport;

pub use config::{Audit, AuditEvent, AuditKind, Auth, Config, Epoch, NoAudit, Refusal, Verdict};
pub use eval::{
    Completion, EvalHost, EvalOutcome, Evaluator, FileInfo, SessionError, Stop, Stream,
};
pub use transport::{Incoming, MemoryTransport, PeerId, Transport, TransportError};

/// How long `Server::serve` waits in `Transport::recv` before it closes idle sessions and looks again.
pub const TICK_MS: u32 = 1000;

/// At most this many messages wait in the backlog during one eval; past it, the rest stay in the transport until the
/// eval ends (so a flood cannot grow RAM without bound while code runs).
pub const MAX_BACKLOG: usize = 16;

/// At most this many messages are taken from the transport per interrupt check, so a steady stream cannot hold the
/// eval inside one check.
pub const POLL_PER_CHECK: usize = 4;

use alloc::collections::VecDeque;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use auth::{Admitted, Gate, PeerFacts};
use bencode::{Dict, Value};
use dedupe::Dedupe;
use session::Sessions;

/// A message that passed the gate (genuine, current, not a redelivery, `seq` taken) and waits to run.
struct Pending {
    peer: PeerId,
    msg: Dict,
    adm: Admitted,
}

/// One nREPL server: a configuration, an evaluator, an audit hook and the core's state.
pub struct Server<E: Evaluator, A: Audit = NoAudit> {
    config: Config,
    eval: E,
    audit: A,
    gate: Gate,
    dedupe: Dedupe,
    sessions: Sessions<E::Session>,
    /// Messages admitted during an eval (authenticated and `seq`-checked on arrival), waiting their turn.
    backlog: VecDeque<Pending>,
}

impl<E: Evaluator, A: Audit> Server<E, A> {
    /// A server with `config` (disabled unless `config.enabled`), over `eval`, reporting to `audit`.
    pub fn new(config: Config, eval: E, audit: A) -> Self {
        Server {
            dedupe: Dedupe::new(config.dedupe),
            sessions: Sessions::new(config.max_sessions, config.idle_ms),
            config,
            eval,
            audit,
            gate: Gate::new(),
            backlog: VecDeque::new(),
        }
    }

    /// Turn the server on with a fresh 128-bit `epoch` the host drew from its random source, and forget every
    /// client's `seq` (`Gate::reset`) (CADR-0231 §1–§2).
    pub fn enable(&mut self, epoch: Epoch) {
        self.config.epoch = epoch;
        self.config.enabled = true;
        self.gate.reset();
        // Replies stored under the old epoch must never answer a request of the new one.
        self.dedupe = Dedupe::new(self.config.dedupe);
        self.backlog.clear();
    }

    /// Turn it off: nothing is answered, open sessions stay until they idle out.
    pub fn disable(&mut self) {
        self.config.enabled = false;
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The evaluator (for a host that also uses it directly).
    pub fn evaluator(&mut self) -> &mut E {
        &mut self.eval
    }

    /// The audit hook.
    pub fn audit(&mut self) -> &mut A {
        &mut self.audit
    }

    /// Open sessions, over all clients.
    pub fn sessions(&self) -> usize {
        self.sessions.len()
    }

    /// Run one message through the order of CADR-0231 §6, sending replies on `t`, then every message that waited
    /// in the backlog meanwhile. `now_ms` is the server's one clock: it marks session and client use, and is what
    /// `OpHost::now_ms` returns.
    pub fn handle<T: Transport>(&mut self, msg: Incoming, t: &mut T, now_ms: u64) {
        let sessions = &self.sessions;
        let admitted = admit(
            &self.config,
            &mut self.gate,
            &self.dedupe,
            &mut self.audit,
            t,
            msg,
            now_ms,
            &|c| sessions.has_client(c),
            &|_, _| false,
        );
        if let Some(p) = admitted {
            self.run(p, t, now_ms);
        }
        while let Some(p) = self.backlog.pop_front() {
            self.run(p, t, now_ms);
        }
    }

    /// Close idle sessions and forget idle clients (`Sessions::close_idle`, `Gate::forget_idle`) as of `now_ms`.
    pub fn tick(&mut self, now_ms: u64) {
        for s in self.sessions.close_idle(now_ms) {
            self.eval.close_session(s);
        }
        let sessions = &self.sessions;
        self.gate
            .forget_idle(&self.config, now_ms, &|c| sessions.has_client(c));
    }

    /// The connection of `peer` went away. Under `Auth::Loopback` and `Auth::Token` the client id is the peer, so its
    /// sessions can never be used again: close them now instead of holding the session cap until `idle_ms`. Editors
    /// open two or three sessions per connection and reconnect often, so without this a few reconnects fill
    /// `Config::max_sessions` and every new `clone` answers `session-limit`. Under `Auth::Mac` the client id is
    /// the signed `client` field and survives a reconnect (CADR-0231 §2), so nothing closes.
    pub fn peer_gone(&mut self, peer: &PeerId) {
        if matches!(self.config.auth, Auth::Mac { .. }) {
            return;
        }
        for s in self.sessions.close_client(&peer.0) {
            self.eval.close_session(s);
        }
    }

    /// Until `t.is_closed()`: take `t.recv(TICK_MS)`; read `now()` once per round and pass it to `handle` and
    /// `tick`. A blocking transport still returns every `TICK_MS`, so idle sessions close on time. (`handle` empties
    /// the backlog itself, so nothing waits across rounds.)
    pub fn serve<T: Transport>(&mut self, t: &mut T, now: &mut dyn FnMut() -> u64) {
        while !t.is_closed() {
            // `recv` may wait up to `TICK_MS`: read the clock after it, so the message is stamped when it arrived.
            let m = t.recv(TICK_MS);
            let now_ms = now();
            if let Some(m) = m {
                self.handle(m, t, now_ms);
            }
            self.tick(now_ms);
        }
    }

    /// Read-only mode, the audit hook, then the op; every reply is signed and sent as it comes, and kept in the ring.
    fn run<T: Transport>(&mut self, p: Pending, t: &mut T, now_ms: u64) {
        let Pending { peer, msg, adm } = p;
        let op = bencode::text(&msg, "op").unwrap_or("");
        let id = msg.get(b"id".as_slice()).cloned();
        let id_bytes = id_of(&msg);
        let session = bencode::text(&msg, "session").map(|s| s.to_string());
        let code = match op {
            "eval" => bencode::text(&msg, "code"),
            "load-file" => bencode::text(&msg, "file"),
            _ => None,
        };
        let mut out = Out {
            t: &mut *t,
            cfg: &self.config,
            gate: &mut self.gate,
            dedupe: &mut self.dedupe,
            audit: &mut self.audit,
            backlog: &mut self.backlog,
            peer: &peer,
            adm: &adm,
            id,
            session: session.clone(),
            running: (op == "eval" || op == "load-file")
                .then(|| (session.clone(), id_bytes.clone())),
            req_id: id_bytes.clone(),
            now_ms,
            sent: Vec::new(),
        };
        let refused = match out.gate.allow_op(out.cfg, op, code) {
            Err(why) => Some(why),
            Ok(()) if code.is_some() => {
                let e = AuditEvent {
                    peer: &peer,
                    client: Some(&adm.client),
                    session: session.as_deref(),
                    op: Some(op),
                    len: code.map_or(0, str::len),
                    kind: AuditKind::Eval,
                };
                match out.audit.event(&e) {
                    Verdict::Allow => None,
                    Verdict::Refuse => Some(Refusal::AuditRefused),
                }
            }
            Ok(()) => None,
        };
        match refused {
            Some(why) => {
                let e = AuditEvent {
                    peer: &peer,
                    client: Some(&adm.client),
                    session: session.as_deref(),
                    op: Some(op),
                    len: code.map_or(0, str::len),
                    kind: AuditKind::Refused(why),
                };
                out.audit.event(&e);
                let mut d = Dict::new();
                d.insert(b"status".to_vec(), status(&["done", "error", "refused"]));
                ops::OpHost::emit(&mut out, d);
            }
            None => {
                let req = ops::Request {
                    op,
                    id: &id_bytes,
                    client: &adm.client,
                    session: session.as_deref(),
                    msg: &msg,
                };
                ops::dispatch(&mut self.sessions, &mut self.eval, &req, &mut out);
            }
        }
        let sent = core::mem::take(&mut out.sent);
        drop(out);
        // A request with no `id` cannot be told from the next one, so it is never stored (nor looked up).
        if !id_bytes.is_empty() {
            self.dedupe.put(&adm.client, &id_bytes, &peer, sent);
        }
    }
}

/// The request's `id` as bytes (empty when it has none: nREPL clients always send one).
fn id_of(msg: &Dict) -> Vec<u8> {
    match msg.get(b"id".as_slice()) {
        Some(Value::Bytes(b)) => b.clone(),
        Some(Value::Int(i)) => i.to_string().into_bytes(),
        _ => Vec::new(),
    }
}

fn status(items: &[&str]) -> Value {
    Value::List(
        items
            .iter()
            .map(|s| Value::Bytes(s.as_bytes().to_vec()))
            .collect(),
    )
}

fn refuse<A: Audit>(audit: &mut A, peer: &PeerId, client: Option<&str>, len: usize, why: Refusal) {
    audit.event(&AuditEvent {
        peer,
        client,
        session: None,
        op: None,
        len,
        kind: AuditKind::Refused(why),
    });
}

/// Steps up to `check_seq` of CADR-0231 §6 for one message. `Some` when it should run; `None` when it was refused
/// (audited; a signed hint sent for a genuine but stale message) or was a redelivery (its stored replies sent again
/// to the peer that got them first).
#[allow(clippy::too_many_arguments)]
fn admit<T: Transport, A: Audit>(
    cfg: &Config,
    gate: &mut Gate,
    dedupe: &Dedupe,
    audit: &mut A,
    t: &mut T,
    inc: Incoming,
    now_ms: u64,
    has_session: &dyn Fn(&str) -> bool,
    in_flight: &dyn Fn(&str, &[u8]) -> bool,
) -> Option<Pending> {
    let Incoming { peer, bytes } = inc;
    let len = bytes.len();
    if len > cfg.max_message {
        refuse(audit, &peer, None, len, Refusal::TooBig);
        return None;
    }
    // A signed message must be canonical (the MAC is over its one encoding); the unsigned modes take any key order,
    // as stock editors write it.
    let decoded = match cfg.auth {
        Auth::Mac { .. } => bencode::decode(&bytes),
        _ => bencode::decode_lenient(&bytes),
    };
    let Ok(msg) = decoded else {
        refuse(audit, &peer, None, len, Refusal::Malformed);
        return None;
    };
    if !cfg.enabled {
        refuse(audit, &peer, None, len, Refusal::Disabled);
        return None;
    }
    let facts = PeerFacts {
        loopback: t.is_loopback(&peer),
        secure: t.is_secure(&peer),
    };
    let adm = match gate.authenticate(cfg, &peer, &msg, facts) {
        Ok(a) => a,
        Err(why) => {
            refuse(audit, &peer, None, len, why);
            if why == Refusal::WrongEpoch {
                let _ = t.send(&peer, &bencode::encode(&gate.hint(cfg, &msg, why)));
            }
            return None;
        }
    };
    let id = id_of(&msg);
    // A redelivery of a request that is running or waiting has no stored replies yet: drop it silently (its replies
    // are on their way), never answer it with a `seq-low` hint.
    if !id.is_empty() && in_flight(&adm.client, &id) {
        return None;
    }
    if id.is_empty() {
        // No id: nothing to look up in the ring.
    } else if let Some((first_peer, replies)) = dedupe.get(&adm.client, &id) {
        let first_peer = first_peer.clone();
        let replies: Vec<Vec<u8>> = replies.to_vec();
        for r in &replies {
            let _ = t.send(&first_peer, r);
        }
        return None;
    }
    if let Some(seq) = adm.seq
        && let Err(why) = gate.check_seq(cfg, &adm.client, seq, now_ms, has_session)
    {
        refuse(audit, &peer, Some(&adm.client), len, why);
        if why == Refusal::Replay {
            let _ = t.send(&peer, &bencode::encode(&gate.hint(cfg, &msg, why)));
        }
        return None;
    }
    Some(Pending { peer, msg, adm })
}

/// The `OpHost` of one running request: replies get the request's `id` and `session`, are signed for its client,
/// sent at once, and kept for the ring; an eval's interrupt check reads the transport.
struct Out<'a, T: Transport, A: Audit> {
    t: &'a mut T,
    cfg: &'a Config,
    gate: &'a mut Gate,
    dedupe: &'a mut Dedupe,
    audit: &'a mut A,
    backlog: &'a mut VecDeque<Pending>,
    peer: &'a PeerId,
    adm: &'a Admitted,
    id: Option<Value>,
    session: Option<String>,
    /// For `eval` and `load-file`: the request's session and id, which an `interrupt` must name.
    running: Option<(Option<String>, Vec<u8>)>,
    /// The running request's id (empty when it has none).
    req_id: Vec<u8>,
    now_ms: u64,
    sent: Vec<Vec<u8>>,
}

impl<T: Transport, A: Audit> Out<'_, T, A> {
    /// Sign, encode and send `reply` to `peer` for request `adm`; the bytes sent.
    fn send_to(&mut self, peer: &PeerId, adm: &Admitted, mut reply: Dict) -> Vec<u8> {
        self.gate.sign(self.cfg, adm, &mut reply);
        let bytes = bencode::encode(&reply);
        let _ = self.t.send(peer, &bytes);
        bytes
    }

    /// Is `p` an `interrupt` for the request that is running: the same client and session, and the running id when
    /// it names one?
    fn interrupts_this(&self, p: &Pending) -> bool {
        let Some((Some(session), id)) = &self.running else {
            return false;
        };
        bencode::text(&p.msg, "op") == Some("interrupt")
            && p.adm.client == self.adm.client
            && bencode::text(&p.msg, "session") == Some(session.as_str())
            && match p.msg.get(b"interrupt-id".as_slice()) {
                Some(Value::Bytes(b)) => b == id,
                Some(Value::Int(i)) => i.to_string().as_bytes() == id.as_slice(),
                Some(_) => false,
                None => true,
            }
    }
}

impl<T: Transport, A: Audit> ops::OpHost for Out<'_, T, A> {
    fn now_ms(&self) -> u64 {
        self.now_ms
    }

    fn emit(&mut self, mut reply: Dict) {
        if let Some(id) = &self.id {
            reply.insert(b"id".to_vec(), id.clone());
        }
        if let Some(s) = &self.session {
            reply.insert(b"session".to_vec(), Value::Bytes(s.as_bytes().to_vec()));
        }
        let (peer, adm) = (self.peer, self.adm);
        let bytes = self.send_to(peer, adm, reply);
        self.sent.push(bytes);
    }

    fn interrupted(&mut self) -> bool {
        for _ in 0..POLL_PER_CHECK {
            if self.backlog.len() >= MAX_BACKLOG {
                // Full: leave the rest in the transport until the eval ends.
                break;
            }
            let Some(inc) = self.t.poll_interrupt() else {
                break;
            };
            let (client, req_id, backlog) = (&self.adm.client, &self.req_id, &*self.backlog);
            let in_flight = |c: &str, id: &[u8]| {
                (c == client.as_str() && id == req_id.as_slice())
                    || backlog
                        .iter()
                        .any(|p| p.adm.client == c && id_of(&p.msg) == id)
            };
            // The sessions are held by the running op: a new client cannot evict an idle one now (see the header).
            let Some(p) = admit(
                self.cfg,
                self.gate,
                &*self.dedupe,
                self.audit,
                self.t,
                inc,
                self.now_ms,
                &|_| true,
                &in_flight,
            ) else {
                continue;
            };
            if self.interrupts_this(&p) {
                // Answer the interrupt itself; the eval ends with status `interrupted`.
                let mut d = Dict::new();
                for k in [b"id".as_slice(), b"session".as_slice()] {
                    if let Some(v) = p.msg.get(k) {
                        d.insert(k.to_vec(), v.clone());
                    }
                }
                d.insert(b"status".to_vec(), status(&["done"]));
                let bytes = self.send_to(&p.peer, &p.adm, d);
                // A redelivered interrupt gets this answer again from the ring.
                let iid = id_of(&p.msg);
                if !iid.is_empty() {
                    self.dedupe.put(&p.adm.client, &iid, &p.peer, vec![bytes]);
                }
                return true;
            }
            self.backlog.push_back(p);
        }
        false
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn the_defaults_are_off_and_bounded() {
        let c = Config::new(Auth::Mac { key: [7; 32] });
        assert!(!c.enabled);
        assert!(!c.read_only);
        assert_eq!(c.max_message, 64 * 1024);
        assert_eq!(c.max_sessions, 4);
        assert_eq!(c.dedupe, 16);
        assert_eq!(c.max_clients, 64);
        assert_eq!(c.epoch, [0; 16]);
        assert_eq!(Config::MAX_SEQ, 1 << 53);
    }

    #[test]
    fn auth_never_prints_a_secret() {
        let s = std::format!(
            "{:?} {:?}",
            Auth::Mac { key: [0xAB; 32] },
            Auth::Token {
                token: b"hunter2".to_vec()
            }
        );
        assert!(
            !s.contains("171") && !s.contains("hunter2") && !s.contains("AB"),
            "{s}"
        );
    }

    #[test]
    fn only_genuine_messages_are_ever_answered() {
        use Refusal::*;
        for r in [
            Disabled,
            TooBig,
            Malformed,
            MissingAuth,
            BadMac,
            BadToken,
            NotLoopback,
            NotSecure,
            TooManyClients,
        ] {
            assert!(!r.answered(), "{r:?}");
        }
        for r in [WrongEpoch, Replay, ReadOnly, AuditRefused] {
            assert!(r.answered(), "{r:?}");
        }
    }

    #[test]
    fn the_mac_tags_tell_a_request_from_a_reply() {
        assert_ne!(auth::REQ_TAG, auth::REP_TAG);
        assert_eq!(auth::REQ_TAG.len(), auth::REP_TAG.len());
        assert_eq!(auth::EPOCH_LEN, 16);
    }

    #[test]
    fn the_memory_transport_moves_whole_messages_in_order() {
        let mut t = MemoryTransport::new();
        t.push("a", b"d1:xi1ee".to_vec());
        t.push("b", b"d1:xi2ee".to_vec());
        assert_eq!(t.pending(), 2);
        assert!(!t.is_closed());
        let m = t.recv(0).unwrap();
        assert_eq!(
            (m.peer.0.as_str(), m.bytes.as_slice()),
            ("a", &b"d1:xi1ee"[..])
        );
        assert_eq!(t.poll_interrupt().unwrap().peer, PeerId("b".into()));
        assert!(t.recv(0).is_none() && t.poll_interrupt().is_none() && t.is_closed());
        t.send(&PeerId("a".into()), b"d2:ok1:ye").unwrap();
        assert_eq!(t.take_sent(), [(PeerId("a".into()), b"d2:ok1:ye".to_vec())]);
        assert!(t.take_sent().is_empty());
        assert!(!t.is_loopback(&PeerId("a".into())));
        assert!(!t.is_secure(&PeerId("a".into())));
        assert!(MemoryTransport::loopback().is_loopback(&PeerId("a".into())));
        assert!(MemoryTransport::secure().is_secure(&PeerId("a".into())));
    }

    #[test]
    fn describe_lists_the_ten_ops_sorted() {
        assert_eq!(ops::OPS.len(), 10);
        assert!(ops::OPS.windows(2).all(|w| w[0] < w[1]));
    }
}
