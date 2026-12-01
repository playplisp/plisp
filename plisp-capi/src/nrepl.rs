//! The `plisp_nrepl.h` calls (LIB1-C3): a TCP loopback `plisp_nrepl::Transport` and a `plisp_nrepl::Evaluator`
//! over one `plisp-embed` instance. Everything runs on the thread that calls `plisp_nrepl_poll`.
//!
//! What this first cut leaves out (named so the adapters batch picks it up): an editor `interrupt` during an eval
//! (the instance's step budget still stops a runaway loop; `plisp-embed` has no poll hook for the transport yet),
//! `out`/`err` streaming of `println`, and `completions`/`lookup` (they answer with nothing). An eval answers one
//! `value`, the last form's.
#![allow(clippy::missing_safety_doc, non_camel_case_types)]

use crate::capi::Instance;
use plisp_embed::Status;
use ::plisp_nrepl::{
    Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, NoAudit, PeerId, Server,
    SessionError, Stop, Transport, TransportError,
};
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
        self.eval_print("(str (ns-name *ns*))")
            .map(|s| s.trim_matches('"').to_string())
            .unwrap_or_else(|_| "user".into())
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
        _host: &mut dyn EvalHost,
    ) -> EvalOutcome {
        // The editor's namespace is its session's; the game's own namespace is put back afterwards.
        let ns = ns.unwrap_or(&session.ns).to_string();
        let p = self.inst().plisp();
        let f = p.frame_push();
        let (v, after) = p.eval_in_ns(Some(&ns), code);
        let r = v.and_then(|v| p.print_edn(v)).map_err(|s| (s, p.error()));
        let _ = p.frame_pop(f);
        session.ns = after;
        let (values, stop) = match r {
            Ok(v) => (vec![v], Stop::Done),
            Err((Status::Steps, _)) => (vec![], Stop::Steps),
            Err((Status::Interrupted, _)) => (vec![], Stop::Interrupted),
            Err((Status::NoMem, _)) => (vec![], Stop::NoMem),
            Err((_, msg)) => (vec![], Stop::Error(msg)),
        };
        EvalOutcome { values, ns: session.ns.clone(), stop }
    }

    fn completions(&mut self, _s: &Session, _prefix: &str, _ns: Option<&str>) -> Vec<Completion> {
        Vec::new()
    }

    fn lookup(&mut self, _s: &Session, _sym: &str, _ns: Option<&str>) -> Option<Vec<(String, String)>> {
        None
    }

    fn versions(&self) -> Vec<(String, String)> {
        vec![("plisp".into(), env!("CARGO_PKG_VERSION").into())]
    }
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
    next: u64,
}

impl Tcp {
    fn bind(port: u16) -> std::io::Result<Tcp> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        listener.set_nonblocking(true)?;
        Ok(Tcp { listener, conns: BTreeMap::new(), inbox: VecDeque::new(), next: 0 })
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
        }
    }
}

impl Transport for Tcp {
    fn recv(&mut self, _wait_ms: u32) -> Option<Incoming> {
        self.pump();
        self.inbox.pop_front()
    }

    /// An editor interrupt during an eval is not seen yet (module docs): nothing is taken here.
    fn poll_interrupt(&mut self) -> Option<Incoming> {
        None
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
    let mut server = Server::new(Config::new(Auth::Loopback), Eval { inst: p }, NoAudit);
    server.enable(epoch());
    let n = Box::new(plisp_nrepl { server, tcp, port, start: Instant::now() });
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
    let Some(n) = (unsafe { n.as_mut() }) else {
        return Status::BadHandle as i32;
    };
    let r = catch_unwind(AssertUnwindSafe(|| {
        let deadline = Instant::now() + Duration::from_millis(u64::from(wait_ms));
        let mut handled = false;
        loop {
            while let Some(msg) = n.tcp.recv(0) {
                let now = n.start.elapsed().as_millis() as u64;
                n.server.handle(msg, &mut n.tcp, now);
                handled = true;
            }
            if handled || Instant::now() >= deadline {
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
