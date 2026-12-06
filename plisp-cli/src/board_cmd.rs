//! `plisp devices`, and `plisp device repl | name | pair` on a board (CADR-0293).
use crate::boards::{self, Board, Client, Link};
use crate::device::SIM;
use crate::out;
use crate::run::INTERRUPT;
use plisp_nrepl::bencode::{Dict, Value};
use rustyline::error::ReadlineError;
use rustyline::history::DefaultHistory;
use rustyline::validate::{ValidationContext, ValidationResult, Validator};
use rustyline::{Completer, Editor, Helper, Highlighter, Hinter};
use std::sync::atomic::Ordering;
use std::time::Duration;

const SHORT: Duration = Duration::from_millis(2000);
/// An eval may run up to the board's step budget; Ctrl-C stops waiting sooner.
const LONG: Duration = Duration::from_secs(120);

/// Every board within reach: USB and the network looked at together, then paired network boards asked. Generic
/// USB bridges (CH340) are asked only with `all`, or when `named` is their port.
pub fn find(all: bool, named: Option<&str>) -> Vec<Board> {
    let net = std::thread::spawn(|| boards::net_boards(Duration::from_millis(1500)));
    let named = named.map(str::to_string);
    let mut all = boards::usb_boards(&|port: &str| {
        all || named
            .as_deref()
            .is_some_and(|n| port == n || port.ends_with(&format!("/{n}")))
    });
    let mut net = net.join().unwrap_or_default();
    let asks: Vec<_> = net
        .iter()
        .map(|b| {
            let mut b = b.clone();
            std::thread::spawn(move || {
                if b.state == "paired" {
                    b.state = match boards::connect(&b).and_then(|mut c| {
                        c.op("describe", SHORT)?;
                        boards::fill_info(&mut b, &mut c, SHORT);
                        Ok(())
                    }) {
                        Ok(()) => "ready".into(),
                        Err(_) => "no answer".into(),
                    };
                }
                b
            })
        })
        .collect();
    net = asks.into_iter().filter_map(|h| h.join().ok()).collect();
    // A board on USB and on Wi-Fi at once is listed twice, once per way to reach it: both work.
    all.extend(net);
    all
}

fn cell(v: &Option<String>) -> String {
    v.clone().unwrap_or_else(|| "?".into())
}

/// The table `plisp devices` prints.
pub fn table(found: &[Board]) -> String {
    let mut rows: Vec<[String; 6]> = vec![
        [
            "NAME".into(),
            "CONNECTION".into(),
            "CHIP".into(),
            "BOARD".into(),
            "FIRMWARE".into(),
            "NREPL".into(),
        ],
        [
            SIM.into(),
            "this computer".into(),
            "-".into(),
            "simulator".into(),
            env!("CARGO_PKG_VERSION").into(),
            "ready".into(),
        ],
    ];
    for b in found {
        let board = match (&b.board, b.board_from) {
            (Some(x), "usb id") => format!("{x}? (usb id)"),
            (Some(x), _) => x.clone(),
            (None, _) => "?".into(),
        };
        rows.push([
            b.name.clone(),
            b.link.text(),
            cell(&b.chip),
            board,
            cell(&b.firmware),
            b.state.clone(),
        ]);
    }
    let mut w = [0usize; 6];
    for r in &rows {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(c.chars().count());
        }
    }
    let mut s = String::new();
    for r in &rows {
        let mut line = String::new();
        for (i, c) in r.iter().enumerate() {
            if i == 5 {
                line.push_str(c);
            } else {
                line.push_str(&format!("{c:<width$}  ", width = w[i]));
            }
        }
        s.push_str(line.trim_end());
        s.push('\n');
    }
    s
}

pub fn list(all: bool) -> i32 {
    let found = find(all, None);
    out(&table(&found));
    if found.is_empty() {
        crate::errln!(
            "No boards found. Check that the cable carries data, the board is on, and no other program (a \
             bridge, an editor, a browser tab) has its port. Boards on Wi-Fi need to be on this network."
        );
    }
    if found.iter().any(|b| b.state == "no permission") {
        crate::errln!(
            "A port said no permission. On Linux, add yourself to the dialout group (or uucp on Arch), then \
             log out and in."
        );
    }
    if found.iter().any(|b| b.state == "not asked") {
        crate::errln!(
            "A generic USB serial adapter was not asked, since opening it can restart the device behind it (an \
             ESP32-CAM, an Arduino, a printer). plisp devices --all asks it."
        );
    }
    if found.iter().any(|b| b.state == "not paired") {
        crate::errln!("To use a board over Wi-Fi, plug it in once and run plisp device pair.");
    }
    0
}

/// The board `-s` names, or the only one there is.
fn pick(serial: Option<&str>, usb_only: bool) -> Result<Board, i32> {
    let found: Vec<Board> = find(false, serial)
        .into_iter()
        .filter(|b| !usb_only || matches!(b.link, Link::Usb { .. }))
        .collect();
    // With no name, only boards that answer as p'lisp count, so an unrelated adapter does not get in the way.
    let mut hits: Vec<&Board> = match serial {
        Some(s) => found.iter().filter(|b| b.is(s)).collect(),
        None => found
            .iter()
            .filter(|b| b.state == "ready" || b.state == "paired")
            .collect(),
    };
    // A board on USB and on Wi-Fi is one board: keep the USB way, which needs no key.
    let usb_ids: Vec<String> = hits
        .iter()
        .filter(|b| matches!(b.link, Link::Usb { .. }))
        .filter_map(|b| b.id.clone())
        .collect();
    hits.retain(|b| {
        matches!(b.link, Link::Usb { .. }) || !b.id.as_ref().is_some_and(|i| usb_ids.contains(i))
    });
    match hits.as_slice() {
        [b] => Ok((*b).clone()),
        [] => {
            let what = if usb_only { "on USB " } else { "" };
            match serial {
                Some(s) => {
                    crate::errln!("plisp: no board {s} {what}found. plisp devices lists them.")
                }
                None => crate::errln!(
                    "plisp: no board {what}found. plisp devices lists them; a board behind a USB serial adapter \
                     (an ESP32-CAM) needs -s with its port."
                ),
            }
            Err(1)
        }
        many => {
            let owned: Vec<Board> = many.iter().map(|b| (*b).clone()).collect();
            crate::errln!(
                "plisp: {} boards found. Pick one with -s NAME:\n",
                many.len()
            );
            crate::errln!("{}", table(&owned).trim_end());
            Err(2)
        }
    }
}

fn open(b: &Board) -> Result<Client, i32> {
    if b.state == "busy" {
        crate::errln!(
            "plisp: {} is busy: another program (a bridge, an editor, a browser tab) has its port.",
            b.name
        );
        return Err(1);
    }
    boards::connect(b).map_err(|e| {
        crate::errln!("plisp: {e}");
        1
    })
}

#[derive(Helper, Completer, Highlighter, Hinter)]
struct Lines;

impl Validator for Lines {
    fn validate(&self, ctx: &mut ValidationContext) -> rustyline::Result<ValidationResult> {
        Ok(if crate::source::complete(ctx.input()) {
            ValidationResult::Valid(None)
        } else {
            ValidationResult::Incomplete
        })
    }
}

fn bytes_text(d: &Dict, k: &str) -> Option<String> {
    match d.get(k.as_bytes()) {
        Some(Value::Bytes(b)) => Some(String::from_utf8_lossy(b).into_owned()),
        _ => None,
    }
}

/// A REPL on a board: each form goes over the board's nREPL, in one session.
pub fn repl(serial: Option<&str>) -> i32 {
    if serial == Some(SIM) {
        crate::errln!("plisp: the simulator's REPL is plisp itself: run plisp with no arguments.");
        return 2;
    }
    let b = match pick(serial, false) {
        Ok(b) => b,
        Err(n) => return n,
    };
    let mut c = match open(&b) {
        Ok(c) => c,
        Err(n) => return n,
    };
    if let Err(e) = c.clone_session(SHORT) {
        crate::errln!("plisp: {} did not answer ({e}).", b.name);
        return 1;
    }
    crate::errln!(
        "p'lisp on {} ({}, {})  Ctrl-D to leave",
        b.name,
        b.link.text(),
        b.firmware.as_deref().unwrap_or("firmware ?")
    );
    let mut ed: Editor<Lines, DefaultHistory> = match Editor::new() {
        Ok(e) => e,
        Err(e) => {
            crate::errln!("plisp: {e}");
            return 1;
        }
    };
    ed.set_helper(Some(Lines));
    crate::IN_REPL.store(true, Ordering::Relaxed);
    let prompt = format!("{}=> ", b.name);
    loop {
        let line = match ed.readline(&prompt) {
            Ok(l) => l,
            Err(ReadlineError::Interrupted) => continue,
            Err(_) => break,
        };
        let code = line.trim();
        if code.is_empty() {
            continue;
        }
        if matches!(code, ":quit" | ":exit" | "exit" | "(exit)") {
            break;
        }
        let _ = ed.add_history_entry(&line);
        INTERRUPT.store(false, Ordering::Relaxed);
        let mut d = Dict::new();
        d.insert(b"op".to_vec(), Value::Bytes(b"eval".to_vec()));
        d.insert(b"code".to_vec(), Value::Bytes(code.as_bytes().to_vec()));
        let r = c.call_with(&mut d, LONG, &mut |r| {
            if let Some(o) = bytes_text(r, "out") {
                out(&o);
            }
            if let Some(e) = bytes_text(r, "err") {
                crate::errln!("{}", e.trim_end());
            }
            if let Some(v) = bytes_text(r, "value") {
                out(&format!("{v}\n"));
            }
        });
        match r {
            Ok(_) => {}
            Err(e) if e == boards::INTERRUPTED => {
                // Ask the board to stop; its replies to the stopped form are skipped by their id.
                let _ = c.op("interrupt", Duration::from_millis(300));
                crate::errln!("Interrupted.");
            }
            Err(e) => {
                crate::errln!("plisp: {} stopped answering ({e}).", b.name);
                return 1;
            }
        }
    }
    0
}

/// `plisp device name [NEW]`: print the board's name, or store a new one on it.
pub fn name(serial: Option<&str>, new: Option<&str>) -> i32 {
    if serial == Some(SIM) {
        crate::errln!("plisp: the simulator is always called sim.");
        return 2;
    }
    if let Some(n) = new
        && !plisp_board_name::valid(n)
    {
        crate::errln!(
            "plisp: {n} can't be a board name. Use 1 to 32 lower-case letters, digits and -, starting with a \
             letter, for example kitchen-lamp."
        );
        return 2;
    }
    let b = match pick(serial, false) {
        Ok(b) => b,
        Err(n) => return n,
    };
    let Some(n) = new else {
        out(&format!("{}\n", b.name));
        return 0;
    };
    let mut c = match open(&b) {
        Ok(c) => c,
        Err(n) => return n,
    };
    match c.eval(&format!("(board/name! \"{n}\")"), SHORT) {
        Ok(Ok(_)) => {
            out(&format!("{} is now {n}.\n", b.name));
            0
        }
        Ok(Err(e)) if e.contains("board/name!") => {
            crate::errln!(
                "plisp: {}'s firmware can't store a name yet. Update its firmware.",
                b.name
            );
            1
        }
        Ok(Err(e)) => {
            crate::errln!("plisp: {}: {e}", b.name);
            1
        }
        Err(e) => {
            crate::errln!("plisp: {} did not answer ({e}).", b.name);
            1
        }
    }
}

/// `plisp device startup [FILE…|--none]` (CADR-0311, WS-RT-23): show, set or clear what a board runs at power-on.
pub fn startup(serial: Option<&str>, files: &[String], none: bool) -> i32 {
    use crate::startup::{self as st, Starts};
    if serial == Some(SIM) {
        crate::errln!("plisp: the simulator has no startup program.");
        return 2;
    }
    // Read the files first, so a typo costs no trip to the board.
    let mut local: Vec<(String, String)> = Vec::new();
    for f in files {
        let path = std::path::Path::new(f);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !st::program_name_ok(&name) {
            crate::errln!(
                "plisp: {name} is the board's own loader name. Give your program its own name, such as \
                 rainbow.clj: its own name keeps it safe."
            );
            return 2;
        }
        if !st::board_name_ok(&name) {
            crate::errln!(
                "plisp: {name} can't be a file on the board. Use 1 to 32 of a-z, 0-9, _ and -, then .clj, such \
                 as rainbow.clj."
            );
            return 2;
        }
        if local.iter().any(|(n, _)| *n == name) {
            crate::errln!("plisp: {name} is named twice.");
            return 2;
        }
        match std::fs::read_to_string(path) {
            Ok(t) => local.push((name, t)),
            Err(e) => {
                crate::errln!("plisp: can't read {f}: {e}");
                return 1;
            }
        }
    }
    let b = match pick(serial, false) {
        Ok(b) => b,
        Err(n) => return n,
    };
    let mut c = match open(&b) {
        Ok(c) => c,
        Err(n) => return n,
    };
    let ops = match st::ops(&mut c) {
        Ok(o) => o,
        Err(e) => {
            crate::errln!("plisp: {} did not answer ({e}).", b.name);
            return 1;
        }
    };
    if !["fs-put", "fs-get", "fs-delete"]
        .iter()
        .all(|o| ops.iter().any(|x| x == o))
    {
        crate::errln!(
            "plisp: {}'s firmware is too old to keep a startup program. Update its firmware.",
            b.name
        );
        return 1;
    }
    let r = if none {
        st::delete_file(&mut c, st::STARTUP).map(|()| {
            format!(
                "{} starts nothing now. Its other files stay on it.\n",
                b.name
            )
        })
    } else if local.is_empty() {
        st::get_file(&mut c, st::STARTUP).map(|t| match st::starts_of(t.as_deref()) {
            Starts::Files(f) if f.is_empty() => format!("{} starts nothing\n", b.name),
            Starts::Files(f) => format!("{} starts {}\n", b.name, f.join(", ")),
            Starts::Custom => format!("{} runs its own main.clj\n", b.name),
        })
    } else {
        st::save(&mut c, &local).map(|saved| {
            let mut m = format!("{} now starts {} at power-on.\n", b.name, saved.files.join(", "));
            for ((asked, _), got) in local.iter().zip(&saved.files) {
                if asked != got {
                    m.push_str(&format!(
                        "{asked} went in as {got}: the board's {asked} holds something else, and it stays.\n"
                    ));
                }
            }
            if let Some(k) = saved.kept {
                m.push_str(&format!("Its own main.clj was kept as {k}.\n"));
            }
            m
        })
    };
    match r {
        Ok(m) => {
            out(&m);
            0
        }
        Err(e) => {
            crate::errln!("plisp: {}: {e}", b.name);
            1
        }
    }
}

/// `plisp device pair`: over USB, copy the key the board made for its Wi-Fi nREPL (`(board/wifi-key)`, made when
/// its setup page is saved; WS-FW-16 §5) to `<plisp home>/keys/<id>.key`. Nothing is written to the board.
pub fn pair(serial: Option<&str>) -> i32 {
    let b = match pick(serial, true) {
        Ok(b) => b,
        Err(n) => return n,
    };
    let Some(id) = b.id.clone() else {
        crate::errln!(
            "plisp: {}'s firmware does not say its id yet, so it can't be paired.",
            b.name
        );
        return 1;
    };
    let Some(file) = boards::key_file(&id) else {
        crate::errln!("plisp: can't find a folder for keys. Set PLISP_HOME to one.");
        return 1;
    };
    let mut c = match open(&b) {
        Ok(c) => c,
        Err(n) => return n,
    };
    let printed = match c.eval("(board/wifi-key)", SHORT) {
        Ok(Ok(v)) => v,
        Ok(Err(e)) if e.contains("board/wifi-key") => {
            crate::errln!(
                "plisp: {}'s firmware can't pair yet. Update its firmware.",
                b.name
            );
            return 1;
        }
        Ok(Err(e)) => {
            crate::errln!("plisp: {}: {e}", b.name);
            return 1;
        }
        Err(e) => {
            crate::errln!("plisp: {} did not answer ({e}).", b.name);
            return 1;
        }
    };
    let hex = match calc_core::reader::read(&printed) {
        Ok(calc_core::value::Form::Str(k)) if boards::parse_key(&k).is_some() => k.to_string(),
        Ok(calc_core::value::Form::Nil) => {
            crate::errln!(
                "plisp: {} has no Wi-Fi key yet. Set up its Wi-Fi first (its plisp-setup page), then pair.",
                b.name
            );
            return 1;
        }
        _ => {
            crate::errln!("plisp: {} gave a key plisp can't read.", b.name);
            return 1;
        }
    };
    let r = write_key(&file, &hex);
    hex.into_bytes().fill(0);
    match r {
        Ok(()) => {
            out(&format!(
                "Paired {}. plisp device repl {} now works over Wi-Fi too.\n",
                b.name, b.name
            ));
            0
        }
        Err(e) => {
            crate::errln!("plisp: {} could not be saved: {e}", file.display());
            1
        }
    }
}

/// Write the key to a new file that only this user can read, then move it into place, so a key file is never half
/// written and an old, wider mode never survives.
fn write_key(file: &std::path::Path, hex: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = file.parent().ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let tmp = file.with_extension(format!("key.{}.tmp", std::process::id()));
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let r = o.open(&tmp).and_then(|mut f| {
        f.write_all(hex.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()
    });
    let r = r.and_then(|()| std::fs::rename(&tmp, file));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_file_is_replaced_whole_and_private() {
        let dir = std::env::temp_dir().join(format!("plisp-keys-{}", std::process::id()));
        let file = dir.join("keys").join("abc.key");
        write_key(&file, &"ab".repeat(32)).unwrap();
        write_key(&file, &"cd".repeat(32)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            "cd".repeat(32)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn table_lines_up() {
        let b = Board {
            name: "plucky-fig".into(),
            id: Some("dc5475c3a1b0".into()),
            chip: Some("esp32s3 r0.1".into()),
            board: Some("esp32s3-feather".into()),
            board_from: "build",
            firmware: Some("0.1.3".into()),
            link: Link::Usb {
                port: "/dev/ttyACM0".into(),
            },
            state: "ready".into(),
        };
        let mut c = b.clone();
        c.name = "?".into();
        c.board = Some("CH340".into());
        c.board_from = "usb id";
        c.chip = None;
        c.state = "no answer".into();
        let t = table(&[b, c]);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with("NAME        CONNECTION"), "{t}");
        assert!(
            lines[2].contains("plucky-fig  usb /dev/ttyACM0  esp32s3 r0.1  esp32s3-feather"),
            "{t}"
        );
        assert!(
            lines[3].contains("CH340? (usb id)") && lines[3].ends_with("no answer"),
            "{t}"
        );
        assert_eq!(lines[1].find("this computer"), lines[2].find("usb "));
    }
}
