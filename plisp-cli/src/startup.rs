//! A board's startup program (CADR-0311, contract request WS-RT-23): `plisp device startup [FILE…|--none]`.
//!
//! At power-on a board runs `main.clj` from its file store (WS-FW-22). The tools never put a person's program in
//! `main.clj`: they save it under its own name and write a slim `main.clj` of `load-file` lines. The loader text and
//! the rule for reading it match the workbench's `web/public/js/workbench-startup.js` (`loaderText`, `startsOf`), so
//! either tool reads what the other wrote.
use crate::boards::Client;
use plisp_nrepl::bencode::{Dict, Value};
use std::time::Duration;

pub const STARTUP: &str = "main.clj";
pub const BACKUP: &str = "main-before.clj";
/// Bytes of a file in one `fs-put`, as the workbench sends (the board takes up to 4096, WS-FW-22).
pub const CHUNK: usize = 2048;
const WAIT: Duration = Duration::from_secs(5);

/// The workbench writes the same first line; comments are not read back, so only the second line differs.
const HEAD: &str = ";; Startup program: this board runs it when it starts.\n\
;; Written by plisp device startup. \"plisp device startup --none\" deletes this file; your program's own files stay.\n";

/// A board file name: `[a-z0-9_-]{1,32}.clj` (WS-FW-22 §2).
pub fn board_name_ok(f: &str) -> bool {
    f.strip_suffix(".clj").is_some_and(|stem| {
        (1..=32).contains(&stem.len())
            && stem
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
    })
}

/// The slim `main.clj` that loads `files`, in order.
pub fn loader_text(files: &[String]) -> String {
    let mut s = String::from(HEAD);
    for f in files {
        s.push_str(&format!("(load-file \"{f}\")\n"));
    }
    s
}

/// What a `main.clj` starts, as the workbench's `startsOf` reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum Starts {
    Files(Vec<String>),
    /// Someone wrote their own: anything other than comments and `load-file` lines.
    Custom,
}

pub fn starts_of(text: Option<&str>) -> Starts {
    let Some(text) = text else {
        return Starts::Files(vec![]);
    };
    // As the workbench: `split(/\r?\n|\r/)`, then `l.replace(/;.*$/, '').trim()`. JS's `.` stops at U+2028 and
    // U+2029 too, so a comment is cut at the first `;` after the last of those; JS's trim also drops a byte-order mark.
    let body: Vec<&str> = text
        .split("\r\n")
        .flat_map(|l| l.split(['\n', '\r']))
        .map(|l| {
            let from = l
                .rfind(['\u{2028}', '\u{2029}'])
                .map_or(0, |r| r + '\u{2028}'.len_utf8());
            let cut = l[from..].find(';').map_or(l.len(), |i| from + i);
            l[..cut].trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        })
        .filter(|l| !l.is_empty())
        .collect();
    let body = body.join(" ");
    if body.is_empty() {
        return Starts::Files(vec![]);
    }
    // Each `(load-file "name.clj")`, spaces allowed inside the parentheses; anything else makes it custom.
    let (mut files, mut rest) = (Vec::new(), body.as_str());
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(r) = rest.strip_prefix('(') else {
            return Starts::Custom;
        };
        let Some(r) = r.trim_start().strip_prefix("load-file") else {
            return Starts::Custom;
        };
        if !r.starts_with(char::is_whitespace) {
            return Starts::Custom;
        }
        let Some(r) = r.trim_start().strip_prefix('"') else {
            return Starts::Custom;
        };
        let Some(end) = r.find('"') else {
            return Starts::Custom;
        };
        let f = &r[..end];
        if !board_name_ok(f) {
            return Starts::Custom;
        }
        let Some(r) = r[end + 1..].trim_start().strip_prefix(')') else {
            return Starts::Custom;
        };
        files.push(f.to_string());
        rest = r;
    }
    if files.is_empty() {
        Starts::Custom
    } else {
        Starts::Files(files)
    }
}

/// `rainbow.clj`, else `rainbow-2.clj`, `rainbow-3.clj`…: the first name `ok` takes (the workbench's `freeName`).
pub fn free_name(
    file: &str,
    ok: &mut dyn FnMut(&str) -> Result<bool, String>,
) -> Result<String, String> {
    let stem = &file[..file.len() - 4];
    for i in 1..100 {
        let f = if i == 1 {
            file.to_string()
        } else {
            let n = i.to_string();
            let keep = stem.len().min(32 - n.len() - 1);
            format!("{}-{n}.clj", &stem[..keep])
        };
        if ok(&f)? {
            return Ok(f);
        }
    }
    Err(format!("no free name for {file} on the board"))
}

/// May the person's own file have this name on the board: not the loader's, not a backup's.
pub fn program_name_ok(f: &str) -> bool {
    f != STARTUP && !f.starts_with("main-before")
}

// ------------------------------------------------------------------ the file ops (WS-FW-22 §2)

fn statuses(r: &Dict) -> Vec<String> {
    match r.get(b"status".as_slice()) {
        Some(Value::List(l)) => l
            .iter()
            .filter_map(|v| match v {
                Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
                _ => None,
            })
            .collect(),
        _ => vec![],
    }
}

fn failure(rs: &[Dict]) -> Option<String> {
    rs.iter().find_map(|r| {
        let st = statuses(r);
        let bad = st
            .iter()
            .any(|s| s == "error" || s == "eval-error" || s == "unknown-op");
        let err = ["err", "ex"]
            .iter()
            .find_map(|k| match r.get(k.as_bytes()) {
                Some(Value::Bytes(b)) => Some(String::from_utf8_lossy(b).trim().to_string()),
                _ => None,
            });
        (bad || err.is_some()).then(|| err.unwrap_or_else(|| st.join(" ")))
    })
}

fn missing(rs: &[Dict]) -> bool {
    rs.iter()
        .any(|r| statuses(r).iter().any(|s| s == "missing"))
}

fn req(op: &str, file: &str) -> Dict {
    let mut d = Dict::new();
    d.insert(b"op".to_vec(), Value::Bytes(op.as_bytes().to_vec()));
    d.insert(b"file".to_vec(), Value::Bytes(file.as_bytes().to_vec()));
    d
}

/// The ops `describe` lists.
pub fn ops(c: &mut Client) -> Result<Vec<String>, String> {
    let rs = c.op("describe", WAIT)?;
    Ok(rs
        .iter()
        .find_map(|r| match r.get(b"ops".as_slice()) {
            Some(Value::Dict(d)) => Some(
                d.keys()
                    .map(|k| String::from_utf8_lossy(k).into_owned())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default())
}

/// A file's text, or None when the board has no such file.
pub fn get_file(c: &mut Client, file: &str) -> Result<Option<String>, String> {
    match get_bytes(c, file)? {
        None => Ok(None),
        Some(b) => String::from_utf8(b)
            .map(Some)
            .map_err(|_| format!("{file} on the board is not UTF-8 text")),
    }
}

/// A file's bytes, or None when the board has no such file.
pub fn get_bytes(c: &mut Client, file: &str) -> Result<Option<Vec<u8>>, String> {
    let mut bytes = Vec::new();
    for _ in 0..512 {
        let mut d = req("fs-get", file);
        d.insert(b"offset".to_vec(), Value::Int(bytes.len() as i64));
        let rs = c.call(d, WAIT)?;
        if missing(&rs) {
            return Ok(None);
        }
        if let Some(e) = failure(&rs) {
            return Err(format!("the board did not read {file} ({e})"));
        }
        let r = rs
            .iter()
            .find(|r| r.contains_key(b"data".as_slice()))
            .cloned()
            .unwrap_or_default();
        let data = match r.get(b"data".as_slice()) {
            Some(Value::Bytes(b)) => b.clone(),
            _ => vec![],
        };
        bytes.extend_from_slice(&data);
        let size = plisp_nrepl::bencode::int(&r, "size");
        if let Some(next) = plisp_nrepl::bencode::int(&r, "next")
            && next as usize != bytes.len()
        {
            return Err(format!("the board's parts of {file} did not line up"));
        }
        if data.is_empty() || size.is_none_or(|s| bytes.len() as i64 >= s) {
            return Ok(Some(bytes));
        }
    }
    Err(format!("{file} on the board is larger than the store"))
}

/// Write a file in parts at rising offsets; the last carries `done 1`, and only then does the board swap it in.
pub fn put_file(c: &mut Client, file: &str, text: &str) -> Result<(), String> {
    put_bytes(c, file, text.as_bytes())
}

pub fn put_bytes(c: &mut Client, file: &str, b: &[u8]) -> Result<(), String> {
    if !board_name_ok(file) {
        return Err(format!("{file} is not a board file name"));
    }
    let mut offset = 0;
    loop {
        let end = (offset + CHUNK).min(b.len());
        let last = end == b.len();
        let mut d = req("fs-put", file);
        d.insert(b"offset".to_vec(), Value::Int(offset as i64));
        d.insert(b"data".to_vec(), Value::Bytes(b[offset..end].to_vec()));
        if last {
            d.insert(b"done".to_vec(), Value::Int(1));
        }
        let rs = c.call(d, WAIT)?;
        if let Some(e) = failure(&rs) {
            return Err(format!("the board did not save {file} ({e})"));
        }
        if last {
            return Ok(());
        }
        offset = end;
    }
}

/// Delete a file; one that is not there is fine.
pub fn delete_file(c: &mut Client, file: &str) -> Result<(), String> {
    let rs = c.call(req("fs-delete", file), WAIT)?;
    if missing(&rs) {
        return Ok(());
    }
    match failure(&rs) {
        Some(e) => Err(format!("the board did not remove {file} ({e})")),
        None => Ok(()),
    }
}

/// What `save` did.
#[derive(Debug, PartialEq)]
pub struct Saved {
    /// The board names the files took, in load order.
    pub files: Vec<String>,
    /// Where a hand-made `main.clj` was kept, if there was one.
    pub kept: Option<String>,
}

/// Save each `(name, text)` under its own name (or `<name>-2.clj` when the board holds something else there that does
/// not start now), then point `main.clj` at them. `main.clj` is read first; a hand-made one is copied to
/// `main-before.clj` (or `-2`…) before it is replaced.
pub fn save(c: &mut Client, files: &[(String, String)]) -> Result<Saved, String> {
    let now_bytes = get_bytes(c, STARTUP)?;
    let now = match &now_bytes {
        None => Starts::Files(vec![]),
        Some(b) => match std::str::from_utf8(b) {
            Ok(t) => starts_of(Some(t)),
            Err(_) => Starts::Custom,
        },
    };
    let mut kept = None;
    if now == Starts::Custom {
        let text = now_bytes.clone().unwrap_or_default();
        // A backup that already holds this text (an earlier try that failed later) is used again.
        let k = free_name(BACKUP, &mut |f| {
            Ok(get_bytes(c, f)?.is_none_or(|b| b == text))
        })?;
        put_bytes(c, &k, &text)?;
        kept = Some(k);
    }
    let starting = match &now {
        Starts::Files(f) => f.clone(),
        Starts::Custom => vec![],
    };
    // Pick every name first. A board file that holds something else and is not what starts now is never written.
    let mut taken: Vec<String> = Vec::new();
    for (name, text) in files {
        let f = free_name(name, &mut |f| {
            if !program_name_ok(f) || taken.iter().any(|t| t == f) {
                return Ok(false);
            }
            let there = get_bytes(c, f)?;
            Ok(there.is_none_or(|b| b == text.as_bytes()) || starting.iter().any(|s| s == f))
        })?;
        taken.push(f);
    }
    // New files first, then the ones the board starts now, then main.clj: a failure before the last step leaves the
    // board starting what it started before, with as few of its files changed as possible.
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|&i| starting.contains(&taken[i]));
    let mut written: Vec<&str> = Vec::new();
    for i in order {
        if let Err(e) = put_file(c, &taken[i], &files[i].1) {
            let done = if written.is_empty() {
                String::new()
            } else {
                format!(
                    " {} already went in; main.clj is unchanged.",
                    written.join(", ")
                )
            };
            return Err(format!("{e}.{done}"));
        }
        written.push(&taken[i]);
    }
    put_file(c, STARTUP, &loader_text(&taken))?;
    Ok(Saved { files: taken, kept })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_workbench_writes() {
        // The workbench's loaderText("rainbow.clj"), byte for byte.
        let wb = ";; Startup program: this board runs it when it starts.\n;; Written by the workbench. \"No startup program\" deletes this file; your program's own file stays.\n(load-file \"rainbow.clj\")\n";
        assert_eq!(
            starts_of(Some(wb)),
            Starts::Files(vec!["rainbow.clj".into()])
        );
        let ours = loader_text(&["a.clj".into(), "b-2.clj".into()]);
        assert_eq!(
            starts_of(Some(&ours)),
            Starts::Files(vec!["a.clj".into(), "b-2.clj".into()])
        );
        assert_eq!(starts_of(None), Starts::Files(vec![]));
        assert_eq!(starts_of(Some(";; nothing\n\n")), Starts::Files(vec![]));
        assert_eq!(
            starts_of(Some("( load-file  \"x.clj\" ) ; hi")),
            Starts::Files(vec!["x.clj".into()])
        );
        assert_eq!(starts_of(Some("(led/fill! 255 0 0)")), Starts::Custom);
        assert_eq!(
            starts_of(Some("(load-file \"x.clj\") (led/show!)")),
            Starts::Custom
        );
        assert_eq!(starts_of(Some("(load-file \"X.clj\")")), Starts::Custom);
        assert_eq!(starts_of(Some("(load-filex \"x.clj\")")), Starts::Custom);
        // As the workbench (PR 1075, 45ff9a7): CRLF and CR end lines, so their comments are cut.
        assert_eq!(
            starts_of(Some(";; mine\r\n(load-file \"lib.clj\")\r\n")),
            Starts::Files(vec!["lib.clj".into()])
        );
        assert_eq!(
            starts_of(Some(";; mine\r(load-file \"lib.clj\") ; ok\r")),
            Starts::Files(vec!["lib.clj".into()])
        );
        assert_eq!(
            starts_of(Some("(load-file \"lib.clj\")\r\n")),
            Starts::Files(vec!["lib.clj".into()])
        );
        assert_eq!(
            starts_of(Some("\u{feff}(load-file \"lib.clj\")")),
            Starts::Files(vec!["lib.clj".into()])
        );
    }

    #[test]
    fn names() {
        assert!(board_name_ok("rainbow.clj") && board_name_ok("a_b-2.clj"));
        assert!(
            !board_name_ok("Rainbow.clj") && !board_name_ok(".clj") && !board_name_ok("a.cljs")
        );
        assert!(!board_name_ok(&format!("{}.clj", "a".repeat(33))));
        let mut seen = vec![];
        let f = free_name("rainbow.clj", &mut |f| {
            seen.push(f.to_string());
            Ok(seen.len() == 3)
        })
        .unwrap();
        assert_eq!(f, "rainbow-3.clj");
        let long = format!("{}.clj", "a".repeat(32));
        let f = free_name(&long, &mut |f| Ok(f != long)).unwrap();
        assert!(board_name_ok(&f) && f.ends_with("-2.clj"), "{f}");
    }
}

/// A fake board with WS-FW-22's file ops over TCP (loopback, like USB): a scripted double, since the shared nREPL core
/// has no file ops of its own.
#[cfg(test)]
mod fake_store {
    use super::*;
    use plisp_nrepl::bencode;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};

    pub type Store = Arc<Mutex<BTreeMap<String, Vec<u8>>>>;

    fn reply(id: &Value, fields: Vec<(&str, Value)>, status: &[&str]) -> Vec<u8> {
        let mut d = Dict::new();
        d.insert(b"id".to_vec(), id.clone());
        for (k, v) in fields {
            d.insert(k.as_bytes().to_vec(), v);
        }
        d.insert(
            b"status".to_vec(),
            Value::List(
                status
                    .iter()
                    .map(|s| Value::Bytes(s.as_bytes().to_vec()))
                    .collect(),
            ),
        );
        bencode::encode(&d)
    }

    /// Serve one connection; `with_ops` false is a firmware without the file ops.
    pub fn start(store: Store, with_ops: bool) -> u16 {
        start_failing(store, with_ops, usize::MAX)
    }

    /// As `start`, and the `fail_put`-th `fs-put` (from 1) answers "store full".
    pub fn start_failing(store: Store, with_ops: bool, fail_put: usize) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut temp: BTreeMap<String, Vec<u8>> = BTreeMap::new();
            let mut puts = 0;
            loop {
                let n = match crate::boards::frame_len(&buf) {
                    Ok(Some(n)) => n,
                    _ => {
                        let mut c = [0u8; 4096];
                        match s.read(&mut c) {
                            Ok(0) | Err(_) => return,
                            Ok(k) => buf.extend_from_slice(&c[..k]),
                        }
                        continue;
                    }
                };
                let m = bencode::decode_lenient(&buf.drain(..n).collect::<Vec<_>>()).unwrap();
                let id = m.get(b"id".as_slice()).cloned().unwrap_or(Value::Int(0));
                let op = bencode::text(&m, "op").unwrap_or("").to_string();
                let file = bencode::text(&m, "file").unwrap_or("").to_string();
                let off = bencode::int(&m, "offset").unwrap_or(0) as usize;
                let mut st = store.lock().unwrap();
                let out = match op.as_str() {
                    "describe" => {
                        let mut ops = Dict::new();
                        let names: &[&str] = if with_ops {
                            &["eval", "fs-put", "fs-get", "fs-delete", "fs-list"]
                        } else {
                            &["eval"]
                        };
                        for o in names {
                            ops.insert(o.as_bytes().to_vec(), Value::Dict(Dict::new()));
                        }
                        reply(&id, vec![("ops", Value::Dict(ops))], &["done"])
                    }
                    _ if !with_ops => reply(&id, vec![], &["error", "unknown-op", "done"]),
                    _ if !board_name_ok(&file) => reply(
                        &id,
                        vec![("err", Value::Bytes(b"bad name".to_vec()))],
                        &["error", "done"],
                    ),
                    "fs-get" => match st.get(&file) {
                        None => reply(&id, vec![], &["missing", "done"]),
                        Some(b) => {
                            // Small parts, to exercise the offsets.
                            let end = (off + 300).min(b.len());
                            reply(
                                &id,
                                vec![
                                    ("data", Value::Bytes(b[off..end].to_vec())),
                                    ("size", Value::Int(b.len() as i64)),
                                    ("next", Value::Int(end as i64)),
                                ],
                                &["done"],
                            )
                        }
                    },
                    "fs-put"
                        if {
                            puts += 1;
                            puts == fail_put
                        } =>
                    {
                        temp.remove(&file);
                        reply(
                            &id,
                            vec![("err", Value::Bytes(b"store full".to_vec()))],
                            &["error", "done"],
                        )
                    }
                    "fs-put" => {
                        let t = temp.entry(file.clone()).or_default();
                        if off == 0 {
                            t.clear();
                        }
                        if off != t.len() {
                            reply(
                                &id,
                                vec![("err", Value::Bytes(b"offset".to_vec()))],
                                &["error", "done"],
                            )
                        } else {
                            if let Some(Value::Bytes(d)) = m.get(b"data".as_slice()) {
                                t.extend_from_slice(d);
                            }
                            let next = t.len() as i64;
                            if bencode::int(&m, "done") == Some(1) {
                                st.insert(file.clone(), temp.remove(&file).unwrap());
                            }
                            reply(&id, vec![("next", Value::Int(next))], &["done"])
                        }
                    }
                    "fs-delete" => match st.remove(&file) {
                        Some(_) => reply(&id, vec![], &["done"]),
                        None => reply(&id, vec![], &["missing", "done"]),
                    },
                    _ => reply(&id, vec![], &["error", "unknown-op", "done"]),
                };
                drop(st);
                let _ = s.write_all(&out);
            }
        });
        port
    }

    pub fn client(port: u16) -> Client {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        Client::new(Box::new(s), None)
    }
}

#[cfg(test)]
mod store_tests {
    use super::fake_store::{Store, client, start};
    use super::*;

    fn board(files: &[(&str, &str)]) -> (Store, Client) {
        let store: Store = Default::default();
        for (f, t) in files {
            store
                .lock()
                .unwrap()
                .insert(f.to_string(), t.as_bytes().to_vec());
        }
        let port = start(store.clone(), true);
        (store, client(port))
    }

    fn text(s: &Store, f: &str) -> Option<String> {
        s.lock()
            .unwrap()
            .get(f)
            .map(|b| String::from_utf8(b.clone()).unwrap())
    }

    #[test]
    fn saves_the_program_under_its_own_name_and_a_slim_loader() {
        let (s, mut c) = board(&[]);
        assert!(ops(&mut c).unwrap().iter().any(|o| o == "fs-put"));
        let big = "(def x \"é🌈\")\n".repeat(300); // more than one part, characters split across parts
        let saved = save(&mut c, &[("rainbow.clj".into(), big.clone())]).unwrap();
        assert_eq!(
            saved,
            Saved {
                files: vec!["rainbow.clj".into()],
                kept: None
            }
        );
        assert_eq!(text(&s, "rainbow.clj").as_deref(), Some(big.as_str()));
        let main = text(&s, STARTUP).unwrap();
        assert_eq!(
            starts_of(Some(&main)),
            Starts::Files(vec!["rainbow.clj".into()])
        );
        assert_eq!(
            get_file(&mut c, "rainbow.clj").unwrap().as_deref(),
            Some(big.as_str())
        );
        // Again with new text: rainbow.clj is what starts now, so it is replaced in place.
        save(&mut c, &[("rainbow.clj".into(), "(def y 2)".into())]).unwrap();
        assert_eq!(text(&s, "rainbow.clj").as_deref(), Some("(def y 2)"));
    }

    #[test]
    fn keeps_a_hand_made_main_and_never_overwrites_another_file() {
        let (s, mut c) = board(&[
            ("main.clj", "(led/fill! 255 0 0) (led/show!)"),
            ("main-before.clj", "older"),
            ("rainbow.clj", "someone else's rainbow"),
        ]);
        let saved = save(
            &mut c,
            &[
                ("rainbow.clj".into(), "mine".into()),
                ("ring.clj".into(), "ring".into()),
            ],
        )
        .unwrap();
        assert_eq!(saved.files, ["rainbow-2.clj", "ring.clj"]);
        assert_eq!(saved.kept.as_deref(), Some("main-before-2.clj"));
        assert_eq!(
            text(&s, "rainbow.clj").as_deref(),
            Some("someone else's rainbow")
        );
        assert_eq!(text(&s, "main-before.clj").as_deref(), Some("older"));
        assert_eq!(
            text(&s, "main-before-2.clj").as_deref(),
            Some("(led/fill! 255 0 0) (led/show!)")
        );
        assert_eq!(
            starts_of(text(&s, STARTUP).as_deref()),
            Starts::Files(vec!["rainbow-2.clj".into(), "ring.clj".into()])
        );
    }

    #[test]
    fn a_failed_save_leaves_the_board_starting_what_it_did() {
        let store: Store = Default::default();
        for (f, t) in [("main.clj", "(load-file \"a.clj\")"), ("a.clj", "old a")] {
            store
                .lock()
                .unwrap()
                .insert(f.into(), t.as_bytes().to_vec());
        }
        // Puts: b.clj (new, first), then a.clj fails.
        let port = super::fake_store::start_failing(store.clone(), true, 2);
        let mut c = client(port);
        let e = save(
            &mut c,
            &[
                ("a.clj".into(), "new a".into()),
                ("b.clj".into(), "b".into()),
            ],
        )
        .unwrap_err();
        assert!(
            e.contains("store full") && e.contains("b.clj already went in"),
            "{e}"
        );
        assert_eq!(text(&store, "a.clj").as_deref(), Some("old a"));
        assert_eq!(
            text(&store, STARTUP).as_deref(),
            Some("(load-file \"a.clj\")")
        );
    }

    #[test]
    fn a_file_with_the_same_text_is_used_again_and_bytes_are_compared() {
        let (s, mut c) = board(&[("lib.clj", "same"), ("odd.clj", "")]);
        s.lock().unwrap().insert("odd.clj".into(), vec![0xff, 0xfe]);
        let saved = save(
            &mut c,
            &[
                ("lib.clj".into(), "same".into()),
                ("odd.clj".into(), "x".into()),
            ],
        )
        .unwrap();
        assert_eq!(saved.files, ["lib.clj", "odd-2.clj"]);
        assert_eq!(s.lock().unwrap().get("odd.clj").unwrap(), &vec![0xff, 0xfe]);
    }

    #[test]
    fn none_deletes_main_only() {
        let (s, mut c) = board(&[("main.clj", "(load-file \"a.clj\")"), ("a.clj", "a")]);
        delete_file(&mut c, STARTUP).unwrap();
        delete_file(&mut c, STARTUP).unwrap(); // already gone is fine
        assert_eq!(text(&s, STARTUP), None);
        assert_eq!(text(&s, "a.clj").as_deref(), Some("a"));
        assert_eq!(get_file(&mut c, STARTUP).unwrap(), None);
    }

    #[test]
    fn old_firmware_has_no_file_ops() {
        let port = start(Store::default(), false);
        let mut c = client(port);
        assert!(!ops(&mut c).unwrap().iter().any(|o| o == "fs-put"));
        assert!(
            put_file(&mut c, "a.clj", "x")
                .unwrap_err()
                .contains("unknown-op")
        );
    }
}
