//! The hash index of a map or set past 8 entries (CADR-0175).
//!
//! A map is still its entries in insertion order (CADR-0024, CONTRACTS §17.1): the index is a
//! side table that says where a key sits, so `get`, `assoc`, `contains?` and `conj` find a key in
//! about one comparison instead of scanning every entry. It is an open-addressing table with
//! linear probing. Each slot holds the entry's position plus one (`0` is empty, `TOMB` is a
//! removed entry), in 2 bytes while the table has at most 65,536 slots and 4 bytes past that. It
//! holds no hash and no `Value`, so it costs 2 to 4 bytes a slot, at most 4/3 slots per entry
//! rounded up to a power of two: about 3 to 5 bytes per entry on the device, against 32 for the
//! entry itself.
//!
//! The hash is `value::hash_key`, consistent with `Value::try_equiv` (the `=` that keys use). A
//! key that has no stable hash (it holds an unrealised lazy seq, or nests past
//! `MAX_VALUE_DEPTH`) is not put in the table; the index counts it in `unstable`, and a lookup
//! that misses the table while that count is above zero scans the entries as before. So the index
//! never changes an answer: it only skips comparisons that could not succeed.
//!
//! Maps and sets of 8 entries or fewer have no index (as Clojure's array map): a scan of 8 is as
//! fast as a hash, and the small maps that games and apps keep by the hundred pay nothing.

use crate::value::{Value, hash_key};
use crate::{Result, mem};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// The smallest map or set that gets an index.
pub(crate) const INDEX_FROM: usize = 9;

/// The keys an index points into: a map's entries or a set's items.
pub(crate) trait Keys {
    fn key(&self, i: usize) -> &Value;
    fn count(&self) -> usize;
}

impl Keys for [(Value, Value)] {
    fn key(&self, i: usize) -> &Value {
        &self[i].0
    }
    fn count(&self) -> usize {
        self.len()
    }
}

impl Keys for [Value] {
    fn key(&self, i: usize) -> &Value {
        &self[i]
    }
    fn count(&self) -> usize {
        self.len()
    }
}

#[derive(Debug)]
enum Slots {
    Narrow(Vec<u16>),
    Wide(Vec<u32>),
}

const NARROW_MAX: usize = 1 << 16;

impl Slots {
    fn new(cap: usize) -> Result<Slots> {
        Ok(if cap <= NARROW_MAX {
            let mut v = mem::with_capacity(cap)?;
            v.resize(cap, 0);
            Slots::Narrow(v)
        } else {
            let mut v = mem::with_capacity(cap)?;
            v.resize(cap, 0);
            Slots::Wide(v)
        })
    }

    fn copy(&self) -> Result<Slots> {
        Ok(match self {
            Slots::Narrow(s) => {
                let mut v = mem::with_capacity(s.len())?;
                v.extend_from_slice(s);
                Slots::Narrow(v)
            }
            Slots::Wide(s) => {
                let mut v = mem::with_capacity(s.len())?;
                v.extend_from_slice(s);
                Slots::Wide(v)
            }
        })
    }

    fn len(&self) -> usize {
        match self {
            Slots::Narrow(s) => s.len(),
            Slots::Wide(s) => s.len(),
        }
    }

    /// The slot's content: `0` empty, `TOMB` removed, else the entry position plus one.
    fn get(&self, i: usize) -> usize {
        match self {
            Slots::Narrow(s) => match s[i] {
                u16::MAX => TOMB,
                x => x as usize,
            },
            Slots::Wide(s) => match s[i] {
                u32::MAX => TOMB,
                x => x as usize,
            },
        }
    }

    fn set(&mut self, i: usize, x: usize) {
        match self {
            // A narrow table has at most 65,536 slots, so at most 49,152 entries: `x` fits.
            Slots::Narrow(s) => s[i] = if x == TOMB { u16::MAX } else { x as u16 },
            Slots::Wide(s) => s[i] = if x == TOMB { u32::MAX } else { x as u32 },
        }
    }
}

const TOMB: usize = usize::MAX;

/// What a lookup in the index found.
pub(crate) enum Probe {
    Hit(usize),
    /// The key is not in the map.
    Miss,
    /// The index cannot tell: scan the entries.
    Scan,
}

/// What sits in a map's or set's `index` slot: the hash table past 8 entries (CADR-0175), or, for a
/// sorted map or set, its comparator. A sorted collection keeps its entries in key order and finds
/// a key by binary search (`corelib::sorted`), so it has no hash table; `nil` as the comparator is
/// `compare`.
#[derive(Debug)]
pub(crate) enum Index {
    Hash(Table),
    Sorted(Value),
}

#[derive(Debug)]
pub(crate) struct Table {
    slots: Slots,
    /// Slots that hold an entry or a tombstone (the load the probe length depends on).
    filled: usize,
    /// Keys with no stable hash, kept out of the table.
    unstable: usize,
}

/// A table with room for `n` entries at a load of at most 3/4.
fn cap_for(n: usize) -> usize {
    (n + n / 3 + 1).next_power_of_two().max(16)
}

impl Index {
    /// The index of `keys`, or `None` when there are fewer than `INDEX_FROM`.
    pub(crate) fn build<K: Keys + ?Sized>(keys: &K) -> Result<Option<Box<Index>>> {
        let n = keys.count();
        if n < INDEX_FROM {
            return Ok(None);
        }
        mem::check(core::mem::size_of::<Index>())?;
        let mut ix = Table { slots: Slots::new(cap_for(n))?, filled: 0, unstable: 0 };
        for i in 0..n {
            ix.place(hash_key(keys.key(i)), i);
        }
        Ok(Some(Box::new(Index::Hash(ix))))
    }

    /// The `index` of an empty sorted map or set whose comparator is `cmp` (`nil`: `compare`).
    pub(crate) fn sorted(cmp: Value) -> Result<Option<Box<Index>>> {
        mem::check(core::mem::size_of::<Index>())?;
        Ok(Some(Box::new(Index::Sorted(cmp))))
    }

    /// A copy, its room reserved through `mem` first.
    pub(crate) fn copy(&self) -> Result<Box<Index>> {
        mem::check(core::mem::size_of::<Index>())?;
        Ok(Box::new(match self {
            Index::Hash(t) => {
                Index::Hash(Table { slots: t.slots.copy()?, filled: t.filled, unstable: t.unstable })
            }
            Index::Sorted(c) => Index::Sorted(c.clone()),
        }))
    }

    /// The comparator of a sorted map or set (`nil` for `compare`), or `None` for any other.
    pub(crate) fn comparator(ix: Option<&Index>) -> Option<&Value> {
        match ix {
            Some(Index::Sorted(c)) => Some(c),
            _ => None,
        }
    }

}

impl Table {
    /// Put entry `i` in the table, which has room.
    fn place(&mut self, h: Option<u32>, i: usize) {
        let Some(h) = h else {
            self.unstable += 1;
            return;
        };
        let mask = self.slots.len() - 1;
        let mut p = h as usize & mask;
        while self.slots.get(p) != 0 {
            p = (p + 1) & mask;
        }
        self.slots.set(p, i + 1);
        self.filled += 1;
    }
}

impl Index {
    /// The entry `keys` just gained at position `i` (the last): index it, building or growing the
    /// table when it needs to.
    pub(crate) fn added<K: Keys + ?Sized>(ix: &mut Option<Box<Index>>, keys: &K, i: usize) -> Result<()> {
        match ix.as_deref_mut() {
            // A sorted collection has no hash table.
            Some(Index::Sorted(_)) => {}
            None => {
                if keys.count() >= INDEX_FROM {
                    *ix = Index::build(keys)?;
                }
            }
            Some(Index::Hash(t)) => {
                let h = hash_key(keys.key(i));
                // A narrow slot holds positions below 49,152 only: past that, a wide table.
                let narrow_full = matches!(t.slots, Slots::Narrow(_)) && keys.count() > NARROW_MAX * 3 / 4;
                if narrow_full || (h.is_some() && (t.filled + 1) * 4 > t.slots.len() * 3) {
                    // Full: a new table, sized for the live entries (tombstones drop out).
                    *ix = Index::build(keys)?;
                } else {
                    t.place(h, i);
                }
            }
        }
        Ok(())
    }

    /// Entry `i` was removed and the entries after it moved down one place. Allocates nothing:
    /// the slot becomes a tombstone and the positions above `i` go down by one. The table goes
    /// when the entries fall below `INDEX_FROM`.
    pub(crate) fn removed(ix: &mut Option<Box<Index>>, remaining: usize, i: usize) {
        let t = match ix.as_deref_mut() {
            Some(Index::Hash(t)) => t,
            _ => return,
        };
        if remaining < INDEX_FROM {
            *ix = None;
            return;
        }
        let gone = i + 1;
        let mut found = false;
        for p in 0..t.slots.len() {
            let x = t.slots.get(p);
            if x == gone {
                t.slots.set(p, TOMB);
                found = true;
            } else if x != 0 && x != TOMB && x > gone {
                t.slots.set(p, x - 1);
            }
        }
        if !found {
            t.unstable = t.unstable.saturating_sub(1);
        }
    }

    /// Where `key` is. `step` runs once for every key compared (one eval step each, as the scan
    /// counted one per entry). The answer is `Scan` when the key or some stored key has no stable
    /// hash.
    pub(crate) fn find<K: Keys + ?Sized>(
        &self,
        keys: &K,
        key: &Value,
        step: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Probe> {
        let Index::Hash(t) = self else { return Ok(Probe::Scan) };
        let Some(h) = hash_key(key) else { return Ok(Probe::Scan) };
        let mask = t.slots.len() - 1;
        let mut p = h as usize & mask;
        loop {
            match t.slots.get(p) {
                0 => break,
                TOMB => {}
                x => {
                    step()?;
                    if keys.key(x - 1).try_equiv(key)? {
                        return Ok(Probe::Hit(x - 1));
                    }
                }
            }
            p = (p + 1) & mask;
        }
        Ok(if t.unstable > 0 { Probe::Scan } else { Probe::Miss })
    }
}

/// The position of `key` in `keys`: through the index when there is one, else a scan. `step`
/// runs once per key compared.
pub(crate) fn find<K: Keys + ?Sized>(
    ix: Option<&Index>,
    keys: &K,
    key: &Value,
    step: &mut dyn FnMut() -> Result<()>,
) -> Result<Option<usize>> {
    if let Some(t) = ix {
        match t.find(keys, key, step)? {
            Probe::Hit(i) => return Ok(Some(i)),
            Probe::Miss => return Ok(None),
            Probe::Scan => {}
        }
    }
    for i in 0..keys.count() {
        step()?;
        if keys.key(i).try_equiv(key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

#[cfg(test)]
impl Index {
    fn unstable(&self) -> usize {
        match self {
            Index::Hash(t) => t.unstable,
            Index::Sorted(_) => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn entries(n: i64) -> Vec<(Value, Value)> {
        (0..n).map(|i| (Value::Int(i), Value::Int(10 * i))).collect()
    }

    fn at(ix: Option<&Index>, keys: &[(Value, Value)], k: &Value) -> Option<usize> {
        find(ix, keys, k, &mut || Ok(())).unwrap()
    }

    #[test]
    fn small_maps_have_no_index_and_big_ones_find_every_key() {
        assert!(Index::build(&entries(8)[..]).unwrap().is_none());
        let e = entries(1000);
        let ix = Index::build(&e[..]).unwrap().unwrap();
        for i in 0..1000 {
            assert_eq!(at(Some(&ix), &e, &Value::Int(i)), Some(i as usize));
        }
        assert_eq!(at(Some(&ix), &e, &Value::Int(1000)), None);
        // `=` across number categories: 7N finds 7.
        assert_eq!(at(Some(&ix), &e, &Value::BigInt(7.into())), Some(7));
        // Few comparisons: a hit compares about one key, not a scan.
        let mut steps = 0;
        find(Some(&ix), &e[..], &Value::Int(999), &mut || {
            steps += 1;
            Ok(())
        })
        .unwrap();
        assert!(steps <= 4, "{steps}");
    }

    #[test]
    fn removal_leaves_tombstones_and_keeps_positions_right() {
        let mut e = entries(40);
        let mut ix = Index::build(&e[..]).unwrap();
        for k in [0, 5, 6, 39, 20] {
            let i = e.iter().position(|(x, _)| *x == Value::Int(k)).unwrap();
            e.remove(i);
            Index::removed(&mut ix, e.len(), i);
        }
        for (i, (k, _)) in e.iter().enumerate() {
            assert_eq!(at(ix.as_deref(), &e, k), Some(i));
        }
        for k in [0, 5, 6, 39, 20] {
            assert_eq!(at(ix.as_deref(), &e, &Value::Int(k)), None);
        }
        // Adding after removals reuses nothing wrongly, and growth rebuilds.
        for k in 100..200 {
            e.push((Value::Int(k), Value::Nil));
            Index::added(&mut ix, &e[..], e.len() - 1).unwrap();
        }
        for (i, (k, _)) in e.iter().enumerate() {
            assert_eq!(at(ix.as_deref(), &e, k), Some(i));
        }
        // Below 9 entries the index goes.
        while e.len() > 8 {
            e.remove(0);
            Index::removed(&mut ix, e.len(), 0);
        }
        assert!(ix.is_none());
    }

    #[test]
    fn a_key_with_no_stable_hash_falls_back_to_the_scan() {
        // An unrealised lazy seq compares by identity: it has no stable hash.
        let pending = Value::lazy(Value::Builtin("plisp.lazy/range-step"), vec![Value::Int(0), Value::Nil, Value::Int(1)]);
        let mut e = entries(12);
        e.push((pending.clone(), Value::Int(-1)));
        let ix = Index::build(&e[..]).unwrap().unwrap();
        assert_eq!(ix.unstable(), 1);
        assert_eq!(at(Some(&ix), &e, &pending), Some(12));
        assert_eq!(at(Some(&ix), &e, &Value::Int(3)), Some(3));
        // A miss scans (the unstable key could be equal), and still says no.
        assert_eq!(at(Some(&ix), &e, &Value::Int(99)), None);
        let mut ix = Some(ix);
        e.remove(12);
        Index::removed(&mut ix, e.len(), 12);
        assert_eq!(ix.as_ref().unwrap().unstable(), 0);
    }

    #[test]
    fn a_cyclic_seq_key_hashes_and_ends() {
        // `(def ones (lazy-seq (cons 1 ones)))` once realised: a one-cell cycle (review M1).
        let ones = Value::lazy(Value::Nil, vec![]);
        let Value::Lazy(l) = &ones else { unreachable!() };
        *l.cell.borrow_mut() = crate::value::LazyState::Cons { first: Value::Int(1), rest: ones.clone() };
        assert!(crate::value::hash_key(&ones).is_some());
        let mut e = entries(9);
        e.push((ones.clone(), Value::Nil));
        let ix = Index::build(&e[..]).unwrap().unwrap();
        assert_eq!(at(Some(&ix), &e, &Value::Int(4)), Some(4));
        drop(ix);
        drop(e);
        // Break the cycle so the test does not leak.
        *l.cell.borrow_mut() = crate::value::LazyState::Empty;
    }

    #[test]
    fn equal_values_hash_alike() {
        use crate::value::hash_key;
        let v = |xs: Vec<Value>| Value::vector(xs).unwrap();
        let l = |xs: Vec<Value>| Value::list(xs).unwrap();
        let one_two = vec![Value::Int(1), Value::Int(2)];
        assert_eq!(hash_key(&v(one_two.clone())), hash_key(&l(one_two.clone())));
        assert_eq!(hash_key(&Value::Int(5)), hash_key(&Value::BigInt(5.into())));
        let m1 = Value::map(entries(12)).unwrap();
        let mut rev = entries(12);
        rev.reverse();
        let m2 = Value::map(rev).unwrap();
        assert!(m1.equiv(&m2));
        assert_eq!(hash_key(&m1), hash_key(&m2));
        assert_ne!(hash_key(&Value::string("a")), hash_key(&Value::keyword_static("a")));
    }
}
