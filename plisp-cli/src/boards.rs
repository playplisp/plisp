//! Boards the computer can reach: on USB serial and on the network (CADR-0293; contract request WS-FW-16).
//!
//! A USB serial port whose USB id belongs to a board p'lisp runs on is opened with DTR and RTS low (so an ESP32's
//! auto-reset does not fire), asked `describe`, then `(board/info)`. Over USB the board admits the computer as
//! loopback (CADR-0288). A board on the network announces `_plisp._tcp` over mDNS with its id, chip, board and
//! firmware in TXT (WS-FW-16 §3); its nREPL answers only messages signed with the key `plisp device pair` gave it
//! (CADR-0231 `Auth::Mac`), so a board with no key here is listed as `not paired`.
use calc_core::value::Form;
use plisp_nrepl::bencode::{self, Dict, Value};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The mDNS service a p'lisp board announces (WS-FW-16 §3).
pub const SERVICE: &str = "_plisp._tcp.local.";

/// USB ids of boards p'lisp runs on (WS-FW-16 §4). A pid of `None` takes any product of that vendor.
/// Generic USB serial bridges: Arduino clones, printers and the ESP32-CAM's adapter all use them, and opening one on
/// Linux or macOS can restart what is behind it. They are asked only with `plisp devices --all` or `-s PORT`.
pub fn generic(maker: &str) -> bool {
    matches!(maker, "CH340" | "CH9102" | "CP2102")
}

const USB_IDS: &[(u16, Option<u16>, &str)] = &[
    (0x303a, Some(0x1001), "Espressif USB serial"),
    (0x239a, None, "Adafruit"),
    (0x2e8a, None, "Raspberry Pi"),
    // The calculator's development id (docs/workstreams/WS-FW/usb-ids.md §1). Its product id will be 2e8a:1xxx,
    // which the Raspberry Pi line above covers.
    (0x1209, Some(0x0001), "p'lisp calc (dev)"),
    (0x1a86, Some(0x7523), "CH340"),
    (0x1a86, Some(0x55d4), "CH9102"),
    (0x10c4, Some(0xea60), "CP2102"),
];

/// The error a Ctrl-C during a call gives.
pub const INTERRUPTED: &str = "interrupted";

/// How a board is reached.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Usb { port: String },
    Net { addr: IpAddr, port: u16 },
}

impl Link {
    pub fn text(&self) -> String {
        match self {
            Link::Usb { port } => format!("usb {port}"),
            Link::Net { addr, port } => format!("wifi {addr}:{port}"),
        }
    }
}

/// One board, as `plisp devices` lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub name: String,
    pub id: Option<String>,
    pub chip: Option<String>,
    pub board: Option<String>,
    /// Where `board` came from: `build` (the firmware says) or `usb id` (only the vendor's id).
    pub board_from: &'static str,
    pub firmware: Option<String>,
    pub link: Link,
    /// `ready`, `busy`, `no answer`, `not paired`, `no permission`.
    pub state: String,
}

impl Board {
    /// Does `-s WHAT` name this board: its name, id, port, or address.
    pub fn is(&self, what: &str) -> bool {
        let w = what.trim_end_matches(".local");
        self.name == w
            || self.id.as_deref() == Some(w)
            || match &self.link {
                Link::Usb { port } => port == what || port.ends_with(&format!("/{what}")),
                Link::Net { addr, .. } => addr.to_string() == what,
            }
    }
}

// ------------------------------------------------------------------ the nREPL client

/// A byte stream to a board: a serial port or a TCP socket, each with a read timeout.
pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// An nREPL client over one stream. With a key it signs every request and checks every reply (CADR-0231 §2).
pub struct Client {
    io: Box<dyn Stream>,
    buf: Vec<u8>,
    key: Option<[u8; 32]>,
    client: String,
    epoch: Vec<u8>,
    seq: i64,
    n: u64,
    pub session: Option<String>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Some(k) = self.key.as_mut() {
            k.fill(0);
        }
    }
}

fn text(d: &Dict, k: &str) -> Option<String> {
    bencode::text(d, k).map(str::to_string)
}

fn statuses(d: &Dict) -> Vec<String> {
    match d.get(b"status".as_slice()) {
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

fn put(d: &mut Dict, k: &str, v: &str) {
    d.insert(k.as_bytes().to_vec(), Value::Bytes(v.as_bytes().to_vec()));
}

/// The length of the first whole bencode value in `b`, `Ok(None)` if more bytes are needed, `Err` if `b` cannot
/// start one.
pub fn frame_len(b: &[u8]) -> Result<Option<usize>, ()> {
    fn value(b: &[u8], i: usize, depth: u32) -> Result<Option<usize>, ()> {
        if depth > 64 {
            return Err(());
        }
        let Some(&c) = b.get(i) else { return Ok(None) };
        match c {
            b'i' => match b[i..].iter().position(|&x| x == b'e') {
                Some(p) => Ok(Some(i + p + 1)),
                None => Ok(None),
            },
            b'l' | b'd' => {
                let mut j = i + 1;
                loop {
                    match b.get(j) {
                        None => return Ok(None),
                        Some(b'e') => return Ok(Some(j + 1)),
                        Some(_) => match value(b, j, depth + 1)? {
                            Some(k) => j = k,
                            None => return Ok(None),
                        },
                    }
                }
            }
            b'0'..=b'9' => {
                let Some(p) = b[i..].iter().position(|&x| x == b':') else {
                    return Ok(None);
                };
                let n: usize = std::str::from_utf8(&b[i..i + p])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or(())?;
                if n > plisp_nrepl::Config::MAX_MESSAGE {
                    return Err(());
                }
                let end = i + p + 1 + n;
                Ok((end <= b.len()).then_some(end))
            }
            _ => Err(()),
        }
    }
    value(b, 0, 0)
}

impl Client {
    pub fn new(io: Box<dyn Stream>, key: Option<[u8; 32]>) -> Client {
        let pid = std::process::id();
        Client {
            io,
            buf: Vec::new(),
            key,
            client: format!("plisp-{pid}-{}", now_ms()),
            epoch: vec![0; 16],
            seq: 0,
            n: 0,
            session: None,
        }
    }

    /// The next whole message from the board, or None when `until` passes. Bytes that cannot start a message
    /// (a panic line on the serial port) are skipped.
    fn read_msg(&mut self, until: Instant) -> Result<Option<Dict>, String> {
        loop {
            let start = self
                .buf
                .iter()
                .position(|&c| c == b'd')
                .unwrap_or(self.buf.len());
            self.buf.drain(..start);
            if self.buf.len() > plisp_nrepl::Config::MAX_MESSAGE + 1024 {
                self.buf.clear();
            }
            match frame_len(&self.buf) {
                Ok(Some(n)) => {
                    let bytes: Vec<u8> = self.buf.drain(..n).collect();
                    if let Ok(d) = bencode::decode_lenient(&bytes) {
                        return Ok(Some(d));
                    }
                    continue;
                }
                Ok(None) => {}
                Err(()) => {
                    self.buf.remove(0);
                    continue;
                }
            }
            if Instant::now() >= until {
                return Ok(None);
            }
            if crate::run::INTERRUPT.swap(false, std::sync::atomic::Ordering::Relaxed) {
                return Err(INTERRUPTED.into());
            }
            let mut chunk = [0u8; 4096];
            match self.io.read(&mut chunk) {
                Ok(0) => return Err("the board closed the connection".into()),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }

    /// Send one request (an `id` is added) and gather its replies until `done`. `wait` bounds the whole exchange.
    pub fn call(&mut self, mut msg: Dict, wait: Duration) -> Result<Vec<Dict>, String> {
        self.call_with(&mut msg, wait, &mut |_| {})
    }

    /// As `call`, handing each reply to `each` as it arrives (the REPL prints output as it comes).
    pub fn call_with(
        &mut self,
        msg: &mut Dict,
        wait: Duration,
        each: &mut dyn FnMut(&Dict),
    ) -> Result<Vec<Dict>, String> {
        let until = Instant::now() + wait;
        self.n += 1;
        let id = format!("{}-{}", self.client, self.n);
        put(msg, "id", &id);
        if let Some(s) = &self.session
            && !msg.contains_key(b"session".as_slice())
        {
            put(msg, "session", s);
        }
        let mut retries = 0;
        'send: loop {
            if let Some(key) = &self.key {
                self.seq += 1;
                msg.remove(b"mac".as_slice());
                put(msg, "client", &self.client);
                msg.insert(b"epoch".to_vec(), Value::Bytes(self.epoch.clone()));
                msg.insert(b"seq".to_vec(), Value::Int(self.seq));
                plisp_nrepl::auth::sign_request(key, msg);
            }
            self.io
                .write_all(&bencode::encode(msg))
                .and_then(|()| self.io.flush())
                .map_err(|e| e.to_string())?;
            let mut got = Vec::new();
            loop {
                let Some(r) = self.read_msg(until)? else {
                    return Err("no answer".into());
                };
                if let Some(key) = &self.key {
                    // A reply is ours only when its MAC is good and it names our client, this send's seq and our
                    // id (CADR-0231 §2.3). A late hint to an earlier request is skipped, never acted on.
                    let mine = plisp_nrepl::auth::verify_reply(key, &r)
                        && text(&r, "client").as_deref() == Some(self.client.as_str())
                        && bencode::int(&r, "seq") == Some(self.seq)
                        && text(&r, "id").as_deref() == Some(id.as_str());
                    if !mine {
                        continue;
                    }
                    let st = statuses(&r);
                    if retries < 3 && st.iter().any(|s| s == "wrong-epoch") {
                        if let Some(Value::Bytes(e)) = r.get(b"epoch".as_slice()) {
                            self.epoch = e.clone();
                        }
                        retries += 1;
                        continue 'send;
                    }
                    if retries < 3 && st.iter().any(|s| s == "seq-low") {
                        if let Some(f) = bencode::int(&r, "seq-floor") {
                            self.seq = self.seq.max(f);
                        }
                        retries += 1;
                        continue 'send;
                    }
                    if !matches!(r.get(b"epoch".as_slice()), Some(Value::Bytes(e)) if *e == self.epoch)
                    {
                        continue;
                    }
                }
                if text(&r, "id").as_deref() != Some(id.as_str()) {
                    continue;
                }
                each(&r);
                let done = statuses(&r).iter().any(|s| s == "done");
                got.push(r);
                if done {
                    return Ok(got);
                }
            }
        }
    }

    pub fn op(&mut self, op: &str, wait: Duration) -> Result<Vec<Dict>, String> {
        let mut d = Dict::new();
        put(&mut d, "op", op);
        self.call(d, wait)
    }

    /// Evaluate `code`; the printed value, or the error text.
    pub fn eval(&mut self, code: &str, wait: Duration) -> Result<Result<String, String>, String> {
        let mut d = Dict::new();
        put(&mut d, "op", "eval");
        put(&mut d, "code", code);
        let rs = self.call(d, wait)?;
        let value = rs.iter().rev().find_map(|r| text(r, "value"));
        let err = rs.iter().find_map(|r| text(r, "err"));
        Ok(match (value, err) {
            (Some(v), _) => Ok(v),
            (None, Some(e)) => Err(e.trim_end().to_string()),
            (None, None) => Err(statuses(rs.last().unwrap_or(&Dict::new())).join(" ")),
        })
    }

    /// Open a session for a REPL, so `def`s stay between forms.
    pub fn clone_session(&mut self, wait: Duration) -> Result<(), String> {
        let rs = self.op("clone", wait)?;
        self.session = rs.iter().find_map(|r| text(r, "new-session"));
        Ok(())
    }
}

pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

// ------------------------------------------------------------------ board info

/// What `(board/info)` printed (WS-FW-16 §1): its string and keyword fields.
pub fn parse_info(printed: &str) -> Vec<(String, String)> {
    let Ok(Form::Map(kv)) = calc_core::reader::read(printed) else {
        return vec![];
    };
    kv.iter()
        .filter_map(|(k, v)| {
            let Form::Keyword(k) = k else { return None };
            let v = match v {
                Form::Str(s) | Form::Keyword(s) => s.to_string(),
                Form::Int(n) => n.to_string(),
                _ => return None,
            };
            Some((k.to_string(), v))
        })
        .collect()
}

fn field(info: &[(String, String)], k: &str) -> Option<String> {
    info.iter()
        .find(|(a, _)| a == k)
        .map(|(_, v)| clean(v))
        .filter(|v| !v.is_empty())
}

/// Fill a board's fields from `(board/info)`, asked over `c`. A firmware without `board/info` keeps what it had.
pub fn fill_info(b: &mut Board, c: &mut Client, wait: Duration) {
    if let Ok(Ok(v)) = c.eval("(board/info)", wait) {
        let info = parse_info(&v);
        if let Some(id) = field(&info, "id") {
            b.id = Some(id);
        }
        b.name = field(&info, "name")
            .or_else(|| b.id.as_deref().map(plisp_board_name::default_name))
            .unwrap_or_else(|| b.name.clone());
        b.chip = field(&info, "chip").or(b.chip.take());
        if let Some(rev) = field(&info, "chip-rev")
            && let Some(c) = &b.chip
        {
            b.chip = Some(format!("{c} r{rev}"));
        }
        if let Some(board) = field(&info, "board") {
            b.board = Some(board);
            b.board_from = "build";
        }
        b.firmware = field(&info, "firmware").or(b.firmware.take());
    }
}

/// The p'lisp version `describe` reports, if any.
pub fn described_version(rs: &[Dict]) -> Option<String> {
    let Some(Value::Dict(vs)) = rs.iter().find_map(|r| r.get(b"versions".as_slice())) else {
        return None;
    };
    for k in ["plisp", "p'lisp", "plisp-embed"] {
        if let Some(Value::Dict(v)) = vs.get(k.as_bytes()) {
            return text(v, "version-string").map(|t| clean(&t));
        }
    }
    None
}

/// The board target `describe` reports under `versions.board.version-string` (TB-24-F6).
pub fn described_board(rs: &[Dict]) -> Option<String> {
    let Some(Value::Dict(vs)) = rs.iter().find_map(|r| r.get(b"versions".as_slice())) else {
        return None;
    };
    let Some(Value::Dict(b)) = vs.get(b"board".as_slice()) else {
        return None;
    };
    text(b, "version-string")
        .map(|t| clean(&t))
        .filter(|t| !t.is_empty())
}

/// The ops `describe` advertises, if any.
pub fn described_ops(rs: &[Dict]) -> Vec<String> {
    let Some(Value::Dict(ops)) = rs.iter().find_map(|r| r.get(b"ops".as_slice())) else {
        return vec![];
    };
    ops.keys()
        .map(|k| String::from_utf8_lossy(k).into_owned())
        .collect()
}

// ------------------------------------------------------------------ USB

/// Open a USB serial port and leave DTR and RTS low, with short reads.
///
/// Linux and macOS raise both lines on open whatever we ask. On an ESP32 auto-reset circuit, DTR low with RTS high
/// pulls EN low (a reset), so RTS is dropped first, then DTR: the way through is DTR high with RTS low, which only
/// holds IO0 low while the chip runs. Windows leaves them as they were.
pub fn open_serial(port: &str) -> Result<Box<dyn Stream>, serialport::Error> {
    let mut p = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(50))
        .preserve_dtr_on_open()
        .open()?;
    let _ = p.write_request_to_send(false);
    let _ = p.write_data_terminal_ready(false);
    Ok(Box::new(p))
}

pub fn known_usb(vid: u16, pid: u16) -> Option<&'static str> {
    USB_IDS
        .iter()
        .find(|(v, p, _)| *v == vid && p.is_none_or(|p| p == pid))
        .map(|(_, _, n)| *n)
}

/// USB serial ports that may hold a p'lisp board, each asked whether it is one. Generic bridges are asked only
/// when `ask_generic` says so (a port name, or every one).
pub fn usb_boards(ask_generic: &dyn Fn(&str) -> bool) -> Vec<Board> {
    let Ok(ports) = serialport::available_ports() else {
        return vec![];
    };
    let mut found: Vec<_> = ports
        .into_iter()
        .filter_map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(u) => {
                known_usb(u.vid, u.pid).map(|maker| (p.port_name, maker))
            }
            _ => None,
        })
        .collect();
    // macOS lists each port twice, as /dev/tty.* and /dev/cu.*; the cu one does not wait for carrier.
    if found.iter().any(|(p, _)| p.starts_with("/dev/cu.")) {
        found.retain(|(p, _)| !p.starts_with("/dev/tty."));
    }
    let probes: Vec<_> = found
        .into_iter()
        .map(|(port, maker)| {
            let ask = !generic(maker) || ask_generic(&port);
            std::thread::spawn(move || {
                if ask {
                    probe_usb(&port, maker)
                } else {
                    let mut b = unasked(&port, maker);
                    b.state = "not asked".into();
                    b
                }
            })
        })
        .collect();
    probes.into_iter().filter_map(|h| h.join().ok()).collect()
}

fn unasked(port: &str, maker: &'static str) -> Board {
    Board {
        name: "?".into(),
        id: None,
        chip: None,
        board: Some(maker.to_string()),
        board_from: "usb id",
        firmware: None,
        link: Link::Usb { port: port.into() },
        state: "no answer".into(),
    }
}

pub fn probe_usb(port: &str, maker: &'static str) -> Board {
    let mut b = unasked(port, maker);
    let io = match open_serial(port) {
        Ok(io) => io,
        Err(e) => {
            b.state = match e.kind() {
                serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) => {
                    "no permission".into()
                }
                _ if e.to_string().to_lowercase().contains("denied") && !cfg!(windows) => {
                    "no permission".into()
                }
                _ => "busy".into(),
            };
            return b;
        }
    };
    let mut c = Client::new(io, None);
    let Ok(rs) = c.op("describe", Duration::from_millis(1500)) else {
        return b;
    };
    b.state = "ready".into();
    b.firmware = described_version(&rs);
    if let Some(board) = described_board(&rs) {
        b.board = Some(board);
        b.board_from = "build";
    }
    fill_info(&mut b, &mut c, Duration::from_millis(1500));
    b
}

// ------------------------------------------------------------------ network

/// Where the key for a paired board lives: `<plisp home>/keys/<id>.key`, 64 hex digits.
pub fn key_file(id: &str) -> Option<PathBuf> {
    let safe: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    (!safe.is_empty())
        .then(|| crate::device::home().map(|h| h.join("keys").join(format!("{safe}.key"))))?
}

pub fn read_key(id: &str) -> Option<[u8; 32]> {
    let t = std::fs::read_to_string(key_file(id)?).ok()?;
    parse_key(&t)
}

/// A key as 64 hex digits.
pub fn parse_key(t: &str) -> Option<[u8; 32]> {
    let t = t.trim();
    if t.len() != 64 {
        return None;
    }
    let mut k = [0u8; 32];
    for (i, k) in k.iter_mut().enumerate() {
        *k = u8::from_str_radix(t.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(k)
}

/// Text from the network or a board, safe to print: control characters (terminal escapes) dropped, at most 64.
pub fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// A board from an mDNS record's fields (WS-FW-16 §3).
pub fn net_board(
    instance: &str,
    addr: IpAddr,
    port: u16,
    txt: &dyn Fn(&str) -> Option<String>,
) -> Board {
    let txt = |k: &str| txt(k).map(|v| clean(&v));
    let id = txt("id");
    Board {
        name: clean(instance),
        chip: txt("chip"),
        board: txt("board"),
        board_from: "build",
        firmware: txt("fw"),
        link: Link::Net { addr, port },
        state: if id.as_deref().and_then(read_key).is_some() {
            "paired".into()
        } else {
            "not paired".into()
        },
        id,
    }
}

/// Boards that answer mDNS within `wait`.
pub fn net_boards(wait: Duration) -> Vec<Board> {
    let Ok(d) = mdns_sd::ServiceDaemon::new() else {
        return vec![];
    };
    let Ok(rx) = d.browse(SERVICE) else {
        let _ = d.shutdown();
        return vec![];
    };
    let until = Instant::now() + wait;
    let mut out: Vec<Board> = Vec::new();
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        let Ok(ev) = rx.recv_timeout(left) else { break };
        if let mdns_sd::ServiceEvent::ServiceResolved(s) = ev {
            let instance = s
                .get_fullname()
                .strip_suffix(&format!(".{SERVICE}"))
                .unwrap_or(s.get_fullname())
                .replace("\\.", ".");
            let mut addrs: Vec<IpAddr> = s.get_addresses().iter().map(|a| a.to_ip_addr()).collect();
            addrs.sort_by_key(|a| (a.is_ipv6(), *a));
            let Some(addr) = addrs.first().copied() else {
                continue;
            };
            let props = &s.txt_properties;
            let b = net_board(&instance, addr, s.get_port(), &|k| {
                props.get_property_val_str(k).map(str::to_string)
            });
            if !out.iter().any(|o| o.name == b.name && o.link == b.link) {
                out.push(b);
            }
        }
    }
    let _ = d.stop_browse(SERVICE);
    let _ = d.shutdown();
    out
}

/// Open a client to a board: USB as loopback, the network signed with the board's key.
pub fn connect(b: &Board) -> Result<Client, String> {
    match &b.link {
        Link::Usb { port } => open_serial(port)
            .map(|io| Client::new(io, None))
            .map_err(|e| {
                format!(
                    "can't open {port}: {e}. Is another program (a bridge, an editor) using it?"
                )
            }),
        Link::Net { addr, port } => {
            let id = b.id.as_deref().unwrap_or("");
            let Some(key) = read_key(id) else {
                return Err(format!(
                    "{} is not paired with this computer. Plug it in over USB and run plisp device pair.",
                    b.name
                ));
            };
            let s =
                TcpStream::connect_timeout(&SocketAddr::new(*addr, *port), Duration::from_secs(3))
                    .map_err(|e| format!("can't reach {}: {e}", b.link.text()))?;
            let _ = s.set_read_timeout(Some(Duration::from_millis(50)));
            let _ = s.set_write_timeout(Some(Duration::from_secs(5)));
            let _ = s.set_nodelay(true);
            Ok(Client::new(Box::new(s), Some(key)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        assert_eq!(frame_len(b"d2:op8:describee"), Ok(Some(16)));
        assert_eq!(frame_len(b"d2:op8:descr"), Ok(None));
        assert_eq!(frame_len(b"d1:ai12ee  trailing"), Ok(Some(9)));
        assert_eq!(frame_len(b"d1:ald1:bi1eeee"), Ok(Some(15)));
        assert_eq!(frame_len(b"dx"), Err(()));
        assert_eq!(frame_len(b"d1:a99999999999999999999:"), Err(()));
        assert_eq!(frame_len(b"d1:a70000:"), Err(()));
    }

    #[test]
    fn info_is_read_from_the_printed_map() {
        let i = parse_info(
            r#"{:name "kitchen", :id "dc5475c3a1b0", :chip "esp32s3", :chip-rev "0.1", :board "esp32s3-feather", :firmware "0.1.3", :nrepl {:usb :loopback}, :ip nil}"#,
        );
        assert_eq!(field(&i, "name").as_deref(), Some("kitchen"));
        assert_eq!(field(&i, "board").as_deref(), Some("esp32s3-feather"));
        assert_eq!(field(&i, "ip"), None);
        assert!(parse_info("not a map").is_empty());
    }

    #[test]
    fn usb_ids() {
        assert_eq!(known_usb(0x303a, 0x1001), Some("Espressif USB serial"));
        assert_eq!(known_usb(0x239a, 0x8114), Some("Adafruit"));
        assert_eq!(known_usb(0x1a86, 0x7523), Some("CH340"));
        assert_eq!(known_usb(0x10c4, 0xea60), Some("CP2102"));
        assert_eq!(known_usb(0x0403, 0x6001), None);
        assert!(generic("CH340") && generic("CH9102") && generic("CP2102"));
        assert!(!generic("Espressif USB serial"));
        assert_eq!(clean("kit\u{1b}[2Jchen"), "kit[2Jchen");
    }

    #[test]
    fn described_board_reads_versions_board_version_string() {
        let mut board_ver = Dict::new();
        put(&mut board_ver, "version-string", "esp32s3-feather");
        let mut plisp_ver = Dict::new();
        put(&mut plisp_ver, "version-string", "0.4.0");
        let mut versions = Dict::new();
        versions.insert(b"board".to_vec(), Value::Dict(board_ver));
        versions.insert(b"plisp".to_vec(), Value::Dict(plisp_ver));
        let mut ops = Dict::new();
        ops.insert(b"fw-boot".to_vec(), Value::Dict(Dict::new()));
        ops.insert(b"describe".to_vec(), Value::Dict(Dict::new()));
        let mut reply = Dict::new();
        reply.insert(b"versions".to_vec(), Value::Dict(versions));
        reply.insert(b"ops".to_vec(), Value::Dict(ops));

        assert_eq!(
            described_board(&[reply.clone()]).as_deref(),
            Some("esp32s3-feather")
        );
        assert_eq!(
            described_version(&[reply.clone()]).as_deref(),
            Some("0.4.0")
        );
        let got_ops = described_ops(&[reply]);
        assert!(got_ops.contains(&"fw-boot".to_string()));
        assert!(got_ops.contains(&"describe".to_string()));
    }

    #[test]
    fn a_board_is_named_by_name_id_port_or_address() {
        let b = net_board("kitchen", "10.0.0.31".parse().unwrap(), 7888, &|k| {
            (k == "id").then(|| "dc5475c3a1b0".to_string())
        });
        assert!(
            b.is("kitchen") && b.is("kitchen.local") && b.is("dc5475c3a1b0") && b.is("10.0.0.31")
        );
        assert!(!b.is("garage"));
        assert_eq!(b.state, "not paired");
    }
}

/// A fake board: the shared nREPL core (`plisp-nrepl`) behind a TCP socket, with an evaluator that knows the
/// `board/*` functions of WS-FW-16 §1, §2 and §5. The same double serves USB (loopback, no key) and Wi-Fi (`Auth::Mac`).
#[cfg(test)]
pub mod fake {
    use super::*;
    use plisp_nrepl::{
        Auth, Completion, Config, EvalHost, EvalOutcome, Evaluator, FileInfo, Incoming, NoAudit,
        PeerId, Server, SessionError, Stop, Transport, TransportError,
    };
    use std::net::TcpListener;

    pub struct Board {
        pub name: String,
        pub key_hex: Option<String>,
    }

    impl Evaluator for Board {
        type Session = ();
        fn open_session(&mut self) -> Result<(), SessionError> {
            Ok(())
        }
        fn clone_session(&mut self, _: &()) -> Result<(), SessionError> {
            Ok(())
        }
        fn eval(
            &mut self,
            _: &mut (),
            code: &str,
            _: Option<&str>,
            _: Option<&FileInfo<'_>>,
            host: &mut dyn EvalHost,
        ) -> EvalOutcome {
            let done = |v: String| EvalOutcome {
                values: vec![v],
                ns: "user".into(),
                stop: Stop::Done,
            };
            match code {
                "(board/info)" => done(format!(
                    r#"{{:name "{}", :id "dc5475c3a1b0", :chip "esp32s3", :chip-rev "0.1", :board "esp32s3-feather", :firmware "0.1.3", :nrepl {{:usb true}}, :ip nil}}"#,
                    self.name
                )),
                "(board/wifi-key)" => done(match &self.key_hex {
                    Some(k) => format!("\"{k}\""),
                    None => "nil".into(),
                }),
                "(+ 1 2)" => done("3".into()),
                "(println \"hi\")" => {
                    host.print(plisp_nrepl::Stream::Out, "hi\n");
                    done("nil".into())
                }
                c if c.starts_with("(board/name! \"") => {
                    self.name = c[14..c.len() - 2].to_string();
                    done(format!("\"{}\"", self.name))
                }
                _ => EvalOutcome {
                    values: vec![],
                    ns: "user".into(),
                    stop: Stop::Error("no".into()),
                },
            }
        }
        fn completions(&mut self, _: &(), _: &str, _: Option<&str>) -> Vec<Completion> {
            vec![]
        }
        fn lookup(&mut self, _: &(), _: &str, _: Option<&str>) -> Option<Vec<(String, String)>> {
            None
        }
        fn versions(&self) -> Vec<(String, String)> {
            vec![("plisp".into(), "0.1.3".into())]
        }
    }

    struct Tcp {
        s: TcpStream,
        buf: Vec<u8>,
        closed: bool,
        loopback: bool,
    }

    impl Transport for Tcp {
        fn recv(&mut self, _: u32) -> Option<Incoming> {
            loop {
                if let Ok(Some(n)) = frame_len(&self.buf) {
                    let bytes = self.buf.drain(..n).collect();
                    return Some(Incoming {
                        peer: PeerId("p".into()),
                        bytes,
                    });
                }
                let mut c = [0u8; 4096];
                match self.s.read(&mut c) {
                    Ok(0) => {
                        self.closed = true;
                        return None;
                    }
                    Ok(n) => self.buf.extend_from_slice(&c[..n]),
                    Err(_) => return None,
                }
            }
        }
        fn poll_interrupt(&mut self) -> Option<Incoming> {
            None
        }
        fn send(&mut self, _: &PeerId, b: &[u8]) -> Result<(), TransportError> {
            self.s.write_all(b).map_err(|_| TransportError::Gone)
        }
        fn is_closed(&self) -> bool {
            self.closed
        }
        fn is_loopback(&self, _: &PeerId) -> bool {
            self.loopback
        }
    }

    /// Serve one connection on a fresh port; with `key`, under `Auth::Mac`, else as loopback (USB).
    pub fn start(board: Board, key: Option<[u8; 32]>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
            let auth = match key {
                Some(k) => Auth::Mac { key: k },
                None => Auth::Loopback,
            };
            let mut srv = Server::new(Config::new(auth), board, NoAudit);
            srv.enable([7; 16]);
            let mut t = Tcp {
                s,
                buf: vec![],
                closed: false,
                loopback: key.is_none(),
            };
            let t0 = Instant::now();
            srv.serve(&mut t, &mut || t0.elapsed().as_millis() as u64);
        });
        port
    }

    pub fn client(port: u16, key: Option<[u8; 32]>) -> Client {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_millis(20))).unwrap();
        Client::new(Box::new(s), key)
    }
}

#[cfg(test)]
mod fake_board_tests {
    use super::*;
    const W: Duration = Duration::from_secs(5);

    fn usb_board() -> Board {
        Board {
            name: "?".into(),
            id: None,
            chip: None,
            board: Some("Espressif USB serial".into()),
            board_from: "usb id",
            firmware: None,
            link: Link::Usb {
                port: "/dev/ttyACM0".into(),
            },
            state: "ready".into(),
        }
    }

    #[test]
    fn usb_probe_reads_describe_and_board_info() {
        let port = fake::start(
            fake::Board {
                name: "plucky-fig".into(),
                key_hex: None,
            },
            None,
        );
        let mut c = fake::client(port, None);
        let rs = c.op("describe", W).unwrap();
        assert_eq!(described_version(&rs).as_deref(), Some("0.1.3"));
        let mut b = usb_board();
        fill_info(&mut b, &mut c, W);
        assert_eq!(b.name, "plucky-fig");
        assert_eq!(b.id.as_deref(), Some("dc5475c3a1b0"));
        assert_eq!(b.chip.as_deref(), Some("esp32s3 r0.1"));
        assert_eq!(
            (b.board.as_deref(), b.board_from),
            (Some("esp32s3-feather"), "build")
        );
        assert_eq!(b.firmware.as_deref(), Some("0.1.3"));
    }

    #[test]
    fn a_session_repl_streams_output_then_the_value() {
        let port = fake::start(
            fake::Board {
                name: "x".into(),
                key_hex: None,
            },
            None,
        );
        let mut c = fake::client(port, None);
        c.clone_session(W).unwrap();
        assert!(c.session.is_some());
        let mut seen = vec![];
        let mut d = Dict::new();
        put(&mut d, "op", "eval");
        put(&mut d, "code", "(println \"hi\")");
        c.call_with(&mut d, W, &mut |r| {
            for k in ["out", "value"] {
                if let Some(v) = text(r, k) {
                    seen.push(format!("{k}:{v}"));
                }
            }
        })
        .unwrap();
        assert_eq!(seen, ["out:hi\n", "value:nil"]);
        assert_eq!(
            c.eval("(board/name! \"kitchen\")", W).unwrap().unwrap(),
            "\"kitchen\""
        );
        assert_eq!(c.eval("(nope)", W).unwrap(), Err("no".into()));
    }

    #[test]
    fn wifi_signs_learns_the_epoch_and_refuses_a_wrong_key() {
        let key = [9u8; 32];
        let port = fake::start(
            fake::Board {
                name: "x".into(),
                key_hex: None,
            },
            Some(key),
        );
        let mut c = fake::client(port, Some(key));
        // The first request carries a zero epoch: the board's signed hint gives the real one, then it runs.
        assert_eq!(c.eval("(+ 1 2)", W).unwrap().unwrap(), "3");
        assert_eq!(c.eval("(+ 1 2)", W).unwrap().unwrap(), "3");

        let port = fake::start(
            fake::Board {
                name: "x".into(),
                key_hex: None,
            },
            Some(key),
        );
        let mut wrong = fake::client(port, Some([1u8; 32]));
        assert_eq!(
            wrong.eval("(+ 1 2)", Duration::from_millis(400)),
            Err("no answer".into())
        );

        let port = fake::start(
            fake::Board {
                name: "x".into(),
                key_hex: None,
            },
            Some(key),
        );
        let mut none = fake::client(port, None);
        assert_eq!(
            none.op("describe", Duration::from_millis(400)).unwrap_err(),
            "no answer"
        );
    }

    #[test]
    fn wifi_key_reads_as_a_key() {
        let hex = "ab".repeat(32);
        let port = fake::start(
            fake::Board {
                name: "x".into(),
                key_hex: Some(hex.clone()),
            },
            None,
        );
        let mut c = fake::client(port, None);
        let v = c.eval("(board/wifi-key)", W).unwrap().unwrap();
        let Ok(Form::Str(k)) = calc_core::reader::read(&v) else {
            panic!("{v}")
        };
        assert_eq!(parse_key(&k), Some([0xab; 32]));
        assert_eq!(parse_key("ab"), None);
    }
}

#[cfg(test)]
mod mdns_tests {
    use super::*;

    /// A record announced on this machine is found and read. Needs multicast on a network interface, which some CI
    /// runners lack, so it runs on request: `cargo test -p plisp-cli -- --ignored mdns`.
    #[test]
    #[ignore]
    fn mdns_record_is_listed() {
        let d = mdns_sd::ServiceDaemon::new().unwrap();
        let ip = "127.0.0.1";
        let props = [
            ("v", "1"),
            ("id", "dc5475c3a1b0"),
            ("chip", "esp32s3"),
            ("board", "esp32s3-feather"),
            ("fw", "0.1.3"),
            ("auth", "mac"),
        ];
        let info = mdns_sd::ServiceInfo::new(
            SERVICE,
            "plucky-fig",
            "plucky-fig.local.",
            ip,
            7888,
            &props[..],
        )
        .unwrap()
        .enable_addr_auto();
        d.register(info).unwrap();
        let found = net_boards(Duration::from_secs(3));
        let _ = d.shutdown();
        let b = found
            .iter()
            .find(|b| b.name == "plucky-fig")
            .expect("found");
        assert_eq!(b.board.as_deref(), Some("esp32s3-feather"));
        assert_eq!(b.firmware.as_deref(), Some("0.1.3"));
        assert_eq!(b.state, "not paired");
        assert!(matches!(b.link, Link::Net { port: 7888, .. }));
    }
}
