//! The redelivery ring (LIB1-N1; `docs/design/embed-nrepl.md` §3, the QoS row; CADR-0231 §6.2).
//!
//! MQTT at QoS 1 may deliver a message twice. The ring keeps the replies of the last `Config::dedupe` `(client, id)`
//! pairs, already encoded and signed. A second delivery gets the same replies again, sent to the peer that got them
//! the first time, never to whoever sent the copy (so a captured message replayed from elsewhere learns nothing),
//! and nothing is evaluated twice. This covers `clone`, which has no session yet.
use crate::transport::PeerId;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;

struct Entry {
    client: String,
    id: Vec<u8>,
    peer: PeerId,
    replies: Vec<Vec<u8>>,
}

/// A bounded ring of recent replies. The oldest entry goes first.
pub struct Dedupe {
    cap: usize,
    entries: VecDeque<Entry>,
}

impl Dedupe {
    /// A ring of `cap` entries (`Config::dedupe`); 0 keeps nothing.
    pub fn new(cap: usize) -> Dedupe {
        Dedupe {
            cap,
            entries: VecDeque::with_capacity(cap),
        }
    }

    /// The peer and the stored replies for `(client, id)`, if the ring still holds them.
    pub fn get(&self, client: &str, id: &[u8]) -> Option<(&PeerId, &[Vec<u8>])> {
        self.entries
            .iter()
            .find(|e| e.client == client && e.id == id)
            .map(|e| (&e.peer, e.replies.as_slice()))
    }

    /// Keep the replies sent to `peer` for `(client, id)`, dropping the oldest entry when full. A pair already held
    /// keeps its first peer and replies: the first answer is the one a redelivery gets.
    pub fn put(&mut self, client: &str, id: &[u8], peer: &PeerId, replies: Vec<Vec<u8>>) {
        if self.cap == 0 || self.get(client, id).is_some() {
            return;
        }
        if self.entries.len() == self.cap {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            client: client.into(),
            id: id.to_vec(),
            peer: peer.clone(),
            replies,
        });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
