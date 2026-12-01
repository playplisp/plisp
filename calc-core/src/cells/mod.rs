//! Code cells: loaded code as a flat array of 32-bit cells (CADR-0088 Decision 2, F2).
//!
//! Spike, runtime roadmap 4.1, option B (`docs/design/code-cells-memo.md`). This module holds the encoding,
//! the builder that turns `Form`s into an image, and a `Code` view that reads one node of an
//! image without building a `Form`. The evaluator does not walk cells yet: the memo §4 says how
//! `eval.rs` and `forms/*.rs` read them, and what has to change.
//!
//! An image is four tables. None of them holds a pointer, so an image can be a `static` (flash
//! through XIP on the device) as well as a heap buffer:
//!
//! - `cells`: the code. One cell is a 4-bit tag and a 28-bit payload (`tag << 28 | payload`).
//! - `text` and `text_at`: every distinct symbol, keyword and string name, once. A text id `i`
//!   is the bytes `text[text_at[i]..text_at[i + 1]]`.
//! - `words`: the constant pool, for numbers that do not fit in a cell.
//! - `roots`: the cell index of each top-level form, in order.
//!
//! The tags (memo §2):
//!
//! | tag | name | payload |
//! |---|---|---|
//! | 0 | `ATOM` | 0 `nil`, 1 `false`, 2 `true` |
//! | 1 | `INT` | a signed 28-bit integer |
//! | 2 | `SYM` | text id |
//! | 3 | `KW` | text id (no colon) |
//! | 4 | `STR` | text id |
//! | 5 | `CONST` | word offset into `words` |
//! | 6..=9 | `LIST` `VEC` `MAP` `SET` | `count << 16 | span` (12 and 16 bits) |
//! | 10 | `LONG` | the collection tag; the next two cells are `count` and `span` in full |
//!
//! A collection header is followed by its items; `span` is the number of cells after the header
//! (after the two extra cells of a `LONG` header) that its items take, so a reader skips a whole
//! subtree in one step. A map's `count` is its number of entries; its items are key, value, key,
//! value. A constant is `kind, …` in `words`: `0` an `i64` (low, high), `1` a BigInt (text id of
//! its decimal digits), `2` a ratio (two text ids), `4` a character (its code), `3` a decimal (text id of the unscaled
//! digits, then the scale as low, high).
use crate::value::Form;
use crate::{Error, Result};
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use num_bigint::BigInt;

/// One code cell: `tag << 28 | payload`.
pub type Cell = u32;

pub const ATOM: u32 = 0;
pub const INT: u32 = 1;
pub const SYM: u32 = 2;
pub const KW: u32 = 3;
pub const STR: u32 = 4;
pub const CONST: u32 = 5;
pub const LIST: u32 = 6;
pub const VEC: u32 = 7;
pub const MAP: u32 = 8;
pub const SET: u32 = 9;
pub const LONG: u32 = 10;

const PAYLOAD: u32 = (1 << 28) - 1;
/// The largest count and span a short collection header holds.
const SHORT_COUNT: u32 = (1 << 12) - 1;
const SHORT_SPAN: u32 = (1 << 16) - 1;
/// How deep the builder recurses; the reader stops deeper forms the same way (§11.1).
const MAX_DEPTH: usize = crate::value::MAX_VALUE_DEPTH;

const fn cell(tag: u32, payload: u32) -> Cell {
    (tag << 28) | (payload & PAYLOAD)
}

/// The tag of a cell.
pub const fn tag(c: Cell) -> u32 {
    c >> 28
}

/// A code image: four flat tables with no pointers, so it can be a `static`. Make one with
/// `ImageBuf`, or write the tables out as Rust arrays (the image generator, memo §5).
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pub cells: &'a [Cell],
    pub text: &'a str,
    pub text_at: &'a [u32],
    pub words: &'a [u32],
    pub roots: &'a [u32],
}

impl<'a> Image<'a> {
    /// Text `id`. Panics on a bad id: an image comes from the builder, which checks every id.
    pub fn text(&self, id: u32) -> &'a str {
        let (a, b) = (self.text_at[id as usize], self.text_at[id as usize + 1]);
        &self.text[a as usize..b as usize]
    }

    /// The top-level forms, in order.
    pub fn roots(&'a self) -> impl Iterator<Item = Code<'a>> + 'a {
        self.roots.iter().map(move |&at| Code { img: self, at })
    }

    /// The image's size in bytes: what it costs in flash (or on the heap, for a heap image).
    pub fn bytes(&self) -> usize {
        4 * (self.cells.len() + self.text_at.len() + self.words.len() + self.roots.len())
            + self.text.len()
    }
}

/// An image being built: owned tables, and a map from each text to its id so a name is stored
/// once.
#[derive(Default, Debug)]
pub struct ImageBuf {
    cells: Vec<Cell>,
    text: String,
    text_at: Vec<u32>,
    words: Vec<u32>,
    roots: Vec<u32>,
    ids: BTreeMap<String, u32>,
}

impl ImageBuf {
    pub fn new() -> ImageBuf {
        ImageBuf {
            text_at: alloc::vec![0],
            ..ImageBuf::default()
        }
    }

    /// The image built so far.
    pub fn image(&self) -> Image<'_> {
        Image {
            cells: &self.cells,
            text: &self.text,
            text_at: &self.text_at,
            words: &self.words,
            roots: &self.roots,
        }
    }

    /// Add `f` as the next top-level form.
    pub fn push(&mut self, f: &Form) -> Result<()> {
        let at = u32::try_from(self.cells.len()).map_err(|_| too_big())?;
        self.form(f, 0)?;
        self.roots.push(at);
        Ok(())
    }

    fn text_id(&mut self, s: &str) -> Result<u32> {
        if let Some(&id) = self.ids.get(s) {
            return Ok(id);
        }
        let id = u32::try_from(self.ids.len()).map_err(|_| too_big())?;
        if id > PAYLOAD {
            return Err(too_big());
        }
        self.text.push_str(s);
        self.text_at
            .push(u32::try_from(self.text.len()).map_err(|_| too_big())?);
        self.ids.insert(s.to_string(), id);
        Ok(id)
    }

    fn word_at(&self) -> Result<u32> {
        let at = u32::try_from(self.words.len()).map_err(|_| too_big())?;
        if at > PAYLOAD {
            return Err(too_big());
        }
        Ok(at)
    }

    fn i64_words(&mut self, n: i64) {
        self.words.push(n as u32);
        self.words.push((n >> 32) as u32);
    }

    fn form(&mut self, f: &Form, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::StackOverflow);
        }
        let c = match f {
            Form::Nil => cell(ATOM, 0),
            Form::Bool(b) => cell(ATOM, 1 + u32::from(*b)),
            Form::Int(n) if fits(*n) => cell(INT, *n as u32),
            Form::Int(n) => {
                let at = self.word_at()?;
                self.words.push(0);
                self.i64_words(*n);
                cell(CONST, at)
            }
            Form::BigInt(b) => {
                let id = self.text_id(&b.to_string())?;
                let at = self.word_at()?;
                self.words.extend([1, id]);
                cell(CONST, at)
            }
            Form::Ratio(n, d) => {
                let (n, d) = (self.text_id(&n.to_string())?, self.text_id(&d.to_string())?);
                let at = self.word_at()?;
                self.words.extend([2, n, d]);
                cell(CONST, at)
            }
            Form::Decimal(u, s) => {
                let id = self.text_id(&u.to_string())?;
                let at = self.word_at()?;
                self.words.extend([3, id]);
                self.i64_words(*s);
                cell(CONST, at)
            }
            Form::Char(c) => {
                let at = self.word_at()?;
                self.words.extend([4, u32::from(*c)]);
                cell(CONST, at)
            }
            Form::Double(bits) => {
                let at = self.word_at()?;
                self.words.push(5);
                self.i64_words(*bits as i64);
                cell(CONST, at)
            }
            Form::Symbol(s) => cell(SYM, self.text_id(s)?),
            Form::Keyword(s) => cell(KW, self.text_id(s)?),
            Form::Str(s) => cell(STR, self.text_id(s)?),
            Form::List(v) => return self.coll(LIST, v.len(), v.iter(), depth),
            Form::Vector(v) => return self.coll(VEC, v.len(), v.iter(), depth),
            Form::Set(v) => return self.coll(SET, v.len(), v.iter(), depth),
            Form::Map(kv) => {
                return self.coll(MAP, kv.len(), kv.iter().flat_map(|(k, v)| [k, v]), depth);
            }
        };
        self.cells.push(c);
        Ok(())
    }

    /// A collection: a header, then its items. The header is written short and widened to a
    /// `LONG` header if the count or the span does not fit.
    fn coll<'f>(
        &mut self,
        t: u32,
        count: usize,
        items: impl Iterator<Item = &'f Form>,
        depth: usize,
    ) -> Result<()> {
        let head = self.cells.len();
        self.cells.push(0);
        for x in items {
            self.form(x, depth + 1)?;
        }
        let span = self.cells.len() - head - 1;
        let count = u32::try_from(count).map_err(|_| too_big())?;
        let span32 = u32::try_from(span).map_err(|_| too_big())?;
        if count <= SHORT_COUNT && span32 <= SHORT_SPAN {
            self.cells[head] = cell(t, (count << 16) | span32);
        } else {
            self.cells[head] = cell(LONG, t);
            self.cells.splice(head + 1..head + 1, [count, span32]);
        }
        Ok(())
    }
}

fn fits(n: i64) -> bool {
    (-(1i64 << 27)..(1i64 << 27)).contains(&n)
}

fn too_big() -> Error {
    Error::Eval("code image too big".to_string())
}

/// Encode `forms` as one image, each a top-level form.
pub fn encode<'f>(forms: impl IntoIterator<Item = &'f Form>) -> Result<ImageBuf> {
    let mut b = ImageBuf::new();
    for f in forms {
        b.push(f)?;
    }
    Ok(b)
}

/// One node of an image: the image and a cell index. Two words, `Copy`, no heap: this is what
/// the evaluator would hold where it now holds a `&Form` (memo §4).
#[derive(Clone, Copy, Debug)]
pub struct Code<'a> {
    pub img: &'a Image<'a>,
    pub at: u32,
}

/// What one node is, read from its cells.
#[derive(Debug)]
pub enum Node<'a> {
    Nil,
    Bool(bool),
    Int(i64),
    /// A number from the constant pool: read it with `Code::to_form`.
    Const(u32),
    Symbol(&'a str),
    Keyword(&'a str),
    Str(&'a str),
    List(Items<'a>),
    Vector(Items<'a>),
    /// Items are key, value, key, value; `Items::len` is twice the entry count.
    Map(Items<'a>),
    Set(Items<'a>),
}

/// The items of a collection node, in order.
#[derive(Clone, Copy, Debug)]
pub struct Items<'a> {
    img: &'a Image<'a>,
    at: u32,
    left: u32,
}

impl<'a> Items<'a> {
    pub fn len(&self) -> usize {
        self.left as usize
    }
    pub fn is_empty(&self) -> bool {
        self.left == 0
    }
}

impl<'a> Iterator for Items<'a> {
    type Item = Code<'a>;
    fn next(&mut self) -> Option<Code<'a>> {
        if self.left == 0 {
            return None;
        }
        let c = Code {
            img: self.img,
            at: self.at,
        };
        self.at = c.end();
        self.left -= 1;
        Some(c)
    }
}

impl<'a> Code<'a> {
    fn raw(&self, i: u32) -> Cell {
        self.img.cells[i as usize]
    }

    /// The header of a collection at `at`: (tag, count, index of the first item, span).
    fn header(&self) -> Option<(u32, u32, u32, u32)> {
        let c = self.raw(self.at);
        let p = c & PAYLOAD;
        match tag(c) {
            t @ LIST..=SET => Some((t, p >> 16, self.at + 1, p & SHORT_SPAN)),
            LONG => Some((p, self.raw(self.at + 1), self.at + 3, self.raw(self.at + 2))),
            _ => None,
        }
    }

    /// The index of the cell after this node: one step, however big the node.
    pub fn end(&self) -> u32 {
        match self.header() {
            Some((_, _, first, span)) => first + span,
            None => self.at + 1,
        }
    }

    pub fn node(&self) -> Node<'a> {
        if let Some((t, count, first, _)) = self.header() {
            let left = if t == MAP { 2 * count } else { count };
            let items = Items {
                img: self.img,
                at: first,
                left,
            };
            return match t {
                LIST => Node::List(items),
                VEC => Node::Vector(items),
                MAP => Node::Map(items),
                _ => Node::Set(items),
            };
        }
        let c = self.raw(self.at);
        let p = c & PAYLOAD;
        match tag(c) {
            ATOM if p == 0 => Node::Nil,
            ATOM => Node::Bool(p == 2),
            // sign-extend the 28-bit payload
            INT => Node::Int(i64::from(((p << 4) as i32) >> 4)),
            SYM => Node::Symbol(self.img.text(p)),
            KW => Node::Keyword(self.img.text(p)),
            STR => Node::Str(self.img.text(p)),
            _ => Node::Const(p),
        }
    }

    /// The symbol name, if this node is a symbol (the evaluator's most common question).
    pub fn symbol(&self) -> Option<&'a str> {
        match self.node() {
            Node::Symbol(s) => Some(s),
            _ => None,
        }
    }

    fn word_i64(&self, at: u32) -> i64 {
        let w = self.img.words;
        i64::from(w[at as usize]) & 0xffff_ffff | (i64::from(w[at as usize + 1]) << 32)
    }

    fn big(&self, id: u32) -> Result<alloc::boxed::Box<BigInt>> {
        self.img
            .text(id)
            .parse::<BigInt>()
            .map(alloc::boxed::Box::new)
            .map_err(|_| Error::Eval("bad constant in code image".to_string()))
    }

    /// Build the `Form` this node encodes (for the REPL, error messages and the round-trip
    /// tests; the evaluator should not need it, memo §4).
    pub fn to_form(self) -> Result<Form> {
        self.to_form_in(0)
    }

    fn to_form_in(self, depth: usize) -> Result<Form> {
        if depth > MAX_DEPTH {
            return Err(Error::StackOverflow);
        }
        let items = |it: Items<'a>| -> Result<Vec<Form>> {
            let mut v = crate::mem::with_capacity(it.len())?;
            for x in it {
                v.push(x.to_form_in(depth + 1)?);
            }
            Ok(v)
        };
        Ok(match self.node() {
            Node::Nil => Form::Nil,
            Node::Bool(b) => Form::Bool(b),
            Node::Int(n) => Form::Int(n),
            Node::Symbol(s) => Form::Symbol(s.into()),
            Node::Keyword(s) => Form::Keyword(s.into()),
            Node::Str(s) => Form::Str(s.into()),
            Node::List(it) => Form::List(items(it)?.into()),
            Node::Vector(it) => Form::Vector(items(it)?.into()),
            Node::Set(it) => Form::Set(items(it)?.into()),
            Node::Map(it) => {
                let flat = items(it)?;
                let mut kv = crate::mem::with_capacity(flat.len() / 2)?;
                let mut flat = flat.into_iter();
                while let (Some(k), Some(v)) = (flat.next(), flat.next()) {
                    kv.push((k, v));
                }
                Form::Map(kv.into())
            }
            Node::Const(at) => {
                let w = |i: u32| self.img.words[(at + i) as usize];
                match w(0) {
                    0 => Form::Int(self.word_i64(at + 1)),
                    4 => Form::Char(char::from_u32(w(1)).unwrap_or(' ')),
                    5 => Form::Double(self.word_i64(at + 1) as u64),
                    1 => Form::BigInt(self.big(w(1))?),
                    2 => Form::Ratio(self.big(w(1))?, self.big(w(2))?),
                    _ => Form::Decimal(self.big(w(1))?, self.word_i64(at + 2)),
                }
            }
        })
    }
}

#[cfg(test)]
mod tests;
