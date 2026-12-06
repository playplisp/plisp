//! Owned by lane A. The reader: text -> exactly one `Form`. CONTRACTS §1, §11.2, §14.1 and, for
//! the batch 1 literals (strings, keywords, qualified symbols, maps, sets, quote, comments),
//! §17.2 (CLJ1-T2). Never panics on any `&str`.
use crate::{Error, Form, Result, Slice, Text, mem};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use num_bigint::BigInt;

/// A read error from `parts`, built into a buffer reserved through `mem` (CONTRACTS §18.5): a
/// refusal is `OutOfMemory` instead of an aborting `format!`.
/// True when the next item of the list `items` names a var: the name of `def`, `defonce`, `defn`
/// or `defn-`, or any argument of `declare`.
fn names_at(items: &[Form]) -> bool {
    match items.first() {
        Some(Form::Symbol(h)) if matches!(&**h, "def" | "defonce" | "defn" | "defn-") => {
            items.len() == 1
        }
        Some(Form::Symbol(h)) if h == "declare" => true,
        _ => false,
    }
}

/// True when the next item of the list `items` is a parameter vector: `(fn name? …)`,
/// `(defn name doc? attr-map? …)` and the like, with only a name, docstring or map so far.
fn params_at(items: &[Form]) -> bool {
    match items.split_first() {
        Some((Form::Symbol(h), rest))
            if matches!(
                &**h,
                "fn" | "fn*" | "clojure.core/fn" | "defn" | "defn-" | "defmacro"
            ) =>
        {
            rest.iter()
                .all(|f| matches!(f, Form::Symbol(_) | Form::Str(_) | Form::Map(_)))
        }
        _ => false,
    }
}

/// `^meta target` (CADR-0167 Decision 5): on a vector, map or set literal, or a `(fn …)` form,
/// with a keyword or map as the metadata, it reads as `(clojure.core/with-meta target {…})`;
/// anywhere else (a type hint on a symbol, `^String [x]` on an arity) the metadata is dropped.
#[inline(never)]
fn keep_meta(target: Form, meta: Form) -> Result<Form> {
    let keep = match &target {
        Form::Vector(_) | Form::Map(_) | Form::Set(_) => true,
        Form::List(items) => matches!(
            items.first(),
            Some(Form::Symbol(s)) if matches!(&**s, "fn" | "fn*" | "clojure.core/fn")
        ),
        _ => false,
    };
    let meta = match meta {
        Form::Map(m) if keep => Form::Map(m),
        Form::Keyword(k) if keep => {
            let mut e = mem::with_capacity(1)?;
            e.push((Form::Keyword(k), Form::Bool(true)));
            Form::Map(Slice::from(e))
        }
        _ => return Ok(target),
    };
    let mut items = mem::with_capacity(3)?;
    items.push(Form::Symbol(Text::from_static("clojure.core/with-meta")));
    items.push(target);
    items.push(meta);
    Ok(Form::List(Slice::from(items)))
}

pub(crate) fn read_err(parts: &[&str]) -> Error {
    let n: usize = parts.iter().map(|p| p.len()).sum();
    let mut s = String::new();
    if mem::reserve_str(&mut s, n).is_err() {
        return Error::OutOfMemory;
    }
    for p in parts {
        s.push_str(p);
    }
    Error::Read(s)
}

/// `s` as an owned `String`, through the helpers.
fn own(s: &str) -> Result<String> {
    let mut o = String::new();
    mem::reserve_str(&mut o, s.len())?;
    o.push_str(s);
    Ok(o)
}

/// Maximum nesting depth of lists, vectors, maps, sets, `@` and `'`; deeper input is a read
/// error (keeps the stack bounded).
const MAX_DEPTH: usize = 256;

fn is_sep(c: char) -> bool {
    c.is_ascii_whitespace() || c == ','
}

/// Ends a token. `"` starts a string and `;` a comment, so both split tokens as in Clojure
/// (`a"b"` is the symbol `a` then the string `"b"`).
fn is_delim(c: char) -> bool {
    is_sep(c) || matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | '@' | '"' | ';' | '^' | '`' | '~')
}

/// `&` is a symbol character, as in Clojure (CLJ1-CF1 item 6): `&` alone is the variadic marker
/// of a parameter vector (`(fn [x & xs] …)`), and it may start or sit inside a name (`&env`,
/// `a&b`, `:&`), as `bb tools/oracle.bb` reads them.
fn is_symbol_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "+-*?!<>=_.'/%&".contains(c)
}

struct Reader<'a> {
    src: &'a str,
    pos: usize,
    /// Inside a `#(...)` body: a nested one is an error, as in Clojure.
    in_fn: bool,
    /// Forms a reader conditional chose, last first; the next `form` call takes the last one.
    pending: Vec<Form>,
    /// The line of `line_at`, a place at or before `pos`.
    line: u32,
    line_at: usize,
    /// Set while a name of `def`, `defonce`, `defn`, `defn-` or `declare` is read: its metadata
    /// is kept for the var (CADR-0166, CADR-0167).
    def_name: bool,
    /// The metadata forms that name carried, as written.
    metas: Vec<Form>,
    /// Set while an even item of a vector, or a `fn`/`defn` parameter vector, is read: a binding
    /// pattern or a parameter list, so `^meta` on it is dropped, not kept as `with-meta`.
    no_meta: bool,
    /// How many quotes the reader is inside: a quoted literal keeps no metadata.
    quoting: usize,
    /// The namespace `::k` resolves in (CADR-0170): the caller's, then the last `(ns X …)` or
    /// `(in-ns 'X)` read.
    ns: Text,
}

impl<'a> Reader<'a> {
    /// The line of `pos`. Places only move on, so the whole text is counted once.
    fn line(&mut self) -> u32 {
        let passed = &self.src.as_bytes()[self.line_at..self.pos];
        self.line += passed.iter().filter(|b| **b == b'\n').count() as u32;
        self.line_at = self.pos;
        if self.line < NO_LINES { self.line } else { 0 }
    }

    fn peek(&self) -> Option<char> {
        self.src.get(self.pos..).and_then(|s| s.chars().next())
    }

    /// Skip separators and `;` comments (to the end of the line).
    fn skip_sep(&mut self) {
        while let Some(c) = self.peek() {
            if is_sep(c) {
                self.pos += c.len_utf8();
            } else if c == ';' {
                let rest = &self.src[self.pos..];
                self.pos += rest.find('\n').map_or(rest.len(), |i| i + 1);
            } else {
                break;
            }
        }
    }

    /// Skip separators, comments and `#_ form` (the form is read and dropped; `#_` stacks), and
    /// read reader conditionals (CADR-0082): `#?(…)` puts its chosen form in `pending`, or reads
    /// as nothing; `#?@(…)` puts each item of its chosen list or vector there, only where
    /// `splice_ok` (inside a collection). Returns at once while `pending` holds a form: the next
    /// `form` call takes it.
    fn skip_gap(&mut self, depth: usize, splice_ok: bool) -> Result<()> {
        loop {
            self.skip_sep();
            if !self.pending.is_empty() {
                return Ok(());
            }
            let rest = &self.src[self.pos..];
            let discard = rest.starts_with("#_");
            let cond = rest.starts_with("#?");
            if !discard && !cond {
                return Ok(());
            }
            if depth >= MAX_DEPTH {
                return Err(read_err(&["nesting too deep"]));
            }
            if discard {
                self.pos += 2;
                self.form(depth + 1)?;
                continue;
            }
            let splice = rest.starts_with("#?@");
            self.pos += if splice { 3 } else { 2 };
            if splice && !splice_ok {
                return Err(read_err(&[
                    "#?@ splices only inside a list, vector, map or set",
                ]));
            }
            let Some(f) = self.conditional(depth)? else {
                continue;
            };
            if !splice {
                mem::reserve(&mut self.pending, 1)?;
                self.pending.push(f);
                continue;
            }
            match f {
                Form::List(v) | Form::Vector(v) => {
                    mem::reserve(&mut self.pending, v.len())?;
                    self.pending.extend(v.into_iter().rev());
                }
                _ => return Err(read_err(&["#?@ needs a list or a vector"])),
            }
        }
    }

    /// After `#?` or `#?@`: the list `(:feature form …)`, and the form of its first pair whose
    /// feature is `:plisp` or `:default` (pairs are tried in order, as in Clojure), or `None`.
    /// Every other branch is only skimmed (`skim`), as Clojure reads it in suppress mode, so a
    /// `:clj` or `:cljs` branch may hold syntax p'lisp does not read (`\a`, `#js {}`, `` ` ``).
    fn conditional(&mut self, depth: usize) -> Result<Option<Form>> {
        self.skip_sep();
        if self.peek() != Some('(') {
            return Err(read_err(&["a reader conditional is #?( … ) or #?@( … )"]));
        }
        self.pos += 1;
        let mut chosen = None;
        loop {
            self.skip_sep();
            match self.peek() {
                None => return Err(read_err(&["EOF while reading reader conditional"])),
                Some(')') => {
                    self.pos += 1;
                    return Ok(chosen);
                }
                Some(_) => {}
            }
            let Form::Keyword(k) = self.form(depth + 1)? else {
                return Err(read_err(&[
                    "a reader conditional feature must be a keyword",
                ]));
            };
            self.skip_sep();
            if matches!(self.peek(), Some(')') | None) {
                return Err(read_err(&[
                    "a reader conditional needs pairs of a feature and a form",
                ]));
            }
            if chosen.is_none() && (k == "plisp" || k == "default") {
                chosen = Some(self.form(depth + 1)?);
            } else {
                self.skim(depth + 1)?;
            }
        }
    }

    /// Pass over one form without building it (Clojure's suppress mode, for the branches of a
    /// reader conditional that p'lisp does not take). It knows delimiters, strings, comments,
    /// character literals and prefix macros, and nothing of what the tokens mean.
    fn skim(&mut self, depth: usize) -> Result<()> {
        if depth >= MAX_DEPTH {
            return Err(read_err(&["nesting too deep"]));
        }
        self.skip_sep();
        let Some(c) = self.peek() else {
            return Err(read_err(&["EOF while reading reader conditional"]));
        };
        self.pos += c.len_utf8();
        match c {
            '(' | '[' | '{' => {
                let close = match c {
                    '(' => ')',
                    '[' => ']',
                    _ => '}',
                };
                loop {
                    self.skip_sep();
                    match self.peek() {
                        None => return Err(read_err(&["EOF while reading reader conditional"])),
                        Some(x) if x == close => {
                            self.pos += 1;
                            return Ok(());
                        }
                        Some(x @ (')' | ']' | '}')) => return Err(unmatched(x)),
                        Some(_) => self.skim(depth + 1)?,
                    }
                }
            }
            ')' | ']' | '}' => Err(unmatched(c)),
            '"' => self.skim_string(),
            '\\' => {
                // One character, then any that could be its name. Another dialect's literal is skipped
                // unread.
                match self.peek() {
                    None => return Err(read_err(&["EOF while reading character"])),
                    Some(x) => self.pos += x.len_utf8(),
                }
                while let Some(x) = self.peek().filter(|x| !ends_char(*x)) {
                    self.pos += x.len_utf8();
                }
                Ok(())
            }
            '\'' | '`' | '@' => self.skim(depth + 1),
            '~' => {
                if self.peek() == Some('@') {
                    self.pos += 1;
                }
                self.skim(depth + 1)
            }
            '^' => {
                self.skim(depth + 1)?;
                self.skim(depth + 1)
            }
            '#' => match self.peek() {
                Some('(' | '{') => self.skim(depth + 1),
                Some('"') => {
                    self.pos += 1;
                    self.skim_string()
                }
                Some('_') => {
                    self.pos += 1;
                    self.skim(depth + 1)?;
                    self.skim(depth + 1)
                }
                Some('\'' | '=') => {
                    self.pos += 1;
                    self.skim(depth + 1)
                }
                Some('?') => {
                    self.pos += 1;
                    if self.peek() == Some('@') {
                        self.pos += 1;
                    }
                    self.skim(depth + 1)
                }
                Some('#') => {
                    // `##Inf`, `##NaN`.
                    self.pos += 1;
                    self.skim_token();
                    Ok(())
                }
                Some(x) if !is_delim(x) => {
                    // A tagged literal: `#js {…}`, `#inst "…"`.
                    self.skim_token();
                    self.skim(depth + 1)
                }
                _ => Err(read_err(&["unsupported dispatch macro: #"])),
            },
            _ => {
                self.skim_token();
                Ok(())
            }
        }
    }

    /// The rest of a string after its opening `"`, escapes included.
    fn skim_string(&mut self) -> Result<()> {
        let rest = &self.src[self.pos..];
        let mut escaped = false;
        for (i, ch) in rest.char_indices() {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                self.pos += i + 1;
                return Ok(());
            }
        }
        Err(read_err(&["EOF while reading string"]))
    }

    /// Token characters up to the next delimiter.
    fn skim_token(&mut self) {
        while let Some(c) = self.peek() {
            if is_delim(c) {
                break;
            }
            self.pos += c.len_utf8();
        }
    }

    /// The forms up to `close`, after the opening delimiter (already consumed). `what` names the
    /// collection in the EOF error.
    fn items(&mut self, depth: usize, close: char, what: &str) -> Result<Vec<Form>> {
        if depth >= MAX_DEPTH {
            return Err(read_err(&["nesting too deep"]));
        }
        let mut items = Vec::new();
        // The names that carried metadata in `(def …)`, `(defn …)`, `(declare …)` …: each name,
        // then a vector of its metadata forms.
        let mut named: Vec<Form> = Vec::new();
        loop {
            self.skip_gap(depth, true)?;
            if !self.pending.is_empty() {
                mem::reserve(&mut items, 1)?;
                items.push(self.form(depth + 1)?);
                continue;
            }
            match self.peek() {
                None => return Err(read_err(&["EOF while reading ", what])),
                Some(c) if c == close => {
                    self.pos += 1;
                    if named.is_empty() {
                        return Ok(items);
                    }
                    // The wrapper nests the list one level deeper.
                    if depth + 1 >= MAX_DEPTH {
                        return Err(read_err(&["nesting too deep"]));
                    }
                    // `(" dynamic" [name [meta…] …] (def …))` (CADR-0166, CADR-0167).
                    let mut out = mem::with_capacity(3)?;
                    out.push(Form::Symbol(Text::from_static(" dynamic")));
                    out.push(Form::Vector(Slice::try_from_vec(named)?));
                    out.push(Form::List(Slice::try_from_vec(items)?));
                    return Ok(out);
                }
                Some(c @ (')' | ']' | '}')) => return Err(unmatched(c)),
                Some(_) => {
                    mem::reserve(&mut items, 1)?;
                    let meta = self.peek() == Some('^');
                    let name = close == ')' && meta && self.quoting == 0 && names_at(&items);
                    self.def_name = name;
                    // A vector's even items are where binding patterns sit (`let`, `loop`,
                    // `binding`, the first parameter).
                    self.no_meta = meta
                        && ((close == ']' && items.len() % 2 == 0)
                            || (close == ')' && params_at(&items)));
                    let f = self.form(depth + 1);
                    self.def_name = false;
                    self.no_meta = false;
                    items.push(f?);
                    if name && !self.metas.is_empty() {
                        let metas = core::mem::take(&mut self.metas);
                        mem::reserve(&mut named, 2)?;
                        named.push(items[items.len() - 1].clone());
                        named.push(Form::Vector(Slice::try_from_vec(metas)?));
                    }
                }
            }
        }
    }

    /// `(head inner)` for the reader macros `@x`, `'x` and `#'x`.
    fn wrap(&mut self, depth: usize, head: &str) -> Result<Form> {
        if depth >= MAX_DEPTH {
            return Err(read_err(&["nesting too deep"]));
        }
        let line = self.line();
        self.pos += 1;
        // Inside a quote a literal stays data: its metadata is dropped (DIVERGENCES 132).
        let quoting = head == "quote";
        self.quoting += usize::from(quoting);
        let inner = self.form(depth + 1);
        self.quoting -= usize::from(quoting);
        let inner = inner?;
        let mut items = mem::with_capacity(2)?;
        items.push(Form::Symbol((own(head)?).into()));
        items.push(inner);
        Ok(Form::List(Slice::from(items).at_line(line)))
    }

    /// `` `form ``: read the form, then rewrite it into the calls that build it (CADR-0171).
    #[inline(never)]
    fn syntax_quote(&mut self, depth: usize) -> Result<Form> {
        if depth + 1 >= MAX_DEPTH {
            return Err(read_err(&["nesting too deep"]));
        }
        self.pos += 1;
        let inner = self.form(depth + 1)?;
        crate::syntax_quote::expand(&inner, &self.ns)
    }

    /// `~x` is `(clojure.core/unquote x)`, `~@x` is `(clojure.core/unquote-splicing x)`.
    #[inline(never)]
    fn unquote(&mut self, depth: usize) -> Result<Form> {
        if self.src[self.pos + 1..].starts_with('@') {
            self.pos += 1;
            self.wrap(depth, "clojure.core/unquote-splicing")
        } else {
            self.wrap(depth, "clojure.core/unquote")
        }
    }

    /// A character literal; `self.pos` is at the backslash. The character after it counts even if it
    /// is a delimiter (`\(`, `\;`).
    fn character(&mut self) -> Result<Form> {
        self.pos += 1;
        let start = self.pos;
        match self.peek() {
            None => return Err(read_err(&["EOF while reading character"])),
            Some(c) => self.pos += c.len_utf8(),
        }
        while let Some(c) = self.peek().filter(|c| !ends_char(*c)) {
            self.pos += c.len_utf8();
        }
        let t = &self.src[start..self.pos];
        match char_named(t) {
            Some(c) => Ok(Form::Char(c)),
            None => Err(read_err(&["Unsupported character: ", t])),
        }
    }

    /// A string literal; `self.pos` is at the opening `"`. Escapes `\"`, `\\`, `\n`, `\t` only;
    /// a raw newline is kept.
    fn string(&mut self) -> Result<Form> {
        self.pos += 1;
        let mut s = String::new();
        loop {
            let rest = &self.src[self.pos..];
            let Some(i) = rest.find(|c: char| c == '"' || c == '\\') else {
                return Err(read_err(&["EOF while reading string"]));
            };
            mem::reserve_str(&mut s, i)?;
            s.push_str(&rest[..i]);
            let quote = rest.as_bytes()[i] == b'"';
            self.pos += i + 1;
            if quote {
                return Ok(Form::Str(Text::try_from_string(s)?));
            }
            let c = match self.peek() {
                None => return Err(read_err(&["EOF while reading string"])),
                Some('"') => '"',
                Some('\\') => '\\',
                Some('n') => '\n',
                Some('t') => '\t',
                Some(other) => {
                    let mut b = [0u8; 4];
                    return Err(read_err(&[
                        "unsupported escape character: \\",
                        other.encode_utf8(&mut b),
                    ]));
                }
            };
            self.pos += 1;
            mem::reserve_str(&mut s, 1)?;
            s.push(c);
        }
    }

    /// `#"…"` as `(clojure.core/re-pattern "…")`; `self.pos` is at the quote. A backslash and the
    /// character after it stay as they are. The pattern is compiled here for its errors.
    fn regex(&mut self) -> Result<Form> {
        let line = self.line();
        self.pos += 1;
        let from = self.pos;
        loop {
            let rest = &self.src[self.pos..];
            let Some(i) = rest.find(['"', '\\']) else {
                return Err(read_err(&["EOF while reading regex"]));
            };
            self.pos += i + 1;
            if rest.as_bytes()[i] == b'"' {
                break;
            }
            self.pos += self.peek().map_or(0, char::len_utf8);
        }
        let text = &self.src[from..self.pos - 1];
        if let Err(e) = crate::regex::Regex::new(text) {
            return Err(match e {
                Error::Eval(m) => Error::Read(m),
                e => e,
            });
        }
        let mut items = mem::with_capacity(2)?;
        items.push(Form::Symbol(Text::from_static("clojure.core/re-pattern")));
        items.push(Form::Str(Text::try_from_string(own(text)?)?));
        Ok(Form::List(Slice::from(items).at_line(line)))
    }

    /// `^meta form`: kept on a literal (`keep_meta`), else read and dropped. Out of line, so
    /// `form`'s frame stays as it was for the forms without metadata.
    #[inline(never)]
    fn meta_form(&mut self, depth: usize) -> Result<Form> {
        if depth >= MAX_DEPTH {
            return Err(read_err(&["nesting too deep"]));
        }
        self.pos += 1;
        let name = core::mem::take(&mut self.def_name);
        let plain = core::mem::take(&mut self.no_meta) || self.quoting > 0;
        let meta = self.form(depth + 1)?;
        // `^:private ^:dynamic x`: the inner metadata is on the name too.
        self.def_name = name;
        let target = self.form(depth + 1);
        self.def_name = false;
        let target = target?;
        if name && matches!(target, Form::Symbol(_)) {
            mem::reserve(&mut self.metas, 1)?;
            self.metas.push(meta);
            return Ok(target);
        }
        if plain {
            return Ok(target);
        }
        keep_meta(target, meta)
    }

    fn form(&mut self, depth: usize) -> Result<Form> {
        self.skip_gap(depth, false)?;
        if let Some(f) = self.pending.pop() {
            return Ok(f);
        }
        match self.peek() {
            Some('^') => self.meta_form(depth),
            None => Err(read_err(&["unexpected end of input"])),
            Some(c @ (')' | ']' | '}')) => Err(unmatched(c)),
            Some('(') => {
                let line = self.line();
                self.pos += 1;
                let items = Slice::try_from_vec(self.items(depth, ')', "list")?)?;
                // Top level only: a file read as `(do …)` has its forms at depth 1.
                if self.quoting == 0 && depth <= 1 {
                    self.follow_ns(&items);
                }
                Ok(Form::List(items.at_line(line)))
            }
            Some('[') => {
                self.pos += 1;
                Ok(Form::Vector(Slice::try_from_vec(
                    self.items(depth, ']', "vector")?,
                )?))
            }
            Some('{') => {
                self.pos += 1;
                map(self.items(depth, '}', "map")?)
            }
            Some('#') => {
                self.pos += 1;
                match self.peek() {
                    Some('{') => {
                        self.pos += 1;
                        set(self.items(depth, '}', "set")?)
                    }
                    Some('(') => {
                        if self.in_fn {
                            return Err(read_err(&["nested #()s are not allowed"]));
                        }
                        // The `(fn* …)` around the body is one more level.
                        if depth + 1 >= MAX_DEPTH {
                            return Err(read_err(&["nesting too deep"]));
                        }
                        let line = self.line();
                        self.pos += 1;
                        self.in_fn = true;
                        let body = self.items(depth, ')', "#()");
                        self.in_fn = false;
                        anon_fn(body?, line)
                    }
                    Some('"') => {
                        if depth + 1 >= MAX_DEPTH {
                            return Err(read_err(&["nesting too deep"]));
                        }
                        self.regex()
                    }
                    // `#'x` is `(var x)`.
                    Some('\'') => self.wrap(depth, "var"),
                    // `#:a{:x 1}` is `{:a/x 1}`: what the REPL prints (`*print-namespace-maps*`).
                    Some(':') => {
                        self.pos += 1;
                        let start = self.pos;
                        self.skim_token();
                        let ns = &self.src[start..self.pos];
                        if ns.is_empty() || ns.starts_with(':') || self.peek() != Some('{') {
                            return Err(read_err(&["Namespaced map must specify a namespace"]));
                        }
                        self.pos += 1;
                        ns_map(ns, self.items(depth, '}', "map")?)
                    }
                    // `##Inf`, `##-Inf`, `##NaN`: the symbolic doubles (CADR-0237 §6).
                    Some('#') => {
                        self.pos += 1;
                        let start = self.pos;
                        self.skim_token();
                        let d = match &self.src[start..self.pos] {
                            "Inf" => f64::INFINITY,
                            "-Inf" => f64::NEG_INFINITY,
                            "NaN" => f64::NAN,
                            other => return Err(read_err(&["Unknown symbolic value: ", other])),
                        };
                        Ok(Form::Double(d.to_bits()))
                    }
                    None => Err(read_err(&["EOF while reading dispatch macro"])),
                    Some(c) => {
                        let mut b = [0u8; 4];
                        Err(read_err(&[
                            "unsupported dispatch macro: #",
                            c.encode_utf8(&mut b),
                        ]))
                    }
                }
            }
            Some('@') => self.wrap(depth, "deref"),
            Some('\'') => self.wrap(depth, "quote"),
            Some('`') => self.syntax_quote(depth),
            Some('~') => self.unquote(depth),
            Some('"') => self.string(),
            Some('\\') => self.character(),
            Some(_) => {
                let start = self.pos;
                while let Some(c) = self.peek() {
                    if is_delim(c) {
                        break;
                    }
                    self.pos += c.len_utf8();
                }
                let tok = &self.src[start..self.pos];
                if tok.starts_with("::") {
                    return self.auto_keyword(tok);
                }
                token(tok)
            }
        }
    }

    /// `::k`: the keyword `k` in the namespace being read (CADR-0170). `::alias/k` needs the
    /// aliases of a namespace, which the reader does not have: a read error (DIVERGENCES 133).
    #[inline(never)]
    fn auto_keyword(&self, tok: &str) -> Result<Form> {
        let name = &tok[2..];
        if name.contains('/') {
            return Err(read_err(&["::alias/name keywords are not supported: ", tok]));
        }
        if !qualified_name(name, true) {
            return Err(read_err(&["invalid token: ", tok]));
        }
        let mut full = own(&self.ns)?;
        mem::reserve_str(&mut full, name.len() + 1)?;
        full.push('/');
        full.push_str(name);
        Ok(Form::Keyword(full.into()))
    }

    /// After `(ns X …)` or `(in-ns 'X)`, `::k` resolves in `X`.
    #[inline(never)]
    fn follow_ns(&mut self, items: &[Form]) {
        match items {
            [Form::Symbol(h), Form::Symbol(x), ..] if &**h == "ns" => self.ns = x.clone(),
            [Form::Symbol(h), Form::List(q)] if &**h == "in-ns" => {
                if let [Form::Symbol(qh), Form::Symbol(x)] = &q[..]
                    && &**qh == "quote"
                {
                    self.ns = x.clone();
                }
            }
            _ => {}
        }
    }
}

/// True when two of `items` are equal as `Form`s (the literal duplicate rule of §17.2).
fn has_duplicate<'f>(items: impl Iterator<Item = &'f Form> + Clone) -> bool {
    items
        .clone()
        .enumerate()
        .any(|(i, a)| items.clone().take(i).any(|b| a == b))
}

/// `#:ns{k v …}`: each keyword or symbol key with no namespace gets `ns`, and one with the
/// namespace `_` loses it, as Clojure's reader.
fn ns_map(ns: &str, mut items: Vec<Form>) -> Result<Form> {
    for k in items.iter_mut().step_by(2) {
        let (Form::Keyword(t) | Form::Symbol(t)) = &*k else { continue };
        let name = match crate::value::split_ns(t) {
            (None, n) => {
                let mut q = String::new();
                mem::reserve_str(&mut q, ns.len() + 1 + n.len())?;
                q.push_str(ns);
                q.push('/');
                q.push_str(n);
                q
            }
            (Some("_"), n) => {
                let mut q = String::new();
                mem::reserve_str(&mut q, n.len())?;
                q.push_str(n);
                q
            }
            _ => continue,
        };
        let t = Text::try_from_string(name)?;
        *k = match k {
            Form::Keyword(_) => Form::Keyword(t),
            _ => Form::Symbol(t),
        };
    }
    map(items)
}

/// `{k v …}`: an even number of forms, keys unique as `Form`s.
fn map(items: Vec<Form>) -> Result<Form> {
    if items.len() % 2 != 0 {
        return Err(read_err(&[
            "map literal must contain an even number of forms",
        ]));
    }
    if has_duplicate(items.iter().step_by(2)) {
        return Err(read_err(&["duplicate key in map literal"]));
    }
    let mut entries = mem::with_capacity(items.len() / 2)?;
    let mut it = items.into_iter();
    while let (Some(k), Some(v)) = (it.next(), it.next()) {
        entries.push((k, v));
    }
    Ok(Form::Map(entries.into()))
}

/// `#{…}`: items unique as `Form`s.
fn set(items: Vec<Form>) -> Result<Form> {
    if has_duplicate(items.iter()) {
        return Err(read_err(&["duplicate item in set literal"]));
    }
    Ok(Form::Set(Slice::try_from_vec(items)?))
}

/// The argument a `#()` symbol names: `%` and `%1` are 1, `%N` is N (1 to 99), `%&` is the rest
/// (0). `None`: not an argument symbol. Any other `%…` symbol is an error, as in Clojure.
fn percent_arg(s: &str) -> Result<Option<usize>> {
    let Some(n) = s.strip_prefix('%') else {
        return Ok(None);
    };
    match n {
        "" => Ok(Some(1)),
        "&" => Ok(Some(0)),
        _ if all_digits(n.as_bytes()) && !n.starts_with('0') && n.len() <= 2 => Ok(n.parse().ok()),
        _ => Err(read_err(&["arg literal must be %, %& or %1 to %99"])),
    }
}

/// Rename `%` to `%1` in `f`, and record in `max`/`rest` the highest `%N` and whether `%&`
/// appears. A set or map whose items become equal by the rename is an error, as in Clojure.
/// `%`s inside a `#_` form are not counted (Clojure counts them).
fn percent_walk(f: &mut Form, max: &mut usize, rest: &mut bool) -> Result<()> {
    match f {
        Form::Symbol(s) => match percent_arg(s)? {
            Some(0) => *rest = true,
            Some(n) => {
                *max = (*max).max(n);
                if s == "%" {
                    *s = (own("%1")?).into();
                }
            }
            None => {}
        },
        Form::List(v) | Form::Vector(v) => {
            for x in v.iter_mut() {
                percent_walk(x, max, rest)?;
            }
        }
        Form::Set(v) => {
            for x in v.iter_mut() {
                percent_walk(x, max, rest)?;
            }
            if has_duplicate(v.iter()) {
                return Err(read_err(&["duplicate item in set literal"]));
            }
        }
        Form::Map(kv) => {
            for (k, v) in kv.iter_mut() {
                percent_walk(k, max, rest)?;
                percent_walk(v, max, rest)?;
            }
            if has_duplicate(kv.iter().map(|(k, _)| k)) {
                return Err(read_err(&["duplicate key in map literal"]));
            }
        }
        _ => {}
    }
    Ok(())
}

/// `#(body ...)` as `(fn* [%1 ... %N & %&] (body ...))`, N the highest `%N` used.
fn anon_fn(items: Vec<Form>, line: u32) -> Result<Form> {
    let mut body = Form::List(Slice::from(items).at_line(line));
    let (mut max, mut rest) = (0, false);
    percent_walk(&mut body, &mut max, &mut rest)?;
    let mut params = mem::with_capacity(max + 2)?;
    for i in 1..=max {
        let mut b = itoa_buf();
        params.push(Form::Symbol((own(percent_name(i, &mut b))?).into()));
    }
    if rest {
        params.push(Form::Symbol((own("&")?).into()));
        params.push(Form::Symbol((own("%&")?).into()));
    }
    let mut out = mem::with_capacity(3)?;
    out.push(Form::Symbol((own("fn*")?).into()));
    out.push(Form::Vector(params.into()));
    out.push(body);
    Ok(Form::List(Slice::from(out).at_line(line)))
}

fn itoa_buf() -> [u8; 3] {
    [b'%', 0, 0]
}

/// `%N` for N in 1..=99, written into `b`.
fn percent_name(n: usize, b: &mut [u8; 3]) -> &str {
    let len = if n < 10 {
        b[1] = b'0' + n as u8;
        2
    } else {
        b[1] = b'0' + (n / 10) as u8;
        b[2] = b'0' + (n % 10) as u8;
        3
    };
    core::str::from_utf8(&b[..len]).unwrap_or("%")
}

fn unmatched(c: char) -> Error {
    let mut b = [0u8; 4];
    read_err(&["unmatched delimiter: ", c.encode_utf8(&mut b)])
}

fn too_big() -> Error {
    read_err(&["too big"])
}

fn invalid_number() -> Error {
    read_err(&["invalid number"])
}

fn all_digits(b: &[u8]) -> bool {
    !b.is_empty() && b.iter().all(|c| c.is_ascii_digit())
}

/// Digit runs longer than this (after leading zeros) exceed `MAX_BIGINT_BITS` in any radix <= 10
/// (octal needs 5462, decimal 4933); rejecting first keeps parse time bounded.
fn too_long(digits: &[u8], max: usize) -> bool {
    let z = digits.iter().take_while(|b| **b == b'0').count();
    digits.len() - z > max
}

fn big(digits: &[u8], neg: bool) -> Result<BigInt> {
    if too_long(digits, 4940) {
        return Err(too_big());
    }
    // The parse allocates about the digit count in bytes (the result plus a work buffer).
    mem::check(digits.len() + digits.len() / 2 + 16)?;
    let b = BigInt::parse_bytes(digits, 10).ok_or_else(invalid_number)?;
    if b.bits() > crate::numbers::MAX_BIGINT_BITS {
        return Err(too_big());
    }
    Ok(if neg { -b } else { b })
}

/// Fast-mode prototype (docs/design/fast-mode.md §4): when set, decimal and exponent literals read
/// as doubles. Off by default; `plisp` sets it from `PLISP_NUMBERS=float` for the benchmark only.
pub static FLOAT_LITERALS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Ratio, decimal or exponent literal; `body` is the token without its sign and holds one of `/`,
/// `.`, `E`.
fn exact_literal(tok: &str, body: &[u8], neg: bool) -> Result<Form> {
    let bad = || read_err(&["invalid number: ", tok]);
    if let Some(i) = body.iter().position(|b| *b == b'/') {
        let (n, d) = (&body[..i], &body[i + 1..]);
        if !all_digits(n) || !all_digits(d) {
            return Err(bad());
        }
        return Ok(Form::Ratio(
            Box::new(big(n, neg)?),
            Box::new(big(d, false)?),
        ));
    }
    if FLOAT_LITERALS.load(core::sync::atomic::Ordering::Relaxed) {
        // Fast-mode prototype (docs/design/fast-mode.md §4): read `1.5` and `1E-3` as Clojure on
        // the JVM does, as a double. Ratios stay exact, as there.
        return match tok.parse::<f64>() {
            Ok(d) => Ok(Form::Double(d.to_bits())),
            Err(_) => Err(bad()),
        };
    }
    let (mant, exp) = match body.iter().position(|b| *b == b'E') {
        Some(i) => (&body[..i], Some(&body[i + 1..])),
        None => (body, None),
    };
    let (int, frac) = match mant.iter().position(|b| *b == b'.') {
        Some(i) => (&mant[..i], &mant[i + 1..]),
        None => (mant, &mant[..0]),
    };
    if !all_digits(int) || (mant.len() > int.len() && !all_digits(frac)) {
        return Err(bad());
    }
    let mut exp_val: i64 = 0;
    if let Some(e) = exp {
        let (eneg, ed) = match e.first() {
            Some(b'-') => (true, &e[1..]),
            Some(b'+') => (false, &e[1..]),
            _ => (false, e),
        };
        if !all_digits(ed) {
            return Err(bad());
        }
        for c in ed {
            // Saturate: anything this large is "too big" below anyway.
            exp_val = (exp_val * 10 + i64::from(c - b'0')).min(1 << 40);
        }
        if eneg {
            exp_val = -exp_val;
        }
    }
    let mut digits: Vec<u8> = mem::with_capacity(int.len() + frac.len())?;
    digits.extend_from_slice(int);
    digits.extend_from_slice(frac);
    // The scale cap is `Value::decimal`'s call (after normalizing), not the reader's.
    let scale = frac.len() as i64 - exp_val;
    Ok(Form::Decimal(Box::new(big(&digits, neg)?), scale))
}

/// `123N`, `-7N`, `010N`: Clojure's BigInt literal, which the printer writes for every BigInt. A
/// BigInt even when the value fits `i64`, as Clojure reads it (BigInt is contagious, so `2N` stays
/// `2N`). A leading zero means octal, as without the `N`: `010N` is `8N`. `digits` is the token
/// without its sign and its `N`.
fn bigint_literal(tok: &str, digits: &[u8], neg: bool) -> Result<Form> {
    let radix = if digits[0] == b'0' && digits.len() > 1 {
        if digits.iter().any(|b| *b >= b'8') {
            return Err(read_err(&["Invalid number: ", tok]));
        }
        8
    } else {
        10
    };
    if too_long(digits, 5462) {
        return Err(too_big());
    }
    mem::check(digits.len() + digits.len() / 2 + 16)?;
    let Some(b) = BigInt::parse_bytes(digits, radix) else {
        return Err(read_err(&["invalid number: ", tok]));
    };
    if b.bits() > crate::numbers::MAX_BIGINT_BITS {
        return Err(too_big());
    }
    Ok(Form::BigInt(Box::new(if neg { -b } else { b })))
}

/// `0x1F`, `-0xff`: `hex` is what follows the `0x`. `0x1FN` is a BigInt (`31N`), as in Clojure.
fn hex_literal(tok: &str, hex: &str, neg: bool) -> Result<Form> {
    if let Some(h) = hex.strip_suffix('N')
        && !h.is_empty()
        && h.bytes().all(|b| b.is_ascii_hexdigit())
    {
        if too_long(h.as_bytes(), 4552) {
            return Err(too_big());
        }
        mem::check(h.len() + 16)?;
        let Some(b) = BigInt::parse_bytes(h.as_bytes(), 16) else {
            return Err(read_err(&["Invalid number: ", tok]));
        };
        if b.bits() > crate::numbers::MAX_BIGINT_BITS {
            return Err(too_big());
        }
        return Ok(Form::BigInt(Box::new(if neg { -b } else { b })));
    }
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(read_err(&["Invalid number: ", tok]));
    }
    if hex.len() <= 15 {
        let n = i64::from_str_radix(hex, 16).unwrap_or(0);
        return Ok(Form::Int(if neg { -n } else { n }));
    }
    if too_long(hex.as_bytes(), 4552) {
        return Err(too_big());
    }
    mem::check(hex.len() + 16)?;
    let Some(b) = BigInt::parse_bytes(hex.as_bytes(), 16) else {
        return Err(read_err(&["Invalid number: ", tok]));
    };
    let b = if neg { -b } else { b };
    match i64::try_from(&b) {
        Ok(n) => Ok(Form::Int(n)),
        Err(_) if b.bits() > crate::numbers::MAX_BIGINT_BITS => Err(too_big()),
        Err(_) => Ok(Form::BigInt(Box::new(b))),
    }
}

/// What ends the name of a character literal: `[\a\b]` is two characters.
fn ends_char(c: char) -> bool {
    is_delim(c) || matches!(c, '\\' | '`' | '~')
}

/// The character a literal's text (after the backslash) names.
fn char_named(t: &str) -> Option<char> {
    let mut cs = t.chars();
    let first = cs.next()?;
    if cs.next().is_none() {
        return Some(first);
    }
    let code = |digits: &str, radix: u32, max: u32| {
        let ok = digits.chars().all(|c| c.is_digit(radix));
        u32::from_str_radix(digits, radix).ok().filter(|n| ok && *n <= max).and_then(char::from_u32)
    };
    match t {
        "newline" => Some('\n'),
        "space" => Some(' '),
        "tab" => Some('\t'),
        "return" => Some('\r'),
        "backspace" => Some(char::from(8)),
        "formfeed" => Some(char::from(12)),
        _ => match first {
            'u' if t.len() == 5 => code(&t[1..], 16, 0xFFFF),
            'o' if t.len() <= 4 => code(&t[1..], 8, 0o377),
            _ => None,
        },
    }
}

fn token(tok: &str) -> Result<Form> {
    let bytes = tok.as_bytes();
    let digits_start = match bytes.first() {
        Some(b'+') | Some(b'-') => 1,
        _ => 0,
    };
    let numeric = bytes.get(digits_start).is_some_and(|b| b.is_ascii_digit());
    if numeric {
        let body = &bytes[digits_start..];
        if let Some(hex) = tok[digits_start..].strip_prefix("0x").or(tok[digits_start..].strip_prefix("0X")) {
            return hex_literal(tok, hex, bytes.first() == Some(&b'-'));
        }
        if let Some(digits) = body.strip_suffix(b"N")
            && all_digits(digits)
        {
            return bigint_literal(tok, digits, bytes.first() == Some(&b'-'));
        }
        if !body.iter().all(|b| b.is_ascii_digit()) {
            return exact_literal(tok, body, bytes.first() == Some(&b'-'));
        }
        // Clojure: a leading zero (with more digits) means octal.
        let radix = if bytes[digits_start] == b'0' && bytes.len() > digits_start + 1 {
            if bytes[digits_start..].iter().any(|b| *b >= b'8') {
                return Err(read_err(&["Invalid number: ", tok]));
            }
            8
        } else {
            10
        };
        if let Ok(n) = i64::from_str_radix(tok, radix) {
            return Ok(Form::Int(n));
        }
        if too_long(body, 5462) {
            return Err(too_big());
        }
        mem::check(body.len() + body.len() / 2 + 16)?;
        return match BigInt::parse_bytes(bytes, radix) {
            // Same cap as arithmetic (§11.4): every BigInt that exists stays printable.
            Some(b) if b.bits() > crate::numbers::MAX_BIGINT_BITS => Err(too_big()),
            Some(b) => Ok(Form::BigInt(Box::new(b))),
            None => Err(read_err(&["invalid number: ", tok])),
        };
    }
    match tok {
        "nil" => return Ok(Form::Nil),
        "true" => return Ok(Form::Bool(true)),
        "false" => return Ok(Form::Bool(false)),
        _ => {}
    }
    if let Some(name) = tok.strip_prefix(':') {
        // `:name`, `:ns/name`; a digit may come first in an unqualified name (`:1`).
        return if qualified_name(name, true) {
            Ok(Form::Keyword((own(name)?).into()))
        } else {
            Err(read_err(&["invalid token: ", tok]))
        };
    }
    // `/` alone is the division symbol; `ns/name` is a qualified symbol.
    if tok == "/" || qualified_name(tok, false) {
        Ok(Form::Symbol((own(tok)?).into()))
    } else {
        Err(read_err(&["invalid token: ", tok]))
    }
}

/// One part of a symbol or keyword name: symbol characters (§1) but no `/`, and not starting with
/// `'`. A symbol part is also not number-shaped: no digit first, no `+1`, `-1`, `.5`, `-.5`,
/// `+.5`. A keyword part after the colon may be (`:1`, `:-1`, `:.5`, `:1/a`, as in Clojure).
fn name_part(p: &str, keyword: bool) -> bool {
    let b = p.as_bytes();
    let Some(&first) = b.first() else {
        return false;
    };
    let digit_at = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let number_like = first.is_ascii_digit()
        || (matches!(first, b'+' | b'-' | b'.') && digit_at(1))
        || (matches!(first, b'+' | b'-') && b.get(1) == Some(&b'.') && digit_at(2));
    // A name may hold `#` after its first character, as in Clojure: `x#` is an auto-gensym
    // (CADR-0171), and `:div#main.wide` is an ordinary keyword (hiccup tags).
    let ok = |(i, c): (usize, char)| c != '/' && (is_symbol_char(c) || (c == '#' && i > 0));
    p.chars().enumerate().all(ok) && first != b'\'' && (keyword || !number_like)
}

/// `name` or `ns/name`, each part a `name_part`. `a/b/c`, `a/`, `/a` and `ns//` are not names.
fn qualified_name(full: &str, keyword: bool) -> bool {
    match full.split_once('/') {
        None => name_part(full, keyword),
        Some((ns, name)) => name_part(ns, keyword) && name_part(name, keyword),
    }
}

/// Read exactly one form from `src`. Leading/trailing whitespace and comments are fine; anything
/// else after the form, an empty input, unbalanced delimiters, or a bad token is
/// `Err(Error::Read(..))`. Never panics.
pub fn read(src: &str) -> Result<Form> {
    read_at(src, 1)
}

/// `read`, with `::k` resolving in namespace `ns` (the REPL's current one, CADR-0170).
pub fn read_in(src: &str, ns: &Text) -> Result<Form> {
    read_full(src, 1, ns.clone())
}

/// The first form of `src` (`read-string`): what follows it is not read.
pub(crate) fn read_first(src: &str) -> Result<Form> {
    let mut r = Reader {
        src,
        pos: 0,
        in_fn: false,
        pending: Vec::new(),
        line: NO_LINES,
        line_at: 0,
        def_name: false,
        metas: Vec::new(),
        no_meta: false,
        quoting: 0,
        ns: Text::from_static("user"),
    };
    r.form(0)
}

/// The next top-level form of the file `src` at byte `pos` or after, with `::k` resolving in `ns`,
/// and the byte where it ends; `None` when only separators and comments are left. Its lines count
/// from the start of `src` (CADR-0199's file load).
pub(crate) fn read_from(src: &str, pos: usize, ns: Text) -> Result<Option<(Form, usize)>> {
    let mut r = Reader {
        src,
        pos,
        in_fn: false,
        pending: Vec::new(),
        line: 1,
        line_at: 0,
        def_name: false,
        metas: Vec::new(),
        no_meta: false,
        quoting: 0,
        ns,
    };
    r.skip_gap(0, false)?;
    if r.pos >= src.len() && r.pending.is_empty() {
        return Ok(None);
    }
    let f = r.form(0)?;
    Ok(Some((f, r.pos)))
}

/// Text with no file to count lines in: its lists get line 0, not known.
pub(crate) const NO_LINES: u32 = 1 << 31;

/// `read`, for text that starts at `line` of its file (or `NO_LINES`).
pub(crate) fn read_at(src: &str, line: u32) -> Result<Form> {
    read_full(src, line, Text::from_static("user"))
}

fn read_full(src: &str, line: u32, ns: Text) -> Result<Form> {
    let mut r = Reader {
        src,
        pos: 0,
        in_fn: false,
        pending: Vec::new(),
        line,
        line_at: 0,
        def_name: false,
        metas: Vec::new(),
        no_meta: false,
        quoting: 0,
        ns,
    };
    let f = r.form(0)?;
    r.skip_gap(0, false)?;
    if r.pos < src.len() || !r.pending.is_empty() {
        return Err(read_err(&["unexpected trailing input"]));
    }
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn sym(s: &str) -> Form {
        Form::Symbol(s.to_string().into())
    }
    fn kw(s: &str) -> Form {
        Form::Keyword(s.to_string().into())
    }
    fn st(s: &str) -> Form {
        Form::Str(s.to_string().into())
    }
    fn ok(src: &str) -> Form {
        read(src).unwrap_or_else(|e| panic!("{src:?}: {e:?}"))
    }
    fn err(src: &str) -> String {
        match read(src) {
            Err(Error::Read(m)) => m,
            other => panic!("{src:?}: expected a read error, got {other:?}"),
        }
    }

    fn list(v: Vec<Form>) -> Form {
        Form::List(v.into())
    }

    /// Clojure's `N` suffix: always a BigInt, octal and hex as without it (values from `bb`).
    #[test]
    fn the_n_suffix_reads_a_bigint() {
        let big = |src: &str| match ok(src) {
            Form::BigInt(b) => b.to_string(),
            other => panic!("{src}: expected a BigInt, got {other:?}"),
        };
        assert_eq!(big("2N"), "2");
        assert_eq!(big("-5N"), "-5");
        assert_eq!(big("+7N"), "7");
        assert_eq!(big("0N"), "0");
        assert_eq!(big("-0N"), "0");
        assert_eq!(big("010N"), "8");
        assert_eq!(big("0x1FN"), "31");
        assert_eq!(big("-0x1FN"), "-31");
        assert_eq!(big("99999999999999999999999N"), "99999999999999999999999");
        for bad in ["1.5N", "1/2N", "12Nx", "019N", "0xN", "1NN"] {
            err(bad);
        }
        // `N` alone, and `-N`, stay symbols.
        assert_eq!(ok("N"), sym("N"));
        assert_eq!(ok("-N"), sym("-N"));
    }

    /// Every BigInt the printer writes reads back as the same value.
    #[test]
    fn a_printed_bigint_reads_back() {
        for src in [
            "2N",
            "-99999999999999999999999N",
            "123456789012345678901234567890N",
        ] {
            let v = crate::forms::form_to_value(&ok(src)).unwrap();
            let printed = crate::printer::print(&v);
            assert_eq!(printed, src.trim_start_matches('+'));
            let again = crate::forms::form_to_value(&ok(&printed)).unwrap();
            assert!(again.equiv(&v), "{src}");
        }
    }

    #[test]
    fn reader_discard_and_meta() {
        // `#_` drops the next form, anywhere a form may sit, and stacks.
        assert_eq!(ok("(a #_b c)"), list(vec![sym("a"), sym("c")]));
        assert_eq!(ok("(a #_ (b c))"), list(vec![sym("a")]));
        assert_eq!(ok("[#_#_ 1 2 3]"), Form::Vector(vec![Form::Int(3)].into()));
        assert_eq!(
            ok("{:a 1 #_:b #_2}"),
            Form::Map((vec![(kw("a"), Form::Int(1))]).into())
        );
        assert_eq!(ok("#_x y"), sym("y"));
        assert_eq!(ok("y #_x"), sym("y"));
        assert!(err("(a #_)").contains("unmatched delimiter"));
        // `^meta` on a symbol is dropped; on a `def` name it is kept for the var (CADR-0167).
        assert_eq!(ok("^:private x"), sym("x"));
        let doc = Form::Map((vec![(kw("doc"), Form::Str("d".into()))]).into());
        assert_eq!(
            ok("(def ^{:doc \"d\"} x 1)"),
            list(vec![
                sym(" dynamic"),
                Form::Vector(vec![sym("x"), Form::Vector(vec![doc].into())].into()),
                list(vec![sym("def"), sym("x"), Form::Int(1)])
            ])
        );
        // On a vector literal it is kept as `with-meta`.
        assert_eq!(
            ok("^:k [1]"),
            list(vec![
                sym("clojure.core/with-meta"),
                Form::Vector(vec![Form::Int(1)].into()),
                Form::Map((vec![(kw("k"), Form::Bool(true))]).into())
            ])
        );
        assert_eq!(ok("[^long n]"), Form::Vector(vec![sym("n")].into()));
    }

    #[test]
    fn reader_conditionals() {
        let v = Form::Vector;
        let i = Form::Int;
        // The first pair whose feature is `:plisp` or `:default` wins, in order (CADR-0082).
        assert_eq!(ok("#?(:clj 1 :plisp 2)"), i(2));
        assert_eq!(ok("#?(:clj 1 :default 2)"), i(2));
        assert_eq!(ok("#?(:default 2 :plisp 3)"), i(2));
        assert_eq!(ok("#?(:plisp 3 :default 2)"), i(3));
        // No matching pair: it reads as nothing.
        assert_eq!(ok("[1 #?(:clj 2) 3]"), v((vec![i(1), i(3)]).into()));
        assert_eq!(ok("#?(:cljs 0) x"), sym("x"));
        assert_eq!(ok("x #?(:clj 0)"), sym("x"));
        assert!(err("#?(:clj 0)").contains("end of input"));
        // Nested and after other reader macros.
        assert_eq!(ok("#?(:plisp #?(:clj 1 :plisp 2))"), i(2));
        assert_eq!(ok("'#?(:plisp x)"), list(vec![sym("quote"), sym("x")]));
        assert_eq!(ok("[#_ #?(:plisp 1) 2]"), v(vec![i(2)].into()));
        // `#?@` splices inside a collection, maps too.
        assert_eq!(
            ok("[0 #?@(:plisp [1 2] :clj [9]) 3]"),
            v((vec![i(0), i(1), i(2), i(3)]).into())
        );
        assert_eq!(ok("(f #?@(:clj [1]))"), list(vec![sym("f")]));
        assert_eq!(ok("{#?@(:plisp (:a 1))}"), Form::Map((vec![(kw("a"), i(1))]).into()));
        assert!(err("#?@(:plisp [1 2])").contains("only inside"));
        assert!(err("[#?@(:plisp 1)]").contains("list or a vector"));
        // A second top-level form is trailing input.
        assert!(err("x #?(:plisp y)").contains("trailing"));
        assert!(err("#?(:clj)").contains("pairs"));
        assert!(err("#?(clj 1)").contains("keyword"));
        assert!(err("#?x").contains("#?("));
        // Branches p'lisp does not take are only skimmed, as Clojure's suppress mode.
        assert_eq!(ok(r#"#?(:clj \a :plisp 1)"#), i(1));
        assert_eq!(ok("#?(:cljs #js {:a [1 2]} :plisp 1)"), i(1));
        assert_eq!(ok("#?(:clj `(~x ~@ys) :default 2)"), i(2));
        assert_eq!(ok(r#"#?(:clj (re-find #"\d+" "a\"1") :plisp 3)"#), i(3));
        assert_eq!(ok("#?(:clj ^String s :clj ##Inf :clj #'v :plisp 4)"), i(4));
        assert_eq!(ok(r#"#?(:clj [\( \)] :plisp 5)"#), i(5));
        assert_eq!(ok("#?(:plisp 6 :default \\b)"), i(6));
        assert!(err("#?(:clj (a] :plisp 1)").contains("unmatched"));
        assert!(err("#?(:clj \"open").contains("EOF"));
        // Whitespace may sit between `#?` and its list, as in Clojure.
        assert_eq!(ok("#? (:plisp 7)"), i(7));
        assert_eq!(ok("[#?@ (:plisp [8])]"), v(vec![i(8)].into()));
    }

    #[test]
    fn reader_anonymous_fns() {
        let fnstar = |params: Vec<&str>, body: Form| {
            list(vec![
                sym("fn*"),
                Form::Vector(params.into_iter().map(sym).collect()),
                body,
            ])
        };
        assert_eq!(
            ok("#(+ % 1)"),
            fnstar(vec!["%1"], list(vec![sym("+"), sym("%1"), Form::Int(1)]))
        );
        assert_eq!(
            ok("#(f %2 [%1])"),
            fnstar(
                vec!["%1", "%2"],
                list(vec![sym("f"), sym("%2"), Form::Vector((vec![sym("%1")]).into())])
            )
        );
        assert_eq!(
            ok("#(apply f %&)"),
            fnstar(
                vec!["&", "%&"],
                list(vec![sym("apply"), sym("f"), sym("%&")])
            )
        );
        assert_eq!(ok("#(g)"), fnstar(vec![], list(vec![sym("g")])));
        assert!(err("#(a #(b))").contains("nested"));
        assert_eq!(
            ok("#(f %3)"),
            fnstar(vec!["%1", "%2", "%3"], list(vec![sym("f"), sym("%3")]))
        );
        assert_eq!(
            ok("#(f '%)"),
            fnstar(
                vec!["%1"],
                list(vec![sym("f"), list(vec![sym("quote"), sym("%1")])])
            )
        );
        assert!(err("#(f %foo)").contains("arg literal"));
        assert!(err("#(f %0)").contains("arg literal"));
        assert!(err("#(f #{% %1})").contains("duplicate item"));
        assert!(err("#(f {% 1 %1 2})").contains("duplicate key"));
        // Outside `#()` a `%` symbol is an ordinary symbol.
        assert_eq!(ok("%foo"), sym("%foo"));
        // `^` ends a token, as in Clojure.
        assert_eq!(ok("[x^:m y]"), Form::Vector((vec![sym("x"), sym("y")]).into()));
        // After a nested error the reader is usable again.
        assert_eq!(
            ok("#(h %)"),
            fnstar(vec!["%1"], list(vec![sym("h"), sym("%1")]))
        );
    }

    #[test]
    fn reader_strings_and_escapes() {
        assert_eq!(ok(r#""a\"b""#), st("a\"b"));
        assert_eq!(ok(r#""a\\b""#), st("a\\b"));
        assert_eq!(ok(r#""line\nnext\ttab""#), st("line\nnext\ttab"));
        assert_eq!(ok("\"raw\nnewline\""), st("raw\nnewline"));
        assert_eq!(ok(r#""""#), st(""));
        assert_eq!(
            ok(r#""(not a list) ; nor a comment""#),
            st("(not a list) ; nor a comment")
        );
        assert_eq!(ok("\"é→\""), st("é→"));
        assert!(err(r#""a\rb""#).contains("unsupported escape character: \\r"));
        assert!(err(r#""\A""#).contains("unsupported escape"));
        assert!(err(r#""\101""#).contains("unsupported escape"));
        assert!(err(r#""open"#).contains("EOF while reading string"));
        assert!(err(r#""ends in backslash\"#).contains("EOF while reading string"));
        // A string ends a token, as in Clojure.
        assert_eq!(
            ok(r#"(a"b")"#),
            Form::List((vec![sym("a"), st("b")]).into())
        );
    }

    #[test]
    fn reader_keywords() {
        assert_eq!(ok(":a"), kw("a"));
        assert_eq!(ok(":ns/a"), kw("ns/a"));
        assert_eq!(ok(":my.ns/a-b?"), kw("my.ns/a-b?"));
        assert_eq!(ok(":1"), kw("1"));
        assert_eq!(ok(":nil"), kw("nil"));
        assert_eq!(ok(":+"), kw("+"));
        // After the colon a part may be number-shaped, as in Clojure.
        assert_eq!(ok(":-1"), kw("-1"));
        assert_eq!(ok(":+1"), kw("+1"));
        assert_eq!(ok(":.5"), kw(".5"));
        assert_eq!(ok(":1.5"), kw("1.5"));
        assert_eq!(ok(":1/a"), kw("1/a"));
        // `:'a` is a keyword in Clojure; §17.2 keeps `'` out of first place (DIVERGENCES.md).
        // `#` after the first character, as in Clojure (hiccup tags such as `:div#main.wide`).
        assert_eq!(ok(":a#"), kw("a#"));
        assert_eq!(ok(":div#main.wide"), kw("div#main.wide"));
        assert_eq!(ok(":ns/a#b"), kw("ns/a#b"));
        for bad in [":", "::a/b", ":a/", ":/a", ":/", ":a/b/c", ":'a", ":#a", ":ns/#a"] {
            err(bad);
        }
    }

    #[test]
    fn reader_symbols_may_be_qualified() {
        assert_eq!(ok("a/b"), sym("a/b"));
        assert_eq!(ok("clojure.string/join"), sym("clojure.string/join"));
        assert_eq!(ok("str/split"), sym("str/split"));
        assert_eq!(ok("/"), sym("/"));
        assert_eq!(ok("+'"), sym("+'"));
        assert_eq!(ok("-a"), sym("-a"));
        assert_eq!(ok(".foo"), sym(".foo"));
        for bad in [
            "a//",
            "a/b/c",
            "clojure.core//",
            "a/",
            "/a",
            "1a",
            ".5",
            "-.5",
            "a/1",
        ] {
            err(bad);
        }
        // Ratios are still numbers.
        assert!(matches!(ok("3/4"), Form::Ratio(..)));
    }

    /// CLJ1-CF1 item 6: `&` reads as a symbol character, as in Clojure (bb reads all of these).
    #[test]
    fn reader_ampersand_is_a_symbol_char() {
        assert_eq!(ok("&"), sym("&"));
        assert_eq!(ok("&env"), sym("&env"));
        assert_eq!(ok("a&b"), sym("a&b"));
        assert_eq!(ok(":&"), kw("&"));
        assert_eq!(
            ok("[x & xs]"),
            Form::Vector((vec![sym("x"), sym("&"), sym("xs")]).into())
        );
        assert_eq!(ok("[&]"), Form::Vector(vec![sym("&")].into()));
        assert_eq!(ok("ns/&"), sym("ns/&"));
    }

    #[test]
    fn reader_maps() {
        assert_eq!(ok("{}"), Form::Map(vec![].into()));
        assert_eq!(
            ok(r#"{:a 1 :b "x"}"#),
            Form::Map((vec![(kw("a"), Form::Int(1)), (kw("b"), st("x"))]).into())
        );
        assert_eq!(
            ok("{:a {:b [1]}}"),
            Form::Map(
                (vec![(
                    kw("a"),
                    Form::Map((vec![(kw("b"), Form::Vector(vec![Form::Int(1)].into()))]).into())
                )])
                .into()
            )
        );
        // Commas are whitespace; source order is kept.
        assert_eq!(
            ok("{:b 2, :a 1}"),
            Form::Map((vec![(kw("b"), Form::Int(2)), (kw("a"), Form::Int(1))]).into())
        );
        assert!(err("{:a}").contains("even number"));
        assert!(err("{:a 1 :b}").contains("even number"));
        assert!(err("{:a 1 :a 2}").contains("duplicate key"));
        assert!(err("{[1] 1 [1] 2}").contains("duplicate key"));
        // Equal values, distinct as forms: allowed by §17.2 (keys are compared as `Form`s). Clojure
        // reads both as 1/2 and refuses the duplicate key: a divergence (DIVERGENCES.md).
        assert!(matches!(ok("{1/2 :a 2/4 :b}"), Form::Map(e) if e.len() == 2));
        assert!(err("{:a 1").contains("EOF while reading map"));
        assert!(err("{:a 1]").contains("unmatched delimiter: ]"));
        assert!(err("}").contains("unmatched delimiter: }"));
        assert!(err("(})").contains("unmatched delimiter: }"));
    }

    #[test]
    fn reader_sets() {
        assert_eq!(ok("#{}"), Form::Set(vec![].into()));
        assert_eq!(
            ok("#{1 :a}"),
            Form::Set((vec![Form::Int(1), kw("a")]).into())
        );
        assert!(err("#{1 1}").contains("duplicate item"));
        assert!(err("#{1").contains("EOF while reading set"));
        for bad in ["#_x", "#inst \"2020\"", "##Infinity", "#"] {
            err(bad);
        }
        // `#'x` is `(var x)`; metadata on a `def` name is kept for the var, inner first
        // (CADR-0166, CADR-0167).
        assert_eq!(ok("#'x"), list(vec![sym("var"), sym("x")]));
        assert_eq!(
            ok("(def ^:private ^:dynamic x 1)"),
            list(vec![
                sym(" dynamic"),
                Form::Vector(
                    vec![
                        sym("x"),
                        Form::Vector(vec![kw("dynamic"), kw("private")].into())
                    ]
                    .into()
                ),
                list(vec![sym("def"), sym("x"), Form::Int(1)]),
            ])
        );
        assert_eq!(ok("(f ^:dynamic x)"), list(vec![sym("f"), sym("x")]));
    }

    #[test]
    fn reader_quote() {
        let q = |f: Form| Form::List((vec![sym("quote"), f]).into());
        assert_eq!(ok("'x"), q(sym("x")));
        assert_eq!(ok("'a/b"), q(sym("a/b")));
        assert_eq!(
            ok("'(+ 1 2)"),
            q(Form::List(
                (vec![sym("+"), Form::Int(1), Form::Int(2)]).into()
            ))
        );
        assert_eq!(ok("''x"), q(q(sym("x"))));
        assert_eq!(ok("' x"), q(sym("x")));
        assert_eq!(
            ok("[:a \"b\" 'c]"),
            Form::Vector((vec![kw("a"), st("b"), q(sym("c"))]).into())
        );
        // `'` inside a symbol is part of it.
        assert_eq!(
            ok("(+' 1)"),
            Form::List((vec![sym("+'"), Form::Int(1)]).into())
        );
        err("'");
        err("(')");
    }

    #[test]
    fn reader_comments() {
        assert_eq!(
            ok("(+ 1 2) ; three"),
            Form::List((vec![sym("+"), Form::Int(1), Form::Int(2)]).into())
        );
        assert_eq!(ok("; lead\n:a"), kw("a"));
        assert_eq!(
            ok("(a ; x)\n b)"),
            Form::List((vec![sym("a"), sym("b")]).into())
        );
        assert_eq!(ok("a;b"), sym("a"));
        err("; only a comment");
        err("(a ; never closed)");
    }

    #[test]
    fn reader_still_rejects() {
        for bad in ["\\ab", "(\\u12)", "\\", "\\o400", "0x", "0xG", "^:x", "`~@x", "`", "~"] {
            err(bad);
        }
        // `@x` stays (§14.1).
        assert_eq!(ok("@x"), Form::List((vec![sym("deref"), sym("x")]).into()));
    }

    #[test]
    fn reader_nesting_limit_counts_maps_sets_and_quote() {
        let deep = |open: &str, close: &str, inner: &str| {
            let mut s = String::new();
            for _ in 0..MAX_DEPTH + 1 {
                s.push_str(open);
            }
            s.push_str(inner);
            for _ in 0..MAX_DEPTH + 1 {
                s.push_str(close);
            }
            s
        };
        assert!(err(&deep("{:a ", "}", "1")).contains("nesting too deep"));
        assert!(err(&deep("#{", "}", "1")).contains("nesting too deep"));
        assert!(err(&deep("'", "", "x")).contains("nesting too deep"));
        assert!(err(&deep("[", "]", "")).contains("nesting too deep"));
        assert!(err(&deep("^:m ", "", "x")).contains("nesting too deep"));
        assert!(err(&deep("#_", "", "x y")).contains("nesting too deep"));
        assert!(err(&deep("#(", ")", "")).contains("nested"));
        // Exactly at the limit is fine.
        let mut s = String::new();
        for _ in 0..MAX_DEPTH {
            s.push('{');
            s.push_str(":a ");
        }
        s.push('1');
        for _ in 0..MAX_DEPTH {
            s.push('}');
        }
        assert!(read(&s).is_ok());
    }

    /// No input panics: short random strings over the characters the reader treats specially.
    #[test]
    fn reader_never_panics_fuzz() {
        const ALPHABET: &[&str] = &[
            "(", ")", "[", "]", "{", "}", "#", "#{", "'", "@", "\"", "\\", ";", "\n", " ", ",",
            ":", "/", "a", "b", "1", "0", "-", "+", ".", "E", "N", "é", "→", "\\n", "\\\"", "^",
            "`", "~", "%", "?", "#_", "#(", "%&", "^:m ", "#?(", "#?@(", ":plisp ",
        ];
        let mut seed: u64 = 0x5eed_c1a1;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for _ in 0..200_000 {
            let len = next() % 12;
            let mut s = String::new();
            for _ in 0..len {
                s.push_str(ALPHABET[next() % ALPHABET.len()]);
            }
            // Only a read error or OutOfMemory may come out of the reader.
            match read(&s) {
                Ok(_) | Err(Error::Read(_)) | Err(Error::OutOfMemory) => {}
                Err(e) => panic!("{s:?}: {e:?}"),
            }
        }
    }

    #[test]
    fn auto_keywords_resolve_in_the_namespace_being_read() {
        assert_eq!(read("::a").unwrap(), kw("user/a"));
        assert_eq!(read_in("::a", &Text::from_static("foo")).unwrap(), kw("foo/a"));
        let Form::List(v) = read("(do (ns my.lib) ::x (in-ns 'other) ::y '(ns z) ::w)").unwrap() else {
            panic!()
        };
        assert_eq!(v[2], kw("my.lib/x"));
        assert_eq!(v[4], kw("other/y"));
        assert_eq!(v[6], kw("other/w"), "a quoted (ns …) is data");
        assert!(matches!(read("::a/b"), Err(Error::Read(_))));
        assert!(matches!(read("::"), Err(Error::Read(_))));
    }

    #[test]
    fn syntax_quote_reads_into_plain_calls() {
        assert_eq!(ok("`a"), list(vec![sym("quote"), sym("user/a")]));
        assert_eq!(ok("`if"), list(vec![sym("quote"), sym("if")]));
        assert_eq!(ok("`:k"), kw("k"));
        assert_eq!(ok("~x"), list(vec![sym("clojure.core/unquote"), sym("x")]));
        assert_eq!(ok("~@x"), list(vec![sym("clojure.core/unquote-splicing"), sym("x")]));
        assert_eq!(ok("x#"), sym("x#"));
        assert!(err("`~@x").contains("splice"));
        let deep = alloc::format!("`{}x{}", "(".repeat(40), ")".repeat(40));
        assert!(err(&deep).contains("too deep"));
    }
}
