//! Shared data shapes. Contract: docs/CONTRACTS.md §1 and §11.1 (bullet 2). Lead-owned: add or
//! change variants only via a contract change.
use crate::hashidx::{self, Index};
use crate::{Error, Result};
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::RefCell;
use num_bigint::BigInt;

/// Every heap pointer between runtime objects goes through this alias, so the memory strategy
/// can change mechanically later (§11.1). Today it is reference counting, with no collector
/// (CADR-0034, `docs/design/gc-memo.md` §1).
///
/// **Cycle policy.** Immutable data cannot form a cycle: a value can only point at values that
/// existed before it. A cycle needs a cell that changes after it is built, and there are exactly
/// three: `Var.root`, `AtomCell` (atoms and transients) and the `LazySeq` cache (`LazySeq.cell`). Maps and sets are
/// copy-on-write, and closures capture `Locals` only, so they join a cycle only through one of
/// those three. Cycles are documented, not detected: a cycle leaks when its last outside
/// reference goes (gc-memo §1.2; S-108). The known classes, each measured by a unit test below:
/// a self-referential lazy seq (`ones`, one cell), the `map` frontier of `fib` (about three cells
/// per redefinition), atom → map → atom, and atom → closure → frame → atom.
///
/// **Drops are flat.** `AtomCell`, `LazySeq`, `MapData` and `SetData` drop through `dismantle`,
/// and `Frame` unlinks its parent chain in a loop: none recurses per link or allocates, so a
/// chain of any length drops on a small stack, also on the error path at a full heap (§18.4). Keep `Rc`, `Weak` and
/// `strong_count` on runtime values out of every other file (gc-memo §3).
pub type Gc<T> = alloc::rc::Rc<T>;

/// Deepest a value may nest (vectors, lists, closures over such values). Building a deeper value
/// is an eval error, so clone, drop, `==` and print recurse at most this far. §11.1.
pub const MAX_VALUE_DEPTH: usize = 128;

/// The one hop cap for every reader of a lazy seq (CLJ1-CF1 part 4): `At` hops (a realised cell
/// whose `coll` is another lazy seq) followed in a row, between two items, before a reader gives
/// up. The printer's `step`, `equiv`'s `Walk::step`, `seq::uncons` and `lazy.rs`'s chain loop all
/// use it, so a cell that one reader can read, every reader can (before, `uncons` used 128 and the
/// others 64, so a seq could print `(...` and still answer `first`). `force` keeps a held cell at
/// most one hop from a realised state, failed retries included (`lazy.rs`, "Chains"), so the cap
/// only stops a pathological loop; 64 is far above any real chain and bounds the loop cheaply.
pub const MAX_HOPS: usize = 64;

/// Building a value deeper than `MAX_VALUE_DEPTH` is the same kind of failure as a deep
/// recursion: the static `StackOverflow` error, so it allocates nothing (CONTRACTS §18.2).
fn too_deep() -> Error {
    Error::StackOverflow
}

/// The top bit of a `Text` or `Slice` length: set when the data is a `static` (flash on the
/// device, `.rodata` elsewhere: a code image, CADR-0088 F3), clear when it is on the heap. A
/// length never reaches it (no allocation is half the address space), so both kinds keep the
/// size of one fat pointer.
const STATIC: usize = 1 << (usize::BITS - 1);

/// A Form's text (a symbol, keyword or string): a shared `str`, 16 bytes on a 64-bit host and 8
/// on the device, with no spare capacity (a `String` is 24 and 12). CADR-0088 F1. On the heap it
/// is an `Rc<str>`, so the app host can keep one copy of each distinct name in loaded code
/// (`share_names`): a game's 600 symbols are about 100 names. It can also point at a `static`
/// (`Text::from_static`): a clone or a drop of that kind touches no count and no heap.
pub struct Text {
    ptr: core::ptr::NonNull<u8>,
    len: usize,
    _rc: core::marker::PhantomData<Gc<str>>,
}

impl Text {
    /// Text in a code image: no heap, no count.
    pub const fn from_static(s: &'static str) -> Text {
        Text {
            // SAFETY: a `&str` is never null.
            ptr: unsafe { core::ptr::NonNull::new_unchecked(s.as_ptr() as *mut u8) },
            len: s.len() | STATIC,
            _rc: core::marker::PhantomData,
        }
    }

    fn from_rc(rc: Gc<str>) -> Text {
        let len = rc.len();
        let ptr = Gc::into_raw(rc) as *const u8 as *mut u8;
        Text {
            // SAFETY: `Rc::into_raw` is never null.
            ptr: unsafe { core::ptr::NonNull::new_unchecked(ptr) },
            len,
            _rc: core::marker::PhantomData,
        }
    }

    /// The same text object: the same static, or the same `Rc` (`identical?`).
    pub fn ptr_eq(&self, o: &Text) -> bool {
        self.ptr == o.ptr && self.len == o.len
    }

    /// True if the text is a `static` (a code image).
    pub fn is_static(&self) -> bool {
        self.len & STATIC != 0
    }

    fn raw(&self) -> *const str {
        core::ptr::slice_from_raw_parts(self.ptr.as_ptr() as *const u8, self.len & !STATIC)
            as *const str
    }

    /// The heap kind as its `Rc` (a new count), or `None` for a `static`.
    fn rc(&self) -> Option<Gc<str>> {
        if self.is_static() {
            return None;
        }
        // SAFETY: the heap kind holds one count of an `Rc<str>` made by `from_rc`.
        unsafe {
            Gc::increment_strong_count(self.raw());
            Some(Gc::from_raw(self.raw()))
        }
    }

    pub fn as_str(&self) -> &str {
        // SAFETY: both kinds point at a live `str` of this length (a static, or an `Rc` this
        // value holds a count of).
        unsafe { &*self.raw() }
    }

    /// `s` as a `Text`, through the meter: one exact allocation, checked first (no shrink in
    /// place, which on the device would allocate unchecked).
    pub fn try_from_string(s: String) -> Result<Text> {
        crate::mem::check(s.len() + 2 * core::mem::size_of::<usize>())?;
        Ok(Text::from_rc(Gc::from(s.as_str())))
    }

    /// `s` as a `Text`, through the meter.
    pub fn try_from_str(s: &str) -> Result<Text> {
        crate::mem::check(s.len() + 2 * core::mem::size_of::<usize>())?;
        Ok(Text::from_rc(Gc::from(s)))
    }

    /// Point this text at the copy of the same name in `names`, or add it there (runtime roadmap
    /// 1.2). A `static` text is already shared by its image and is left alone.
    pub fn share(&mut self, names: &mut alloc::collections::BTreeSet<Gc<str>>) {
        let Some(own) = self.rc() else { return };
        if let Some(n) = names.get(&*own) {
            if !Gc::ptr_eq(n, &own) {
                *self = Text::from_rc(n.clone());
            }
        } else {
            names.insert(own);
        }
    }
}
impl Clone for Text {
    fn clone(&self) -> Text {
        match self.rc() {
            Some(rc) => Text::from_rc(rc),
            None => Text { ..*self },
        }
    }
}
impl Drop for Text {
    fn drop(&mut self) {
        if !self.is_static() {
            // SAFETY: the heap kind holds one count of an `Rc<str>` made by `from_rc`.
            unsafe { drop(Gc::from_raw(self.raw())) }
        }
    }
}
impl Default for Text {
    fn default() -> Text {
        Text::from_static("")
    }
}
impl PartialEq for Text {
    fn eq(&self, o: &Text) -> bool {
        self.as_str() == o.as_str()
    }
}
impl Eq for Text {}
impl PartialOrd for Text {
    fn partial_cmp(&self, o: &Text) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Text {
    fn cmp(&self, o: &Text) -> core::cmp::Ordering {
        self.as_str().cmp(o.as_str())
    }
}
impl core::hash::Hash for Text {
    fn hash<H: core::hash::Hasher>(&self, h: &mut H) {
        self.as_str().hash(h)
    }
}
impl core::ops::Deref for Text {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}
impl AsRef<str> for Text {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl core::borrow::Borrow<str> for Text {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}
impl core::fmt::Debug for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}
impl core::fmt::Display for Text {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}
impl From<String> for Text {
    fn from(s: String) -> Text {
        Text::from_rc(Gc::from(s.as_str()))
    }
}
impl From<&str> for Text {
    fn from(s: &str) -> Text {
        Text::from_rc(Gc::from(s))
    }
}
impl From<Text> for String {
    fn from(t: Text) -> String {
        String::from(t.as_str())
    }
}

/// Share every symbol and keyword name in `f` through `names` (`Text::share`), so loaded code
/// holds one copy of each distinct name. Strings are left alone. The walk keeps its own stack
/// (no recursion), as a form may be deep.
pub fn share_names(f: &mut Form, names: &mut alloc::collections::BTreeSet<Gc<str>>) -> Result<()> {
    let mut stack: Vec<&mut Form> = crate::mem::with_capacity(16)?;
    stack.push(f);
    while let Some(f) = stack.pop() {
        match f {
            Form::Symbol(t) | Form::Keyword(t) => {
                // A new name may grow the table by two B-tree nodes (about 100 and 150 bytes on
                // the device); on the device a failed allocation inside the tree aborts.
                if !names.contains(&**t) {
                    crate::mem::check(320)?;
                }
                t.share(names)
            }
            Form::List(v) | Form::Vector(v) | Form::Set(v) => {
                crate::mem::reserve(&mut stack, v.len())?;
                stack.extend(v.iter_mut())
            }
            Form::Map(kv) => {
                crate::mem::reserve(&mut stack, 2 * kv.len())?;
                for (k, v) in kv.iter_mut() {
                    stack.push(k);
                    stack.push(v);
                }
            }
            _ => {}
        }
    }
    Ok(())
}
impl PartialEq<str> for Text {
    fn eq(&self, o: &str) -> bool {
        self.as_str() == o
    }
}
impl PartialEq<&str> for Text {
    fn eq(&self, o: &&str) -> bool {
        self.as_str() == *o
    }
}
impl PartialEq<String> for Text {
    fn eq(&self, o: &String) -> bool {
        self.as_str() == o.as_str()
    }
}
impl PartialEq<Text> for str {
    fn eq(&self, o: &Text) -> bool {
        self == o.as_str()
    }
}
impl PartialEq<Text> for &str {
    fn eq(&self, o: &Text) -> bool {
        *self == o.as_str()
    }
}

/// A Form's children: a boxed slice, 16 bytes on a 64-bit host and 8 on the device, with no
/// spare capacity (a `Vec` is 24 and 12). Build one from a `Vec` with `.into()`; take it apart
/// with `into_vec`. CADR-0088 F1. It can also point at a `static` (`Slice::from_static`, a code
/// image, F3): a clone of that kind copies the pointer only, and a write copies it to the heap
/// first.
pub struct Slice<T> {
    ptr: core::ptr::NonNull<T>,
    /// `STATIC`, then either `LONG` and the length, or 16 bits of `line` and a `SHORT`-bit length:
    /// a list has a line at no cost, and one too long to have it is longer than a device's heap.
    meta: usize,
    _own: core::marker::PhantomData<Box<[T]>>,
}

/// `Slice::meta`: the length is in full, and there is no line.
const LONG: usize = STATIC >> 1;
/// `Slice::meta`: the bits of a short length.
const SHORT: u32 = 14;

const fn meta(len: usize) -> usize {
    if len < 1 << SHORT { len } else { len | LONG }
}

impl<T> Slice<T> {
    /// Children in a code image: no heap.
    pub const fn from_static(s: &'static [T]) -> Slice<T> {
        Slice {
            // SAFETY: a slice pointer is never null.
            ptr: unsafe { core::ptr::NonNull::new_unchecked(s.as_ptr() as *mut T) },
            meta: meta(s.len()) | STATIC,
            _own: core::marker::PhantomData,
        }
    }

    fn from_box(b: Box<[T]>) -> Slice<T> {
        let len = b.len();
        let ptr = Box::into_raw(b) as *mut T;
        Slice {
            // SAFETY: `Box::into_raw` is never null.
            ptr: unsafe { core::ptr::NonNull::new_unchecked(ptr) },
            meta: meta(len),
            _own: core::marker::PhantomData,
        }
    }

    /// The source line of the list these are the items of; 0: not known. Not part of equality.
    pub fn line(&self) -> u32 {
        match self.meta & LONG {
            0 => (self.meta >> SHORT & 0xFFFF) as u32,
            _ => 0,
        }
    }

    /// The same children at `line`.
    pub(crate) fn at_line(mut self, line: u32) -> Slice<T> {
        if self.meta & LONG == 0 && line <= 0xFFFF {
            self.meta = self.meta & !(0xFFFF << SHORT) | (line as usize) << SHORT;
        }
        self
    }

    /// True if the children are a `static` (a code image).
    pub fn is_static(&self) -> bool {
        self.meta & STATIC != 0
    }

    fn raw(&self) -> *mut [T] {
        let len = match self.meta & LONG {
            0 => self.meta & ((1 << SHORT) - 1),
            _ => self.meta & !(STATIC | LONG),
        };
        core::ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), len)
    }

    /// The children from `from` on, sharing this slice when it is a `static`; `None` for the heap
    /// kind (the caller copies).
    pub fn static_tail(&self, from: usize) -> Option<Slice<T>>
    where
        T: 'static,
    {
        if !self.is_static() {
            return None;
        }
        // SAFETY: the static kind points at a `&'static [T]`.
        let s: &'static [T] = unsafe { &*self.raw() };
        s.get(from..).map(Slice::from_static)
    }

    /// `v` as a `Slice`, through the meter: a `Vec` with spare capacity is copied into an exact
    /// buffer from `mem::with_capacity` (a refusal is `OutOfMemory`), never shrunk in place. A
    /// shrink is a `realloc`, which on the device allocates the new buffer unchecked and aborts
    /// when the heap is full. The reader builds code with this (CADR-0088 F1 review).
    pub fn try_from_vec(v: Vec<T>) -> Result<Slice<T>> {
        if v.len() == v.capacity() {
            return Ok(Slice::from_box(v.into_boxed_slice()));
        }
        let mut exact = crate::mem::with_capacity(v.len())?;
        exact.extend(v);
        Ok(Slice::from_box(exact.into_boxed_slice()))
    }
}

impl<T: Clone> Slice<T> {
    pub fn into_vec(self) -> Vec<T> {
        let me = core::mem::ManuallyDrop::new(self);
        if me.is_static() {
            return me.to_vec();
        }
        // SAFETY: the heap kind owns the `Box<[T]>` made by `from_box`; `me` is not dropped.
        unsafe { Box::from_raw(me.raw()) }.into_vec()
    }
}

impl<T> Drop for Slice<T> {
    fn drop(&mut self) {
        if !self.is_static() {
            // SAFETY: the heap kind owns the `Box<[T]>` made by `from_box`.
            unsafe { drop(Box::from_raw(self.raw())) }
        }
    }
}
impl<T: Clone> Clone for Slice<T> {
    fn clone(&self) -> Slice<T> {
        if self.is_static() {
            Slice { ..*self }
        } else {
            Slice::from_box(Box::from(&**self)).at_line(self.line())
        }
    }
}
impl<T> Default for Slice<T> {
    fn default() -> Slice<T> {
        Slice::from_box(Box::default())
    }
}
impl<T: PartialEq> PartialEq for Slice<T> {
    fn eq(&self, o: &Slice<T>) -> bool {
        **self == **o
    }
}
impl<T: Eq> Eq for Slice<T> {}
impl<T> core::ops::Deref for Slice<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        // SAFETY: both kinds point at a live slice of this length.
        unsafe { &*self.raw() }
    }
}
impl<T: Clone> core::ops::DerefMut for Slice<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        if self.is_static() {
            *self = Slice::from_box(Box::from(&**self)).at_line(self.line());
        }
        // SAFETY: the heap kind owns its buffer, and `&mut self` is unique.
        unsafe { &mut *self.raw() }
    }
}
impl<T: core::fmt::Debug> core::fmt::Debug for Slice<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}
impl<T> From<Vec<T>> for Slice<T> {
    fn from(v: Vec<T>) -> Slice<T> {
        Slice::from_box(v.into_boxed_slice())
    }
}
impl<T: Clone> From<Slice<T>> for Vec<T> {
    fn from(s: Slice<T>) -> Vec<T> {
        s.into_vec()
    }
}
impl<T: Clone> IntoIterator for Slice<T> {
    type Item = T;
    type IntoIter = alloc::vec::IntoIter<T>;
    fn into_iter(self) -> Self::IntoIter {
        self.into_vec().into_iter()
    }
}
impl<'a, T> IntoIterator for &'a Slice<T> {
    type Item = &'a T;
    type IntoIter = core::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}
impl<T> FromIterator<T> for Slice<T> {
    fn from_iter<I: IntoIterator<Item = T>>(it: I) -> Slice<T> {
        Slice::from_box(it.into_iter().collect())
    }
}
impl<T: PartialEq> PartialEq<Vec<T>> for Slice<T> {
    fn eq(&self, o: &Vec<T>) -> bool {
        **self == **o
    }
}

/// What the reader produces. The number variants are boxed: they are rare in code, and inline
/// they set the size of every node (64 bytes on a 64-bit host, about 40 on wasm32, against 32
/// and 16 boxed), which is most of what loaded code costs on the heap (ASK-0082).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Form {
    /// `nil`
    Nil,
    /// `true` / `false`
    Bool(bool),
    /// A character literal `\a`, `\newline` (CADR-0069).
    Char(char),
    /// Integer literal that fits in i64.
    Int(i64),
    /// Integer literal that does not fit in i64 (Clojure reads it as BigInt).
    BigInt(Box<BigInt>),
    /// Ratio literal `3/4`, `-3/4` (R§3.1): numerator, denominator as typed (the evaluator
    /// normalizes through `Value::ratio`, so `2/4` is `1/2` and `4/2` is `2`).
    Ratio(Box<BigInt>, Box<BigInt>),
    /// Exact decimal literal `0.1`, `2.49`, `6.022E23`, `1E-3` (R§7): value = unscaled × 10^-scale.
    Decimal(Box<BigInt>, i64),
    /// `##Inf`, `##-Inf`, `##NaN` (CADR-0237 §6): the only double literals; `1.5` stays exact.
    /// Held as the `f64`'s bits, so `Form` keeps `Eq`.
    Double(u64),
    Symbol(Text),
    List(Slice<Form>),
    /// `[a b c]`
    Vector(Slice<Form>),
    /// `"a\"b"` → the unescaped text.
    Str(Text),
    /// `:a` → `"a"`, `:ns/a` → `"ns/a"` (no colon).
    Keyword(Text),
    /// `{k v …}`, in source order.
    Map(Slice<(Form, Form)>),
    /// `#{…}`, in source order.
    Set(Slice<Form>),
}

/// What eval produces. Cloning is O(1) for every variant: collections and functions are shared.
#[derive(Debug, Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    /// A Clojure double (CADR-0237 §6, CADR-0243 §1): binary floating point, made only by `double`,
    /// `clojure.math`, a host, `##Inf`/`##-Inf`/`##NaN`, or contagion. Typed decimals stay exact.
    Double(f64),
    /// Clojure BigInt. Contagious: once arithmetic is BigInt it stays BigInt, even if it fits in i64.
    BigInt(BigInt),
    /// Result of evaluating `()`. Build with `Value::list`.
    List(Gc<Seq>),
    /// Build with `Value::vector`.
    Vector(Gc<Seq>),
    /// A built-in function, by name (`+`, `*'`, `zero?`, …). See `numbers::BUILTINS`.
    Builtin(&'static str),
    /// A user function made by `fn` (or `defn`). Build with `Closure::new`.
    Fn(Gc<Closure>),
    /// What `def` returns. Prints `#'user/x`. Depth 0: a var is a name, its root is not walked.
    Var(Gc<Var>),
    /// Exact ratio, always normalized: denominator > 1, gcd 1. Build with `Value::ratio`.
    Ratio(Gc<Ratio>),
    /// Exact decimal (R§7: no binary floating point anywhere), always normalized: no trailing zeros
    /// in `unscaled`. Build with `Value::decimal`.
    Decimal(Gc<Decimal>),
    /// A Clojure atom (`m` is one, R§8.2). Depth 0: like a var, its contents are a place, not part
    /// of this value's structure. Build with `Value::atom`. `AtomCell` derefs to `RefCell<Value>`.
    Atom(Gc<AtomCell>),
    /// A string (UTF-8). Build with `Value::string`. Depth 0. CONTRACTS §17.1.
    Str(Gc<str>),
    /// A keyword: the full name without the colon (`:a` → `"a"`, `:ns/a` → `"ns/a"`). Depth 0.
    Keyword(Text),
    /// A symbol as data (from `quote` or `symbol`): `"a"`, `"ns/a"`. Depth 0.
    Symbol(Text),
    /// A map: entries in insertion order, keys unique by `equiv` (S-005). Build with `Value::map`.
    Map(Gc<MapData>),
    /// A set: items in insertion order, unique by `equiv`. Build with `Value::set`.
    Set(Gc<SetData>),
    /// Every seq that is not a `List`: lazy, cons cell, cursor (§17.1). Depth 0, like an atom:
    /// walks into its items count their own nesting.
    Lazy(Gc<LazySeq>),
    /// A transient vector, map or set (CADR-0101): a place, as an atom is (depth 0, identity), that
    /// holds the collection being built, or `Nil` after `persistent!`. Build with
    /// `Value::transient`. Used by `corelib::transients` only.
    Transient(Gc<AtomCell>),
    /// A character (CADR-0069), `\a`. Never equal to the string `"a"`.
    Char(char),
    /// An exception or a regular expression (CADR-0130, CADR-0131). Depth 0, identity equality.
    Obj(Gc<Obj>),
}

/// What `Value::Obj` holds.
#[derive(Debug)]
pub enum Obj {
    Ex(Ex),
    Regex(crate::regex::Regex),
    /// A volatile or a delay (CORE-7 B5).
    Place(Place),
    /// A chunk of a chunked seq (CADR-0175). Only ever the `coll` of an `At` cell: no program
    /// sees it as a value.
    Chunk(Chunk),
    /// What `deftype` and `reify` make (CADR-0172 part 3).
    Inst(Inst),
}

/// A `deftype` or `reify` value (CADR-0172 part 3): identity equality, fields seen only inside
/// its methods.
#[derive(Debug)]
pub struct Inst {
    pub tag: Gc<TypeTag>,
    /// The field values, in the order of `tag.fields`.
    pub fields: Vec<Value>,
    /// For `reify`, a map from a protocol's var to its method map; nil for `deftype`, whose
    /// methods are in the protocols' `:impls`.
    pub impls: Value,
}

/// The most items in one chunk, as Clojure's chunked seqs.
pub const CHUNK: usize = 32;

/// Up to `CHUNK` realised items, then the rest of the seq (`nil` or a lazy seq). The cell
/// `At { coll: <chunk>, at }` is the seq of `items[at..]` followed by `rest` (CADR-0175): a walk
/// reads the items with no allocation, and `range`, `map` and `filter` make one chunk per 32 items
/// instead of a cons cell and a pending cell per item. Never empty.
#[derive(Debug)]
pub struct Chunk {
    pub(crate) items: Vec<Value>,
    pub(crate) rest: Value,
}

impl Drop for Chunk {
    fn drop(&mut self) {
        while let Some(v) = take_slot(&mut self.rest).or_else(|| self.items.pop()) {
            dismantle(v);
        }
    }
}

/// A volatile or a delay: one slot, as an atom has. A volatile's slot is its value. A delay's slot
/// is its thunk until it is forced, then the value. Depth 0 and identity equality, as an atom.
#[derive(Debug)]
pub struct Place {
    pub(crate) kind: core::cell::Cell<PlaceKind>,
    pub(crate) slot: RefCell<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceKind {
    Volatile,
    /// A delay not yet forced: the slot is the thunk.
    Pending,
    /// A delay being forced now.
    Running,
    /// A forced delay: the slot is its value.
    Done,
}

/// An exception: what `ex-info` makes, and what `catch` binds.
#[derive(Debug)]
pub struct Ex {
    /// The name of a row of `corelib::errors::CLASSES`.
    pub(crate) class: &'static str,
    /// A string or nil.
    pub(crate) message: Value,
    pub(crate) data: Value,
    pub(crate) cause: Value,
}

// `Value` stays as small as before the batch 1 variants (measured by T0c): the `BigInt` arm sets
// the size (a `Vec` of limbs and a sign); the fat `Gc<str>` pointers of `Str`/`Keyword`/`Symbol`
// fit inside it. A change here changes every frame, list and map: re-measure the frame costs.
#[cfg(target_pointer_width = "64")]
const _: () = assert!(core::mem::size_of::<Value>() == 32);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<Value>() == 16);
// The GC memo's limit (gc-memo §2): a `Value` never grows past 16 B on the 32-bit targets.
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<Value>() <= 16);
// The heap objects of the batch 1 types on thumbv8m (CLJ1-T1, measured 2026-11-20). A lazy cell
// is 40 B + 8 B of `Rc` counts = 48 B (gc-memo §2 estimated 44–48 B): the `RefCell` flag, padding
// to 8, and `LazyState` (two `Value`s; the discriminant sits in a `Value` niche). A map or set is
// its `Vec` (12 B), the cached depth, the metadata pointer (CADR-0167) and the index pointer
// (CADR-0175; null up to 8 entries).
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<LazySeq>() == 40);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<MapData>() == 24);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<SetData>() == 24);

/// The metadata of a collection or fn (CADR-0167): a map, or `None`. 4 B on the device.
pub type Meta = Option<Gc<MapData>>;

/// The depth a node's metadata gives it: one more than the meta map's (CADR-0167).
fn meta_depth(m: &Meta) -> usize {
    m.as_ref().map_or(0, |m| 1 + m.depth)
}

/// A copy of `v` (the handles inside it), its room reserved through `mem` first.
fn copy_vec<T: Clone>(v: &[T]) -> Result<Vec<T>> {
    let mut out = Vec::new();
    crate::mem::reserve_exact(&mut out, v.len())?;
    out.extend_from_slice(v);
    Ok(out)
}

/// A map's entries, in insertion order, plus their cached nesting depth. Copy-on-write: `assoc`
/// and `dissoc` on a shared map build a new `MapData` (S-005); on a map nothing else holds they
/// change it in place. Past 8 entries a hash index finds a key (CADR-0175, `hashidx`); up to 8,
/// lookup is a scan.
#[derive(Debug)]
pub struct MapData {
    entries: Vec<(Value, Value)>,
    depth: usize,
    /// The metadata (CADR-0167) and the record type (CADR-0172), `None` for neither.
    extra: Option<Gc<MapExtra>>,
    /// Where each key is, past 8 entries (CADR-0175).
    index: Option<Box<Index>>,
}

/// The name and fields of a record or a type (CADR-0172 parts 2 and 3), one per `defrecord`,
/// `deftype` or `reify` call, shared by every value it makes.
#[derive(Debug)]
pub struct TypeTag {
    /// The full name, `user.R`: what `type` gives and protocols dispatch on.
    pub name: Gc<str>,
    /// The declared fields, as keywords, in order.
    pub fields: Vec<Value>,
}

/// What a map's one side slot holds (CADR-0172 decision 6): the metadata, and the record type
/// for a record. Made only for a map with either, so a plain map costs no more bytes.
#[derive(Debug)]
struct MapExtra {
    meta: Meta,
    tag: Option<Gc<TypeTag>>,
}

/// The side slot for `meta` and `tag`, or `None` when both are `None`.
fn map_extra(meta: Meta, tag: Option<Gc<TypeTag>>) -> Option<Gc<MapExtra>> {
    if meta.is_none() && tag.is_none() { None } else { Some(Gc::new(MapExtra { meta, tag })) }
}

impl MapData {
    /// The entries, in insertion order.
    pub fn entries(&self) -> &[(Value, Value)] {
        &self.entries
    }

    /// The metadata (CADR-0167), `None` for none.
    fn meta(&self) -> &Meta {
        match &self.extra {
            Some(x) => &x.meta,
            None => &None,
        }
    }

    /// The record type (CADR-0172), `None` for a plain map.
    pub fn tag(&self) -> Option<&Gc<TypeTag>> {
        self.extra.as_ref().and_then(|x| x.tag.as_ref())
    }

    /// An empty map with room for `n` entries, to build with `push` and `into_value`.
    pub(crate) fn with_capacity(n: usize) -> Result<MapData> {
        Ok(MapData { entries: crate::mem::with_capacity(n)?, depth: 1, extra: None, index: None })
    }

    /// The map value. Its depth is already checked by `push`.
    pub(crate) fn into_value(self) -> Value {
        Value::Map(Gc::new(self))
    }

    /// The position of `key` (prepared: realised), through the index when there is one. `step`
    /// runs once per key compared.
    pub(crate) fn find(&self, key: &Value, step: &mut dyn FnMut() -> Result<()>) -> Result<Option<usize>> {
        hashidx::find(self.index.as_deref(), &self.entries[..], key, step)
    }

    /// The comparator of a sorted map (`nil` is `compare`), or `None` for any other map.
    pub(crate) fn comparator(&self) -> Option<&Value> {
        Index::comparator(self.index.as_deref())
    }

    /// An empty sorted map, ordered by `cmp` (`nil`: `compare`). Its entries stay in key order:
    /// `corelib::sorted` finds a key and its place by binary search.
    pub(crate) fn sorted(cmp: Value) -> Result<MapData> {
        Ok(MapData { entries: Vec::new(), depth: 1, extra: None, index: Index::sorted(cmp)? })
    }

    /// An empty map of the same kind as this one: sorted by the same comparator, or not.
    pub(crate) fn empty_like(&self) -> Result<MapData> {
        match self.comparator() {
            Some(c) => MapData::sorted(c.clone()),
            None => MapData::with_capacity(0),
        }
    }

    /// Add an entry whose key is new at position `i`: the end of a map that is not sorted, the
    /// key's place in a sorted one.
    pub(crate) fn insert(&mut self, i: usize, k: Value, v: Value) -> Result<()> {
        if i >= self.entries.len() {
            return self.push(k, v);
        }
        debug_assert!(self.comparator().is_some());
        let d = fits_in(&k)?.max(fits_in(&v)?);
        room(&mut self.entries)?;
        self.entries.insert(i, (k, v));
        self.depth = self.depth.max(d);
        Ok(())
    }

    /// A copy with room for `extra` more entries, its room reserved through `mem` first.
    pub(crate) fn copy_with_room(&self, extra: usize) -> Result<MapData> {
        let mut entries = crate::mem::with_capacity(self.entries.len().saturating_add(extra))?;
        entries.extend_from_slice(&self.entries);
        Ok(MapData {
            entries,
            depth: self.depth,
            extra: self.extra.clone(),
            index: self.index.as_ref().map(|t| t.copy()).transpose()?,
        })
    }

    fn copy(&self) -> Result<MapData> {
        Ok(MapData {
            entries: copy_vec(&self.entries)?,
            depth: self.depth,
            extra: self.extra.clone(),
            index: self.index.as_ref().map(|t| t.copy()).transpose()?,
        })
    }

    /// Put `v` at entry `i`, for a map that nothing else holds (`Seq::set`).
    pub(crate) fn set(&mut self, i: usize, v: Value) -> Result<()> {
        let d = fits_in(&v)?;
        let old = core::mem::replace(&mut self.entries[i].1, v);
        if d >= self.depth {
            self.depth = d;
        } else if 1 + old.depth() == self.depth {
            let deepest = self.entries.iter().map(|(k, v)| k.depth().max(v.depth())).max();
            self.depth = (1 + deepest.unwrap_or(0)).max(meta_depth(self.meta()));
        }
        Ok(())
    }

    /// Take the value of entry `i` out, leaving nil, to be `set` again. The depth stays an upper
    /// bound until then.
    pub(crate) fn lend(&mut self, i: usize) -> Value {
        core::mem::replace(&mut self.entries[i].1, Value::Nil)
    }

    /// Put back what `lend` took, changed: the depth is counted again if it may have shrunk.
    pub(crate) fn give_back(&mut self, i: usize, was: usize, v: Value) -> Result<()> {
        let d = fits_in(&v)?;
        self.entries[i].1 = v;
        if d >= self.depth {
            self.depth = d;
        } else if 1 + was == self.depth {
            let deepest = self.entries.iter().map(|(k, v)| k.depth().max(v.depth())).max();
            self.depth = (1 + deepest.unwrap_or(0)).max(meta_depth(self.meta()));
        }
        Ok(())
    }

    /// Add an entry whose key is new, under the same rule.
    pub(crate) fn push(&mut self, k: Value, v: Value) -> Result<()> {
        let d = fits_in(&k)?.max(fits_in(&v)?);
        room(&mut self.entries)?;
        self.entries.push((k, v));
        if let Err(e) = Index::added(&mut self.index, &self.entries[..], self.entries.len() - 1) {
            // No room for the index: the entry goes too, so the map stays as it was.
            self.entries.pop();
            return Err(e);
        }
        self.depth = self.depth.max(d);
        Ok(())
    }

    /// Remove entry `i`, under the same rule; the others keep their order.
    pub(crate) fn remove(&mut self, i: usize) {
        let (k, v) = self.entries.remove(i);
        Index::removed(&mut self.index, self.entries.len(), i);
        if 1 + k.depth().max(v.depth()) == self.depth {
            let deepest = self.entries.iter().map(|(k, v)| k.depth().max(v.depth())).max();
            self.depth = (1 + deepest.unwrap_or(0)).max(meta_depth(self.meta()));
        }
    }
}

/// A set's items, in insertion order, plus their cached nesting depth (S-005, S-011).
#[derive(Debug)]
pub struct SetData {
    items: Vec<Value>,
    depth: usize,
    /// The metadata (CADR-0167), `None` for none.
    meta: Meta,
    /// Where each item is, past 8 items (CADR-0175).
    index: Option<Box<Index>>,
}

impl SetData {
    /// The items, in insertion order.
    pub fn items(&self) -> &[Value] {
        &self.items
    }

    /// An empty set with room for `n` items, to build with `push` and `into_value`.
    pub(crate) fn with_capacity(n: usize) -> Result<SetData> {
        Ok(SetData { items: crate::mem::with_capacity(n)?, depth: 1, meta: None, index: None })
    }

    /// The set value. Its depth is already checked by `push`.
    pub(crate) fn into_value(self) -> Value {
        Value::Set(Gc::new(self))
    }

    /// The position of `item` (prepared: realised), through the index when there is one.
    pub(crate) fn find(&self, item: &Value, step: &mut dyn FnMut() -> Result<()>) -> Result<Option<usize>> {
        hashidx::find(self.index.as_deref(), &self.items[..], item, step)
    }

    /// The comparator of a sorted set (`nil` is `compare`), or `None` for any other set.
    pub(crate) fn comparator(&self) -> Option<&Value> {
        Index::comparator(self.index.as_deref())
    }

    /// An empty sorted set, ordered by `cmp` (`nil`: `compare`).
    pub(crate) fn sorted(cmp: Value) -> Result<SetData> {
        Ok(SetData { items: Vec::new(), depth: 1, meta: None, index: Index::sorted(cmp)? })
    }

    /// An empty set of the same kind as this one.
    pub(crate) fn empty_like(&self) -> Result<SetData> {
        match self.comparator() {
            Some(c) => SetData::sorted(c.clone()),
            None => SetData::with_capacity(0),
        }
    }

    /// Add an item that is new at position `i` (as `MapData::insert`).
    pub(crate) fn insert(&mut self, i: usize, v: Value) -> Result<()> {
        if i >= self.items.len() {
            return self.push(v);
        }
        debug_assert!(self.comparator().is_some());
        let d = fits_in(&v)?;
        room(&mut self.items)?;
        self.items.insert(i, v);
        self.depth = self.depth.max(d);
        Ok(())
    }

    /// A copy with room for `extra` more items.
    pub(crate) fn copy_with_room(&self, extra: usize) -> Result<SetData> {
        let mut items = crate::mem::with_capacity(self.items.len().saturating_add(extra))?;
        items.extend_from_slice(&self.items);
        Ok(SetData {
            items,
            depth: self.depth,
            meta: self.meta.clone(),
            index: self.index.as_ref().map(|t| t.copy()).transpose()?,
        })
    }

    fn copy(&self) -> Result<SetData> {
        Ok(SetData {
            items: copy_vec(&self.items)?,
            depth: self.depth,
            meta: self.meta.clone(),
            index: self.index.as_ref().map(|t| t.copy()).transpose()?,
        })
    }

    /// Add an item that is new, for a set that nothing else holds (`Seq::set`).
    pub(crate) fn push(&mut self, v: Value) -> Result<()> {
        let d = fits_in(&v)?;
        room(&mut self.items)?;
        self.items.push(v);
        if let Err(e) = Index::added(&mut self.index, &self.items[..], self.items.len() - 1) {
            self.items.pop();
            return Err(e);
        }
        self.depth = self.depth.max(d);
        Ok(())
    }

    /// Remove item `i`, under the same rule; the others keep their order.
    pub(crate) fn remove(&mut self, i: usize) {
        let v = self.items.remove(i);
        Index::removed(&mut self.index, self.items.len(), i);
        if 1 + v.depth() == self.depth {
            self.depth = (1 + self.items.iter().map(Value::depth).max().unwrap_or(0))
                .max(meta_depth(&self.meta));
        }
    }
}

/// A lazy seq, cons cell or cursor (§17.1, §17.6). Realising (`lazy::force`, T8) moves the state
/// `Pending → Running → Empty | Cons | At` once and caches it. A store into `cell` follows the
/// §18 order (compute, clone, check `mem::low()`, store, then allocate nothing).
#[derive(Debug)]
pub struct LazySeq {
    pub cell: RefCell<LazyState>,
}

/// The state of a `LazySeq` (§17.1).
#[derive(Debug)]
pub enum LazyState {
    /// Not realised: realising calls `f` with `args`.
    Pending { f: Value, args: Gc<[Value]> },
    /// Being realised now; meeting it again is the eval error
    /// `lazy seq realised inside its own realisation`.
    Running,
    /// Realised: the empty seq.
    Empty,
    /// Realised: the first item, then any seqable value.
    Cons { first: Value, rest: Value },
    /// The items of a List/Vector/Map/Set from index `at`, or of a Str from byte offset `at` (a
    /// char boundary).
    At { coll: Value, at: usize },
}

/// Split a qualified name: `"a/b"` → `(Some("a"), "b")`; `"/"` → `(None, "/")`;
/// `"clojure.core//"` → `(Some("clojure.core"), "/")`; an unqualified name → `(None, name)`.
pub fn split_ns(full: &str) -> (Option<&str>, &str) {
    if full == "/" {
        return (None, full);
    }
    match full.find('/') {
        Some(i) if i > 0 && i + 1 < full.len() => (Some(&full[..i]), &full[i + 1..]),
        _ => (None, full),
    }
}

/// An atom's storage. Because atoms have depth 0, a chain of atoms (or atoms alternating with
/// vectors or closures) can be arbitrarily long, so dropping one must not recurse per link: `Drop`
/// hands the contents to `dismantle` (L3 review, HIGH 2; same idea as `Frame`).
#[derive(Debug)]
pub struct AtomCell(RefCell<Value>);

impl core::ops::Deref for AtomCell {
    type Target = RefCell<Value>;
    fn deref(&self) -> &RefCell<Value> {
        &self.0
    }
}

impl Drop for AtomCell {
    fn drop(&mut self) {
        // Common and cheap: an emptied cell (see `dismantle`) or a scalar payload.
        if let Some(v) = take_slot(self.0.get_mut()) {
            dismantle(v);
        }
    }
}

// A lazy seq has depth 0, so a chain of cells can be any length (1,000,000 realised cells is
// ordinary); maps and sets follow the same rule so that every depth-0 path through them is flat.
// Each `Drop` takes its children out one at a time and hands each to `dismantle`, which never
// recurses. When `dismantle` drops a node, the node is already empty, so this loop ends at once.

impl Drop for LazySeq {
    fn drop(&mut self) {
        while let Some(v) = lazy_take(self.cell.get_mut()) {
            dismantle(v);
        }
    }
}

impl Drop for Ex {
    fn drop(&mut self) {
        while let Some(v) = take_slot(&mut self.data).or_else(|| take_slot(&mut self.cause)) {
            dismantle(v);
        }
    }
}

impl Drop for MapData {
    fn drop(&mut self) {
        while let Some(v) = map_take(&mut self.entries) {
            dismantle(v);
        }
    }
}

impl Drop for SetData {
    fn drop(&mut self) {
        while let Some(v) = self.items.pop() {
            dismantle(v);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// `dismantle`: drop a value and everything it uniquely owns with no recursion and no allocation
// (CONTRACTS §18.4: a drop on the error path must not allocate; GC memo §5 item 3, CADR-0034).
//
// It walks the owned tree depth first. The walk needs a stack of the nodes that still have
// children to visit; that stack is threaded THROUGH the nodes: when a child is taken out of a
// node, the node has a free slot (a `Nil` field, or `Vec` capacity), and the rest of the stack
// goes into that slot (`fill_hole`). The slot is always the one `take_child` looks at first, so
// popping the stack is one more `take_child`. Every link costs nothing, and no branch is ever
// leaked, however deep. Shared nodes (`Gc::get_mut` fails) are only decremented.
// ---------------------------------------------------------------------------------------------

/// Take a non-`Nil` value out of `slot`, leaving `Nil` (the hole).
fn take_slot(slot: &mut Value) -> Option<Value> {
    if matches!(slot, Value::Nil) {
        None
    } else {
        Some(core::mem::replace(slot, Value::Nil))
    }
}

/// Put `p` into `slot` if it is a hole (`Nil`).
fn put(slot: &mut Value, p: Value) -> core::result::Result<(), Value> {
    if matches!(slot, Value::Nil) {
        *slot = p;
        Ok(())
    } else {
        Err(p)
    }
}

/// Push `x` only if `v` has spare capacity, so it never reallocates.
fn push_spare<T>(v: &mut Vec<T>, x: T) -> core::result::Result<(), T> {
    if v.len() < v.capacity() {
        v.push(x);
        Ok(())
    } else {
        Err(x)
    }
}

/// A map's next child: the last entry's value (leaving `(k, Nil)`), else its key (popping it).
fn map_take(entries: &mut Vec<(Value, Value)>) -> Option<Value> {
    let (_, v) = entries.last_mut()?;
    if let Some(v) = take_slot(v) {
        return Some(v);
    }
    entries.pop().map(|(k, _)| k)
}

/// A lazy cell's next child. Order: `Cons.rest` before `Cons.first`, and `Pending.f` before
/// `Pending.args`, so the hole after any take is a `Nil` `rest` or `f`. (A cell with a non-`Nil`
/// `first` therefore goes on the threaded stack while its `rest` is walked: still linear and
/// allocation-free, but a long chain frees its cells from the far end.) `Pending.args` is taken
/// from the end and rescanned each time (a `Gc<[Value]>` cannot shrink): O(k²) in its length k,
/// so `lazy::force` (CLJ1-T8) keeps `args` short (see the invariant in `lazy.rs`).
fn lazy_take(st: &mut LazyState) -> Option<Value> {
    match st {
        LazyState::Cons { first, rest } => take_slot(rest).or_else(|| take_slot(first)),
        LazyState::Pending { f, args } => take_slot(f).or_else(|| {
            // Shared args only decrement when the state drops.
            Gc::get_mut(args)?.iter_mut().rev().find_map(take_slot)
        }),
        LazyState::At { coll, .. } => take_slot(coll),
        LazyState::Running | LazyState::Empty => None,
    }
}

/// True when `lazy_take` has nothing left.
fn lazy_empty(st: &mut LazyState) -> bool {
    match st {
        LazyState::Cons { first, rest } => {
            matches!(first, Value::Nil) && matches!(rest, Value::Nil)
        }
        LazyState::Pending { f, args } => {
            matches!(f, Value::Nil)
                && Gc::get_mut(args).is_none_or(|a| a.iter().all(|v| matches!(v, Value::Nil)))
        }
        LazyState::At { coll, .. } => matches!(coll, Value::Nil),
        LazyState::Running | LazyState::Empty => true,
    }
}

/// A closure's next child: the last non-`Nil` binding value of its uniquely owned frames, which
/// becomes the hole (the binding stays, with `Nil`). Emptied frames are released on the way; a
/// shared rest of the chain is let go of (it only decrements).
fn fn_take(c: &mut Closure) -> Option<Value> {
    loop {
        let frame = c.env.as_mut()?;
        let Some(f) = Gc::get_mut(frame) else {
            c.env = None;
            return None;
        };
        let b = f.bindings.get_mut();
        while let Some((_, val)) = b.last_mut() {
            if let Some(v) = take_slot(val) {
                return Some(v);
            }
            b.pop();
        }
        // This frame is empty: step to its parent (the old frame then drops flat).
        let parent = f.parent.take();
        c.env = parent;
    }
}

/// Called right after `fn_take` returned a value: true when the closure has no child left. Keeps
/// the hole (the last binding of the current frame) when it answers false. Each `nil` binding and
/// each empty parent frame it removes is looked at once, so the work is amortised O(1).
fn fn_exhausted(c: &mut Closure) -> bool {
    let Some(frame) = c.env.as_mut() else {
        return true;
    };
    let Some(f) = Gc::get_mut(frame) else {
        c.env = None;
        return true;
    };
    // Remove `nil` bindings just below the hole; `swap_remove` moves the hole down, so it stays
    // last.
    let b = f.bindings.get_mut();
    while b.len() >= 2 && matches!(b[b.len() - 2].1, Value::Nil) {
        let i = b.len() - 2;
        b.swap_remove(i);
    }
    if b.len() >= 2 {
        return false;
    }
    // Only the hole is left in this frame: the parents decide. Empty them as we go.
    loop {
        let Some(pf) = f.parent.as_mut() else {
            return true;
        };
        let Some(p) = Gc::get_mut(pf) else {
            f.parent = None;
            return true;
        };
        let pb = p.bindings.get_mut();
        while let Some((_, val)) = pb.last() {
            if !matches!(val, Value::Nil) {
                return false;
            }
            pb.pop();
        }
        let grand = p.parent.take();
        f.parent = grand;
    }
}

/// Take one child out of a uniquely owned node, leaving the node valid but smaller and leaving a
/// hole where the child was. `None` for a leaf, for a shared node (dropping it only decrements)
/// and for a node that has nothing left.
fn take_child(v: &mut Value) -> Option<Value> {
    match v {
        Value::Atom(rc) | Value::Transient(rc) => take_slot(Gc::get_mut(rc)?.0.get_mut()),
        // The metadata (CADR-0167) is taken last, when nothing else is left, so a chain through
        // metadata drops flat too.
        Value::List(rc) | Value::Vector(rc) => {
            let s = Gc::get_mut(rc)?;
            s.items.pop().or_else(|| s.meta.take().map(Value::Map))
        }
        Value::Set(rc) => {
            let s = Gc::get_mut(rc)?;
            s.items.pop().or_else(|| s.meta.take().map(Value::Map))
        }
        Value::Map(rc) => {
            let m = Gc::get_mut(rc)?;
            map_take(&mut m.entries).or_else(|| {
                // A shared side slot only drops a count; one nothing else holds gives its meta.
                let x = m.extra.take()?;
                Gc::try_unwrap(x).ok()?.meta.map(Value::Map)
            })
        }
        Value::Lazy(rc) => lazy_take(Gc::get_mut(rc)?.cell.get_mut()),
        Value::Fn(rc) => {
            let c = Gc::get_mut(rc)?;
            fn_take(c).or_else(|| c.meta.take().map(Value::Map))
        }
        Value::Obj(rc) => match Gc::get_mut(rc)? {
            Obj::Ex(e) => take_slot(&mut e.data).or_else(|| take_slot(&mut e.cause)),
            Obj::Regex(_) => None,
            Obj::Place(pl) => take_slot(pl.slot.get_mut()),
            // `rest` first, so the hole is always `rest` (`fill_hole`).
            Obj::Chunk(c) => take_slot(&mut c.rest).or_else(|| c.items.pop()),
            // As a chunk: `impls` first, so the hole is always `impls`.
            Obj::Inst(i) => take_slot(&mut i.impls).or_else(|| i.fields.pop()),
        },
        _ => None,
    }
}

/// Called right after `take_child` returned a value: true when `v` has no child left.
fn exhausted(v: &mut Value) -> bool {
    match v {
        Value::Atom(rc) | Value::Transient(rc) => {
            Gc::get_mut(rc).is_none_or(|c| matches!(c.0.get_mut(), Value::Nil))
        }
        Value::List(rc) | Value::Vector(rc) => {
            Gc::get_mut(rc).is_none_or(|s| s.items.is_empty() && s.meta.is_none())
        }
        Value::Set(rc) => Gc::get_mut(rc).is_none_or(|s| s.items.is_empty() && s.meta.is_none()),
        Value::Map(rc) => Gc::get_mut(rc).is_none_or(|m| m.entries.is_empty() && m.extra.is_none()),
        Value::Lazy(rc) => Gc::get_mut(rc).is_none_or(|l| lazy_empty(l.cell.get_mut())),
        // After a binding was taken the hole stays in its frame even when `fn_exhausted` says
        // true, so a closure that still holds its metadata can take the stack there.
        Value::Fn(rc) => Gc::get_mut(rc).is_none_or(|c| fn_exhausted(c) && c.meta.is_none()),
        Value::Obj(rc) => match Gc::get_mut(rc) {
            Some(Obj::Ex(e)) => matches!((&e.data, &e.cause), (Value::Nil, Value::Nil)),
            Some(Obj::Place(pl)) => matches!(pl.slot.get_mut(), Value::Nil),
            Some(Obj::Chunk(c)) => c.items.is_empty() && matches!(c.rest, Value::Nil),
            Some(Obj::Inst(i)) => i.fields.is_empty() && matches!(i.impls, Value::Nil),
            _ => true,
        },
        _ => true,
    }
}

/// Put `p` into the hole that the last `take_child` on `v` left, so that the next `take_child`
/// on `v` returns `p` again. `Err(p)` if there is no hole (a bug: `dismantle` asserts).
fn fill_hole(v: &mut Value, p: Value) -> core::result::Result<(), Value> {
    match v {
        Value::Atom(rc) | Value::Transient(rc) => match Gc::get_mut(rc) {
            Some(c) => put(c.0.get_mut(), p),
            None => Err(p),
        },
        Value::List(rc) | Value::Vector(rc) => match Gc::get_mut(rc) {
            Some(s) => push_spare(&mut s.items, p),
            None => Err(p),
        },
        Value::Set(rc) => match Gc::get_mut(rc) {
            Some(s) => push_spare(&mut s.items, p),
            None => Err(p),
        },
        Value::Map(rc) => match Gc::get_mut(rc) {
            // After a value was taken the last entry is `(k, Nil)`; after a key was taken
            // (popped) there is spare capacity, and `map_take` pops `(p, Nil)` back as `p`.
            Some(m) => match m.entries.last_mut() {
                Some((_, val)) if matches!(val, Value::Nil) => put(val, p),
                _ => push_spare(&mut m.entries, (p, Value::Nil)).map_err(|(p, _)| p),
            },
            None => Err(p),
        },
        Value::Lazy(rc) => match Gc::get_mut(rc) {
            Some(l) => {
                let st = l.cell.get_mut();
                match st {
                    // `lazy_take` always leaves `rest` Nil, and takes `rest` first.
                    LazyState::Cons { rest, .. } => put(rest, p),
                    // `f` is taken first, so it is Nil whenever a child was taken.
                    LazyState::Pending { f, .. } => put(f, p),
                    LazyState::At { coll, .. } => put(coll, p),
                    LazyState::Running | LazyState::Empty => Err(p),
                }
            }
            None => Err(p),
        },
        Value::Fn(rc) => match Gc::get_mut(rc) {
            Some(c) => match c.env.as_mut().and_then(Gc::get_mut) {
                Some(f) => match f.bindings.get_mut().last_mut() {
                    Some((_, val)) => put(val, p),
                    None => Err(p),
                },
                None => Err(p),
            },
            None => Err(p),
        },
        Value::Obj(rc) => match Gc::get_mut(rc) {
            Some(Obj::Ex(e)) => put(&mut e.data, p),
            Some(Obj::Place(pl)) => put(pl.slot.get_mut(), p),
            Some(Obj::Chunk(c)) => put(&mut c.rest, p),
            Some(Obj::Inst(i)) => put(&mut i.impls, p),
            _ => Err(p),
        },
        _ => Err(p),
    }
}

/// Drop `first` and everything it uniquely owns: no recursion, no allocation, no leak (see the
/// section comment above). `stack` is the top of the threaded stack; `n` counts its nodes.
#[inline(never)]
fn dismantle(first: Value) {
    let mut cur = first;
    let mut stack: Option<Value> = None;
    let mut n: usize = 0;
    loop {
        match take_child(&mut cur) {
            None => {
                drop(cur);
                let Some(top) = stack.take() else {
                    return;
                };
                cur = top;
                n -= 1;
                if n > 0 {
                    // The node's last hole holds the rest of the stack.
                    stack = take_child(&mut cur);
                    debug_assert!(stack.is_some(), "dismantle lost its stack");
                }
            }
            Some(child) => {
                if exhausted(&mut cur) {
                    drop(cur);
                } else {
                    match stack.take() {
                        None => stack = Some(cur),
                        Some(rest) => match fill_hole(&mut cur, rest) {
                            Ok(()) => stack = Some(cur),
                            Err(rest) => {
                                // Not reachable: every take leaves a hole. In a release build,
                                // keep the stack and leak this one node rather than recurse.
                                debug_assert!(false, "dismantle found no hole");
                                stack = Some(rest);
                                core::mem::forget(cur);
                                cur = child;
                                continue;
                            }
                        },
                    }
                    n += 1;
                }
                cur = child;
            }
        }
    }
}

/// `num / den`, normalized (den > 1, gcd(num, den) = 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ratio {
    pub num: BigInt,
    pub den: BigInt,
}

/// `unscaled × 10^-scale`, normalized (`unscaled` has no trailing decimal zero unless it is 0, and
/// then `scale` is 0). `approx` marks a value that is not exact (only `sqrt` makes one today); it
/// is contagious through arithmetic and drives the `≈` glyph (R§6, R§7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decimal {
    pub unscaled: BigInt,
    pub scale: i64,
    pub approx: bool,
}

/// Largest |scale| a decimal may have (an exponent literal `1E99999` would otherwise print 99999
/// zeros). Above it → `Error::Eval("too big")`. §14.2.
pub const MAX_DECIMAL_SCALE: i64 = 4096;

/// The most trailing decimal zeros `Value::decimal` strips in one division (it builds `10^c` for
/// c up to this, so the strip's scratch is a few hundred bits whatever the number's size).
#[doc(hidden)]
pub const STRIP_CHUNK: i64 = 100;

fn too_big() -> Error {
    Error::Eval(alloc::string::String::from("too big"))
}

fn div_by_zero() -> Error {
    Error::Eval(alloc::string::String::from("\u{F7} by zero"))
}

/// An exact integer as a `Value` (`Int` when it fits in i64, else `BigInt`). Integers that came
/// out of ratio/decimal arithmetic are not "contagious" BigInts, so they shrink back to `Int`.
pub fn integer(n: BigInt) -> Result<Value> {
    if n.bits() > crate::numbers::MAX_BIGINT_BITS {
        return Err(too_big());
    }
    Ok(match i64::try_from(&n) {
        Ok(i) => Value::Int(i),
        Err(_) => Value::BigInt(n),
    })
}

impl Value {
    /// The exact ratio `num/den`, normalized: den 0 → "÷ by zero"; sign moves to the numerator;
    /// gcd divided out; den 1 → an integer (`Int`/`BigInt`). Parts above `MAX_BIGINT_BITS` →
    /// "too big".
    pub fn ratio(num: BigInt, den: BigInt) -> Result<Value> {
        use num_integer::Integer;
        use num_traits::{One, Signed, Zero};
        if den.is_zero() {
            return Err(div_by_zero());
        }
        let (mut num, mut den) = (num, den);
        if den.is_negative() {
            num = -num;
            den = -den;
        }
        let g = num.gcd(&den);
        if !g.is_one() && !g.is_zero() {
            num /= &g;
            den /= &g;
        }
        if den.is_one() {
            return integer(num);
        }
        let cap = crate::numbers::MAX_BIGINT_BITS;
        if num.bits() > cap || den.bits() > cap {
            return Err(too_big());
        }
        Ok(Value::Ratio(Gc::new(Ratio { num, den })))
    }

    /// The exact decimal `unscaled × 10^-scale`, normalized (trailing zeros stripped into the
    /// scale). Too many bits or |scale| > `MAX_DECIMAL_SCALE` → "too big". The result is always a
    /// `Decimal`, even when it is integral (`1050.00` → `Decimal(105, -1)`, printed `1050`).
    pub fn decimal(unscaled: BigInt, scale: i64, approx: bool) -> Result<Value> {
        use num_traits::Zero;
        let (mut u, mut s) = (unscaled, scale);
        if u.is_zero() {
            s = 0;
        } else {
            // Strip trailing decimal zeros in chunks of at most `STRIP_CHUNK` digits (L2 review,
            // MINOR 4: one division per digit was O(digits) big divisions; PLI-14: a chunk as
            // wide as the binary trailing-zero count built a 10^c as big as the number itself,
            // twice over in the halving, so the chunk is capped and a number with no factor 5
            // is not divided at all). A decimal zero needs a binary zero and a factor 5, so the
            // binary trailing-zero count bounds how many there can be.
            let mut left = u.trailing_zeros().unwrap_or(0) as i64;
            if left > 0 && num_integer::Integer::is_multiple_of(&u, &BigInt::from(5)) {
                let mut step = if left > STRIP_CHUNK { STRIP_CHUNK } else { left };
                while left > 0 {
                    let c = step.min(left);
                    let p = num_traits::pow(BigInt::from(10), c as usize);
                    let (q, r) = num_integer::Integer::div_rem(&u, &p);
                    if r.is_zero() {
                        u = q;
                        s -= c;
                        left -= c;
                    } else if c == 1 {
                        break;
                    } else {
                        step = c / 2;
                    }
                }
            }
        }
        if u.bits() > crate::numbers::MAX_BIGINT_BITS || s.abs() > MAX_DECIMAL_SCALE {
            return Err(too_big());
        }
        Ok(Value::Decimal(Gc::new(Decimal {
            unscaled: u,
            scale: s,
            approx,
        })))
    }

    /// The exact rational `num/den` as a decimal when it terminates (den has only factors 2 and
    /// 5 after reduction), else as a ratio (or integer). This is the result rule for arithmetic
    /// with any decimal operand (§14.2): exact first, decimal when exact allows.
    pub fn decimal_or_ratio(num: BigInt, den: BigInt, approx: bool) -> Result<Value> {
        use num_integer::Integer;
        use num_traits::{One, Signed, Zero};
        if den.is_zero() {
            return Err(div_by_zero());
        }
        let (mut num, mut den) = (num, den);
        if den.is_negative() {
            num = -num;
            den = -den;
        }
        let g = num.gcd(&den);
        if !g.is_zero() && !g.is_one() {
            num /= &g;
            den /= &g;
        }
        // An approximate value is always shown to APPROX_DIGITS: never carry exact-product digits
        // (L2 review, MAJOR 2: (sq (sqrt 2)) had 23 digits and long products hit "too big").
        if approx {
            return Value::decimal_rounded(&num, &den, true);
        }
        // den = 2^a 5^b ? Count fully before applying the scale cap, so a den with another
        // factor gives the exact ratio instead of "too big" (L2 review, MINOR 5).
        let a = den.trailing_zeros().unwrap_or(0) as i64;
        let mut rest = &den >> (a as usize);
        let mut b = 0i64;
        let five = BigInt::from(5);
        let mut step: i64 = 64;
        while !rest.is_one() && step > 0 {
            let p = num_traits::pow(five.clone(), step as usize);
            let (q, r) = rest.div_rem(&p);
            if r.is_zero() {
                rest = q;
                b += step;
            } else {
                step /= 2;
            }
        }
        if !rest.is_one() {
            return Value::ratio(num, den);
        }
        if a.max(b) > MAX_DECIMAL_SCALE {
            return Err(too_big());
        }
        let scale = a.max(b);
        let factor = num_traits::pow(BigInt::from(10), scale as usize) / &den;
        Value::decimal(num * factor, scale, approx)
    }

    /// `num/den` rounded half-up to `APPROX_DIGITS` significant digits, as an approximate decimal.
    pub fn decimal_rounded(num: &BigInt, den: &BigInt, approx: bool) -> Result<Value> {
        use num_traits::{Signed, Zero};
        if den.is_zero() {
            return Err(div_by_zero());
        }
        if num.is_zero() {
            return Value::decimal(BigInt::zero(), 0, approx);
        }
        let neg = num.is_negative() != den.is_negative();
        let (n, d) = (num.abs(), den.abs());
        // Choose scale so that the integer part of n*10^scale/d has APPROX_DIGITS digits.
        let digits = |x: &BigInt| x.to_string().len() as i64;
        let mut scale = APPROX_DIGITS as i64 - (digits(&n) - digits(&d));
        if scale.abs() > MAX_DECIMAL_SCALE {
            return Err(too_big());
        }
        let ten = BigInt::from(10);
        let pow10 = |k: i64| num_traits::pow(ten.clone(), k as usize);
        let q = |s: i64| -> BigInt {
            if s >= 0 {
                (&n * pow10(s)) / &d
            } else {
                &n / (&d * pow10(-s))
            }
        };
        let mut v = q(scale);
        if digits(&v) > APPROX_DIGITS as i64 {
            scale -= 1;
            v = q(scale);
        }
        // Half-up rounding from the next digit.
        let next = q(scale + 1) % &ten;
        if next >= BigInt::from(5) {
            v += 1;
        }
        Value::decimal(if neg { -v } else { v }, scale, approx)
    }

    /// A fresh atom holding `v`.
    pub fn atom(v: Value) -> Value {
        Value::Atom(Gc::new(AtomCell(RefCell::new(v))))
    }

    /// A transient that holds the vector, map or set `v`.
    pub(crate) fn transient(v: Value) -> Value {
        Value::Transient(Gc::new(AtomCell(RefCell::new(v))))
    }

    /// True for `Int`, `BigInt`, `Ratio`, `Decimal`, `Double`.
    pub fn is_number(&self) -> bool {
        matches!(
            self,
            Value::Int(_) | Value::BigInt(_) | Value::Ratio(_) | Value::Decimal(_) | Value::Double(_)
        )
    }

    /// True when the value is an approximate decimal (drives `Entry::approx` and the `≈` glyph).
    pub fn is_approx(&self) -> bool {
        matches!(self, Value::Decimal(d) if d.approx)
    }
}

/// Significant digits of an approximate result (`sqrt 2` → `1.41421356237`), and the default
/// decimal view of a non-terminating ratio (R§7: "12 digits (settable)").
pub const APPROX_DIGITS: usize = 12;

/// The items of a list or vector, plus their cached nesting depth.
#[derive(Debug)]
pub struct Seq {
    items: Vec<Value>,
    depth: usize,
    /// The metadata (CADR-0167), `None` for none.
    meta: Meta,
}

impl Seq {
    pub fn items(&self) -> &[Value] {
        &self.items
    }

    /// A copy of the shell: the item handles, the depth and the meta (`Value::with_meta`).
    fn copy(&self) -> Result<Seq> {
        Ok(Seq {
            items: copy_vec(&self.items)?,
            depth: self.depth,
            meta: self.meta.clone(),
        })
    }

    fn set_meta(&mut self, meta: Meta, md: usize) {
        self.depth = self.depth.max(md);
        self.meta = meta;
    }

    /// Put `v` at `i` (in range). For a vector that nothing else holds (`Gc::get_mut`): nobody can
    /// see the change, so it is a new value as far as any program knows.
    pub(crate) fn set(&mut self, i: usize, v: Value) -> Result<()> {
        let d = fits_in(&v)?;
        let old = core::mem::replace(&mut self.items[i], v);
        if d >= self.depth {
            self.depth = d;
        } else if 1 + old.depth() == self.depth {
            self.depth = (1 + self.items.iter().map(Value::depth).max().unwrap_or(0))
                .max(meta_depth(&self.meta));
        }
        Ok(())
    }

    /// Add `v` at the end, under the same rule as `set`.
    pub(crate) fn push(&mut self, v: Value) -> Result<()> {
        let d = fits_in(&v)?;
        room(&mut self.items)?;
        self.items.push(v);
        self.depth = self.depth.max(d);
        Ok(())
    }

    /// Take the last item off, under the same rule.
    pub(crate) fn pop(&mut self) -> Option<Value> {
        let v = self.items.pop()?;
        if 1 + v.depth() == self.depth {
            self.depth = (1 + self.items.iter().map(Value::depth).max().unwrap_or(0))
                .max(meta_depth(&self.meta));
        }
        Some(v)
    }
}

/// The depth of a collection that holds `v`, or the error past `MAX_VALUE_DEPTH`.
fn fits_in(v: &Value) -> Result<usize> {
    let d = 1 + v.depth();
    if d > MAX_VALUE_DEPTH {
        return Err(too_deep());
    }
    Ok(d)
}

/// Room for one more in a collection that grows in place: an eighth more and 4, not double, as
/// the spare room is heap that a small device pays for.
fn room<T>(v: &mut Vec<T>) -> Result<()> {
    if v.len() == v.capacity() {
        crate::mem::reserve_exact(v, v.len() / 8 + 4)?;
    }
    Ok(())
}

impl Value {
    /// Nesting depth, O(1): scalars, strings, keywords, symbols, builtins, vars, atoms and lazy
    /// seqs 0; a list, vector, map, set or closure is one more than the deepest value inside it.
    pub fn depth(&self) -> usize {
        match self {
            Value::List(s) | Value::Vector(s) => s.depth,
            Value::Map(m) => m.depth,
            Value::Set(s) => s.depth,
            Value::Fn(c) => c.depth,
            _ => 0,
        }
    }

    /// The metadata of a collection or fn (CADR-0167); `None` for any other value.
    pub fn meta(&self) -> Option<&Gc<MapData>> {
        match self {
            Value::List(s) | Value::Vector(s) => s.meta.as_ref(),
            Value::Map(m) => m.meta().as_ref(),
            Value::Set(s) => s.meta.as_ref(),
            Value::Fn(c) => c.meta.as_ref(),
            _ => None,
        }
    }

    /// The same value with `meta` as its metadata (CADR-0167): in place when nothing else holds
    /// it, else a new shell over the same items (the item handles are copied, not the items).
    /// `None` when the value cannot take metadata. The meta map counts toward the depth.
    pub fn with_meta(self, meta: Meta) -> Option<Result<Value>> {
        let md = meta.as_ref().map_or(0, |m| 1 + m.depth);
        if md > MAX_VALUE_DEPTH {
            return Some(Err(too_deep()));
        }
        fn shell<T>(
            mut g: Gc<T>,
            copy: impl FnOnce(&T) -> Result<T>,
            set: impl FnOnce(&mut T),
        ) -> Result<Gc<T>> {
            if Gc::get_mut(&mut g).is_none() {
                g = Gc::new(copy(&g)?);
            }
            if let Some(t) = Gc::get_mut(&mut g) {
                set(t);
            }
            Ok(g)
        }
        let r = match self {
            Value::List(s) => shell(s, Seq::copy, |t| t.set_meta(meta, md)).map(Value::List),
            Value::Vector(s) => shell(s, Seq::copy, |t| t.set_meta(meta, md)).map(Value::Vector),
            Value::Map(m) => shell(m, MapData::copy, |t| {
                t.depth = t.depth.max(md);
                t.extra = map_extra(meta, t.tag().cloned());
            })
            .map(Value::Map),
            Value::Set(m) => shell(m, SetData::copy, |t| {
                t.depth = t.depth.max(md);
                t.meta = meta;
            })
            .map(Value::Set),
            Value::Fn(c) => shell(c, |c| Ok(c.copy()), |t| {
                t.depth = t.depth.max(md);
                t.meta = meta;
            })
            .map(Value::Fn),
            _ => return None,
        };
        Some(r)
    }

    /// The record type of a record, or the type of a `deftype` or `reify` value (CADR-0172).
    pub fn tag(&self) -> Option<&Gc<TypeTag>> {
        match self {
            Value::Map(m) => m.tag(),
            Value::Obj(o) => match &**o {
                Obj::Inst(i) => Some(&i.tag),
                _ => None,
            },
            _ => None,
        }
    }

    /// A map with `tag` as its record type (`None`: a plain map), keeping its metadata, in place
    /// when nothing else holds it. Any other value is returned as it is.
    pub fn with_tag(self, tag: Option<Gc<TypeTag>>) -> Result<Value> {
        if tag.is_none() && self.tag().is_none() {
            return Ok(self);
        }
        match self {
            Value::Map(mut g) => {
                if Gc::get_mut(&mut g).is_none() {
                    g = Gc::new(g.copy()?);
                }
                if let Some(t) = Gc::get_mut(&mut g) {
                    t.extra = map_extra(t.meta().clone(), tag);
                }
                Ok(Value::Map(g))
            }
            v => Ok(v),
        }
    }

    fn seq(items: Vec<Value>) -> Result<Gc<Seq>> {
        let depth = 1 + items.iter().map(Value::depth).max().unwrap_or(0);
        if depth > MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        Ok(Gc::new(Seq {
            items,
            depth,
            meta: None,
        }))
    }

    /// A list value. Errors if it would nest deeper than `MAX_VALUE_DEPTH`.
    pub fn list(items: Vec<Value>) -> Result<Value> {
        Ok(Value::List(Self::seq(items)?))
    }

    /// A vector value. Errors if it would nest deeper than `MAX_VALUE_DEPTH`.
    pub fn vector(items: Vec<Value>) -> Result<Value> {
        Ok(Value::Vector(Self::seq(items)?))
    }

    /// A string value. The copy is input-sized: a caller on an input-controlled path calls
    /// `mem::check(s.len())` first (§18.5).
    pub fn string(s: &str) -> Value {
        Value::Str(Gc::from(s))
    }

    /// A keyword from its full name without the colon (`"a"`, `"ns/a"`).
    pub fn keyword(full: &str) -> Value {
        Value::Keyword(Text::from_rc(Gc::from(full)))
    }

    /// A keyword whose name is already a `Text`: a static one (a code image, a core table) costs
    /// no heap (CADR-0238).
    /// The text of a string, keyword or symbol.
    pub fn name_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Keyword(s) | Value::Symbol(s) => Some(s),
            _ => None,
        }
    }

    /// A keyword named in Rust source: the name stays in flash (CADR-0238).
    pub const fn keyword_static(full: &'static str) -> Value {
        Value::Keyword(Text::from_static(full))
    }

    /// A symbol named in Rust source: the name stays in flash (CADR-0238).
    pub const fn symbol_static(full: &'static str) -> Value {
        Value::Symbol(Text::from_static(full))
    }

    pub fn keyword_text(full: Text) -> Value {
        Value::Keyword(full)
    }

    /// A symbol as data from its full name (`"a"`, `"ns/a"`).
    pub fn symbol(full: &str) -> Value {
        Value::Symbol(Text::from_rc(Gc::from(full)))
    }

    /// A symbol whose name is already a `Text` (no heap if it is static, CADR-0238).
    pub fn symbol_text(full: Text) -> Value {
        Value::Symbol(full)
    }

    /// A map value, entries in the given (insertion) order. Keys must already be unique by
    /// `equiv`: this does not de-duplicate. Errors (`StackOverflow`) if it would nest deeper than
    /// `MAX_VALUE_DEPTH`.
    pub fn map(entries: Vec<(Value, Value)>) -> Result<Value> {
        let deepest = entries
            .iter()
            .map(|(k, v)| k.depth().max(v.depth()))
            .max()
            .unwrap_or(0);
        if deepest >= MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        let index = Index::build(&entries[..])?;
        Ok(Value::Map(Gc::new(MapData {
            entries,
            depth: 1 + deepest,
            extra: None,
            index,
        })))
    }

    /// A set value, items in the given (insertion) order. Items must already be unique by
    /// `equiv`: this does not de-duplicate. Errors (`StackOverflow`) if it would nest deeper than
    /// `MAX_VALUE_DEPTH`.
    pub fn set(items: Vec<Value>) -> Result<Value> {
        let deepest = items.iter().map(Value::depth).max().unwrap_or(0);
        if deepest >= MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        let index = Index::build(&items[..])?;
        Ok(Value::Set(Gc::new(SetData {
            items,
            depth: 1 + deepest,
            meta: None,
            index,
        })))
    }

    /// An unrealised lazy seq: realising calls `f` with `args`. The args copy is input-sized: a
    /// caller with input-controlled `args` checks `mem` first (§18.5).
    pub fn lazy(f: Value, args: Vec<Value>) -> Value {
        Value::Lazy(Gc::new(LazySeq {
            cell: RefCell::new(LazyState::Pending {
                f,
                args: Gc::from(args),
            }),
        }))
    }

    /// A realised cons cell: `first`, then the seqable `rest`. Refuses (`StackOverflow`) a `first`
    /// whose depth is already `MAX_VALUE_DEPTH` (§17.1).
    pub fn cons(first: Value, rest: Value) -> Result<Value> {
        if first.depth() >= MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        Ok(Value::Lazy(Gc::new(LazySeq {
            cell: RefCell::new(LazyState::Cons { first, rest }),
        })))
    }

    /// A cursor over the items of a List/Vector/Map/Set from index `at`, or of a Str from byte
    /// offset `at` (which must be a char boundary).
    pub fn seq_at(coll: Value, at: usize) -> Value {
        Value::Lazy(Gc::new(LazySeq {
            cell: RefCell::new(LazyState::At { coll, at }),
        }))
    }

    /// A chunk (CADR-0175): `items` (not empty, at most `CHUNK`), then `rest` (`nil` or a lazy
    /// seq). The value is only for an `At` cell's `coll` (`lazy::settle` makes that cell from a
    /// step's result). Refuses an item as deep as `MAX_VALUE_DEPTH`, as `cons` does.
    pub(crate) fn chunk(items: Vec<Value>, rest: Value) -> Result<Value> {
        debug_assert!(!items.is_empty() && items.len() <= CHUNK);
        if items.iter().any(|v| v.depth() >= MAX_VALUE_DEPTH) {
            return Err(too_deep());
        }
        Ok(Value::Obj(Gc::new(Obj::Chunk(Chunk { items, rest }))))
    }

    /// The chunk this value is, if it is one.
    pub(crate) fn as_chunk(&self) -> Option<&Chunk> {
        match self {
            Value::Obj(o) => match &**o {
                Obj::Chunk(c) => Some(c),
                _ => None,
            },
            _ => None,
        }
    }
}

/// A user function: one or more arities, each a parameter vector and a body evaluated like `do`,
/// and the lexical scope it closed over (§17.1, S-012). Calling it picks the arity
/// (`forms::fnarity::select`), binds `name` (if any) to the function itself, then the parameter
/// patterns to the arguments (`destructure::bind`), in a new frame whose parent is `env`.
#[derive(Debug)]
pub struct Closure {
    /// The self-binding: `Some("f")` for `(fn f [n] …)`; `None` for an anonymous `fn` and for
    /// `defn` (§11.3). Bound to the closure itself at call time.
    pub name: Option<Name>,
    /// What prints and appears in arity errors (`#function[fact]`, `passed to: fact`). Starts
    /// equal to `name`; `def` sets it to the var name when the value is an unlabelled fresh fn.
    pub label: Option<Name>,
    /// The arities, as `forms::fnarity::parse` built them. Shared, so making a closure never
    /// deep-copies a body again.
    pub arities: Gc<[Arity]>,
    env: Locals,
    depth: usize,
    /// The namespace the closure was made in (CLJ1-NS2): a call runs the body with it current
    /// (`ns::Home`), so the body resolves its global names there, as in Clojure. Weak, so a
    /// closure stored in a var of its own namespace makes no cycle (namespace → var → closure →
    /// namespace). Empty (`Weak::new()`, no allocation) for a closure built by `Closure::new`
    /// alone: its body then runs in the caller's namespace, as before NS2.
    home: alloc::rc::Weak<crate::env::Namespace>,
    /// The metadata (CADR-0167), `None` for none.
    meta: Meta,
}

/// One arity of a `Closure` (§17.1). `params` = the elements of the parameter vector, `&`
/// included; `required` = the patterns before `&`; `variadic` = whether `&` is there (exactly one
/// rest pattern follows it). Built only by `forms::fnarity::parse`.
#[derive(Debug, Clone)]
pub struct Arity {
    pub params: Slice<Form>,
    pub required: usize,
    pub variadic: bool,
    pub body: Slice<Form>,
    pub proto: crate::vm::Slot,
}

/// A shared, immutable name (parameter, self-name, label, var). Cloning is O(1) and allocates
/// nothing; a name that stands in a code image is there, not on the heap.
pub type Name = Text;

/// The name `:keys [a/b]` binds: the part after the `/`, sharing `s` if it is all of it.
pub(crate) fn local_name(s: &Text) -> Result<Name> {
    match split_ns(s) {
        (None, _) => Ok(s.clone()),
        (Some(_), n) => Text::try_from_str(n),
    }
}

/// The name a parameter binds: a plain symbol's; `None` for `&` and for a pattern.
pub fn param_name(p: &Form) -> Option<&Name> {
    match p {
        Form::Symbol(s) if s != "&" => Some(s),
        _ => None,
    }
}

impl Closure {
    /// The lexical scope the closure captured. Read-only: replacing it would skip the depth check.
    pub fn env(&self) -> &Locals {
        &self.env
    }

    /// Errors if a value captured anywhere in `env`'s frame chain makes it deeper than
    /// `MAX_VALUE_DEPTH`. Walks the frame chain once (its length is the lexical nesting).
    pub fn new(name: Option<Name>, arities: Gc<[Arity]>, env: Locals) -> Result<Closure> {
        let depth = 1 + Closure::deepest(&env);
        if depth > MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        let label = name.clone();
        Ok(Closure {
            name,
            label,
            arities,
            env,
            depth,
            home: alloc::rc::Weak::new(),
            meta: None,
        })
    }

    /// The same function over another captured scope `env`, unlabelled, sharing its code and its
    /// parameters (a `fn` form that runs again, `vm`).
    pub fn over(&self, env: Locals) -> Result<Closure> {
        let depth = 1 + Closure::deepest(&env);
        if depth > MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        Ok(Closure {
            name: self.name.clone(),
            label: self.name.clone(),
            arities: self.arities.clone(),
            env,
            depth,
            home: self.home.clone(),
            meta: None,
        })
    }

    /// A copy of this closure (`Value::with_meta`): the same code, scope, labels and meta.
    fn copy(&self) -> Closure {
        Closure {
            name: self.name.clone(),
            label: self.label.clone(),
            arities: self.arities.clone(),
            env: self.env.clone(),
            depth: self.depth,
            home: self.home.clone(),
            meta: self.meta.clone(),
        }
    }

    /// The deepest value in a scope.
    fn deepest(env: &Locals) -> usize {
        let mut deepest = 0;
        let mut frame = env.as_deref();
        while let Some(f) = frame {
            for (_, v) in f.bindings.borrow().iter() {
                deepest = deepest.max(v.depth());
            }
            frame = f.parent.as_deref();
        }
        deepest
    }

    /// The same closure, made in namespace `ns` (CLJ1-NS2; `eval::make_fn` sets it). A weak
    /// count increment: no allocation.
    pub fn with_home(mut self, ns: &Gc<crate::env::Namespace>) -> Closure {
        self.home = Gc::downgrade(ns);
        self
    }

    /// True if the closure was made in `ns` (a pointer compare; no count changes).
    #[inline(always)]
    pub fn is_home(&self, ns: &Gc<crate::env::Namespace>) -> bool {
        core::ptr::eq(self.home.as_ptr(), Gc::as_ptr(ns))
    }

    /// The namespace the closure was made in, if it has one and it still exists.
    pub fn home(&self) -> Option<Gc<crate::env::Namespace>> {
        self.home.upgrade()
    }
}

/// A lexical scope: `None` at top level, else the innermost frame.
pub type Locals = Option<Gc<Frame>>;

/// One lexical frame. Lookup walks `bindings` (last match wins), then `parent`. In a shared frame
/// the names never change, and only locals clearing writes a value: it takes the value out at
/// the local's last use (`clear_local`, CLJ1-CF3, CADR-0065), so `bindings` is a `RefCell`. The
/// drop code also empties a frame that has one owner (`fn_take`, `fn_exhausted`, `fill_hole`,
/// through `get_mut`). Every borrow is short and calls nothing while it is held, so no borrow
/// ever fails.
///
/// A frame chain can be long: a binding may hold a closure whose own chain is long, and so on.
/// So `Drop` unlinks the parent chain in a loop instead of recursing (round-2 review, Major 3).
#[derive(Debug)]
pub struct Frame {
    pub bindings: RefCell<Vec<(Name, Value)>>,
    pub parent: Locals,
}

impl Frame {
    pub fn new(bindings: Vec<(Name, Value)>, parent: Locals) -> Frame {
        Frame {
            bindings: RefCell::new(bindings),
            parent,
        }
    }

    /// The value of the last binding named `s` in this frame (not its parents).
    pub fn get(&self, s: &str) -> Option<Value> {
        self.bindings
            .borrow()
            .iter()
            .rev()
            .find(|(n, _)| &**n == s)
            .map(|(_, v)| v.clone())
    }

    /// True if this frame (not its parents) binds `s`.
    pub fn binds(&self, s: &str) -> bool {
        self.bindings.borrow().iter().any(|(n, _)| &**n == s)
    }
}

/// Locals clearing (CLJ1-CF3, CADR-0065): take the value of the innermost local named `s` out of
/// its frame, leaving `nil` there, and return it; `None` if no frame of `locals` binds `s`. Only
/// the evaluator's internal clear form calls it, at a use that the analysis in
/// `forms::fnarity` proved is the last read of that binding. The old value moves to the caller,
/// so nothing is dropped while the frame is borrowed.
pub fn clear_local(locals: &Locals, s: &str) -> Option<Value> {
    let mut frame = locals;
    while let Some(f) = frame {
        if let Ok(mut b) = f.bindings.try_borrow_mut() {
            if let Some((_, v)) = b.iter_mut().rev().find(|(n, _)| &**n == s) {
                return Some(core::mem::replace(v, Value::Nil));
            }
        } else if let Ok(b) = f.bindings.try_borrow() {
            // Never reached (no borrow is held across a call): read it without clearing.
            if let Some((_, v)) = b.iter().rev().find(|(n, _)| &**n == s) {
                return Some(v.clone());
            }
        }
        frame = &f.parent;
    }
    None
}

impl Drop for Frame {
    fn drop(&mut self) {
        let mut next = self.parent.take();
        while let Some(rc) = next {
            match Gc::try_unwrap(rc) {
                // Sole owner: take its parent before it drops, so its own Drop has nothing to walk.
                Ok(mut f) => next = f.parent.take(),
                // Someone else still holds the rest of the chain.
                Err(_) => break,
            }
        }
    }
}

/// A global var, interned in namespace `ns` (§17.1, §17.5). `def` on an existing name re-roots the
/// same var. Prints `#'<ns>/<name>`.
#[derive(Debug)]
pub struct Var {
    /// The namespace it was interned in (`user` by default).
    pub ns: Name,
    pub name: Name,
    /// `None` only while unbound (not reachable today: `def` always gives a value).
    pub root: RefCell<Option<Value>>,
    /// True for a dynamic var (`(def ^:dynamic *x* …)`, CADR-0166): a read looks at the
    /// `binding` frames on the `Env` first.
    pub dynamic: core::cell::Cell<bool>,
    /// The metadata the program gave (CADR-0167): `^{…}` on the name, a docstring, `defn-`,
    /// `alter-meta!`. `:ns` and `:name` are not stored: `meta` adds them.
    pub meta: VarMeta,
}

/// A var's stored metadata (CADR-0167). The usual kind, a docstring and `:private` (`defn`,
/// `defn-`), stays as the text the code gave, so the Calculator's docstrings take no map and no copy
/// until `meta` asks (WS-RT-17). A `Cell`, not a `RefCell`: no borrow flag, so `Var` stays 56 B on
/// wasm32.
#[derive(Default)]
pub struct VarMeta(core::cell::Cell<StoredMeta>);

/// What `VarMeta` holds.
#[derive(Clone, Default)]
pub enum StoredMeta {
    #[default]
    None,
    /// `{:doc "…"}`, `{:private true}` or both, built when asked.
    Doc { doc: Option<Text>, private: bool },
    Map(Gc<MapData>),
}

impl VarMeta {
    /// A copy of what is stored (no allocation: a `Gc` or a `Text` is shared).
    pub fn get(&self) -> StoredMeta {
        let m = self.0.take();
        self.0.set(m.clone());
        m
    }

    pub fn set(&self, m: StoredMeta) {
        self.0.set(m);
    }

    pub fn clear(&self) {
        drop(self.0.take());
    }
}

impl core::fmt::Debug for VarMeta {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.get() {
            StoredMeta::None => f.write_str("None"),
            StoredMeta::Doc { doc, private } => write!(f, "Doc({:?}, {private})", doc.as_deref()),
            StoredMeta::Map(_) => f.write_str("Map(..)"),
        }
    }
}

/// Structural equality on data; identity on `Fn` and `Var`.
impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        use Value::*;
        match (self, other) {
            (Nil, Nil) => true,
            (Bool(a), Bool(b)) => a == b,
            (Int(a), Int(b)) => a == b,
            (BigInt(a), BigInt(b)) => a == b,
            (List(a), List(b)) | (Vector(a), Vector(b)) => Gc::ptr_eq(a, b) || a.items == b.items,
            (Builtin(a), Builtin(b)) => a == b,
            (Fn(a), Fn(b)) => Gc::ptr_eq(a, b),
            (Var(a), Var(b)) => Gc::ptr_eq(a, b),
            (Ratio(a), Ratio(b)) => a == b,
            (Decimal(a), Decimal(b)) => a == b,
            (Atom(a), Atom(b)) | (Transient(a), Transient(b)) => Gc::ptr_eq(a, b),
            (Str(a), Str(b)) => a == b,
            (Keyword(a), Keyword(b)) | (Symbol(a), Symbol(b)) => a == b,
            (Map(a), Map(b)) => Gc::ptr_eq(a, b) || a.entries == b.entries,
            (Set(a), Set(b)) => Gc::ptr_eq(a, b) || a.items == b.items,
            (Lazy(a), Lazy(b)) => Gc::ptr_eq(a, b),
            (Char(a), Char(b)) => a == b,
            _ => false,
        }
    }
}
impl Eq for Value {}

// ---------------------------------------------------------------------------------------------
// `equiv`: Clojure `=` (CONTRACTS §17.1). Allocates nothing of its own (only `Gc` clones), and
// counts its own nesting: past `MAX_VALUE_DEPTH` levels it stops with `StackOverflow`, because a
// lazy seq has depth 0 and can hide any nesting.
//
// One walk, two modes (CLJ1-CF1 part 1), chosen by the `Realise` it is given:
// - `NoRealise` (`Value::equiv`, `try_equiv`: map keys, set items, duplicate checks): never
//   realises; an unrealised lazy seq compares by identity.
// - The `=` built-in's (`seq::equiv`): realises a lazy cell only when the walk reaches it, item by
//   item, and counts one eval step per lazy cell it enters (cancel, low memory). So `(= ones ones)`
//   is `true` (the same object, checked first), and an infinite seq against a finite one is
//   `false` once the finite side ends, as in Clojure. The walk owns its cursor and moves it on, so
//   it never holds more of a seq than the cell it stands at (the built-in hands over its argument
//   handles, so nothing else holds the heads either).
// ---------------------------------------------------------------------------------------------

/// How an `equiv` walk treats a lazy cell it reaches (see the section comment).
pub(crate) trait Realise {
    /// True when `force` realises; false for `NoRealise`.
    fn realises(&self) -> bool;
    /// One eval step, run each time the walk enters a lazy cell.
    fn step(&mut self) -> Result<()>;
    /// Realise the `Pending` cell `l`, met `depth` levels down the comparison (each level is
    /// Rust stack that the realiser charges to the eval depth budget).
    fn force(&mut self, l: &LazySeq, depth: usize) -> Result<()>;
    /// The comparison enters nesting level `depth`: `StackOverflow` if that many levels of the
    /// walk's Rust frames would pass the eval depth budget (CLJ1-CF3, the B3 merge review's MINOR
    /// 1: realised values deep enough used no charge at all). `NoRealise` charges nothing.
    fn level(&mut self, _depth: usize) -> Result<()> {
        Ok(())
    }
}

/// The `Realise` of the non-realising `equiv`.
struct NoRealise;

impl Realise for NoRealise {
    fn realises(&self) -> bool {
        false
    }
    fn step(&mut self) -> Result<()> {
        Ok(())
    }
    fn force(&mut self, _: &LazySeq, _: usize) -> Result<()> {
        Ok(())
    }
}

impl Value {
    /// Clojure `=`: structural; numbers by category (integer, ratio, decimal; never equal across
    /// categories, `approx` ignored); maps and sets order-free; lists, vectors and lazy seqs equal
    /// when their items are pairwise equal. `Fn`, `Var`, `Atom` and an unrealised lazy seq compare
    /// by identity. Never realises anything: the `=` built-in realises as it walks
    /// (`seq::equiv`). A comparison nested past `MAX_VALUE_DEPTH` levels is `false` here; see
    /// `try_equiv`.
    pub fn equiv(&self, other: &Value) -> bool {
        self.try_equiv(other).unwrap_or(false)
    }

    /// `equiv`, but a comparison nested past `MAX_VALUE_DEPTH` levels (only reachable through
    /// lazy seqs, which have depth 0) is `Err(Error::StackOverflow)`, which allocates nothing.
    pub fn try_equiv(&self, other: &Value) -> Result<bool> {
        equiv_at(self, other, 0, &mut NoRealise)
    }
}

// ---------------------------------------------------------------------------------------------
// `hash_key`: the hash of the map and set index (CADR-0175, `hashidx`). It agrees with
// `try_equiv`: two values that are `=` have the same hash. So numbers hash by category (an `Int`
// and the `BigInt` of the same value alike), lists, vectors and realised seqs by their items in
// order (a map entry as the vector `[k v]`, a string's items as chars), maps and sets by a sum
// that ignores order, and the values that compare by identity (fns, vars, atoms, objects) by
// address. It is not Clojure's `hash` (no program can see it), and it never allocates.
// ---------------------------------------------------------------------------------------------

/// The murmur3 finaliser: spreads every input bit over the output.
fn fmix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

fn hash_i64(i: i64) -> u32 {
    fmix(fmix(i as u32 ^ 0x1b87_3593) ^ ((i >> 32) as u32))
}

fn hash_big(b: &BigInt) -> u32 {
    if let Ok(i) = i64::try_from(b) {
        return hash_i64(i);
    }
    let mut h = 0x2545_f491 ^ b.sign() as u32;
    for d in b.iter_u32_digits() {
        h = fmix(h ^ d);
    }
    h
}

/// FNV-1a over the bytes, from a seed that names the kind (string, keyword, symbol, builtin).
fn hash_bytes(kind: u32, s: &[u8]) -> u32 {
    let mut h = 0x811c_9dc5 ^ kind.wrapping_mul(0x9e37_79b9);
    for b in s {
        h = (h ^ *b as u32).wrapping_mul(0x0100_0193);
    }
    fmix(h)
}

fn hash_ptr<T: ?Sized>(g: &Gc<T>) -> u32 {
    let a = Gc::as_ptr(g) as *const u8 as usize as u64;
    fmix(a as u32 ^ (a >> 32) as u32 ^ 0x5bd1_e995)
}

/// The seed and the step of an ordered (sequential) hash.
const SEQ_SEED: u32 = 0x3c6e_f372;
fn seq_mix(h: u32, x: u32) -> u32 {
    h.rotate_left(5).wrapping_mul(31).wrapping_add(x)
}
fn seq_end(h: u32, n: u32) -> u32 {
    fmix(h ^ n)
}

/// The hash of `v` for the index, or `None` when it has none that stays the same: it holds an
/// unrealised lazy seq (which compares by identity until it is realised) or nests past
/// `MAX_VALUE_DEPTH`.
pub(crate) fn hash_key(v: &Value) -> Option<u32> {
    hash_at(v, 0)
}

/// The deepest level `hash_at` walks; a deeper key has no hash (the index scans for it). Far
/// under `MAX_VALUE_DEPTH`, so the walk's Rust stack stays small at any eval depth.
const HASH_DEPTH: usize = 16;

/// The most items of a list, vector or seq that its hash reads. A prefix hash still agrees with
/// `=` (equal seqs have equal prefixes), and it ends on a cyclic seq (`(def ones (lazy-seq (cons 1
/// ones)))`) and stays O(1) for a long one, where no eval step is counted.
const HASH_ITEMS: u32 = 32;

fn hash_at(v: &Value, depth: usize) -> Option<u32> {
    use Value::*;
    if depth > HASH_DEPTH {
        return None;
    }
    Some(match v {
        Nil => 0x6e69_6c21,
        Bool(b) => fmix(0x626f_6f6c ^ *b as u32),
        Char(c) => fmix(0x6368_6172 ^ *c as u32),
        Int(i) => hash_i64(*i),
        // 0.0 and -0.0 are `=`, so they hash alike. NaN equals nothing, so its hash is free.
        Double(d) => hash_i64((if *d == 0.0 { 0.0 } else { *d }).to_bits() as i64) ^ 0x646f_7562,
        BigInt(b) => hash_big(b),
        Ratio(r) => fmix(hash_big(&r.num) ^ hash_big(&r.den).rotate_left(13) ^ 0x7261_7469),
        Decimal(d) => fmix(hash_big(&d.unscaled) ^ hash_i64(d.scale).rotate_left(7) ^ 0x6465_6369),
        Str(s) => hash_bytes(1, s.as_bytes()),
        Keyword(s) => hash_bytes(2, s.as_bytes()),
        Symbol(s) => hash_bytes(3, s.as_bytes()),
        Builtin(s) => hash_bytes(4, s.as_bytes()),
        Map(m) => {
            let mut h: u32 = 0x6d61_7073;
            for (k, v) in &m.entries {
                let e = fmix(hash_at(k, depth + 1)? ^ hash_at(v, depth + 1)?.rotate_left(16));
                h = h.wrapping_add(e);
            }
            fmix(h ^ m.entries.len() as u32)
        }
        Set(s) => {
            let mut h: u32 = 0x7365_7473;
            for i in &s.items {
                h = h.wrapping_add(hash_at(i, depth + 1)?);
            }
            fmix(h ^ s.items.len() as u32)
        }
        List(_) | Vector(_) | Lazy(_) => {
            let mut walk = Walk { coll: v.clone(), at: 0 };
            let (mut h, mut n) = (SEQ_SEED, 0u32);
            loop {
                let x = match walk.step(depth, &mut NoRealise).ok()? {
                    Step::End => break,
                    Step::Unknown => return None,
                    Step::Item(Item::Val(x)) => hash_at(&x, depth + 1)?,
                    // As the vector `[k v]`.
                    Step::Item(Item::Entry(k, v)) => {
                        let h2 = seq_mix(seq_mix(SEQ_SEED, hash_at(&k, depth + 2)?), hash_at(&v, depth + 2)?);
                        seq_end(h2, 2)
                    }
                    Step::Item(Item::Char(c)) => hash_at(&Value::Char(c), depth + 1)?,
                };
                h = seq_mix(h, x);
                n = n.wrapping_add(1);
                if n == HASH_ITEMS {
                    break;
                }
            }
            seq_end(h, n)
        }
        Fn(g) => hash_ptr(g),
        Var(g) => hash_ptr(g),
        Atom(g) | Transient(g) => hash_ptr(g),
        Obj(g) => hash_ptr(g),
    })
}

/// `=` on two values that the caller hands over, with `r` deciding what a lazy cell does. Two
/// sequential values are walked from the handles themselves, so the walk is the only holder of
/// their heads.
pub(crate) fn equiv_with(a: Value, b: Value, r: &mut dyn Realise) -> Result<bool> {
    val_equiv(a, b, 0, r)
}

/// True for the values `seq_equiv` walks.
fn sequential(v: &Value) -> bool {
    matches!(v, Value::List(_) | Value::Vector(_) | Value::Lazy(_))
}

/// `equiv_at` on owned values: a pair of sequential values moves into the walk.
fn val_equiv(a: Value, b: Value, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    r.level(depth)?;
    if sequential(&a) && sequential(&b) {
        if depth > MAX_VALUE_DEPTH {
            return Err(too_deep());
        }
        if same_obj(&a, &b) {
            return Ok(true);
        }
        return seq_equiv(a, b, depth, r);
    }
    equiv_at(&a, &b, depth, r)
}

/// True when `a` and `b` are the same heap object (never for unboxed scalars).
fn same_obj(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (List(x), List(y)) | (Vector(x), Vector(y)) => Gc::ptr_eq(x, y),
        (Str(x), Str(y)) => Gc::ptr_eq(x, y),
        (Keyword(x), Keyword(y)) | (Symbol(x), Symbol(y)) => x.ptr_eq(y),
        (Map(x), Map(y)) => Gc::ptr_eq(x, y),
        (Set(x), Set(y)) => Gc::ptr_eq(x, y),
        (Lazy(x), Lazy(y)) => Gc::ptr_eq(x, y),
        (Fn(x), Fn(y)) => Gc::ptr_eq(x, y),
        (Var(x), Var(y)) => Gc::ptr_eq(x, y),
        (Atom(x), Atom(y)) | (Transient(x), Transient(y)) => Gc::ptr_eq(x, y),
        (Obj(x), Obj(y)) => Gc::ptr_eq(x, y),
        _ => false,
    }
}

/// Numbers by Clojure category. `a` is a number; anything else in `b` is `false`.
fn num_equiv(a: &Value, b: &Value) -> bool {
    use Value::*;
    match (a, b) {
        (Int(x), Int(y)) => x == y,
        (BigInt(x), BigInt(y)) => x == y,
        (Int(x), BigInt(y)) | (BigInt(y), Int(x)) => i64::try_from(y).is_ok_and(|y| y == *x),
        (Ratio(x), Ratio(y)) => x.num == y.num && x.den == y.den,
        // Both normalized (no trailing zeros), so equal values have equal parts.
        (Decimal(x), Decimal(y)) => x.unscaled == y.unscaled && x.scale == y.scale,
        // Clojure: `(= 0.0 -0.0)` is true, `(= ##NaN ##NaN)` false, and a double never equals an
        // exact number (`(= 1 1.0)` is false; `==` compares across categories).
        (Double(x), Double(y)) => x == y,
        _ => false,
    }
}

fn equiv_at(a: &Value, b: &Value, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    use Value::*;
    if depth > MAX_VALUE_DEPTH {
        return Err(too_deep());
    }
    if same_obj(a, b) {
        return Ok(true);
    }
    r.level(depth)?;
    Ok(match (a, b) {
        (Nil, Nil) => true,
        (Bool(x), Bool(y)) => x == y,
        (Char(x), Char(y)) => x == y,
        (Int(_) | BigInt(_) | Ratio(_) | Decimal(_) | Double(_), _) => num_equiv(a, b),
        (Str(x), Str(y)) => x == y,
        (Keyword(x), Keyword(y)) | (Symbol(x), Symbol(y)) => x == y,
        (Builtin(x), Builtin(y)) => x == y,
        // A record equals only a record of the same type (CADR-0172).
        (Map(x), Map(y)) => same_tag(x.tag(), y.tag()) && map_equiv(x, y, depth, r)?,
        (Set(x), Set(y)) => set_equiv(x, y, depth, r)?,
        (List(_) | Vector(_) | Lazy(_), List(_) | Vector(_) | Lazy(_)) => {
            seq_equiv(a.clone(), b.clone(), depth, r)?
        }
        // Fn, Var, Atom: identity (checked above). Anything else: different types.
        _ => false,
    })
}

/// Both plain maps, or records of types with the same name (a type defined again is the same).
pub(crate) fn same_tag(a: Option<&Gc<TypeTag>>, b: Option<&Gc<TypeTag>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.name == b.name,
        _ => false,
    }
}

#[inline(never)]
fn map_equiv(x: &MapData, y: &MapData, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    if x.entries.len() != y.entries.len() {
        return Ok(false);
    }
    for (k, v) in &x.entries {
        let mut found = None;
        // Through `y`'s index when it can answer. The index compares without realising, and a
        // lazy key can have a stable hash (its first HASH_ITEMS items) with its tail still
        // pending, so a miss is only final when `r` does not realise either; otherwise scan.
        let probe = match &y.index {
            Some(t) => t.find(&y.entries[..], k, &mut || Ok(()))?,
            None => hashidx::Probe::Scan,
        };
        let probe = match probe {
            hashidx::Probe::Miss if r.realises() => hashidx::Probe::Scan,
            p => p,
        };
        match probe {
            hashidx::Probe::Hit(i) => found = Some(&y.entries[i].1),
            hashidx::Probe::Miss => return Ok(false),
            hashidx::Probe::Scan => {
                for (k2, v2) in &y.entries {
                    if equiv_at(k, k2, depth + 1, r)? {
                        found = Some(v2);
                        break;
                    }
                }
            }
        }
        match found {
            Some(v2) if equiv_at(v, v2, depth + 1, r)? => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

#[inline(never)]
fn set_equiv(x: &SetData, y: &SetData, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    if x.items.len() != y.items.len() {
        return Ok(false);
    }
    for i in &x.items {
        let probe = match &y.index {
            Some(t) => t.find(&y.items[..], i, &mut || Ok(()))?,
            None => hashidx::Probe::Scan,
        };
        // As in `map_equiv`: a miss of the non-realising index is final only if `r` does not realise.
        let probe = match probe {
            hashidx::Probe::Miss if r.realises() => hashidx::Probe::Scan,
            p => p,
        };
        let mut found = matches!(probe, hashidx::Probe::Hit(_));
        if matches!(probe, hashidx::Probe::Scan) {
            for j in &y.items {
                if equiv_at(i, j, depth + 1, r)? {
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return Ok(false);
        }
    }
    Ok(true)
}

/// One item of a sequential walk, made without allocating: a value, a map entry (Clojure sees it
/// as the vector `[k v]`), or one char of a string (seen as a one-char string, §17.1).
enum Item {
    Val(Value),
    Entry(Value, Value),
    Char(char),
}

enum Step {
    Item(Item),
    End,
    /// For `NoRealise`: an unrealised (or busy) lazy cell, a cursor chain longer than `MAX_HOPS`,
    /// or something that is not seqable. The walk cannot go on without realising.
    Unknown,
}

/// A sequential walk: the items of `coll` from `at`. It owns its cursor and moves it on.
struct Walk {
    coll: Value,
    at: usize,
}

impl Walk {
    /// The next item. `r` realises a `Pending` cell the walk reaches (or not, for `NoRealise`),
    /// and counts a step for every lazy cell entered; `depth` is the comparison's level, for the
    /// realiser's stack charge. With a realising `r`, a busy cell is the `running` error (from
    /// `force`) and a chain past `MAX_HOPS` is `StackOverflow`, as in `seq::uncons`.
    fn step(&mut self, depth: usize, r: &mut dyn Realise) -> Result<Step> {
        for _ in 0..MAX_HOPS {
            let coll = self.coll.clone();
            let at = self.at;
            match &coll {
                Value::Nil => return Ok(Step::End),
                Value::List(s) | Value::Vector(s) => {
                    return Ok(match s.items.get(at) {
                        Some(v) => {
                            self.at += 1;
                            Step::Item(Item::Val(v.clone()))
                        }
                        None => Step::End,
                    });
                }
                Value::Set(s) => {
                    return Ok(match s.items.get(at) {
                        Some(v) => {
                            self.at += 1;
                            Step::Item(Item::Val(v.clone()))
                        }
                        None => Step::End,
                    });
                }
                Value::Map(m) => {
                    return Ok(match m.entries.get(at) {
                        Some((k, v)) => {
                            self.at += 1;
                            Step::Item(Item::Entry(k.clone(), v.clone()))
                        }
                        None => Step::End,
                    });
                }
                Value::Str(t) => {
                    return Ok(match t.get(at..).map(|r| r.chars().next()) {
                        Some(Some(c)) => {
                            self.at += c.len_utf8();
                            Step::Item(Item::Char(c))
                        }
                        Some(None) => Step::End,
                        None => Step::Unknown,
                    });
                }
                Value::Lazy(l) => {
                    // A cursor into a lazy seq is always at 0 (`seq::uncons` hands out `rest`
                    // cells, never offsets into them).
                    if at != 0 {
                        return Ok(Step::Unknown);
                    }
                    r.step()?;
                    let pending = {
                        let Ok(st) = l.cell.try_borrow() else {
                            return Ok(Step::Unknown);
                        };
                        match &*st {
                            LazyState::Empty => return Ok(Step::End),
                            LazyState::Pending { .. } | LazyState::Running => true,
                            LazyState::Cons { first, rest } => {
                                let item = first.clone();
                                self.coll = rest.clone();
                                self.at = 0;
                                return Ok(Step::Item(Item::Val(item)));
                            }
                            LazyState::At { coll, at } => {
                                self.coll = coll.clone();
                                self.at = *at;
                                false
                            }
                        }
                    };
                    if pending {
                        if !r.realises() {
                            return Ok(Step::Unknown);
                        }
                        // No borrow is held: the thunk may read this seq. On `Ok` the cell is
                        // realised, and the next turn of the loop reads it (one hop).
                        r.force(l, depth)?;
                    }
                }
                // A chunk's items, then its rest (CADR-0175).
                Value::Obj(_) if coll.as_chunk().is_some() => {
                    #[allow(clippy::expect_used, reason = "audited: the case is ruled out just above")]
                    let c = coll.as_chunk().expect("checked");
                    if let Some(v) = c.items.get(at) {
                        self.at += 1;
                        return Ok(Step::Item(Item::Val(v.clone())));
                    }
                    self.coll = c.rest.clone();
                    self.at = 0;
                }
                _ => return Ok(Step::Unknown),
            }
        }
        if r.realises() {
            Err(Error::StackOverflow)
        } else {
            Ok(Step::Unknown)
        }
    }

    /// Both walks stand at the same place of the same object: the rest is equal (and an
    /// unrealised lazy seq is equal to itself, by identity).
    fn same_place(&self, other: &Walk) -> bool {
        self.at == other.at && same_obj(&self.coll, &other.coll)
    }
}

/// Two sequential values, item by item. The walks take `a` and `b` (the caller's handles), so a
/// seq that nothing else holds is freed behind them as they move on. Before each pair of items,
/// the same object at the same place means the rest is equal: that is how `(= ones ones)` and a
/// shared tail end at once.
#[inline(never)]
fn seq_equiv(a: Value, b: Value, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    let mut x = Walk { coll: a, at: 0 };
    let mut y = Walk { coll: b, at: 0 };
    loop {
        if x.same_place(&y) {
            return Ok(true);
        }
        let i = x.step(depth, r)?;
        // `x` cannot go on: not equal, and `y` is not realised further. (When `x` ends, `y` takes
        // one more step, which realises at most one cell, as Clojure's `next` does: an infinite
        // seq against a finite one ends there.)
        if matches!(i, Step::Unknown) {
            return Ok(false);
        }
        let j = y.step(depth, r)?;
        let same = match (i, j) {
            (Step::End, Step::End) => return Ok(true),
            // The common case straight to `val_equiv`: the seq-in-seq recursion then passes
            // through `seq_equiv` and `val_equiv` only (a smaller frame per level than through
            // `item_equiv`; the recursion is bounded by `MAX_VALUE_DEPTH`).
            (Step::Item(Item::Val(a)), Step::Item(Item::Val(b))) => val_equiv(a, b, depth + 1, r)?,
            (Step::Item(i), Step::Item(j)) => item_equiv(i, j, depth + 1, r)?,
            _ => false,
        };
        if !same {
            return Ok(false);
        }
    }
}

/// The items that are not two plain values: map entries and string chars.
#[inline(never)]
fn item_equiv(x: Item, y: Item, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    match (x, y) {
        (Item::Val(a), Item::Val(b)) => val_equiv(a, b, depth, r),
        (Item::Entry(k, v), Item::Entry(k2, v2)) => {
            if depth + 1 > MAX_VALUE_DEPTH {
                return Err(too_deep());
            }
            Ok(equiv_at(&k, &k2, depth + 1, r)? && equiv_at(&v, &v2, depth + 1, r)?)
        }
        (Item::Entry(k, v), Item::Val(w)) | (Item::Val(w), Item::Entry(k, v)) => {
            entry_equiv(&k, &v, w, depth, r)
        }
        (Item::Char(c), Item::Char(d)) => Ok(c == d),
        (Item::Char(c), Item::Val(Value::Char(d))) | (Item::Val(Value::Char(d)), Item::Char(c)) => {
            Ok(c == d)
        }
        _ => Ok(false),
    }
}

/// A map entry `[k v]` against a value: equal when `w` is sequential with exactly the items `k`, `v`.
#[inline(never)]
fn entry_equiv(k: &Value, v: &Value, w: Value, depth: usize, r: &mut dyn Realise) -> Result<bool> {
    if !sequential(&w) {
        return Ok(false);
    }
    if depth + 1 > MAX_VALUE_DEPTH {
        return Err(too_deep());
    }
    let mut walk = Walk { coll: w, at: 0 };
    for want in [k, v] {
        match walk.step(depth + 1, r)? {
            Step::Item(i) => {
                if !item_equiv(Item::Val(want.clone()), i, depth + 1, r)? {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(matches!(walk.step(depth + 1, r)?, Step::End))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs on the default 2 MB test thread: a recursive drop of these chains would overflow it.
    /// The length and the line share a word (CADR-0125).
    #[test]
    fn a_slice_keeps_its_length_and_line() {
        for n in [0, 1, 16_383, 16_384, 70_000] {
            let line = if n < 16_384 { 65_535 } else { 0 };
            let s = Slice::from(alloc::vec![Form::Int(7); n]).at_line(65_535);
            assert_eq!((s.len(), s.line(), s.is_static()), (n, line, false));
            let mut c = s.clone();
            assert_eq!((c.len(), c.line()), (n, line));
            if n > 0 {
                c[n - 1] = Form::Nil;
                assert_ne!(c, s);
            }
            assert_eq!((c.at_line(3).into_vec().len(), s.at_line(70_000).line()), (n, line));
        }
        static S: [u64; 2] = [1, 2];
        let mut s = Slice::from_static(&S).at_line(9);
        assert_eq!((s.len(), s.line(), s.is_static(), s.clone().line()), (2, 9, true, 9));
        s[0] = 5;
        assert_eq!((s.len(), s.line(), s.is_static()), (2, 9, false));
    }

    #[test]
    fn long_atom_chains_drop_iteratively() {
        // atom -> atom -> … (200k links)
        let mut v = Value::Nil;
        for _ in 0..200_000 {
            v = Value::atom(v);
        }
        drop(v);
        // atom -> [atom] -> [atom] … (vectors have depth 1 because atoms are depth 0)
        let mut v = Value::Nil;
        for _ in 0..100_000 {
            v = Value::vector(alloc::vec![Value::atom(v)]).unwrap();
        }
        drop(v);
    }

    fn dec(v: &Value) -> (BigInt, i64, bool) {
        match v {
            Value::Decimal(d) => (d.unscaled.clone(), d.scale, d.approx),
            other => panic!("not a decimal: {other:?}"),
        }
    }

    #[test]
    fn approximate_results_round_to_approx_digits_even_when_they_terminate() {
        // 1.41421356237 squared, exactly, has 23 digits; an approximate result keeps 12.
        let s = BigInt::from(141421356237i64);
        let v =
            Value::decimal_or_ratio(&s * &s, num_traits::pow(BigInt::from(10), 22), true).unwrap();
        let (u, _, approx) = dec(&v);
        assert!(approx);
        assert!(
            u.to_string().trim_start_matches('-').len() <= APPROX_DIGITS,
            "{u}"
        );
    }

    #[test]
    fn a_den_with_another_factor_is_an_exact_ratio_not_too_big() {
        let den = BigInt::from(3) * num_traits::pow(BigInt::from(2), 5001);
        let v = Value::decimal_or_ratio(BigInt::from(1), den, false).unwrap();
        assert!(matches!(v, Value::Ratio(_)), "{v:?}");
        // A pure 2^5001 den really is too big as a decimal.
        let den = num_traits::pow(BigInt::from(2), 5001);
        assert!(Value::decimal_or_ratio(BigInt::from(1), den, false).is_err());
    }

    #[test]
    fn stripping_many_trailing_zeros_is_exact() {
        let u = BigInt::from(7) * num_traits::pow(BigInt::from(10), 3000);
        let (u2, s, _) = dec(&Value::decimal(u, 0, false).unwrap());
        assert_eq!((u2, s), (BigInt::from(7), -3000));
        let (u3, s3, _) = dec(&Value::decimal(BigInt::from(1050), 2, false).unwrap());
        assert_eq!((u3, s3), (BigInt::from(105), 1));
        let (u4, s4, _) = dec(&Value::decimal(BigInt::from(1001), 0, false).unwrap());
        assert_eq!((u4, s4), (BigInt::from(1001), 0));
    }

    // ---- CLJ1-T1: flat drops and the cycle classes (gc-memo §5, CADR-0034) -------------------
    //
    // The lib tests have no `mem::Metered` global allocator (only the integration tests install
    // one), so `mem::in_use` reads 0 here. This counting allocator plays its part: it counts the
    // allocations of the calling thread only, while `measure` runs, so parallel tests do not
    // disturb it. Sizes are host sizes (64-bit, `Value` = 32 B).

    mod count {
        use core::cell::Cell;
        use std::alloc::{GlobalAlloc, Layout, System};

        // `const` init and no destructor: safe inside a global allocator (as in `mem.rs`).
        std::thread_local! {
            static ON: Cell<bool> = const { Cell::new(false) };
            static ALLOCS: Cell<usize> = const { Cell::new(0) };
            static GOT: Cell<usize> = const { Cell::new(0) };
            static FREED: Cell<usize> = const { Cell::new(0) };
        }

        fn on() -> bool {
            ON.try_with(Cell::get).unwrap_or(false)
        }

        pub struct Counting;

        // SAFETY: forwards every call unchanged to `System`; the counters are bookkeeping only.
        unsafe impl GlobalAlloc for Counting {
            unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
                if on() {
                    let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
                    let _ = GOT.try_with(|c| c.set(c.get() + layout.size()));
                }
                unsafe { System.alloc(layout) }
            }
            unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
                if on() {
                    let _ = FREED.try_with(|c| c.set(c.get() + layout.size()));
                }
                unsafe { System.dealloc(ptr, layout) }
            }
        }

        #[global_allocator]
        static A: Counting = Counting;

        /// What `f` did to this thread's heap: allocations made, and net live bytes (allocated
        /// minus freed; positive = still live after `f`).
        pub struct Delta {
            pub allocs: usize,
            pub net: isize,
        }

        pub fn measure<R>(f: impl FnOnce() -> R) -> (R, Delta) {
            ALLOCS.with(|c| c.set(0));
            GOT.with(|c| c.set(0));
            FREED.with(|c| c.set(0));
            ON.with(|c| c.set(true));
            let r = f();
            ON.with(|c| c.set(false));
            let d = Delta {
                allocs: ALLOCS.with(Cell::get),
                net: GOT.with(Cell::get) as isize - FREED.with(Cell::get) as isize,
            };
            (r, d)
        }
    }
    use count::measure;

    /// Run `f` on a fresh 2 MB thread (§17.1): a recursive drop of these shapes overflows it.
    fn on_2mb(f: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap();
    }

    /// CADR-0167: a chain that runs through metadata (a vector whose meta holds an atom that
    /// holds the next vector) drops flat too: the meta is taken last, as a child.
    #[test]
    fn a_chain_through_metadata_drops_flat() {
        on_2mb(|| {
            let mut v = Value::vector(Vec::new()).unwrap();
            for _ in 0..100_000 {
                let Value::Map(m) =
                    Value::map(alloc::vec![(Value::keyword_static("m"), Value::atom(v))]).unwrap()
                else {
                    unreachable!()
                };
                v = Value::vector(Vec::new())
                    .unwrap()
                    .with_meta(Some(m))
                    .unwrap()
                    .unwrap();
            }
            drop(v);
        });
    }

    fn set_rest(cell: &Value, rest: Value) {
        let Value::Lazy(l) = cell else {
            panic!("not a lazy seq: {cell:?}")
        };
        match &mut *l.cell.borrow_mut() {
            LazyState::Cons { rest: r, .. } => *r = rest,
            other => panic!("not a cons cell: {other:?}"),
        }
    }

    /// Nine node kinds in turn, each wrapping the previous value: every lazy state, maps, sets,
    /// vectors, atoms and closures. Depth-carrying nodes alternate with depth-0 ones, so the
    /// chain is valid at any length.
    fn mixed_chain(links: usize) -> Value {
        let mut v = Value::Nil;
        for i in 0..links {
            let n = i as i64;
            v = match i % 9 {
                0 => Value::cons(Value::Int(n), v).unwrap(),
                1 => Value::map(alloc::vec![
                    (Value::keyword_static("next"), v),
                    (Value::Int(n), Value::Int(n))
                ])
                .unwrap(),
                2 => Value::atom(v),
                3 => Value::set(alloc::vec![Value::Int(n), v]).unwrap(),
                4 => Value::lazy(Value::Builtin("+"), alloc::vec![v, Value::Int(n)]),
                5 => {
                    let frame = Frame::new(
                        alloc::vec![(Name::from("x"), v), (Name::from("n"), Value::Int(n))],
                        None,
                    );
                    let c = Closure::new(None, Gc::from(Vec::new()), Some(Gc::new(frame))).unwrap();
                    Value::Fn(Gc::new(c))
                }
                6 => Value::atom(v),
                7 => Value::vector(alloc::vec![v, Value::Int(n)]).unwrap(),
                _ => Value::seq_at(v, 0),
            };
        }
        v
    }

    /// The memo's test: 1,000,000 realised cells drop on a 2 MB thread, allocating nothing.
    #[test]
    fn drop_long_chain() {
        on_2mb(|| {
            let mut v = Value::Nil;
            for i in 0..1_000_000 {
                v = Value::cons(Value::Int(i), v).unwrap();
            }
            let ((), d) = measure(move || drop(v));
            assert_eq!(d.allocs, 0, "the drop allocated");
            assert!(d.net < 0, "the drop freed nothing");

            // lazy → map → atom → set → pending → closure → atom → vector → cursor → lazy …
            let v = mixed_chain(900_000);
            let ((), d) = measure(move || drop(v));
            assert_eq!(d.allocs, 0, "the mixed drop allocated");
        });
    }

    /// Building and dropping leaves the heap where it was: nothing leaks, on any shape.
    #[test]
    fn drop_long_chain_frees_every_byte() {
        on_2mb(|| {
            let ((), d) = measure(|| {
                let mut v = Value::Nil;
                for i in 0..100_000 {
                    v = Value::cons(Value::Int(i), v).unwrap();
                }
                drop(v);
                drop(mixed_chain(90_000));
            });
            assert_eq!(d.net, 0, "bytes leaked");
        });
    }

    /// The old dismantler kept at most 16 pending nodes and leaked the rest. Here every level
    /// keeps a side branch while the walk goes down the main branch: 100,000 pending nodes.
    #[test]
    fn drop_deep_branching_leaks_nothing() {
        on_2mb(|| {
            let ((), d) = measure(|| {
                // [side, atom(next)]: `pop` takes the atom first, so the vector stays pending.
                let mut v = Value::Nil;
                for i in 0..100_000 {
                    let side = Value::atom(Value::vector(alloc::vec![Value::Int(i)]).unwrap());
                    v = Value::vector(alloc::vec![side, Value::atom(v)]).unwrap();
                }
                drop(v);
                // The same through lazy cells: Cons { first: side, rest: next }.
                let mut v = Value::Nil;
                for i in 0..100_000 {
                    let side = Value::atom(Value::vector(alloc::vec![Value::Int(i)]).unwrap());
                    v = Value::cons(side, v).unwrap();
                }
                drop(v);
                // And through closures: two frames, each binding holds a branch.
                let mut v = Value::Nil;
                for i in 0..50_000 {
                    let side = Value::atom(Value::vector(alloc::vec![Value::Int(i)]).unwrap());
                    let outer = Frame::new(alloc::vec![(Name::from("next"), Value::atom(v))], None);
                    let inner = Frame::new(
                        alloc::vec![(Name::from("side"), side), (Name::from("nil"), Value::Nil)],
                        Some(Gc::new(outer)),
                    );
                    let c = Closure::new(None, Gc::from(Vec::new()), Some(Gc::new(inner))).unwrap();
                    v = Value::atom(Value::Fn(Gc::new(c)));
                }
                drop(v);
            });
            assert_eq!(d.net, 0, "bytes leaked");
        });
    }

    #[test]
    fn shared_nodes_survive_a_dismantle() {
        let tail = Value::cons(Value::Int(2), Value::Nil).unwrap();
        let shared_map = Value::map(alloc::vec![(Value::keyword_static("a"), Value::Int(1))]).unwrap();
        let head = Value::cons(shared_map.clone(), tail.clone()).unwrap();
        drop(Value::atom(head));
        assert!(tail.equiv(&Value::list(alloc::vec![Value::Int(2)]).unwrap()));
        let Value::Map(m) = &shared_map else {
            unreachable!()
        };
        assert_eq!(m.entries().len(), 1);
    }

    /// Bytes of one `Gc` allocation of a `T` on this target: the two counts, then the value.
    fn gc_box<T>() -> isize {
        (2 * core::mem::size_of::<usize>() + core::mem::size_of::<T>()) as isize
    }

    /// Cycle class 1, `(def ones (lazy-seq (cons 1 ones)))` then a redefinition: one cell leaks.
    #[test]
    fn cycle_ones_leaks_one_cell() {
        let ((), d) = measure(|| {
            let a = Value::cons(Value::Int(1), Value::Nil).unwrap();
            set_rest(&a, a.clone());
            drop(a); // the var lets go
        });
        assert_eq!(d.net, gc_box::<LazySeq>(), "ones: one cell");
        // Control: with the cycle broken first, nothing leaks.
        let ((), d) = measure(|| {
            let a = Value::cons(Value::Int(1), Value::Nil).unwrap();
            set_rest(&a, a.clone());
            set_rest(&a, Value::Nil);
            drop(a);
        });
        assert_eq!(d.net, 0);
    }

    /// Cycle class 2, the `fib` frontier: `X(0) → Y(1) → Z`, where `Z` is the pending `map` whose
    /// args hold `X` and `Y`. A long realised prefix leads into it. Redefining `fib` frees the
    /// prefix and leaks only the three frontier cells and Z's args.
    #[test]
    fn cycle_fib_frontier_leaks_three_cells() {
        on_2mb(|| {
            let ((), d) = measure(|| {
                let x = Value::cons(Value::Int(0), Value::Nil).unwrap();
                let y = Value::cons(Value::Int(1), Value::Nil).unwrap();
                let z = Value::lazy(
                    Value::Builtin("map"),
                    alloc::vec![Value::Builtin("+"), x.clone(), y.clone()],
                );
                set_rest(&x, y.clone());
                set_rest(&y, z);
                drop(y);
                // The realised prefix: 100,000 cells ending in X; the var holds its head.
                let mut head = x;
                for i in 0..100_000 {
                    head = Value::cons(Value::Int(i), head).unwrap();
                }
                drop(head);
            });
            let args =
                (2 * core::mem::size_of::<usize>() + 3 * core::mem::size_of::<Value>()) as isize;
            assert_eq!(
                d.net,
                3 * gc_box::<LazySeq>() + args,
                "fib: X, Y, Z and Z's args"
            );
        });
    }

    /// Cycle class 3, `(reset! a {:self a})`: the atom and the map leak.
    #[test]
    fn cycle_atom_map_atom_leaks_the_atom_and_the_map() {
        let (_, built) = measure(|| {
            let a = Value::atom(Value::Nil);
            let m = Value::map(alloc::vec![(Value::keyword_static("self"), a.clone())]).unwrap();
            (a, m)
        });
        let ((), d) = measure(|| {
            let a = Value::atom(Value::Nil);
            let m = Value::map(alloc::vec![(Value::keyword_static("self"), a.clone())]).unwrap();
            let Value::Atom(cell) = &a else {
                unreachable!()
            };
            *cell.borrow_mut() = m;
            drop(a);
        });
        assert_eq!(
            d.net, built.net,
            "atom → map → atom: the whole cycle, nothing more"
        );
        assert_eq!(
            built.net,
            gc_box::<AtomCell>()
                + gc_box::<MapData>()
                // the key's name is static (CADR-0238): no heap
                + core::mem::size_of::<(Value, Value)>() as isize,
        );
        // Control: `(reset! a nil)` first, and nothing leaks.
        let ((), d) = measure(|| {
            let a = Value::atom(Value::Nil);
            let m = Value::map(alloc::vec![(Value::keyword_static("self"), a.clone())]).unwrap();
            let Value::Atom(cell) = &a else {
                unreachable!()
            };
            *cell.borrow_mut() = m;
            *cell.borrow_mut() = Value::Nil;
            drop(a);
        });
        assert_eq!(d.net, 0);
    }

    /// Cycle class 4, `(reset! a (fn [] @a))` through a captured frame: atom → closure → frame →
    /// atom. The atom, the closure, its frame and the frame's binding leak.
    fn closure_over(a: &Value) -> Value {
        let frame = Frame::new(alloc::vec![(Name::from("a"), a.clone())], None);
        let c = Closure::new(None, Gc::from(Vec::new()), Some(Gc::new(frame))).unwrap();
        Value::Fn(Gc::new(c))
    }

    #[test]
    fn cycle_atom_closure_frame_atom_leaks_the_cycle_only() {
        let (_, built) = measure(|| {
            let a = Value::atom(Value::Nil);
            let f = closure_over(&a);
            (a, f)
        });
        let ((), d) = measure(|| {
            let a = Value::atom(Value::Nil);
            let f = closure_over(&a);
            let Value::Atom(cell) = &a else {
                unreachable!()
            };
            *cell.borrow_mut() = f;
            drop(a);
        });
        assert_eq!(
            d.net, built.net,
            "atom → closure → frame → atom: the whole cycle"
        );
        let ((), d) = measure(|| {
            let a = Value::atom(Value::Nil);
            let f = closure_over(&a);
            let Value::Atom(cell) = &a else {
                unreachable!()
            };
            *cell.borrow_mut() = f;
            *cell.borrow_mut() = Value::Nil;
            drop(a);
        });
        assert_eq!(d.net, 0);
    }

    #[test]
    fn shared_atoms_are_not_dismantled() {
        let inner = Value::atom(Value::Int(7));
        let outer = Value::atom(inner.clone());
        drop(outer);
        match inner {
            Value::Atom(a) => assert_eq!(*a.borrow(), Value::Int(7)),
            _ => unreachable!(),
        }
    }

    #[test]
    fn share_names_keeps_one_copy_of_each_name_and_leaves_strings_alone() {
        let sym = |n: &str| Form::Symbol(Text::from(n));
        let mut f = Form::List(
            alloc::vec![
                sym("a"),
                Form::Vector(alloc::vec![sym("a"), Form::Keyword(Text::from("k"))].into()),
                Form::Keyword(Text::from("k")),
                Form::Str(Text::from("a")),
            ]
            .into(),
        );
        let mut names = alloc::collections::BTreeSet::new();
        share_names(&mut f, &mut names).unwrap();
        assert_eq!(names.len(), 2);
        let Form::List(v) = &f else { unreachable!() };
        let (Form::Symbol(a1), Form::Vector(inner), Form::Keyword(k1), Form::Str(s)) =
            (&v[0], &v[1], &v[2], &v[3])
        else {
            unreachable!()
        };
        let (Form::Symbol(a2), Form::Keyword(k2)) = (&inner[0], &inner[1]) else { unreachable!() };
        assert!(core::ptr::eq(a1.as_str(), a2.as_str()));
        assert!(core::ptr::eq(k1.as_str(), k2.as_str()));
        assert!(!core::ptr::eq(a1.as_str(), s.as_str()), "strings are not shared with names");
    }
}
