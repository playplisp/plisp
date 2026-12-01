//! The transport seam (frozen by LIB1-N0; `docs/design/embed-nrepl.md` §2, S-508, S-510).
//!
//! A transport moves whole bencode messages. It never parses them: framing (TCP's stream, MQTT's publish) is the
//! adapter's job, and every message the core sees is one complete message. The core owns no socket and no thread.
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

/// Where a message came from and where its replies go: a TCP connection, an MQTT client's reply topic, a C host's
/// callback slot. Under `Auth::Mac` it is routing only (the client id is signed in the message); under `Auth::Token`
/// and `Auth::Loopback` it is also the client id (CADR-0231 §4).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId(pub String);

/// One whole message and its sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    pub peer: PeerId,
    pub bytes: Vec<u8>,
}

/// Why a reply could not be sent. The core drops the reply and carries on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// The peer has gone (a closed connection).
    Gone,
    /// The message is larger than this transport carries.
    TooBig,
    /// Anything else the adapter wants to say.
    Other(String),
}

/// One control plane: TCP, MQTT, USB serial, a C host's callbacks.
pub trait Transport {
    /// The next message, waiting at most `wait_ms` for one (0 = do not wait). `None` when none came in time, so
    /// `Server::serve` gets control back to close idle sessions.
    fn recv(&mut self, wait_ms: u32) -> Option<Incoming>;

    /// Non-blocking: the next waiting message, if there is one. The core calls it during an eval (from the
    /// evaluator's cancel hook, every 256 steps) to see an `interrupt` for the running session. It authenticates
    /// every message it takes here at once and keeps the others for later, in order (S-510, CADR-0231 §6).
    fn poll_interrupt(&mut self) -> Option<Incoming>;

    /// Send one whole message to `to`.
    fn send(&mut self, to: &PeerId, bytes: &[u8]) -> Result<(), TransportError>;

    /// True when no message will come again (the listener or connection closed). `Server::serve` returns then.
    fn is_closed(&self) -> bool {
        false
    }

    /// True only if `peer` is on this machine (127.0.0.1, `::1`, a local socket). `Auth::Loopback` admits nothing
    /// else (CADR-0231 §3). The default is `false`.
    fn is_loopback(&self, peer: &PeerId) -> bool {
        let _ = peer;
        false
    }

    /// True only if the channel to `peer` is confidential and authenticated (TLS with a client certificate the
    /// adapter checked). `Auth::Token` admits nothing else (CADR-0231 §3). The default is `false`.
    fn is_secure(&self, peer: &PeerId) -> bool {
        let _ = peer;
        false
    }
}

/// An in-memory transport for tests and for hosts that feed bytes themselves: messages are pushed in, replies are
/// collected. `poll_interrupt` takes from the same queue as `recv`. It counts as closed once its queue is empty.
#[derive(Debug, Default)]
pub struct MemoryTransport {
    inbox: VecDeque<Incoming>,
    sent: Vec<(PeerId, Vec<u8>)>,
    loopback: bool,
    secure: bool,
}

impl MemoryTransport {
    pub fn new() -> MemoryTransport {
        MemoryTransport::default()
    }

    /// A transport whose every peer counts as loopback (for `Auth::Loopback` tests).
    pub fn loopback() -> MemoryTransport {
        MemoryTransport {
            loopback: true,
            ..MemoryTransport::default()
        }
    }

    /// A transport whose every peer counts as secure (for `Auth::Token` tests).
    pub fn secure() -> MemoryTransport {
        MemoryTransport {
            secure: true,
            ..MemoryTransport::default()
        }
    }

    /// Queue a message from `peer`.
    pub fn push(&mut self, peer: &str, bytes: Vec<u8>) {
        self.inbox.push_back(Incoming {
            peer: PeerId(peer.into()),
            bytes,
        });
    }

    /// Every message sent so far, in order, and forget them.
    pub fn take_sent(&mut self) -> Vec<(PeerId, Vec<u8>)> {
        core::mem::take(&mut self.sent)
    }

    /// Messages still queued.
    pub fn pending(&self) -> usize {
        self.inbox.len()
    }
}

impl Transport for MemoryTransport {
    fn recv(&mut self, _wait_ms: u32) -> Option<Incoming> {
        self.inbox.pop_front()
    }

    fn poll_interrupt(&mut self) -> Option<Incoming> {
        self.inbox.pop_front()
    }

    fn send(&mut self, to: &PeerId, bytes: &[u8]) -> Result<(), TransportError> {
        self.sent.push((to.clone(), bytes.to_vec()));
        Ok(())
    }

    fn is_closed(&self) -> bool {
        self.inbox.is_empty()
    }

    fn is_loopback(&self, _peer: &PeerId) -> bool {
        self.loopback
    }

    fn is_secure(&self, _peer: &PeerId) -> bool {
        self.secure
    }
}
