//! Sessions, each bound to the client that cloned it (LIB1-N2 owns this file; CADR-0231 §4).
//!
//! A session id named by another client is unknown to that client: a session id seen on the wire cannot be taken
//! over. Ids come from a counter that never repeats in the life of one `Sessions`, so a closed id is never reused for
//! a new session.
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Why `Sessions::open` refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

/// One open session: its id, its client, when it was last used, and the evaluator's state.
struct Entry<S> {
    id: String,
    client: String,
    used_ms: u64,
    state: S,
}

/// The open sessions: at most `max`, closed after `idle_ms` without use.
pub struct Sessions<S> {
    max: usize,
    idle_ms: u64,
    next: u64,
    open: Vec<Entry<S>>,
}

impl<S> Sessions<S> {
    pub fn new(max: usize, idle_ms: u64) -> Sessions<S> {
        Sessions {
            max,
            idle_ms,
            next: 1,
            open: Vec::new(),
        }
    }

    /// Keep `state` as a new session of `client`; its new id.
    pub fn open(&mut self, client: &str, state: S, now_ms: u64) -> Result<String, Full> {
        if self.is_full() {
            return Err(Full);
        }
        // A UUID-shaped id, because some editors expect one; the last group is the counter.
        let id = format!("00000000-0000-4000-8000-{:012x}", self.next);
        self.next += 1;
        self.open.push(Entry {
            id: id.clone(),
            client: client.into(),
            used_ms: now_ms,
            state,
        });
        Ok(id)
    }

    /// `client`'s session `id`, marked as used now; `None` if it does not exist, is another client's, or has been
    /// idle for `idle_ms` (it waits for `close_idle`, which hands its state back).
    pub fn get_mut(&mut self, client: &str, id: &str, now_ms: u64) -> Option<&mut S> {
        let idle_ms = self.idle_ms;
        let e = self.open.iter_mut().find(|e| {
            e.id == id && e.client == client && now_ms.saturating_sub(e.used_ms) < idle_ms
        })?;
        e.used_ms = e.used_ms.max(now_ms);
        Some(&mut e.state)
    }

    /// Close `client`'s session `id`; its state, for `Evaluator::close_session`.
    pub fn close(&mut self, client: &str, id: &str) -> Option<S> {
        let i = self
            .open
            .iter()
            .position(|e| e.id == id && e.client == client)?;
        Some(self.open.remove(i).state)
    }

    /// The ids of `client`'s sessions (`ls-sessions`), oldest first.
    pub fn ids(&self, client: &str) -> Vec<String> {
        self.open
            .iter()
            .filter(|e| e.client == client)
            .map(|e| e.id.clone())
            .collect()
    }

    /// True if `client` has at least one session (the gate keeps such a client; CADR-0231 §2).
    pub fn has_client(&self, client: &str) -> bool {
        self.open.iter().any(|e| e.client == client)
    }

    /// Close every session of `client`; their states (a connection that went away).
    pub fn close_client(&mut self, client: &str) -> Vec<S> {
        let mut closed = Vec::new();
        let mut i = 0;
        while i < self.open.len() {
            if self.open[i].client == client {
                closed.push(self.open.remove(i).state);
            } else {
                i += 1;
            }
        }
        closed
    }

    /// Close every session unused for `idle_ms`; their states.
    pub fn close_idle(&mut self, now_ms: u64) -> Vec<S> {
        let mut closed = Vec::new();
        let mut i = 0;
        while i < self.open.len() {
            if now_ms.saturating_sub(self.open[i].used_ms) >= self.idle_ms {
                closed.push(self.open.remove(i).state);
            } else {
                i += 1;
            }
        }
        closed
    }

    /// True when `open` would refuse.
    pub fn is_full(&self) -> bool {
        self.open.len() >= self.max
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
