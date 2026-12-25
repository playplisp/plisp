//! The `plisp_nrepl.h` calls (LIB1-C3): a TCP loopback `plisp_nrepl::Transport` and a `plisp_nrepl::Evaluator`
//! over one `plisp-embed` instance. Everything runs on the thread that calls `plisp_nrepl_poll`.
//!
//! What is still open (named so the adapters batch picks it up): `*1`, `*2`, `*3` and `*e` per session
//! (they are the instance's, shared by every session). An editor `interrupt` during an eval is seen within about 10 ms
//! (`Plisp::set_poll`, which polls the transport through the core's `EvalHost::interrupted`).
//! Text a form prints goes out as it is printed. `completions` and `lookup` answer from p'lisp's own `apropos` and `doc`.
#![allow(clippy::missing_safety_doc, non_camel_case_types)]

use crate::capi::Instance;
use plisp_embed::Status;
use ::plisp_nrepl::{
    Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, NoAudit, PeerId, Server,
    SessionError, Stop, Stream, Transport, TransportError,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::collections::{BTreeMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

/// The largest message a connection may buffer before it is closed (the core refuses bigger ones anyway).
const MAX_BUFFER: usize = Config::MAX_MESSAGE + 1024;

// ---- the evaluator ------------------------------------------------------------------------------------------

/// Evaluates into the instance at `inst`. The header requires the listener to stop before `plisp_free`.
pub struct Eval {
    inst: *const Instance,
}

/// Set by a host that is shutting down (`plisp nrepl-server` on Ctrl-C or SIGTERM): evals still queued by an editor
/// do not run, and the one in progress stops. An atomic store, so a signal handler may set it.
pub static STOPPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A session remembers its namespace; the instance's globals are shared.
pub struct Session {
    ns: String,
}

impl Eval {
    fn inst(&self) -> &Instance {
        // SAFETY: plisp_nrepl_start took a live instance, and plisp_nrepl_stop runs before plisp_free.
        unsafe { &*self.inst }
    }

    /// Eval `src` and print the result as EDN, inside a frame so no handle outlives the call.
    fn eval_print(&self, src: &str) -> Result<String, (Status, String)> {
        let p = self.inst().plisp();
        let f = p.frame_push();
        let r = p
            .eval(src)
            .and_then(|v| p.print_edn(v))
            .map_err(|s| (s, p.error()));
        let _ = p.frame_pop(f);
        r
    }

    fn current_ns(&self) -> String {
        self.inst().plisp().current_ns_name()
    }
}

impl Evaluator for Eval {
    type Session = Session;

    fn open_session(&mut self) -> Result<Session, SessionError> {
        Ok(Session { ns: self.current_ns() })
    }

    fn clone_session(&mut self, from: &Session) -> Result<Session, SessionError> {
        Ok(Session { ns: from.ns.clone() })
    }

    fn eval(
        &mut self,
        session: &mut Session,
        code: &str,
        ns: Option<&str>,
        _file: Option<&FileInfo<'_>>,
        host: &mut dyn EvalHost,
    ) -> EvalOutcome {
        if STOPPING.load(std::sync::atomic::Ordering::Relaxed) {
            return EvalOutcome { values: Vec::new(), ns: session.ns.clone(), stop: Stop::Interrupted };
        }
        // The editor's namespace is its session's; the game's own namespace is put back afterwards.
        let ns = ns.unwrap_or(&session.ns).to_string();
        let p = self.inst().plisp();
        let f = p.frame_push();
        // An editor's `interrupt` arrives on the socket while this thread evaluates. The cancel check polls the host
        // (at most every 10 ms), which reads the socket and answers `true` for an interrupt of this session. The
        // pointer is only used while `p.eval_each_in_ns` below runs, and is cleared before `host` is used again.
        // SAFETY: erases the lifetime of `host`; see above.
        let hostp: *mut (dyn EvalHost + 'static) = unsafe { std::mem::transmute::<*mut dyn EvalHost, _>(&mut *host) };
        let last = std::cell::Cell::new(Instant::now());
        p.set_poll(Some(Rc::new(move || {
            if STOPPING.load(std::sync::atomic::Ordering::Relaxed) {
                return true;
            }
            if last.get().elapsed() < Duration::from_millis(10) {
                return false;
            }
            last.set(Instant::now());
            // SAFETY: `hostp` points at `host`, which outlives the eval this hook runs in.
            unsafe { (*hostp).interrupted() }
        })));
        // Printed text goes to the editor as it is printed (an `out` reply each), through the same pointer.
        let hostp2 = hostp;
        p.set_out(Some(Rc::new(move |t: &str| {
            // SAFETY: as above.
            unsafe { (*hostp2).print(Stream::Out, t) };
        })));
        // The hooks hold `hostp`, so they are cleared on every way out, a panic included. A panic also poisons the
        // instance, as `plisp_eval` does.
        struct Clear<'a>(&'a Instance);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                self.0.plisp().set_poll(None);
                self.0.plisp().set_out(None);
                if std::thread::panicking() {
                    self.0.panicked.set(true);
                }
            }
        }
        let clear = Clear(self.inst());
        let (vals, r, after, missing) = p.eval_each_in_ns(Some(&ns), code);
        drop(clear);
        let mut values: Vec<String> = Vec::new();
        let mut unprintable = false;
        for v in vals {
            match p.print_edn(v) {
                Ok(t) => values.push(t),
                Err(_) => {
                    unprintable = true;
                    break;
                }
            }
        }
        let err = p.error();
        let _ = p.frame_pop(f);
        if !missing {
            session.ns = after;
        }
        let stop = match r {
            Ok(()) if missing => Stop::NamespaceNotFound,
            Ok(()) if unprintable => Stop::Error("a value cannot be printed whole".into()),
            Ok(()) => Stop::Done,
            Err(Status::Steps) => Stop::Steps,
            Err(Status::Interrupted) => Stop::Interrupted,
            Err(Status::NoMem) => Stop::NoMem,
            Err(_) => Stop::Error(err),
        };
        EvalOutcome { values, ns: session.ns.clone(), stop }
    }

    fn completions(&mut self, s: &Session, prefix: &str, ns: Option<&str>) -> Vec<Completion> {
        if !symbol_text(prefix) {
            return Vec::new();
        }
        // `apropos` matches anywhere in the name; keep names that start with the typed text, from the namespaces
        // the editor can see without a qualifier (clojure.core and its own), or from the one it typed.
        let (qual, name) = match prefix.rsplit_once('/') {
            Some((q, n)) => (Some(q), n),
            None => (None, prefix),
        };
        let own = ns.unwrap_or(&s.ns);
        let Ok(list) = self.eval_print(&format!("(apropos \"{name}\")")) else {
            return Vec::new();
        };
        let mut out: Vec<Completion> = list
            .trim_matches(|c| c == '(' || c == ')')
            .split_whitespace()
            .filter_map(|full| {
                let (vns, vname) = full.rsplit_once('/').unwrap_or(("", full));
                let visible = match qual {
                    Some(q) => vns == q,
                    None => vns == "clojure.core" || vns == own,
                };
                (visible && vname.starts_with(name)).then(|| Completion {
                    candidate: if qual.is_some() { format!("{vns}/{vname}") } else { vname.to_string() },
                    ns: Some(vns.to_string()),
                    kind: "function".into(),
                })
            })
            .collect();
        out.sort_by(|a, b| a.candidate.cmp(&b.candidate));
        out.dedup_by(|a, b| a.candidate == b.candidate);
        out
    }

    fn lookup(&mut self, s: &Session, sym: &str, ns: Option<&str>) -> Option<Vec<(String, String)>> {
        if !symbol_text(sym) {
            return None;
        }
        // `(doc sym)` prints a dashed line, `ns/name`, the arglists and the docstring, and nothing for an unknown
        // symbol.
        let ns = ns.unwrap_or(&s.ns).to_string();
        let p = self.inst().plisp();
        let f = p.frame_push();
        let printed = Rc::new(RefCell::new(String::new()));
        let sink = Rc::clone(&printed);
        p.set_out(Some(Rc::new(move |t: &str| sink.borrow_mut().push_str(t))));
        let _ = p.eval_in_ns(Some(&ns), &format!("(doc {sym})"));
        p.set_out(None);
        let _ = p.frame_pop(f);
        let text = printed.take();
        let mut lines = text.lines().filter(|l| !l.starts_with("-----"));
        let full = lines.next()?.trim();
        let (vns, name) = full.rsplit_once('/').unwrap_or(("", full));
        let mut info = vec![("name".to_string(), name.to_string())];
        if !vns.is_empty() {
            info.push(("ns".into(), vns.into()));
        }
        let rest: Vec<&str> = lines.collect();
        let arglists = rest.iter().find(|l| l.starts_with('(') || l.trim_start().starts_with('(')).map(|l| l.trim());
        if let Some(a) = arglists {
            info.push(("arglists-str".into(), a.trim_matches(|c| c == '(' || c == ')').to_string()));
        }
        let doc: Vec<&str> = rest
            .iter()
            .filter(|l| l.starts_with("  ") && !arglists.is_some_and(|a| l.trim() == a))
            .map(|l| l.trim())
            .collect();
        if !doc.is_empty() {
            info.push(("doc".into(), doc.join("\n")));
        }
        Some(info)
    }

    fn versions(&self) -> Vec<(String, String)> {
        vec![("plisp".into(), env!("CARGO_PKG_VERSION").into())]
    }
}

/// True when `t` is only symbol characters, so it can sit inside a form or a string without quoting.
fn symbol_text(t: &str) -> bool {
    !t.is_empty() && t.len() < 128 && t.chars().all(|c| c.is_alphanumeric() || "-_*+!?<>=./'&%$".contains(c))
}

// ---- the transport ------------------------------------------------------------------------------------------

struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

/// TCP on 127.0.0.1, non-blocking, framed by bencode: each complete top-level value is one message.
pub struct Tcp {
    listener: TcpListener,
    conns: BTreeMap<String, Conn>,
    inbox: VecDeque<Incoming>,
    /// Connections that closed since the last `take_gone`: the server closes their sessions.
    gone: Vec<PeerId>,
    next: u64,
}

impl Tcp {
    fn bind(port: u16) -> std::io::Result<Tcp> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        Ok(Tcp { listener, conns: BTreeMap::new(), inbox: VecDeque::new(), gone: Vec::new(), next: 0 })
    }

    /// Accept what is waiting and read what has arrived; whole messages go to the inbox.
    fn pump(&mut self) {
        while let Ok((stream, addr)) = self.listener.accept() {
            if !addr.ip().is_loopback() || stream.set_nonblocking(true).is_err() {
                continue;
            }
            let _ = stream.set_nodelay(true);
            self.next += 1;
            self.conns.insert(format!("tcp:{}", self.next), Conn { stream, buf: Vec::new() });
        }
        let mut dead = Vec::new();
        let mut chunk = [0u8; 4096];
        for (id, c) in self.conns.iter_mut() {
            loop {
                match c.stream.read(&mut chunk) {
                    Ok(0) => {
                        dead.push(id.clone());
                        break;
                    }
                    Ok(n) => c.buf.extend_from_slice(&chunk[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        dead.push(id.clone());
                        break;
                    }
                }
            }
            loop {
                match frame_len(&c.buf) {
                    Frame::Whole(n) => {
                        let bytes: Vec<u8> = c.buf.drain(..n).collect();
                        self.inbox.push_back(Incoming { peer: PeerId(id.clone()), bytes });
                    }
                    Frame::More if c.buf.len() <= MAX_BUFFER => break,
                    _ => {
                        dead.push(id.clone());
                        break;
                    }
                }
            }
        }
        for id in dead {
            self.conns.remove(&id);
            self.gone.push(PeerId(id));
        }
    }

    /// The peers whose connection closed since the last call.
    fn take_gone(&mut self) -> Vec<PeerId> {
        std::mem::take(&mut self.gone)
    }
}

impl Transport for Tcp {
    fn recv(&mut self, _wait_ms: u32) -> Option<Incoming> {
        self.pump();
        self.inbox.pop_front()
    }

    /// During an eval: read what has arrived and hand over the next whole message. The core keeps the ones that are
    /// not an `interrupt` for the running session until the eval returns.
    fn poll_interrupt(&mut self) -> Option<Incoming> {
        self.pump();
        self.inbox.pop_front()
    }

    fn send(&mut self, to: &PeerId, bytes: &[u8]) -> Result<(), TransportError> {
        let c = self.conns.get_mut(&to.0).ok_or(TransportError::Gone)?;
        // A short blocking write: replies are small, and a stuck editor must not hang the game forever.
        let _ = c.stream.set_nonblocking(false);
        let _ = c.stream.set_write_timeout(Some(Duration::from_millis(500)));
        let r = c.stream.write_all(bytes).map_err(|_| TransportError::Gone);
        let _ = c.stream.set_nonblocking(true);
        if r.is_err() {
            self.conns.remove(&to.0);
            self.gone.push(to.clone());
        }
        r
    }

    fn is_loopback(&self, peer: &PeerId) -> bool {
        // Only loopback connections are accepted (`pump`).
        self.conns.contains_key(&peer.0)
    }
}

enum Frame {
    Whole(usize),
    More,
    Bad,
}

/// The length of the first complete bencode value in `b`.
fn frame_len(b: &[u8]) -> Frame {
    fn value(b: &[u8], at: usize, depth: u32) -> Result<usize, bool> {
        // Err(true) = need more bytes, Err(false) = malformed.
        if depth > 64 {
            return Err(false);
        }
        let c = *b.get(at).ok_or(true)?;
        match c {
            b'i' => {
                let end = b[at..].iter().position(|&x| x == b'e').ok_or(true)?;
                Ok(at + end + 1)
            }
            b'l' | b'd' => {
                let mut i = at + 1;
                loop {
                    match b.get(i) {
                        None => return Err(true),
                        Some(b'e') => return Ok(i + 1),
                        Some(_) => i = value(b, i, depth + 1)?,
                    }
                }
            }
            b'0'..=b'9' => {
                let colon = b[at..].iter().position(|&x| x == b':').ok_or(true)?;
                let digits = std::str::from_utf8(&b[at..at + colon]).map_err(|_| false)?;
                let n: usize = digits.parse().map_err(|_| false)?;
                // A length past the buffer cap can never complete: malformed, not "wait for more".
                let end = (at + colon + 1).checked_add(n).filter(|e| *e <= MAX_BUFFER).ok_or(false)?;
                if end > b.len() { Err(true) } else { Ok(end) }
            }
            _ => Err(false),
        }
    }
    if b.is_empty() {
        return Frame::More;
    }
    match value(b, 0, 0) {
        Ok(n) => Frame::Whole(n),
        Err(true) => Frame::More,
        Err(false) => Frame::Bad,
    }
}

// ---- the C calls --------------------------------------------------------------------------------------------

/// `plisp_nrepl*`.
pub struct plisp_nrepl {
    server: Server<Eval, NoAudit>,
    tcp: Tcp,
    port: u16,
    start: Instant,
    /// The instance this server evaluates on (`plisp_nrepl_stop` runs before `plisp_free`).
    inst: *const Instance,
}

/// A fresh 128-bit epoch from the OS-seeded hasher (no extra dependency).
fn epoch() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    let mut out = [0u8; 16];
    for half in out.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(Instant::now().elapsed().as_nanos());
        half.copy_from_slice(&h.finish().to_le_bytes());
    }
    out
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_nrepl_start(p: *mut Instance, port: u16, out: *mut *mut plisp_nrepl) -> i32 {
    let Some(inst) = (unsafe { p.as_ref() }) else {
        return Status::BadHandle as i32;
    };
    if out.is_null() {
        return Status::BadHandle as i32;
    }
    let tcp = match Tcp::bind(port) {
        Ok(t) => t,
        Err(e) => {
            let m = format!("nREPL could not listen on 127.0.0.1:{port}: {e}");
            inst.plisp().set_error(&m);
            inst.set_err(&m);
            return Status::Error as i32;
        }
    };
    let port = tcp.listener.local_addr().map(|a| a.port()).unwrap_or(port);
    // The core's default cap of 4 sessions is sized for a microcontroller. A desktop host serving stock editors needs
    // more: CIDER opens two sessions per REPL, Calva two or three, and a second editor or a test suite adds more.
    let mut cfg = Config::new(Auth::Loopback);
    cfg.max_sessions = 64;
    // TCP never delivers a message twice, and every editor numbers its messages from 1: keep no old replies to send again.
    cfg.dedupe = 0;
    let mut server = Server::new(cfg, Eval { inst: p }, NoAudit);
    server.enable(epoch());
    let n = Box::new(plisp_nrepl { server, tcp, port, start: Instant::now(), inst: p });
    unsafe { *out = Box::into_raw(n) };
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_nrepl_port(n: *const plisp_nrepl, port: *mut u16) -> i32 {
    match (unsafe { n.as_ref() }, port.is_null()) {
        (Some(n), false) => {
            unsafe { *port = n.port };
            0
        }
        _ => Status::BadHandle as i32,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_nrepl_poll(n: *mut plisp_nrepl, wait_ms: u32) -> i32 {
    unsafe { poll_max(n, wait_ms, usize::MAX) }
}

/// Like `plisp_nrepl_poll`, but answers at most `max` messages. `plisp nrepl-server` takes one at a time, so a stop
/// signal is seen between two evals, not after every message an editor has queued.
///
/// # Safety
/// The same as `plisp_nrepl_poll`.
pub unsafe fn poll_max(n: *mut plisp_nrepl, wait_ms: u32, max: usize) -> i32 {
    let Some(n) = (unsafe { n.as_mut() }) else {
        return Status::BadHandle as i32;
    };
    // After a panic in an eval the instance is poisoned, as for `plisp_eval`: nothing runs on it again.
    if unsafe { &*n.inst }.panicked.get() {
        return Status::Panic as i32;
    }
    let r = catch_unwind(AssertUnwindSafe(|| {
        let deadline = Instant::now() + Duration::from_millis(u64::from(wait_ms));
        let mut handled = false;
        let mut taken = 0usize;
        loop {
            while taken < max
                && let Some(msg) = n.tcp.recv(0)
            {
                let now = n.start.elapsed().as_millis() as u64;
                n.server.handle(msg, &mut n.tcp, now);
                handled = true;
                taken += 1;
            }
            // After the messages: a connection's sessions go once the messages it sent were handled. (A message that arrives
            // in the same read as the close is refused, since `pump` already dropped the connection.)
            for peer in n.tcp.take_gone() {
                n.server.peer_gone(&peer);
            }
            if handled || taken >= max || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        n.server.tick(n.start.elapsed().as_millis() as u64);
    }));
    match r {
        Ok(()) => 0,
        Err(_) => Status::Panic as i32,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn plisp_nrepl_stop(n: *mut plisp_nrepl) {
    if !n.is_null() {
        let b = unsafe { Box::from_raw(n) };
        let _ = catch_unwind(AssertUnwindSafe(|| drop(b)));
    }
}

#[cfg(test)]
mod tests {
    use super::{Frame, frame_len};

    #[test]
    fn frames_split_a_stream_into_messages() {
        assert!(matches!(frame_len(b"d2:op5:clonee"), Frame::Whole(13)));
        assert!(matches!(frame_len(b"d2:op5:clo"), Frame::More));
        assert!(matches!(frame_len(b"d2:opi3ee d"), Frame::Whole(9)));
        assert!(matches!(frame_len(b"x"), Frame::Bad));
        assert!(matches!(frame_len(b"d4:listl1:ai2eee"), Frame::Whole(16)));
        // A length that overflows or passes the cap is malformed, never "wait for more" (review finding).
        assert!(matches!(frame_len(b"l18446744073709551595:"), Frame::Bad));
        assert!(matches!(frame_len(b"d99999999:"), Frame::Bad));
    }
}
