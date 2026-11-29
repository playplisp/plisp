//! Regular expressions (CADR-0131): Java's syntax, for `#"…"`, `re-find` and friends. A pattern is
//! compiled to a small program; a match runs it with a backtrack stack on the heap, reserved
//! through `mem`, so a bad pattern is a slow or out-of-memory error that cancel can stop, never a
//! stack overflow. Text is Unicode scalar values; classes such as `\w` are ASCII, as in Java.
//!
//! Not here (an error when the pattern is read): `\p{…}` past the ASCII names, `\G`, `\X`, `\N`.
use crate::{Error, Result, mem};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

/// The most program words: a nested counted repeat (`(a{99}){99}`) is refused, not built.
const MAX_OPS: usize = 4000;
/// How deep groups and classes may nest. The parser and the code writer recurse: at most 416 B a
/// group level for the parser and about 450 B for the writer (thumbv8m release), so under 8 KB, a
/// leaf inside the ~32 KB that `eval::MAX_EVAL_DEPTH` leaves.
const MAX_NEST: usize = 16;
/// Instructions between two calls of the caller's step.
const STEP_EVERY: u32 = 32;
const NONE: usize = usize::MAX;

/// Sorted, separate, inclusive ranges.
type Set = Vec<(u32, u32)>;

#[derive(Debug)]
enum Op {
    Char(char),
    /// Either case of an ASCII letter (stored lower).
    CharI(char),
    /// Anything but a line end; with `true`, anything.
    Any(bool),
    Set(u16),
    Start,
    /// `^` with `(?m)`.
    LineStart,
    /// `$`: the end, or before a last line end. `true`: at every line end.
    End(bool),
    /// `\z`
    AbsEnd,
    Word(bool),
    Save(u16),
    Back(u16, bool),
    Jump(u32),
    /// Try the first place, then the second.
    Split(u32, u32),
    /// Remember the place in a slot; `Moved`: leave the loop if it has not moved.
    Mark(u16),
    Moved(u16),
    /// The next word (one character wide) at least `min` and at most `max` times, as many as it
    /// can; then the word after it. `true`: never gives one back.
    Many(u32, u32, bool),
    /// Run the words from the next to `SubEnd`, then go to the place: lookaround, `(?>…)`.
    Sub(Kind, u32),
    SubEnd,
    Match,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Ahead,
    NotAhead,
    Behind,
    NotBehind,
    Atomic,
}

/// A compiled pattern.
#[derive(Debug)]
pub struct Regex {
    source: Box<str>,
    ops: Vec<Op>,
    sets: Vec<Set>,
    /// Groups, the whole match included.
    groups: usize,
    slots: usize,
}

// ---- Parsing ----------------------------------------------------------------------------------

enum Node {
    Empty,
    /// One character: `Char`, `CharI`, `Any` or `Set`.
    One(Op),
    /// Zero-width: `Start`, `End`, `Word`, ….
    Zero(Op),
    Back(u16, bool),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Group(u16, Box<Node>),
    Repeat(Box<Node>, u32, u32, Mode),
    Sub(Kind, Box<Node>),
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Greedy,
    Lazy,
    Possessive,
}

#[derive(Clone, Copy, Default)]
struct Flags {
    i: bool,
    s: bool,
    m: bool,
    x: bool,
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    f: Flags,
    sets: Vec<Set>,
    groups: usize,
    names: Vec<(&'a str, u16)>,
    nest: usize,
}

#[cold]
#[inline(never)]
fn error(msg: &str, src: &str) -> Error {
    let mut s = String::new();
    if mem::reserve_str(&mut s, msg.len() + src.len() + 16).is_err() {
        return Error::OutOfMemory;
    }
    s.push_str(msg);
    s.push_str(" in regex: ");
    s.push_str(src);
    Error::Eval(s)
}

fn bad<T>(msg: &str, src: &str) -> Result<T> {
    Err(error(msg, src))
}

fn push<T>(v: &mut Vec<T>, x: T) -> Result<()> {
    mem::reserve(v, 1)?;
    v.push(x);
    Ok(())
}

fn boxed(n: Node) -> Result<Box<Node>> {
    mem::check(core::mem::size_of::<Node>())?;
    Ok(Box::new(n))
}

/// `set` as sorted, separate ranges.
fn tidy(mut set: Set) -> Set {
    // an insertion sort: classes are short, and the library's sort is 7 KB of flash
    for i in 1..set.len() {
        let mut k = i;
        while k > 0 && set[k] < set[k - 1] {
            set.swap(k, k - 1);
            k -= 1;
        }
    }
    let mut n = 0;
    for i in 0..set.len() {
        let (a, b) = set[i];
        if n > 0 && a <= set[n - 1].1.saturating_add(1) {
            set[n - 1].1 = set[n - 1].1.max(b);
        } else {
            set[n] = (a, b);
            n += 1;
        }
    }
    set.truncate(n);
    set
}

fn inverse(set: &Set) -> Result<Set> {
    let mut out = mem::with_capacity(set.len() + 1)?;
    let mut from = 0;
    for &(a, b) in set {
        if a > from {
            out.push((from, a - 1));
        }
        from = b + 1;
    }
    if from <= char::MAX as u32 {
        out.push((from, char::MAX as u32));
    }
    Ok(out)
}

fn both(a: &Set, b: &Set) -> Result<Set> {
    let mut out = Vec::new();
    for &(x, y) in a {
        for &(p, q) in b {
            let (lo, hi) = (x.max(p), y.min(q));
            if lo <= hi {
                push(&mut out, (lo, hi))?;
            }
        }
    }
    Ok(tidy(out))
}

fn join(into: &mut Set, more: &[(u32, u32)]) -> Result<()> {
    mem::reserve(into, more.len())?;
    into.extend_from_slice(more);
    Ok(())
}

const DIGIT: &[(u32, u32)] = &[(48, 57)];
const WORD: &[(u32, u32)] = &[(48, 57), (65, 90), (95, 95), (97, 122)];
const SPACE: &[(u32, u32)] = &[(9, 13), (32, 32)];
const BLANK: &[(u32, u32)] = &[(9, 9), (32, 32)];
const VERT: &[(u32, u32)] = &[(10, 13), (0x85, 0x85), (0x2028, 0x2029)];
const HORIZ: &[(u32, u32)] = &[
    (9, 9),
    (32, 32),
    (0xA0, 0xA0),
    (0x1680, 0x1680),
    (0x180E, 0x180E),
    (0x2000, 0x200A),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
];

/// The ASCII names of `\p{…}`.
fn named(name: &str) -> Option<&'static [(u32, u32)]> {
    Some(match name {
        "Alpha" => &[(65, 90), (97, 122)],
        "Digit" => DIGIT,
        "Alnum" => &[(48, 57), (65, 90), (97, 122)],
        "Upper" => &[(65, 90)],
        "Lower" => &[(97, 122)],
        "Punct" => &[(33, 47), (58, 64), (91, 96), (123, 126)],
        "Graph" => &[(33, 126)],
        "Print" => &[(32, 126)],
        "Blank" => BLANK,
        "Space" => SPACE,
        "XDigit" => &[(48, 57), (65, 70), (97, 102)],
        "Cntrl" => &[(0, 31), (127, 127)],
        "ASCII" => &[(0, 127)],
        _ => return None,
    })
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<char> {
        self.src[self.pos..].chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn eat(&mut self, t: &str) -> bool {
        let yes = self.src[self.pos..].starts_with(t);
        if yes {
            self.pos += t.len();
        }
        yes
    }

    fn fail<T>(&self, msg: &str) -> Result<T> {
        bad(msg, self.src)
    }

    /// With `(?x)`: white space and `#` comments.
    fn gap(&mut self) {
        while self.f.x {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.pos += 1,
                Some('#') => {
                    let rest = &self.src[self.pos..];
                    self.pos += rest.find('\n').unwrap_or(rest.len());
                }
                _ => return,
            }
        }
    }

    fn alt(&mut self) -> Result<Node> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.fail("Groups nested too deep");
        }
        let mut arms = Vec::new();
        loop {
            let arm = self.cat()?;
            push(&mut arms, arm)?;
            if !self.eat("|") {
                break;
            }
        }
        self.nest -= 1;
        Ok(match arms.len() {
            1 => arms.remove(0),
            _ => Node::Alt(arms),
        })
    }

    fn cat(&mut self) -> Result<Node> {
        let mut out = Vec::new();
        loop {
            self.gap();
            if matches!(self.peek(), None | Some('|' | ')')) {
                break;
            }
            let Some(n) = self.atom()? else { continue };
            let n = self.repeats(n)?;
            push(&mut out, n)?;
        }
        Ok(match out.len() {
            0 => Node::Empty,
            1 => out.remove(0),
            _ => Node::Cat(out),
        })
    }

    fn number(&mut self) -> Result<Option<u32>> {
        let from = self.pos;
        while matches!(self.peek(), Some('0'..='9')) {
            self.pos += 1;
        }
        if from == self.pos {
            return Ok(None);
        }
        match self.src[from..self.pos].parse::<u32>() {
            Ok(n) if n <= i32::MAX as u32 => Ok(Some(n)),
            _ => self.fail("Illegal repetition range"),
        }
    }

    /// `n` with the repetition after it, if any; a second one is an error.
    fn repeats(&mut self, mut n: Node) -> Result<Node> {
        let mut again = false;
        loop {
            self.gap();
            if again && matches!(self.peek(), Some('*' | '+' | '?' | '{')) {
                return self.fail("Dangling meta character");
            }
            let (min, max) = match self.peek() {
                Some('*') => (0, u32::MAX),
                Some('+') => (1, u32::MAX),
                Some('?') => (0, 1),
                Some('{') => {
                    self.pos += 1;
                    let Some(a) = self.number()? else {
                        return self.fail("Illegal repetition");
                    };
                    let b = if self.eat(",") {
                        self.number()?.unwrap_or(u32::MAX)
                    } else {
                        a
                    };
                    // `}` is taken below
                    if self.peek() != Some('}') {
                        return self.fail("Unclosed counted closure");
                    }
                    if b < a {
                        return self.fail("Illegal repetition range");
                    }
                    (a, b)
                }
                _ => return Ok(n),
            };
            self.pos += 1;
            let mode = if self.eat("?") {
                Mode::Lazy
            } else if self.eat("+") {
                Mode::Possessive
            } else {
                Mode::Greedy
            };
            again = true;
            n = Node::Repeat(boxed(n)?, min, max, mode);
        }
    }

    fn set_node(&mut self, set: Set) -> Result<Node> {
        let mut set = set;
        set.shrink_to_fit();
        let Ok(k) = u16::try_from(self.sets.len()) else {
            return self.fail("Too many classes");
        };
        push(&mut self.sets, set)?;
        Ok(Node::One(Op::Set(k)))
    }

    fn one(&self, c: char) -> Node {
        Node::One(if self.f.i && c.is_ascii_alphabetic() {
            Op::CharI(c.to_ascii_lowercase())
        } else {
            Op::Char(c)
        })
    }

    /// The next atom; `None` for a flag such as `(?i)`, which is none.
    fn atom(&mut self) -> Result<Option<Node>> {
        let Some(c) = self.next() else {
            return Ok(None);
        };
        Ok(Some(match c {
            '.' => Node::One(Op::Any(self.f.s)),
            '^' => Node::Zero(if self.f.m { Op::LineStart } else { Op::Start }),
            '$' => Node::Zero(Op::End(self.f.m)),
            '(' => return self.group(),
            '[' => {
                let set = self.class()?;
                self.set_node(set)?
            }
            '\\' => self.escape()?,
            '*' | '+' | '?' => return self.fail("Dangling meta character"),
            '{' => return self.fail("Illegal repetition"),
            c => self.one(c),
        }))
    }

    fn group(&mut self) -> Result<Option<Node>> {
        let outer = self.f;
        let mut capture = None;
        let mut sub = None;
        if self.eat("?") {
            if self.eat("<=") {
                sub = Some(Kind::Behind);
            } else if self.eat("<!") {
                sub = Some(Kind::NotBehind);
            } else if self.eat("=") {
                sub = Some(Kind::Ahead);
            } else if self.eat("!") {
                sub = Some(Kind::NotAhead);
            } else if self.eat(">") {
                sub = Some(Kind::Atomic);
            } else if self.eat("<") {
                let rest = &self.src[self.pos..];
                let end = rest.find('>').unwrap_or(0);
                let name = &rest[..end];
                if !name.starts_with(|c: char| c.is_ascii_alphabetic())
                    || !name.chars().all(|c| c.is_ascii_alphanumeric())
                {
                    return self.fail("Bad group name");
                }
                if self.names.iter().any(|n| n.0 == name) {
                    return self.fail("Group name is already defined");
                }
                self.pos += end + 1;
                let k = self.new_group()?;
                push(&mut self.names, (name, k))?;
                capture = Some(k);
            } else {
                let mut on = true;
                loop {
                    match self.next() {
                        Some('-') => on = false,
                        Some('i') => self.f.i = on,
                        Some('s') => self.f.s = on,
                        Some('m') => self.f.m = on,
                        Some('x') => self.f.x = on,
                        // Unicode case and Unix lines: nothing to change here.
                        Some('u' | 'd') => {}
                        Some(':') => break,
                        // the flags hold to the end of the group around this
                        Some(')') => return Ok(None),
                        _ => return self.fail("Unknown inline modifier"),
                    }
                }
            }
        } else {
            capture = Some(self.new_group()?);
        }
        let body = self.alt()?;
        if !self.eat(")") {
            return self.fail("Unclosed group");
        }
        self.f = outer;
        Ok(Some(match (capture, sub) {
            (Some(k), _) => Node::Group(k, boxed(body)?),
            (None, Some(kind)) => Node::Sub(kind, boxed(body)?),
            (None, None) => body,
        }))
    }

    fn new_group(&mut self) -> Result<u16> {
        self.groups += 1;
        match u16::try_from(self.groups) {
            Ok(k) if k < 1000 => Ok(k),
            _ => self.fail("Too many groups"),
        }
    }

    /// The ranges of a class escape (`\d`), if `c` is one; the backslash and `c` are taken.
    fn class_escape(&mut self, c: char) -> Result<Option<Set>> {
        let r = match c.to_ascii_lowercase() {
            'd' => DIGIT,
            'w' => WORD,
            's' => SPACE,
            'h' => HORIZ,
            'v' => VERT,
            'p' => {
                let rest = &self.src[self.pos..];
                let name = match rest.strip_prefix('{').and_then(|r| r.split_once('}')) {
                    Some((n, _)) => {
                        self.pos += n.len() + 2;
                        n
                    }
                    None => return self.fail("Unclosed character family"),
                };
                match named(name) {
                    Some(r) => r,
                    None => return self.fail("Unsupported character property name"),
                }
            }
            _ => return Ok(None),
        };
        let mut set = Set::new();
        join(&mut set, r)?;
        Ok(Some(if c.is_ascii_uppercase() {
            inverse(&set)?
        } else {
            set
        }))
    }

    fn hex(&mut self, n: usize) -> Result<char> {
        let end = self.pos + n;
        let v = self
            .src
            .get(self.pos..end)
            .filter(|t| t.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|t| u32::from_str_radix(t, 16).ok())
            .and_then(char::from_u32);
        match v {
            Some(c) => {
                self.pos = end;
                Ok(c)
            }
            None => self.fail("Illegal hexadecimal or Unicode escape sequence"),
        }
    }

    /// The character of a character escape; the backslash and `c` are taken.
    fn char_escape(&mut self, c: char) -> Result<char> {
        Ok(match c {
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\u{C}',
            'a' => '\u{7}',
            'e' => '\u{1B}',
            'x' if self.eat("{") => {
                let len = self.src[self.pos..].find('}').unwrap_or(0);
                let c = self.hex(len)?;
                self.pos += 1;
                c
            }
            'x' => self.hex(2)?,
            'u' => self.hex(4)?,
            '0' => {
                let from = self.pos;
                let most = if matches!(self.peek(), Some('0'..='3')) { 3 } else { 2 };
                while self.pos - from < most && matches!(self.peek(), Some('0'..='7')) {
                    self.pos += 1;
                }
                let v = u32::from_str_radix(&self.src[from..self.pos], 8);
                match v.ok().and_then(char::from_u32) {
                    Some(c) => c,
                    None => return self.fail("Illegal octal escape sequence"),
                }
            }
            c if c.is_ascii_alphanumeric() => {
                return self.fail("Illegal/unsupported escape sequence");
            }
            c => c,
        })
    }

    /// The text of `\Q…\E`; the `\Q` is taken.
    fn quoted(&mut self) -> &'a str {
        let src: &'a str = self.src;
        let rest = &src[self.pos..];
        let text = rest.split("\\E").next().unwrap_or(rest);
        self.pos += text.len();
        self.eat("\\E");
        text
    }

    fn escape(&mut self) -> Result<Node> {
        let Some(c) = self.next() else {
            return self.fail("A backslash at the end");
        };
        if let Some(set) = self.class_escape(c)? {
            return self.set_node(set);
        }
        Ok(match c {
            'b' => Node::Zero(Op::Word(true)),
            'B' => Node::Zero(Op::Word(false)),
            'A' => Node::Zero(Op::Start),
            'z' => Node::Zero(Op::AbsEnd),
            'Z' => Node::Zero(Op::End(false)),
            'R' => {
                let mut arms = mem::with_capacity(2)?;
                let mut crlf = mem::with_capacity(2)?;
                crlf.push(Node::One(Op::Char('\r')));
                crlf.push(Node::One(Op::Char('\n')));
                arms.push(Node::Cat(crlf));
                let mut v = Set::new();
                join(&mut v, VERT)?;
                arms.push(self.set_node(v)?);
                Node::Alt(arms)
            }
            'Q' => {
                let mut out = Vec::new();
                for c in self.quoted().chars() {
                    push(&mut out, self.one(c))?;
                }
                // a repeat after `\E` is of the last character
                match out.pop() {
                    None => Node::Empty,
                    Some(last) => {
                        let last = self.repeats(last)?;
                        push(&mut out, last)?;
                        Node::Cat(out)
                    }
                }
            }
            'k' => {
                let rest = &self.src[self.pos..];
                let name = rest
                    .strip_prefix('<')
                    .and_then(|r| r.split_once('>'))
                    .map(|r| r.0);
                let found = name.and_then(|n| self.names.iter().find(|x| x.0 == n));
                match (name, found) {
                    (Some(n), Some(&(_, k))) => {
                        self.pos += n.len() + 2;
                        Node::Back(k, self.f.i)
                    }
                    _ => return self.fail("Named capturing group does not exist"),
                }
            }
            '1'..='9' => {
                let mut k = c as usize - '0' as usize;
                // more digits only while that group is there, as in Java
                while let Some(d @ '0'..='9') = self.peek() {
                    let more = k * 10 + (d as usize - '0' as usize);
                    if more > self.groups {
                        break;
                    }
                    k = more;
                    self.pos += 1;
                }
                Node::Back(k as u16, self.f.i)
            }
            c => {
                let c = self.char_escape(c)?;
                self.one(c)
            }
        })
    }

    /// A class; the `[` is taken.
    fn class(&mut self) -> Result<Set> {
        self.nest += 1;
        if self.nest > MAX_NEST {
            return self.fail("Classes nested too deep");
        }
        let not = self.eat("^");
        let mut all: Option<Set> = None;
        let mut set = Set::new();
        let mut first = true;
        loop {
            self.gap();
            if self.eat("&&") {
                let part = tidy(core::mem::take(&mut set));
                all = Some(match all {
                    None => part,
                    Some(a) => both(&a, &part)?,
                });
                first = false;
                continue;
            }
            let Some(c) = self.next() else {
                return self.fail("Unclosed character class");
            };
            let lo = match c {
                ']' if !first => break,
                '[' => {
                    let inner = self.class()?;
                    join(&mut set, &inner)?;
                    first = false;
                    continue;
                }
                '\\' => {
                    let Some(e) = self.next() else {
                        return self.fail("Unclosed character class");
                    };
                    first = false;
                    if let Some(more) = self.class_escape(e)? {
                        join(&mut set, &more)?;
                        continue;
                    }
                    if e == 'Q' {
                        for c in self.quoted().chars() {
                            self.add(&mut set, c as u32, c as u32)?;
                        }
                        continue;
                    }
                    self.char_escape(e)?
                }
                c => c,
            };
            first = false;
            let rest = &self.src[self.pos..];
            let mut hi = lo;
            if rest.starts_with('-') && !["-]", "-[", "-&&"].iter().any(|t| rest.starts_with(t)) {
                self.pos += 1;
                hi = match self.next() {
                    Some('\\') => match self.next() {
                        Some(e) => self.char_escape(e)?,
                        None => return self.fail("Unclosed character class"),
                    },
                    Some(c) => c,
                    None => return self.fail("Unclosed character class"),
                };
                if hi < lo {
                    return self.fail("Illegal character range");
                }
            }
            self.add(&mut set, lo as u32, hi as u32)?;
        }
        self.nest -= 1;
        let mut set = tidy(set);
        if let Some(a) = all {
            // `[a&&]` is `[a]`
            set = if set.is_empty() { a } else { both(&a, &set)? };
        }
        if not { inverse(&set) } else { Ok(set) }
    }

    fn add(&self, set: &mut Set, lo: u32, hi: u32) -> Result<()> {
        push(set, (lo, hi))?;
        if self.f.i {
            for (a, z, up) in [(65, 90, true), (97, 122, false)] {
                let (x, y) = (lo.max(a), hi.min(z));
                if x <= y {
                    push(set, if up { (x + 32, y + 32) } else { (x - 32, y - 32) })?;
                }
            }
        }
        Ok(())
    }
}

// ---- The program ------------------------------------------------------------------------------

struct Writer<'a> {
    src: &'a str,
    ops: Vec<Op>,
    slots: usize,
    /// Nodes written: an empty body repeated writes no word, but takes a turn each.
    turns: usize,
}

/// True if `n` can match no text.
fn may_be_empty(n: &Node) -> bool {
    match n {
        Node::One(_) => false,
        Node::Empty | Node::Zero(_) | Node::Back(..) => true,
        Node::Cat(v) => v.iter().all(may_be_empty),
        Node::Alt(v) => v.iter().any(may_be_empty),
        Node::Group(_, n) => may_be_empty(n),
        Node::Repeat(n, min, ..) => *min == 0 || may_be_empty(n),
        Node::Sub(k, n) => *k != Kind::Atomic || may_be_empty(n),
    }
}

/// A word of a `One` or a `Zero`.
fn copy(op: &Op) -> Op {
    match *op {
        Op::CharI(c) => Op::CharI(c),
        Op::Any(b) => Op::Any(b),
        Op::Set(k) => Op::Set(k),
        Op::Char(c) => Op::Char(c),
        Op::Start => Op::Start,
        Op::LineStart => Op::LineStart,
        Op::End(b) => Op::End(b),
        Op::AbsEnd => Op::AbsEnd,
        Op::Word(b) => Op::Word(b),
        _ => Op::Match,
    }
}

impl Writer<'_> {
    fn op(&mut self, op: Op) -> Result<usize> {
        if self.ops.len() >= MAX_OPS {
            return bad("Pattern too big", self.src);
        }
        push(&mut self.ops, op)?;
        Ok(self.ops.len() - 1)
    }

    fn here(&self) -> u32 {
        self.ops.len() as u32
    }

    fn slot(&mut self) -> Result<u16> {
        self.slots += 1;
        match u16::try_from(self.slots - 1) {
            Ok(s) => Ok(s),
            Err(_) => bad("Pattern too big", self.src),
        }
    }

    fn node(&mut self, n: &Node) -> Result<()> {
        self.turns += 1;
        if self.turns > 2 * MAX_OPS {
            return bad("Pattern too big", self.src);
        }
        match n {
            Node::Empty => {}
            Node::One(op) | Node::Zero(op) => {
                self.op(copy(op))?;
            }
            Node::Back(k, i) => {
                self.op(Op::Back(*k, *i))?;
            }
            Node::Cat(v) => {
                for x in v {
                    self.node(x)?;
                }
            }
            Node::Alt(v) => {
                let mut jumps = Vec::new();
                for (i, x) in v.iter().enumerate() {
                    if i + 1 == v.len() {
                        self.node(x)?;
                        break;
                    }
                    let s = self.op(Op::Split(0, 0))?;
                    self.node(x)?;
                    let j = self.op(Op::Jump(0))?;
                    push(&mut jumps, j)?;
                    self.ops[s] = Op::Split(s as u32 + 1, self.here());
                }
                let end = self.here();
                for j in jumps {
                    self.ops[j] = Op::Jump(end);
                }
            }
            Node::Group(k, n) => {
                self.op(Op::Save(2 * k))?;
                self.node(n)?;
                self.op(Op::Save(2 * k + 1))?;
            }
            Node::Sub(kind, n) => {
                let s = self.op(Op::Sub(*kind, 0))?;
                self.node(n)?;
                self.op(Op::SubEnd)?;
                self.ops[s] = Op::Sub(*kind, self.here());
            }
            Node::Repeat(n, min, max, mode) => self.repeat(n, *min, *max, *mode)?,
        }
        Ok(())
    }

    fn repeat(&mut self, n: &Node, min: u32, max: u32, mode: Mode) -> Result<()> {
        if let (Node::One(op), true) = (n, mode != Mode::Lazy) {
            self.op(Op::Many(min, max, mode == Mode::Possessive))?;
            self.op(copy(op))?;
            return Ok(());
        }
        if mode == Mode::Possessive {
            let s = self.op(Op::Sub(Kind::Atomic, 0))?;
            self.repeat(n, min, max, Mode::Greedy)?;
            self.op(Op::SubEnd)?;
            self.ops[s] = Op::Sub(Kind::Atomic, self.here());
            return Ok(());
        }
        let lazy = mode == Mode::Lazy;
        let split = |go: u32, out: u32| if lazy { Op::Split(out, go) } else { Op::Split(go, out) };
        for _ in 0..min {
            self.node(n)?;
        }
        if max == u32::MAX {
            let mark = if may_be_empty(n) { Some(self.slot()?) } else { None };
            let top = self.op(Op::Split(0, 0))?;
            if let Some(m) = mark {
                self.op(Op::Mark(m))?;
            }
            self.node(n)?;
            if let Some(m) = mark {
                self.op(Op::Moved(m))?;
            }
            self.op(Op::Jump(top as u32))?;
            self.ops[top] = split(top as u32 + 1, self.here());
            return Ok(());
        }
        let mut tops = Vec::new();
        for _ in min..max {
            let t = self.op(Op::Split(0, 0))?;
            push(&mut tops, t)?;
            self.node(n)?;
        }
        let end = self.here();
        for t in tops {
            self.ops[t] = split(t as u32 + 1, end);
        }
        Ok(())
    }
}

// ---- Matching ---------------------------------------------------------------------------------

enum Back {
    /// Go on at a word and a place.
    Try(u32, usize),
    /// Put a slot back.
    Slot(u16, usize),
    /// `Many`: the word after it, the least place, the place now.
    Less(u32, usize, usize),
}

struct Run<'r, 't, 's> {
    r: &'r Regex,
    t: &'t str,
    slots: Vec<usize>,
    stack: Vec<Back>,
    count: u32,
    step: &'s mut dyn FnMut() -> Result<()>,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn line_end(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

impl Regex {
    pub fn new(source: &str) -> Result<Regex> {
        let mut p = Parser {
            src: source,
            pos: 0,
            f: Flags::default(),
            sets: Vec::new(),
            groups: 0,
            names: Vec::new(),
            nest: 0,
        };
        let node = p.alt()?;
        if p.pos < source.len() {
            return p.fail("Unmatched closing ')'");
        }
        let groups = p.groups + 1;
        let mut w = Writer {
            src: source,
            ops: Vec::new(),
            slots: 2 * groups,
            turns: 0,
        };
        w.node(&node)?;
        w.op(Op::Match)?;
        let (mut ops, slots) = (w.ops, w.slots);
        ops.shrink_to_fit();
        mem::check(source.len())?;
        Ok(Regex {
            source: Box::from(source),
            ops,
            sets: p.sets,
            groups,
            slots,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// The number of groups, the whole match included.
    pub fn groups(&self) -> usize {
        self.groups
    }

    /// Program words: what keeping the pattern costs.
    pub(crate) fn size(&self) -> usize {
        self.ops.len()
    }

    /// The first match at or after byte `from`: the places of each group, two a group (`NONE`
    /// twice for one that took no part).
    pub fn find(
        &self,
        text: &str,
        from: usize,
        step: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<Vec<usize>>> {
        let mut run = self.run(text, step)?;
        let mut at = from;
        loop {
            run.tick()?;
            if let Some(end) = run.go(0, at, None)? {
                return run.done(at, end).map(Some);
            }
            match text[at..].chars().next() {
                Some(c) => at += c.len_utf8(),
                None => return Ok(None),
            }
        }
    }

    /// The first match.
    pub fn find_first(
        &self,
        text: &str,
        step: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<Vec<usize>>> {
        self.find(text, 0, step)
    }

    /// A match of the whole text.
    pub fn matches(
        &self,
        text: &str,
        step: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<Vec<usize>>> {
        let mut run = self.run(text, step)?;
        match run.go(0, 0, Some(text.len()))? {
            Some(end) => run.done(0, end).map(Some),
            None => Ok(None),
        }
    }

    fn run<'r, 't, 's>(
        &'r self,
        t: &'t str,
        step: &'s mut dyn FnMut() -> Result<()>,
    ) -> Result<Run<'r, 't, 's>> {
        let mut slots = mem::with_capacity(self.slots)?;
        slots.resize(self.slots, NONE);
        Ok(Run {
            r: self,
            t,
            slots,
            stack: Vec::new(),
            count: 0,
            step,
        })
    }
}

/// The text of group `k` of a match.
pub fn group<'t>(text: &'t str, m: &[usize], k: usize) -> Option<&'t str> {
    match (m.get(2 * k), m.get(2 * k + 1)) {
        (Some(&a), Some(&b)) if a != NONE && b != NONE => text.get(a..b),
        _ => None,
    }
}

impl Run<'_, '_, '_> {
    fn done(mut self, at: usize, end: usize) -> Result<Vec<usize>> {
        self.slots[0] = at;
        self.slots[1] = end;
        self.slots.truncate(2 * self.r.groups);
        Ok(self.slots)
    }

    fn tick(&mut self) -> Result<()> {
        self.count = self.count.wrapping_add(1);
        if self.count % STEP_EVERY == 0 {
            (self.step)()?;
        }
        Ok(())
    }

    fn at(&self, pos: usize) -> Option<char> {
        self.t[pos..].chars().next()
    }

    fn before(&self, pos: usize) -> Option<char> {
        self.t[..pos].chars().next_back()
    }

    /// The place after one character of the kind `op`, if the next one is.
    fn one(&self, op: &Op, pos: usize) -> Option<usize> {
        let c = self.at(pos)?;
        let yes = match op {
            Op::Char(x) => c == *x,
            Op::CharI(x) => c.to_ascii_lowercase() == *x,
            Op::Any(all) => *all || !line_end(c),
            Op::Set(k) => {
                let set = &self.r.sets[*k as usize];
                let c = c as u32;
                let i = set.partition_point(|r| r.1 < c);
                set.get(i).is_some_and(|r| r.0 <= c)
            }
            _ => false,
        };
        yes.then(|| pos + c.len_utf8())
    }

    fn zero(&self, op: &Op, pos: usize) -> bool {
        let rest = &self.t[pos..];
        // between the two halves of `\r\n`
        let halves = rest.starts_with('\n') && self.t[..pos].ends_with('\r');
        match op {
            Op::Start => pos == 0,
            Op::LineStart => {
                pos == 0 || (!rest.is_empty() && !halves && self.before(pos).is_some_and(line_end))
            }
            Op::End(many) => match self.at(pos) {
                None => true,
                Some(c) if line_end(c) && !halves => {
                    *many || rest.len() == c.len_utf8() || rest == "\r\n"
                }
                _ => false,
            },
            Op::AbsEnd => rest.is_empty(),
            Op::Word(want) => {
                let w = |c: Option<char>| c.is_some_and(is_word);
                (w(self.before(pos)) != w(self.at(pos))) == *want
            }
            _ => false,
        }
    }

    fn set(&mut self, slot: u16, to: usize) -> Result<()> {
        let old = self.slots[slot as usize];
        if old != to {
            push(&mut self.stack, Back::Slot(slot, old))?;
            self.slots[slot as usize] = to;
        }
        Ok(())
    }

    /// Back to the last choice above `base`.
    fn back(&mut self, base: usize) -> Option<(u32, usize)> {
        while self.stack.len() > base {
            match self.stack.pop()? {
                Back::Try(pc, pos) => return Some((pc, pos)),
                Back::Slot(s, old) => self.slots[s as usize] = old,
                Back::Less(pc, least, pos) => {
                    let pos = pos - self.before(pos).map_or(0, char::len_utf8);
                    if pos > least {
                        // into the room of the one just popped
                        self.stack.push(Back::Less(pc, least, pos));
                    }
                    return Some((pc, pos));
                }
            }
        }
        None
    }

    /// Run from word `pc` at `pos` until `Match` or `SubEnd`: where it ended, which is `must` if
    /// that is given. On success the stack keeps the choices made, on failure it is as it was.
    /// Recurses only for `Sub`, so as deep as the pattern's groups nest.
    fn go(&mut self, pc: usize, pos: usize, must: Option<usize>) -> Result<Option<usize>> {
        let base = self.stack.len();
        let (mut pc, mut pos) = (pc, pos);
        let r = self.r;
        loop {
            self.tick()?;
            let next = match &r.ops[pc] {
                op @ (Op::Char(_) | Op::CharI(_) | Op::Any(_) | Op::Set(_)) => {
                    self.one(op, pos).map(|p| (pc + 1, p))
                }
                op @ (Op::Start | Op::LineStart | Op::End(_) | Op::AbsEnd | Op::Word(_)) => {
                    self.zero(op, pos).then_some((pc + 1, pos))
                }
                Op::Save(s) | Op::Mark(s) => {
                    self.set(*s, pos)?;
                    Some((pc + 1, pos))
                }
                // an empty turn ends the loop: on past its `Jump`
                Op::Moved(s) if self.slots[*s as usize] == pos => Some((pc + 2, pos)),
                Op::Moved(_) => Some((pc + 1, pos)),
                Op::Back(k, fold) => {
                    let text = group(self.t, &self.slots, *k as usize);
                    let here = self.t.as_bytes()[pos..].get(..text.map_or(0, str::len));
                    match (text, here) {
                        (Some(a), Some(b))
                            if a.as_bytes() == b
                                || (*fold && a.as_bytes().eq_ignore_ascii_case(b)) =>
                        {
                            Some((pc + 1, pos + a.len()))
                        }
                        _ => None,
                    }
                }
                Op::Jump(to) => Some((*to as usize, pos)),
                Op::Split(a, b) => {
                    push(&mut self.stack, Back::Try(*b, pos))?;
                    Some((*a as usize, pos))
                }
                Op::Many(min, max, keep) => {
                    let op = &r.ops[pc + 1];
                    let (mut n, mut p, mut least) = (0u32, pos, pos);
                    while n < *max {
                        let Some(q) = self.one(op, p) else { break };
                        p = q;
                        n += 1;
                        if n == *min {
                            least = p;
                        }
                        self.tick()?;
                    }
                    if n < *min {
                        None
                    } else {
                        if !*keep && p > least {
                            push(&mut self.stack, Back::Less(pc as u32 + 2, least, p))?;
                        }
                        Some((pc + 2, p))
                    }
                }
                Op::Sub(kind, to) => {
                    let mark = self.stack.len();
                    let end = match kind {
                        Kind::Behind | Kind::NotBehind => {
                            let mut from = pos;
                            loop {
                                let e = self.go(pc + 1, from, Some(pos))?;
                                if e.is_some() || from == 0 {
                                    break e;
                                }
                                from -= self.before(from).map_or(1, char::len_utf8);
                            }
                        }
                        _ => self.go(pc + 1, pos, None)?,
                    };
                    let to = *to as usize;
                    match (kind, end) {
                        (Kind::NotAhead | Kind::NotBehind, None) => Some((to, pos)),
                        (_, None) => None,
                        (Kind::NotAhead | Kind::NotBehind, Some(_)) => {
                            while self.back(mark).is_some() {}
                            None
                        }
                        (kind, Some(end)) => {
                            // its choices are made; what it saved can still be put back
                            let mut k = mark;
                            for i in mark..self.stack.len() {
                                if matches!(self.stack[i], Back::Slot(..)) {
                                    self.stack.swap(k, i);
                                    k += 1;
                                }
                            }
                            self.stack.truncate(k);
                            Some((to, if *kind == Kind::Atomic { end } else { pos }))
                        }
                    }
                }
                Op::SubEnd | Op::Match => match must {
                    Some(m) if m != pos => None,
                    _ => return Ok(Some(pos)),
                },
            };
            match next {
                Some((a, b)) => (pc, pos) = (a, b),
                None => match self.back(base) {
                    Some((a, b)) => (pc, pos) = (a as usize, b),
                    None => return Ok(None),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn find(p: &str, t: &str) -> Option<Vec<Option<String>>> {
        let r = Regex::new(p).unwrap();
        let m = r.find(t, 0, &mut || Ok(())).unwrap()?;
        Some((0..r.groups()).map(|k| group(t, &m, k).map(str::to_string)).collect())
    }

    #[test]
    fn a_sub_puts_back_what_it_saved() {
        assert_eq!(find("(?:(?>(a))b|ac)", "ac"), Some(vec![Some("ac".into()), None]));
        assert_eq!(find("(?=(a+))a*b\\1", "baaabac").unwrap()[0].as_deref(), Some("aba"));
        assert_eq!(find("(?!(a)b)a", "ac"), Some(vec![Some("a".into()), None]));
    }

    #[test]
    fn a_stuck_pattern_can_be_stopped() {
        let r = Regex::new("(a|aa)+$").unwrap();
        let text = "a".repeat(60) + "b";
        let mut n = 0;
        let out = r.matches(&text, &mut || {
            n += 1;
            if n > 1000 { Err(Error::Eval("cancelled".into())) } else { Ok(()) }
        });
        assert!(out.is_err());
    }

    #[test]
    fn big_and_deep_patterns_are_refused() {
        let deep = "(".repeat(60) + &")".repeat(60);
        let many = "a".to_string() + &"??".repeat(60);
        for p in ["((a{99}){99}){99}", &deep, &"[".repeat(60), &many, "(?:){2000000000}", "(?:(?:a?){90}){90}"] {
            assert!(Regex::new(p).is_err(), "{p}");
        }
    }
}
