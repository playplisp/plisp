//! Bencode, strict (LIB1-N1; BEP 3).
//!
//! The decoder refuses everything that would give one message two encodings (unsorted or duplicate dict keys,
//! leading zeros, `-0`), so the canonical encoding the MAC covers is unique (CADR-0231 §2). The encoder writes that
//! canonical form: a `Dict` is a `BTreeMap` of byte strings, whose order is bencode's raw byte order.
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The deepest nesting a message may have (the top-level dict counts as 1).
pub const MAX_DEPTH: usize = 32;

/// A dict: keys are byte strings, kept sorted (bencode's canonical order).
pub type Dict = BTreeMap<Vec<u8>, Value>;

/// One bencode value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Dict(Dict),
}

/// Why bytes are not one message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    /// The input ended inside a value, or a string's length runs past the end.
    Truncated,
    /// Bytes after the message.
    Trailing,
    /// The top level is not a dict.
    NotADict,
    /// Dict keys out of order, or a key twice.
    KeyOrder,
    /// A malformed integer or length (leading zero, `-0`, no digits, too large).
    BadNumber,
    /// Nesting deeper than `MAX_DEPTH`.
    TooDeep,
    /// A byte that starts no value (or a dict key that is not a byte string).
    BadByte,
}

/// One whole message: a top-level dict and nothing after it, in canonical form (sorted, unique keys). For
/// `Auth::Mac`, whose MAC is over the canonical form.
pub fn decode(bytes: &[u8]) -> Result<Dict, DecodeError> {
    decode_with(bytes, true)
}

/// As `decode`, but dict keys may come in any order (duplicates are still refused). For `Auth::Loopback` and
/// `Auth::Token`, where nothing is signed: stock clients such as CIDER's elisp encoder write keys in insertion order.
pub fn decode_lenient(bytes: &[u8]) -> Result<Dict, DecodeError> {
    decode_with(bytes, false)
}

fn decode_with(bytes: &[u8], sorted: bool) -> Result<Dict, DecodeError> {
    let mut r = Reader {
        b: bytes,
        at: 0,
        sorted,
    };
    match r.peek()? {
        b'd' => {}
        b'i' | b'l' | b'0'..=b'9' => return Err(DecodeError::NotADict),
        _ => return Err(DecodeError::BadByte),
    }
    let Value::Dict(d) = r.value(1)? else {
        return Err(DecodeError::NotADict);
    };
    if r.at != bytes.len() {
        return Err(DecodeError::Trailing);
    }
    Ok(d)
}

/// The canonical encoding of a message.
pub fn encode(msg: &Dict) -> Vec<u8> {
    let mut out = Vec::new();
    encode_dict(msg, &mut out);
    out
}

/// Append the canonical encoding of one value.
pub fn encode_value(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Int(i) => {
            out.push(b'i');
            push_int(*i, out);
            out.push(b'e');
        }
        Value::Bytes(b) => push_bytes(b, out),
        Value::List(items) => {
            out.push(b'l');
            for it in items {
                encode_value(it, out);
            }
            out.push(b'e');
        }
        Value::Dict(d) => encode_dict(d, out),
    }
}

/// The field `key` as UTF-8 text, if it is a byte string that is valid UTF-8.
pub fn text<'a>(msg: &'a Dict, key: &str) -> Option<&'a str> {
    match msg.get(key.as_bytes())? {
        Value::Bytes(b) => core::str::from_utf8(b).ok(),
        _ => None,
    }
}

/// The field `key` as an integer.
pub fn int(msg: &Dict, key: &str) -> Option<i64> {
    match msg.get(key.as_bytes())? {
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

// ---- encoding -------------------------------------------------------------------------------------------------

fn encode_dict(d: &Dict, out: &mut Vec<u8>) {
    out.push(b'd');
    for (k, v) in d {
        push_bytes(k, out);
        encode_value(v, out);
    }
    out.push(b'e');
}

fn push_bytes(b: &[u8], out: &mut Vec<u8>) {
    push_uint(b.len() as u64, out);
    out.push(b':');
    out.extend_from_slice(b);
}

fn push_int(i: i64, out: &mut Vec<u8>) {
    if i < 0 {
        out.push(b'-');
    }
    push_uint(i.unsigned_abs(), out);
}

fn push_uint(mut n: u64, out: &mut Vec<u8>) {
    let mut digits = [0u8; 20];
    let mut k = digits.len();
    loop {
        k -= 1;
        digits[k] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[k..]);
}

// ---- decoding -------------------------------------------------------------------------------------------------

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
    /// Dict keys must be in canonical order (else only unique).
    sorted: bool,
}

impl Reader<'_> {
    fn peek(&self) -> Result<u8, DecodeError> {
        self.b.get(self.at).copied().ok_or(DecodeError::Truncated)
    }

    fn next(&mut self) -> Result<u8, DecodeError> {
        let c = self.peek()?;
        self.at += 1;
        Ok(c)
    }

    fn value(&mut self, depth: usize) -> Result<Value, DecodeError> {
        match self.peek()? {
            b'i' => {
                self.at += 1;
                Ok(Value::Int(self.int_until(b'e')?))
            }
            b'0'..=b'9' => Ok(Value::Bytes(self.bytes()?)),
            b'l' => {
                if depth > MAX_DEPTH {
                    return Err(DecodeError::TooDeep);
                }
                self.at += 1;
                let mut items = Vec::new();
                while self.peek()? != b'e' {
                    items.push(self.value(depth + 1)?);
                }
                self.at += 1;
                Ok(Value::List(items))
            }
            b'd' => {
                if depth > MAX_DEPTH {
                    return Err(DecodeError::TooDeep);
                }
                self.at += 1;
                let mut d = BTreeMap::new();
                let mut last: Option<Vec<u8>> = None;
                while self.peek()? != b'e' {
                    if !self.peek()?.is_ascii_digit() {
                        return Err(DecodeError::BadByte);
                    }
                    let k = self.bytes()?;
                    let out_of_order = last.as_ref().is_some_and(|l| *l >= k);
                    if (self.sorted && out_of_order) || d.contains_key(&k) {
                        return Err(DecodeError::KeyOrder);
                    }
                    let v = self.value(depth + 1)?;
                    last = Some(k.clone());
                    d.insert(k, v);
                }
                self.at += 1;
                Ok(Value::Dict(d))
            }
            _ => Err(DecodeError::BadByte),
        }
    }

    /// A byte string: a length with no leading zero, `:`, then that many bytes.
    fn bytes(&mut self) -> Result<Vec<u8>, DecodeError> {
        let n = self.uint_until(b':')?;
        let n = usize::try_from(n).map_err(|_| DecodeError::BadNumber)?;
        let end = self.at.checked_add(n).ok_or(DecodeError::BadNumber)?;
        if end > self.b.len() {
            return Err(DecodeError::Truncated);
        }
        let s = self.b[self.at..end].to_vec();
        self.at = end;
        Ok(s)
    }

    /// Digits up to `stop`: no sign, no leading zero (except `0` itself).
    fn uint_until(&mut self, stop: u8) -> Result<u64, DecodeError> {
        let start = self.at;
        let mut n: u64 = 0;
        loop {
            let c = self.next()?;
            if c == stop {
                break;
            }
            if !c.is_ascii_digit() {
                return Err(DecodeError::BadNumber);
            }
            n = n
                .checked_mul(10)
                .and_then(|n| n.checked_add(u64::from(c - b'0')))
                .ok_or(DecodeError::BadNumber)?;
        }
        let digits = &self.b[start..self.at - 1];
        if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
            return Err(DecodeError::BadNumber);
        }
        Ok(n)
    }

    /// An optional `-`, then digits up to `stop`; no leading zero, no `-0`, within `i64`.
    fn int_until(&mut self, stop: u8) -> Result<i64, DecodeError> {
        let neg = self.peek()? == b'-';
        if neg {
            self.at += 1;
        }
        let n = self.uint_until(stop)?;
        if neg {
            if n == 0 {
                return Err(DecodeError::BadNumber);
            }
            if n == i64::MIN.unsigned_abs() {
                return Ok(i64::MIN);
            }
            i64::try_from(n)
                .map(|v| -v)
                .map_err(|_| DecodeError::BadNumber)
        } else {
            i64::try_from(n).map_err(|_| DecodeError::BadNumber)
        }
    }
}
