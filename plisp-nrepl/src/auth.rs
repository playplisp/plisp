//! Authentication, replay protection, read-only mode and reply signing (LIB1-N3 owns this file; CADR-0231).
//!
//! Under `Auth::Mac` a request carries `client` (text), `epoch` (16 bytes), `seq` (integer,
//! 1..=`Config::MAX_SEQ`) and `mac` (32 bytes). The MAC is HMAC-SHA256 with the key over `REQ_TAG` followed by the
//! canonical encoding of the message without `mac`. A reply carries `epoch`, the request's `client` and `seq`, and a
//! MAC over `REP_TAG` and its own canonical encoding, so a reply can never pass as a request or answer another
//! request. Every comparison of a secret is constant time (`subtle`; `Mac::verify_slice` uses it too).
//!
//! The `Server` (LIB1-N4) calls, in this order: `authenticate` (genuine and current?), then its redelivery ring on
//! `(client, id)` (a redelivered message gets its stored replies before any `seq` check), then `check_seq`.
//!
//! The MAC input is fed to HMAC straight from the `Dict` by a small canonical encoder in this file, so checking a
//! 64 KiB message allocates no copy of it. A `Dict` is a `BTreeMap`, so its keys are already in bencode's order, and
//! this encoder writes exactly what `bencode::encode` writes for the same `Dict`.
use crate::bencode::{Dict, Value};
use crate::config::{Auth, Config, Epoch, Refusal};
use crate::transport::PeerId;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The message field names CADR-0231 fixes.
pub const MAC: &str = "mac";
pub const TOKEN: &str = "token";
pub const CLIENT: &str = "client";
pub const EPOCH: &str = "epoch";
pub const SEQ: &str = "seq";
/// In a `Replay` hint: the lowest `seq` the gate would take, less one.
pub const SEQ_FLOOR: &str = "seq-floor";

/// The direction tags in front of the MAC input (CADR-0231 §2).
pub const REQ_TAG: &[u8] = b"plisp-nrepl/1 req\0";
pub const REP_TAG: &[u8] = b"plisp-nrepl/1 rep\0";

/// The length of a MAC on the wire.
pub const MAC_LEN: usize = 32;

/// The longest `client` id the gate keeps, in bytes. A longer one is `MissingAuth`, so a key holder cannot make the
/// gate hold `max_clients` ids of 64 KiB each on the device.
pub const MAX_CLIENT_LEN: usize = 64;

/// The ops read-only mode allows whatever they carry (CADR-0231 §5).
const READ_ONLY_OPS: [&str; 7] = [
    "describe",
    "lookup",
    "completions",
    "ls-sessions",
    "clone",
    "close",
    "interrupt",
];

/// What a transport says about the peer a message came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeerFacts {
    pub loopback: bool,
    pub secure: bool,
}

/// A genuine message from a known client id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admitted {
    /// The signed `client` field under `Auth::Mac`; the peer under `Auth::Token` and `Auth::Loopback`.
    pub client: String,
    /// The signed `seq` under `Auth::Mac`; `None` under the other modes, which have no replay protection.
    pub seq: Option<i64>,
}

/// One client the gate knows in this epoch.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// The last `seq` taken from it.
    seq: i64,
    /// `now_ms` when that `seq` was taken.
    at: u64,
}

/// The gate: the last `seq` and last use of each client in this epoch, and the floor for clients it forgot.
pub struct Gate {
    clients: BTreeMap<String, Seen>,
    /// The highest last `seq` of any client forgotten in this epoch. An unknown client must send above it.
    floor: i64,
}

impl Gate {
    pub fn new() -> Gate {
        Gate {
            clients: BTreeMap::new(),
            floor: 0,
        }
    }

    /// Forget every client and set the floor to 0. `Server::enable` calls it with each new epoch.
    pub fn reset(&mut self) {
        self.clients.clear();
        self.floor = 0;
    }

    /// Is `msg` genuine and current? Checks the mode (MAC over `REQ_TAG`, token on a secure peer, loopback), then
    /// the epoch. `WrongEpoch` is returned only for a message with a good MAC (the `Server` then sends a signed hint
    /// with the current epoch); every other refusal here is silent. Changes no state.
    ///
    /// Under `Auth::Mac`: a missing `mac`, `client`, `epoch` or `seq` is `MissingAuth`; a `mac` that is not 32 bytes,
    /// or does not match, is `BadMac`. The shape of `client` (UTF-8), `epoch` (16 bytes) and `seq` (an integer) is
    /// checked only after the MAC, so a sender without the key learns nothing from which check failed.
    pub fn authenticate(
        &self,
        cfg: &Config,
        peer: &PeerId,
        msg: &Dict,
        facts: PeerFacts,
    ) -> Result<Admitted, Refusal> {
        match &cfg.auth {
            Auth::Mac { key } => {
                let mac = field(msg, MAC).ok_or(Refusal::MissingAuth)?;
                if [CLIENT, EPOCH, SEQ].iter().any(|k| field(msg, k).is_none()) {
                    return Err(Refusal::MissingAuth);
                }
                let mac = match mac {
                    Value::Bytes(m) if m.len() == MAC_LEN => m,
                    _ => return Err(Refusal::BadMac),
                };
                if !verify(key, REQ_TAG, msg, mac) {
                    return Err(Refusal::BadMac);
                }
                let client = match field(msg, CLIENT) {
                    Some(Value::Bytes(c)) if c.len() <= MAX_CLIENT_LEN => core::str::from_utf8(c)
                        .map_err(|_| Refusal::MissingAuth)?
                        .to_string(),
                    _ => return Err(Refusal::MissingAuth),
                };
                let epoch: Epoch = match field(msg, EPOCH) {
                    Some(Value::Bytes(e)) => {
                        e.as_slice().try_into().map_err(|_| Refusal::MissingAuth)?
                    }
                    _ => return Err(Refusal::MissingAuth),
                };
                let seq = match field(msg, SEQ) {
                    Some(Value::Int(s)) => *s,
                    _ => return Err(Refusal::MissingAuth),
                };
                // The epoch is not a secret (it only makes old messages stale), so a plain compare is enough.
                if epoch != cfg.epoch {
                    return Err(Refusal::WrongEpoch);
                }
                Ok(Admitted {
                    client,
                    seq: Some(seq),
                })
            }
            Auth::Token { token } => {
                if !facts.secure {
                    return Err(Refusal::NotSecure);
                }
                let given = match field(msg, TOKEN) {
                    Some(Value::Bytes(t)) => t,
                    _ => return Err(Refusal::MissingAuth),
                };
                // Hash both, so the compare leaks neither the content nor the length (CADR-0231 §3).
                let want = Sha256::digest(token);
                let got = Sha256::digest(given);
                if !bool::from(want.as_slice().ct_eq(got.as_slice())) {
                    return Err(Refusal::BadToken);
                }
                Ok(Admitted {
                    client: peer.0.clone(),
                    seq: None,
                })
            }
            Auth::Loopback => {
                if !facts.loopback {
                    return Err(Refusal::NotLoopback);
                }
                Ok(Admitted {
                    client: peer.0.clone(),
                    seq: None,
                })
            }
        }
    }

    /// Take `seq` from `client` if it is above the client's last `seq` (or the floor, for a client the gate does not
    /// know) and at most `Config::MAX_SEQ`, and record it with `now_ms`. A new client past `Config::max_clients`
    /// makes room by forgetting the least recently used client for which `has_session` is false, raising the floor
    /// to its last `seq`; if every client has a session, `TooManyClients`. `Replay` carries no state change; the
    /// `Server` sends a signed hint with `seq_floor`.
    ///
    /// A new client's `seq` is held to the floor as it was before this call makes room. That is safe: the floor only
    /// has to stay above the old messages of the clients forgotten so far, and the client it forgets now is not the
    /// one being admitted.
    pub fn check_seq(
        &mut self,
        cfg: &Config,
        client: &str,
        seq: i64,
        now_ms: u64,
        has_session: &dyn Fn(&str) -> bool,
    ) -> Result<(), Refusal> {
        if !(1..=Config::MAX_SEQ).contains(&seq) || seq <= self.seq_floor(client) {
            return Err(Refusal::Replay);
        }
        if let Some(seen) = self.clients.get_mut(client) {
            *seen = Seen { seq, at: now_ms };
            return Ok(());
        }
        if self.clients.len() >= cfg.max_clients {
            // The least recently used client with no session; ties go to the first name, so the choice is fixed.
            let victim = self
                .clients
                .iter()
                .filter(|(c, _)| !has_session(c))
                .min_by_key(|(_, s)| s.at)
                .map(|(c, _)| c.clone())
                .ok_or(Refusal::TooManyClients)?;
            self.forget(&victim);
        }
        self.clients
            .insert(client.to_string(), Seen { seq, at: now_ms });
        Ok(())
    }

    /// The lowest `seq` `client` may send, less one (the `seq-floor` of a `Replay` hint).
    pub fn seq_floor(&self, client: &str) -> i64 {
        match self.clients.get(client) {
            Some(seen) => seen.seq,
            None => self.floor,
        }
    }

    /// Forget clients with no session that have sent nothing for `Config::idle_ms`, raising the floor (so a restarted
    /// bridge is never locked out). `Server` calls it with `Sessions::close_idle`. A clock that went back forgets
    /// nobody.
    pub fn forget_idle(&mut self, cfg: &Config, now_ms: u64, has_session: &dyn Fn(&str) -> bool) {
        let idle: Vec<String> = self
            .clients
            .iter()
            .filter(|(c, s)| now_ms.saturating_sub(s.at) >= cfg.idle_ms && !has_session(c))
            .map(|(c, _)| c.clone())
            .collect();
        for c in idle {
            self.forget(&c);
        }
    }

    /// Read-only mode: may this op (with this code, for `eval` and `load-file`) run?
    pub fn allow_op(&self, cfg: &Config, op: &str, code: Option<&str>) -> Result<(), Refusal> {
        if !cfg.read_only || READ_ONLY_OPS.contains(&op) {
            return Ok(());
        }
        match (op, code) {
            ("eval" | "load-file", Some(code)) if cfg.allowlist.iter().any(|a| a == code) => Ok(()),
            _ => Err(Refusal::ReadOnly),
        }
    }

    /// Sign a reply to `req` in place under `Auth::Mac`: add `epoch`, the request's `client` and `seq`, then `mac`
    /// over `REP_TAG`. Any `epoch`, `client`, `seq` or `mac` the reply held is replaced. Nothing under the other
    /// modes.
    pub fn sign(&self, cfg: &Config, req: &Admitted, reply: &mut Dict) {
        let Auth::Mac { key } = &cfg.auth else {
            return;
        };
        put(reply, EPOCH, Value::Bytes(cfg.epoch.to_vec()));
        put(reply, CLIENT, Value::Bytes(req.client.as_bytes().to_vec()));
        match req.seq {
            Some(s) => put(reply, SEQ, Value::Int(s)),
            None => {
                reply.remove(SEQ.as_bytes());
            }
        }
        seal(key, REP_TAG, reply);
    }

    /// A signed hint for a genuine but stale request `msg` (`WrongEpoch` or `Replay`): its `id`, `status` with
    /// `wrong-epoch` or `seq-low` (and `done`, which ends the request for an nREPL client), the current `epoch`, for
    /// `Replay` the `seq-floor`, and the request's `client` and `seq` under the reply MAC. Under `Auth::Mac` only:
    /// under the other modes, or for any other refusal, an empty `Dict` (nothing to send).
    pub fn hint(&self, cfg: &Config, msg: &Dict, why: Refusal) -> Dict {
        let mut h = Dict::new();
        let Auth::Mac { key } = &cfg.auth else {
            return h;
        };
        let word = match why {
            Refusal::WrongEpoch => "wrong-epoch",
            Refusal::Replay => "seq-low",
            _ => return h,
        };
        // Echo only scalars, so a hint stays small whatever the request carried.
        for k in ["id", CLIENT, SEQ] {
            if let Some(v @ (Value::Bytes(_) | Value::Int(_))) = field(msg, k) {
                put(&mut h, k, v.clone());
            }
        }
        put(&mut h, EPOCH, Value::Bytes(cfg.epoch.to_vec()));
        put(
            &mut h,
            "status",
            Value::List(vec![bytes(word), bytes("done")]),
        );
        if why == Refusal::Replay {
            let floor = match field(msg, CLIENT) {
                Some(Value::Bytes(c)) => match core::str::from_utf8(c) {
                    Ok(c) => self.seq_floor(c),
                    Err(_) => self.floor,
                },
                _ => self.floor,
            };
            put(&mut h, SEQ_FLOOR, Value::Int(floor));
        }
        seal(key, REP_TAG, &mut h);
        h
    }

    /// Drop `client`, raising the floor to its last `seq`.
    fn forget(&mut self, client: &str) {
        if let Some(seen) = self.clients.remove(client) {
            self.floor = self.floor.max(seen.seq);
        }
    }
}

impl Default for Gate {
    fn default() -> Self {
        Gate::new()
    }
}

/// An epoch as the wire carries it: a 16-byte string.
pub const EPOCH_LEN: usize = core::mem::size_of::<Epoch>();

/// HMAC-SHA256 of the concatenation of `parts` under `key`.
pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; MAC_LEN] {
    let mut m = new_mac(key);
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// Sign a request in place for `Auth::Mac`: `mac` over `REQ_TAG` and the message without `mac`. The caller has put
/// `client`, `epoch` and `seq` in it. For the bridge and for tests; the `Server` never signs a request.
pub fn sign_request(key: &[u8; 32], msg: &mut Dict) {
    seal(key, REQ_TAG, msg);
}

/// Is `reply` signed with `key` as a reply (`REP_TAG`)? Constant time. For the bridge, which checks every reply.
/// It proves only that the server sent it: the bridge must also check that its `client`, `seq` and `epoch` are the
/// ones of the request it is waiting on.
pub fn verify_reply(key: &[u8; 32], reply: &Dict) -> bool {
    match field(reply, MAC) {
        Some(Value::Bytes(m)) if m.len() == MAC_LEN => verify(key, REP_TAG, reply, m),
        _ => false,
    }
}

// ---------------------------------------------------------------- private

type HmacSha256 = Hmac<Sha256>;

fn new_mac(key: &[u8]) -> HmacSha256 {
    // HMAC takes a key of any length, so this cannot fail.
    <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC takes any key length")
}

/// The MAC state after `tag` and the canonical encoding of `msg` without its `mac` key.
fn mac_state(key: &[u8], tag: &[u8], msg: &Dict) -> HmacSha256 {
    let mut m = new_mac(key);
    m.update(tag);
    feed_dict(msg, Some(MAC.as_bytes()), &mut |b| m.update(b));
    m
}

/// Constant-time check of `mac` against `msg` under `tag`.
fn verify(key: &[u8], tag: &[u8], msg: &Dict, mac: &[u8]) -> bool {
    mac_state(key, tag, msg).verify_slice(mac).is_ok()
}

/// Replace `msg`'s `mac` with the MAC over `tag` and the rest of it.
fn seal(key: &[u8], tag: &[u8], msg: &mut Dict) {
    let mac: [u8; MAC_LEN] = mac_state(key, tag, msg).finalize().into_bytes().into();
    put(msg, MAC, Value::Bytes(mac.to_vec()));
}

fn field<'a>(msg: &'a Dict, key: &str) -> Option<&'a Value> {
    msg.get(key.as_bytes())
}

fn put(msg: &mut Dict, key: &str, v: Value) {
    msg.insert(key.as_bytes().to_vec(), v);
}

fn bytes(s: &str) -> Value {
    Value::Bytes(s.as_bytes().to_vec())
}

/// The canonical bencode of `d`, leaving out the top-level key `skip`, fed to `out` in pieces.
fn feed_dict(d: &Dict, skip: Option<&[u8]>, out: &mut dyn FnMut(&[u8])) {
    out(b"d");
    for (k, v) in d {
        if Some(k.as_slice()) == skip {
            continue;
        }
        feed_bytes(k, out);
        feed_value(v, out);
    }
    out(b"e");
}

fn feed_value(v: &Value, out: &mut dyn FnMut(&[u8])) {
    match v {
        Value::Int(i) => {
            out(b"i");
            feed_int(*i, out);
            out(b"e");
        }
        Value::Bytes(b) => feed_bytes(b, out),
        Value::List(l) => {
            out(b"l");
            for x in l {
                feed_value(x, out);
            }
            out(b"e");
        }
        Value::Dict(d) => feed_dict(d, None, out),
    }
}

fn feed_bytes(b: &[u8], out: &mut dyn FnMut(&[u8])) {
    feed_uint(b.len() as u64, out);
    out(b":");
    out(b);
}

fn feed_int(i: i64, out: &mut dyn FnMut(&[u8])) {
    if i < 0 {
        out(b"-");
    }
    feed_uint(i.unsigned_abs(), out);
}

fn feed_uint(mut n: u64, out: &mut dyn FnMut(&[u8])) {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    loop {
        at -= 1;
        buf[at] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out(&buf[at..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(v: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        feed_value(v, &mut |b| out.extend_from_slice(b));
        out
    }

    #[test]
    fn the_encoder_writes_canonical_bencode() {
        assert_eq!(enc(&Value::Int(0)), b"i0e");
        assert_eq!(enc(&Value::Int(-42)), b"i-42e");
        assert_eq!(enc(&Value::Int(i64::MIN)), b"i-9223372036854775808e");
        assert_eq!(enc(&Value::Int(i64::MAX)), b"i9223372036854775807e");
        assert_eq!(enc(&bytes("")), b"0:");
        assert_eq!(enc(&bytes("spam")), b"4:spam");
        assert_eq!(enc(&Value::List(vec![])), b"le");
        let mut d = Dict::new();
        put(&mut d, "zz", Value::Int(1));
        put(&mut d, "a", Value::List(vec![bytes("x"), Value::Int(2)]));
        put(&mut d, "mac", bytes("dropped"));
        assert_eq!(
            enc(&Value::Dict(d.clone())),
            b"d1:al1:xi2ee3:mac7:dropped2:zzi1ee"
        );
        let mut top = Vec::new();
        feed_dict(&d, Some(b"mac"), &mut |b| top.extend_from_slice(b));
        assert_eq!(top, b"d1:al1:xi2ee2:zzi1ee");
        // Only the top-level `mac` is left out; a nested one is part of the message.
        let mut outer = Dict::new();
        put(&mut outer, "x", Value::Dict(d));
        let mut all = Vec::new();
        feed_dict(&outer, Some(b"mac"), &mut |b| all.extend_from_slice(b));
        assert_eq!(all, b"d1:xd1:al1:xi2ee3:mac7:dropped2:zzi1eee");
    }
}
