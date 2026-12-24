//! Typed value handles with an EDN fallback (LIB1-T5; CADR-0223, CADR-0225 §1).
//!
//! Each instance keeps one `Handles` table. A slot holds a `Value`, and calc-core's values are reference counted
//! (`Gc` is `Rc`), so a slot keeps its value alive however the instance drops it: a collection never frees a value
//! the host still holds.
//!
//! **A handle's bits** (`Val`, opaque to the host): the instance's tag (8 bits, never 0), the slot's generation
//! (8 bits) and the slot's index (16 bits). Nil is 0 and takes no slot. `get` refuses with `Status::BadHandle`:
//! a handle of another instance (its tag differs), a slot past the table's top (released), and a slot that was
//! released and used again (its generation moved on). Every check is a bounds-checked lookup, never undefined
//! behaviour. Two limits, both stated: tags repeat after 255 instances, and a generation repeats after a slot is
//! reused 256 times, so a very old handle may then name a live slot. It still reads a valid value; it is never UB.
//!
//! **Slots are a stack**, like Lua's: a new handle goes on top; `release(frame)` drops every slot made since the
//! frame's mark and bumps their generations. A frame has its own generation, so a popped frame cannot be popped
//! again, and popping an outer frame pops the inner ones too. A host call (`begin_call`, `end_call`) sets a floor:
//! the host function cannot pop a frame made before it started, and every handle it made is released when it
//! returns, except its result.
use crate::{Frame, Kind, Status, Val};
use alloc::string::String;
use alloc::vec::Vec;
use calc_core::{Error, Value};
use portable_atomic::{AtomicU32, Ordering};

/// The most slots one table holds (the 16 index bits).
pub const MAX_SLOTS: usize = 1 << 16;
/// The deepest frame nesting (16 depth bits).
pub const MAX_FRAMES: usize = (1 << 16) - 1;

/// The next instance tag, shared by every table of the process.
static NEXT_TAG: AtomicU32 = AtomicU32::new(0);

fn new_tag() -> u32 {
    NEXT_TAG.fetch_add(1, Ordering::Relaxed) % 255 + 1
}

fn pack(tag: u32, generation: u8, low: usize) -> u32 {
    tag << 24 | u32::from(generation) << 16 | low as u32
}

fn unpack(bits: u32) -> (u32, u8, usize) {
    (bits >> 24, (bits >> 16) as u8, (bits & 0xffff) as usize)
}

/// A calc-core error as a status: out of memory is `NoMem`, everything else `Error`.
pub fn status_of(e: &Error) -> Status {
    match e {
        Error::OutOfMemory => Status::NoMem,
        _ => Status::Error,
    }
}

/// A handle table is not shrunk while its spare capacity is at most this many slots (about 8 KB), so ordinary
/// calls do not churn the allocator.
const SPARE_SLOTS: usize = 256;

/// One instance's handle table.
pub struct Handles {
    tag: u32,
    slots: Vec<Value>,
    /// The generation of each slot index ever used (never shrinks).
    gens: Vec<u8>,
    /// Each live frame: the table's length at its mark, and its generation.
    marks: Vec<(usize, u8)>,
    /// The generation of each frame depth ever used (never shrinks).
    mark_gens: Vec<u8>,
    /// For each host call in progress, the frame depth it may not pop (innermost last).
    floors: Vec<usize>,
}

impl Handles {
    /// An empty table for one instance, with its own tag.
    pub fn new() -> Handles {
        Handles {
            tag: new_tag(),
            slots: Vec::new(),
            gens: Vec::new(),
            marks: Vec::new(),
            mark_gens: Vec::new(),
            floors: Vec::new(),
        }
    }

    /// Live handles (not counting nil).
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Root `v` and give its handle (`Val::NIL` for nil, which takes no slot). `NoMem` past `MAX_SLOTS`.
    pub fn push(&mut self, v: Value) -> Result<Val, Status> {
        if matches!(v, Value::Nil) {
            return Ok(Val::NIL);
        }
        let i = self.slots.len();
        if i >= MAX_SLOTS {
            return Err(Status::NoMem);
        }
        self.slots.try_reserve(1).map_err(|_| Status::NoMem)?;
        if self.gens.len() <= i {
            self.gens.try_reserve(1).map_err(|_| Status::NoMem)?;
            self.gens.push(0);
        }
        self.slots.push(v);
        Ok(Val(pack(self.tag, self.gens[i], i)))
    }

    /// The value behind `h`; `BadHandle` if `h` is stale or foreign. Nil reads as `Value::Nil`.
    pub fn get(&self, h: Val) -> Result<&Value, Status> {
        static NIL: NilCell = NilCell(Value::Nil);
        if h == Val::NIL {
            return Ok(&NIL.0);
        }
        let (tag, generation, i) = unpack(h.0);
        if tag != self.tag {
            return Err(Status::BadHandle);
        }
        match (self.slots.get(i), self.gens.get(i)) {
            (Some(v), Some(g)) if *g == generation => Ok(v),
            _ => Err(Status::BadHandle),
        }
    }

    /// Mark the table. `NoMem` past `MAX_FRAMES`.
    pub fn mark(&mut self) -> Result<Frame, Status> {
        let d = self.marks.len();
        if d >= MAX_FRAMES {
            return Err(Status::NoMem);
        }
        if self.mark_gens.len() <= d {
            self.mark_gens.try_reserve(1).map_err(|_| Status::NoMem)?;
            self.mark_gens.push(0);
        }
        self.marks.try_reserve(1).map_err(|_| Status::NoMem)?;
        let g = self.mark_gens[d];
        self.marks.push((self.slots.len(), g));
        Ok(Frame(pack(self.tag, g, d + 1)))
    }

    /// Release every handle made since `f`; `f` and every frame made after it are no longer live. `BadHandle` if
    /// `f` is not live, belongs to another instance, or was made before the host call in progress started.
    pub fn release(&mut self, f: Frame) -> Result<(), Status> {
        let d = self.live_depth(f)?;
        if d <= self.floors.last().copied().unwrap_or(0) {
            return Err(Status::BadHandle);
        }
        self.pop_to(d);
        Ok(())
    }

    /// A host call starts: a new frame, and the floor its function may not pop below.
    pub fn begin_call(&mut self) -> Result<Frame, Status> {
        let f = self.mark()?;
        self.floors.try_reserve(1).map_err(|_| Status::NoMem)?;
        // The call's own frame is the floor: its function may pop only frames it made itself.
        self.floors.push(self.marks.len());
        Ok(f)
    }

    /// A host call ends: release every handle it made except `keep` (its result), lower the floor again, and give
    /// `keep`'s new handle. `BadHandle` if `keep` is not a live handle of this table (the call's handles are still
    /// released).
    pub fn end_call(&mut self, f: Frame, keep: Val) -> Result<Val, Status> {
        let kept = self.get(keep).cloned();
        self.floors.pop();
        let d = self.live_depth(f)?;
        self.pop_to(d);
        self.push(kept?)
    }

    // ---- typed constructors ---------------------------------------------------------------------------

    pub fn bool(&mut self, b: bool) -> Result<Val, Status> {
        self.push(Value::Bool(b))
    }

    pub fn int(&mut self, i: i64) -> Result<Val, Status> {
        self.push(Value::Int(i))
    }

    pub fn string(&mut self, s: &str) -> Result<Val, Status> {
        calc_core::mem::check(s.len()).map_err(|e| status_of(&e))?;
        self.push(Value::string(s))
    }

    /// The name without its colon; `"ns/name"` makes a qualified keyword. An empty name is `Error`.
    pub fn keyword(&mut self, name: &str) -> Result<Val, Status> {
        if name.is_empty() {
            return Err(Status::Error);
        }
        calc_core::mem::check(name.len()).map_err(|e| status_of(&e))?;
        self.push(Value::keyword(name))
    }

    /// An empty name is `Error`.
    pub fn symbol(&mut self, name: &str) -> Result<Val, Status> {
        if name.is_empty() {
            return Err(Status::Error);
        }
        calc_core::mem::check(name.len()).map_err(|e| status_of(&e))?;
        self.push(Value::symbol(name))
    }

    pub fn vector(&mut self, items: &[Val]) -> Result<Val, Status> {
        let mut vs = calc_core::mem::with_capacity(items.len()).map_err(|e| status_of(&e))?;
        for h in items {
            vs.push(self.get(*h)?.clone());
        }
        let v = Value::vector(vs).map_err(|e| status_of(&e))?;
        self.push(v)
    }

    /// Key, value pairs; a later key that is `=` to an earlier one replaces its value, in the earlier place.
    pub fn map(&mut self, pairs: &[(Val, Val)]) -> Result<Val, Status> {
        let mut entries: Vec<(Value, Value)> =
            calc_core::mem::with_capacity(pairs.len()).map_err(|e| status_of(&e))?;
        for (k, v) in pairs {
            let k = self.get(*k)?.clone();
            let v = self.get(*v)?.clone();
            match entries.iter_mut().find(|(ek, _)| ek.equiv(&k)) {
                Some(slot) => slot.1 = v,
                None => entries.push((k, v)),
            }
        }
        let m = Value::map(entries).map_err(|e| status_of(&e))?;
        self.push(m)
    }

    // ---- typed accessors ------------------------------------------------------------------------------

    pub fn kind_of(&self, h: Val) -> Result<Kind, Status> {
        Ok(match self.get(h)? {
            Value::Nil => Kind::Nil,
            Value::Bool(_) => Kind::Bool,
            Value::Int(_) => Kind::Int,
            Value::Double(_) => Kind::Double,
            Value::BigInt(b) if i64::try_from(b).is_ok() => Kind::Int,
            Value::Str(_) => Kind::String,
            Value::Keyword(_) => Kind::Keyword,
            Value::Symbol(_) => Kind::Symbol,
            Value::Vector(_) => Kind::Vector,
            Value::Map(_) => Kind::Map,
            _ => Kind::Other,
        })
    }

    pub fn to_bool(&self, h: Val) -> Result<bool, Status> {
        match self.get(h)? {
            Value::Bool(b) => Ok(*b),
            _ => Err(Status::BadHandle),
        }
    }

    /// An integer that fits `i64` (a small `BigInt` too); anything else is `BadHandle`.
    pub fn to_int(&self, h: Val) -> Result<i64, Status> {
        match self.get(h)? {
            Value::Int(i) => Ok(*i),
            Value::BigInt(b) => i64::try_from(b).map_err(|_| Status::BadHandle),
            _ => Err(Status::BadHandle),
        }
    }

    /// A double (LIB1-C2, CADR-0243).
    pub fn double(&mut self, d: f64) -> Result<Val, Status> {
        self.push(Value::Double(d))
    }

    /// A vector of doubles, in one call (a Vector3, a Quaternion, a Color).
    pub fn doubles(&mut self, xs: &[f64]) -> Result<Val, Status> {
        let mut vs = calc_core::mem::with_capacity(xs.len()).map_err(|e| status_of(&e))?;
        vs.extend(xs.iter().map(|d| Value::Double(*d)));
        let v = Value::vector(vs).map_err(|e| status_of(&e))?;
        self.push(v)
    }

    /// A double, or an integer that fits `i64`, as `f64` (an integer past 2^53 rounds); anything else
    /// is `BadHandle`.
    pub fn to_double(&self, h: Val) -> Result<f64, Status> {
        number_f64(self.get(h)?)
    }

    /// The numbers of a vector into `buf`, each as [`Handles::to_double`] reads it; the count. A vector
    /// longer than `buf` is `Err(Status::Error)` (`count` gives the size needed); not a vector, or an item
    /// that is not a double or an integer, is `BadHandle`. `buf` is written only on success.
    pub fn to_doubles(&self, h: Val, buf: &mut [f64]) -> Result<usize, Status> {
        let Value::Vector(s) = self.get(h)? else {
            return Err(Status::BadHandle);
        };
        let items = s.items();
        if items.len() > buf.len() {
            return Err(Status::Error);
        }
        for v in items {
            number_f64(v)?;
        }
        for (slot, v) in buf.iter_mut().zip(items) {
            *slot = number_f64(v)?;
        }
        Ok(items.len())
    }

    pub fn to_string(&self, h: Val) -> Result<String, Status> {
        match self.get(h)? {
            Value::Str(s) => Ok(String::from(&**s)),
            _ => Err(Status::BadHandle),
        }
    }

    /// A keyword's or a symbol's name, without the colon, namespace included.
    pub fn to_name(&self, h: Val) -> Result<String, Status> {
        match self.get(h)? {
            Value::Keyword(s) | Value::Symbol(s) => Ok(String::from(&**s)),
            _ => Err(Status::BadHandle),
        }
    }

    /// Items of a vector, or entries of a map.
    pub fn count(&self, coll: Val) -> Result<usize, Status> {
        match self.get(coll)? {
            Value::Vector(s) => Ok(s.items().len()),
            Value::Map(m) => Ok(m.entries().len()),
            _ => Err(Status::BadHandle),
        }
    }

    /// Item `i` of a vector; `Error` when `i` is past the end.
    pub fn nth(&mut self, vec: Val, i: usize) -> Result<Val, Status> {
        let item = match self.get(vec)? {
            Value::Vector(s) => s.items().get(i).cloned().ok_or(Status::Error)?,
            _ => return Err(Status::BadHandle),
        };
        self.push(item)
    }

    /// The value at `key` in a map (`plisp_get`), by `=`; nil when absent. (`get` is the handle lookup above.)
    pub fn map_get(&mut self, map: Val, key: Val) -> Result<Val, Status> {
        let k = self.get(key)?;
        let found = match self.get(map)? {
            Value::Map(m) => m
                .entries()
                .iter()
                .find(|(ek, _)| ek.equiv(k))
                .map(|(_, v)| v.clone()),
            _ => return Err(Status::BadHandle),
        };
        match found {
            Some(v) => self.push(v),
            None => Ok(Val::NIL),
        }
    }

    /// Entry `i` of a map, in the map's own (insertion) order; `Error` when `i` is past the end.
    pub fn entry(&mut self, map: Val, i: usize) -> Result<(Val, Val), Status> {
        let (k, v) = match self.get(map)? {
            Value::Map(m) => m.entries().get(i).cloned().ok_or(Status::Error)?,
            _ => return Err(Status::BadHandle),
        };
        let kh = self.push(k)?;
        let vh = self.push(v)?;
        Ok((kh, vh))
    }

    // ---- EDN ------------------------------------------------------------------------------------------

    /// Read one EDN form as a value, not evaluated (calc-core's reader, then `quote`). `Error` for text that is
    /// not exactly one form.
    pub fn read_edn(&mut self, s: &str) -> Result<Val, Status> {
        let form = calc_core::read(s).map_err(|e| status_of(&e))?;
        let v = calc_core::forms::form_to_value(&form).map_err(|e| status_of(&e))?;
        self.push(v)
    }

    /// Print a value as EDN text, whole: no length cap (`printer::print_code`). `Error` if it cannot be written
    /// whole (deeper than the printer's limit, an unrealised lazy seq, out of memory).
    pub fn print_edn(&self, h: Val) -> Result<String, Status> {
        calc_core::printer::print_code(self.get(h)?).ok_or(Status::Error)
    }

    // ---- frames, inside ---------------------------------------------------------------------------------

    /// The 1-based depth of live frame `f`, or `BadHandle`.
    fn live_depth(&self, f: Frame) -> Result<usize, Status> {
        let (tag, generation, d) = unpack(f.0);
        if tag != self.tag || d == 0 {
            return Err(Status::BadHandle);
        }
        match self.marks.get(d - 1) {
            Some((_, g)) if *g == generation => Ok(d),
            _ => Err(Status::BadHandle),
        }
    }

    /// Pop frame depth `d` and every frame above it: drop their slots and move the generations on.
    fn pop_to(&mut self, d: usize) {
        let len = self.marks[d - 1].0;
        for g in &mut self.gens[len..self.slots.len()] {
            *g = g.wrapping_add(1);
        }
        self.slots.truncate(len);
        // Give the grown table back: its spare capacity counts against the instance's heap cap, and a call that made
        // many handles must not leave the instance over the cap for every later call. The spare left is at most
        // `SPARE_SLOTS` or the live length, whichever is larger.
        let spare = self.slots.capacity() - len;
        if spare > len.max(SPARE_SLOTS) {
            self.slots.shrink_to(len + len / 2 + SPARE_SLOTS);
        }
        for g in &mut self.mark_gens[d - 1..self.marks.len()] {
            *g = g.wrapping_add(1);
        }
        self.marks.truncate(d - 1);
    }
}

impl Default for Handles {
    fn default() -> Self {
        Handles::new()
    }
}

/// A `static` nil for `get(Val::NIL)`. `Value` is not `Sync` (its heap kinds hold an `Rc`), but `Nil` holds
/// nothing, and nothing ever writes it.
struct NilCell(Value);

// SAFETY: the cell only ever holds `Value::Nil`, which owns no pointer, and is never written.
unsafe impl Sync for NilCell {}

/// A double, or an integer that fits `i64`, as `f64`.
fn number_f64(v: &Value) -> Result<f64, Status> {
    match v {
        Value::Double(d) => Ok(*d),
        Value::Int(i) => Ok(*i as f64),
        Value::BigInt(b) => i64::try_from(b).map(|i| i as f64).map_err(|_| Status::BadHandle),
        _ => Err(Status::BadHandle),
    }
}
