//! The security configuration (frozen by LIB1-N0; CADR-0231). Every name and default here is CADR-0231's.
//!
//! `Auth` and `Config` hold secrets, so they are neither `Clone` nor `PartialEq` (no copy left behind, no
//! comparison that is not constant time), their `Debug` hides the secret, and `Auth` wipes it when dropped.
use crate::transport::PeerId;
use alloc::string::String;
use alloc::vec::Vec;
use zeroize::Zeroize;

/// A random number the host draws each time it enables the server: 128 bits from the RP2350's TRNG or the OS.
pub type Epoch = [u8; 16];

/// How every message is authenticated (CADR-0231 §2–§4). There is no "none": a host picks one.
pub enum Auth {
    /// HMAC-SHA256 with this key; the message carries `client`, `epoch`, `seq` and `mac`. The default for any
    /// transport that leaves the machine. Replies are signed too. One key: any holder may claim any client id
    /// (per-client keys are later work, CADR-0231 Consequences).
    Mac { key: [u8; 32] },
    /// The `token` field must match, compared in constant time over SHA-256 hashes. Replayable, so it is admitted only
    /// when `Transport::is_secure(peer)`. Replies are not signed. The client id is the peer.
    Token { token: Vec<u8> },
    /// No field: admitted only when `Transport::is_loopback(peer)`. For stock editors on this machine. The client id
    /// is the peer.
    Loopback,
}

impl Drop for Auth {
    fn drop(&mut self) {
        match self {
            Auth::Mac { key } => key.zeroize(),
            Auth::Token { token } => token.zeroize(),
            Auth::Loopback => {}
        }
    }
}

impl core::fmt::Debug for Auth {
    /// Never prints a secret.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Auth::Mac { .. } => f.write_str("Mac { key: <hidden> }"),
            Auth::Token { .. } => f.write_str("Token { token: <hidden> }"),
            Auth::Loopback => f.write_str("Loopback"),
        }
    }
}

/// The core's settings. `Config::new` gives CADR-0231's defaults; a host changes fields before `Server::new`.
#[derive(Debug)]
pub struct Config {
    /// Off until the host turns it on (`Server::enable`); while off nothing is answered (CADR-0231 §1).
    pub enabled: bool,
    pub auth: Auth,
    /// The current epoch (`Server::enable` sets a fresh one). Signed messages carry it, so a message captured before
    /// a restart is refused after it (CADR-0231 §2).
    pub epoch: Epoch,
    /// Only `describe`, `lookup`, `completions`, `ls-sessions`, `clone`, `close` and `interrupt`, and evals whose
    /// code is exactly one of `allowlist` (CADR-0231 §5).
    pub read_only: bool,
    pub allowlist: Vec<String>,
    /// Larger messages are refused before they are decoded. Default 64 KiB.
    pub max_message: usize,
    /// Sessions at once, over all clients. Default 4.
    pub max_sessions: usize,
    /// A session unused this long is closed, and so is a client id with no session (CADR-0231 §2). Default 30 min.
    pub idle_ms: u64,
    /// Recent `(client, id)` pairs whose replies are kept for redelivery. Default 16.
    pub dedupe: usize,
    /// Client ids whose last `seq` the gate keeps. Past it, the least recently used client with no session is
    /// forgotten and the gate's floor rises to its last `seq` (CADR-0231 §2). Default 64.
    pub max_clients: usize,
}

impl Config {
    pub const MAX_MESSAGE: usize = 64 * 1024;
    pub const MAX_SESSIONS: usize = 4;
    pub const IDLE_MS: u64 = 30 * 60 * 1000;
    pub const DEDUPE: usize = 16;
    pub const MAX_CLIENTS: usize = 64;
    /// The largest `seq` the gate takes: far from `i64::MAX`, so a counter can never wrap (CADR-0231 §2).
    pub const MAX_SEQ: i64 = 1 << 53;

    /// CADR-0231's defaults: disabled, not read-only, the limits above, an all-zero epoch until `Server::enable`.
    pub fn new(auth: Auth) -> Config {
        Config {
            enabled: false,
            auth,
            epoch: [0; 16],
            read_only: false,
            allowlist: Vec::new(),
            max_message: Config::MAX_MESSAGE,
            max_sessions: Config::MAX_SESSIONS,
            idle_ms: Config::IDLE_MS,
            dedupe: Config::DEDUPE,
            max_clients: Config::MAX_CLIENTS,
        }
    }
}

/// Why a message was refused (CADR-0231 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    // ---- before the message is shown to be genuine: never answered ----
    Disabled,
    TooBig,
    Malformed,
    /// No `mac` or `token`, or no `client`, `epoch` or `seq` under `Auth::Mac`.
    MissingAuth,
    BadMac,
    BadToken,
    NotLoopback,
    /// `Auth::Token` on a peer that is not secure.
    NotSecure,
    /// Every known client still has a session, so a new one cannot be admitted.
    TooManyClients,
    // ---- genuine (a good MAC) but stale: one signed hint, so a key holder can recover ----
    /// The `epoch` is not the current one. The reply carries the current epoch.
    WrongEpoch,
    /// `seq` not above the last one this client sent (or the floor, for a client the gate does not know), or above
    /// `Config::MAX_SEQ`. The reply carries the lowest `seq` that would be taken, less one.
    Replay,
    // ---- genuine and current: status `refused` ----
    /// Read-only mode.
    ReadOnly,
    /// The audit hook said no.
    AuditRefused,
}

impl Refusal {
    /// True if the sender is told: a signed hint (`WrongEpoch`, `Replay`; only a message with a good MAC can get
    /// one) or status `refused` (`ReadOnly`, `AuditRefused`). False: nothing is sent back.
    pub const fn answered(self) -> bool {
        matches!(
            self,
            Refusal::WrongEpoch | Refusal::Replay | Refusal::ReadOnly | Refusal::AuditRefused
        )
    }
}

/// What the audit hook is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditKind {
    /// An `eval` or `load-file` is about to run. The verdict counts.
    Eval,
    /// A message was refused. The verdict is ignored.
    Refused(Refusal),
}

/// One audit event: who, what and how much. Never the code itself, so a log holds no secrets the code carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditEvent<'a> {
    pub peer: &'a PeerId,
    /// The authenticated client id (`None` before authentication).
    pub client: Option<&'a str>,
    pub session: Option<&'a str>,
    pub op: Option<&'a str>,
    /// Bytes of code for an eval, of message for a refusal.
    pub len: usize,
    pub kind: AuditKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Refuse,
}

/// The host's audit hook (CADR-0231 §6): log every eval and every refusal, and refuse an eval if it wants.
pub trait Audit {
    fn event(&mut self, e: &AuditEvent<'_>) -> Verdict;
}

/// No audit: allows every eval.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoAudit;

impl Audit for NoAudit {
    fn event(&mut self, _e: &AuditEvent<'_>) -> Verdict {
        Verdict::Allow
    }
}
