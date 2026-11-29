//! The keys an app says it uses (`:keys` and `:tap` of the manifest, CADR-0114). A statement, not a
//! filter: a key that is not here still reaches the app.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::keys::{ALL_KEYS, Key};
use crate::value::Value;

/// Rows at most.
pub const MAX_ROWS: usize = 24;
/// Characters of a row's text at most.
pub const MAX_TEXT: usize = 20;

/// One row of the legend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRow {
    /// Sets expanded, in keypad order.
    pub keys: Vec<Key>,
    /// A turn of the wheel.
    pub wheel: bool,
    /// The wheel's click.
    pub click: bool,
    pub text: String,
}

/// The whole list, in the legend's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredKeys {
    pub rows: Vec<KeyRow>,
    /// The key a tap presses on a small embed (CADR-0098 decision 5); it is in a row.
    pub tap: Option<Key>,
}

impl DeclaredKeys {
    /// The manifest's `:keys` and `:tap`; `None` if it has no `:keys`. `Err`: why it is refused.
    pub fn read(keys: Option<&Value>, tap: Option<&Value>) -> Result<Option<DeclaredKeys>, String> {
        let m = match keys {
            None | Some(Value::Nil) => {
                return match tap {
                    None | Some(Value::Nil) => Ok(None),
                    _ => Err(":tap: no :keys".to_string()),
                };
            }
            Some(Value::Map(m)) => m,
            Some(_) => return Err(":keys: not a map".to_string()),
        };
        if m.entries().len() > MAX_ROWS {
            return Err(format!(":keys: over {MAX_ROWS} rows"));
        }
        let mut rows = Vec::new();
        for (what, text) in m.entries() {
            let Value::Str(text) = text else {
                return Err(":keys: a text is not a string".to_string());
            };
            if text.chars().count() > MAX_TEXT {
                return Err(format!(":keys: \"{text}\" is over {MAX_TEXT} characters"));
            }
            let mut row = KeyRow {
                keys: Vec::new(),
                wheel: false,
                click: false,
                text: text.to_string(),
            };
            match what {
                Value::Keyword(k) => row.add(k)?,
                Value::Vector(v) if !v.items().is_empty() => {
                    for k in v.items() {
                        let Value::Keyword(k) = k else {
                            return Err(":keys: a name is not a keyword".to_string());
                        };
                        row.add(k)?;
                    }
                }
                _ => return Err(":keys: a name is not a keyword".to_string()),
            }
            row.keys.sort_by_key(|k| ALL_KEYS.iter().position(|a| a == k));
            row.keys.dedup();
            rows.push(row);
        }
        let mut out = DeclaredKeys { rows, tap: None };
        out.tap = match tap {
            None | Some(Value::Nil) => None,
            Some(Value::Keyword(k)) => match key(k).filter(|k| out.has_key(*k)) {
                Some(k) => Some(k),
                None => return Err(format!(":tap: :{k} is not a key of :keys")),
            },
            Some(_) => return Err(":tap: not a keyword".to_string()),
        };
        Ok(Some(out))
    }

    pub fn has_key(&self, k: Key) -> bool {
        self.rows.iter().any(|r| r.keys.contains(&k))
    }

    /// True for the key's event name, `k/d8`.
    pub fn has_name(&self, name: &str) -> bool {
        name.strip_prefix("k/")
            .and_then(key)
            .is_some_and(|k| self.has_key(k))
    }

    pub fn has_click(&self) -> bool {
        self.rows.iter().any(|r| r.click)
    }
}

impl KeyRow {
    fn add(&mut self, name: &str) -> Result<(), String> {
        let set = |of: fn(usize, usize) -> bool| {
            ALL_KEYS.into_iter().enumerate().filter(move |(i, _)| of(row(*i), col(*i))).map(|(_, k)| k)
        };
        match name {
            "wheel" => self.wheel = true,
            "click" => self.click = true,
            "any" => self.keys.extend(ALL_KEYS),
            // `g/halves`: the rows above and below the middle one.
            "top" => self.keys.extend(set(|r, _| r < 2)),
            "bottom" => self.keys.extend(set(|r, _| r > 2)),
            // Slipstream's halves: the top row has six keys, three a side; the others five, whose
            // middle column is in neither.
            "left-half" => self.keys.extend(set(|r, c| if r == 0 { c < 3 } else { c < 2 })),
            "right-half" => self.keys.extend(set(|_, c| c > 2)),
            _ => match key(name) {
                Some(k) => self.keys.push(k),
                None => return Err(format!(":keys: no key is called :{name}")),
            },
        }
        Ok(())
    }
}

/// The key of an event name without its `k/`.
fn key(name: &str) -> Option<Key> {
    ALL_KEYS
        .into_iter()
        .find(|k| crate::clojure_app::key_name(*k).strip_prefix("k/") == Some(name))
}

/// `ALL_KEYS` is the keypad in reading order: a row of six, then four of five.
fn row(i: usize) -> usize {
    if i < 6 { 0 } else { 1 + (i - 6) / 5 }
}

fn col(i: usize) -> usize {
    if i < 6 { i } else { (i - 6) % 5 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(src: &str, tap: Option<&str>) -> Result<Option<DeclaredKeys>, String> {
        let v = |s: &str| crate::forms::form_to_value(&crate::reader::read(s).unwrap()).unwrap();
        let tap = tap.map(v);
        DeclaredKeys::read(Some(&v(src)), tap.as_ref())
    }

    #[test]
    fn a_list_in_the_written_order() {
        let d = read(
            "{:wheel \"steer\", [:d2 :d8] \"up, down\", [:eq :click] \"go\", :left-half \"left\", :top \"up\"}",
            Some(":eq"),
        )
        .unwrap()
        .unwrap();
        let texts: Vec<&str> = d.rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["steer", "up, down", "go", "left", "up"]);
        assert!(d.rows[0].wheel && d.rows[0].keys.is_empty());
        assert_eq!(d.rows[1].keys, [Key::Digit(8), Key::Digit(2)], "keypad order");
        assert!(d.rows[2].click && d.has_click() && d.tap == Some(Key::Eq));
        use Key::*;
        assert_eq!(
            d.rows[3].keys,
            [Shift, C, Del, Digit(7), Digit(8), Digit(4), Digit(5), Digit(1), Digit(2), Digit(0), Dot]
        );
        assert_eq!(d.rows[4].keys.len(), 11);
        assert!(d.has_name("k/d8") && !d.has_name("k/ans") && !d.has_name("click"));
        let all = read("{:any \"a\" :right-half \"r\" :bottom \"b\"}", None).unwrap().unwrap();
        assert_eq!([0, 1, 2].map(|i| all.rows[i].keys.len()), [26, 11, 10]);
    }

    #[test]
    fn what_is_refused() {
        for (src, tap, why) in [
            ("[]", None, ":keys: not a map"),
            ("{:d11 \"x\"}", None, ":keys: no key is called :d11"),
            ("{:k/d1 \"x\"}", None, ":keys: no key is called :k/d1"),
            ("{[] \"x\"}", None, ":keys: a name is not a keyword"),
            ("{:d1 2}", None, ":keys: a text is not a string"),
            ("{:d1 \"123456789012345678901\"}", None, ":keys: \"123456789012345678901\" is over 20 characters"),
            ("{:d1 \"x\"}", Some(":d2"), ":tap: :d2 is not a key of :keys"),
            ("{:wheel \"x\"}", Some(":wheel"), ":tap: :wheel is not a key of :keys"),
        ] {
            assert_eq!(read(src, tap).unwrap_err(), why);
        }
        let many: String = (0..25).map(|i| format!("[:d1 :d{}] \"x\" ", i % 10)).collect();
        assert!(crate::reader::read(&format!("{{{many}}}")).is_err(), "a name appears once");
        let many: String = (0..25).map(|i| format!("{:?} \"x\" ", alloc::vec![":d1"; i + 1]).replace("\":d1\"", ":d1").replace(',', "")).collect();
        assert_eq!(read(&format!("{{{many}}}"), None).unwrap_err(), ":keys: over 24 rows");
        assert_eq!(DeclaredKeys::read(None, None), Ok(None));
    }
}
