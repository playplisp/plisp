//! `plisp mcp`: a Model Context Protocol server on stdin and stdout, so that a coding assistant can
//! run p'lisp, read its docs and look at the simulator screen (PLI-105, docs/ai-assistants/plisp-mcp.md).
//!
//! **Two processes.** The server (`serve`) only speaks the protocol. It never runs the assistant's
//! code. That runs in a child, the same binary with the hidden flag `mcp --worker` (`worker`). The
//! server waits for each reply for a limited time and kills the child when the time is over, so a
//! loop that no step counter sees still ends. The next call starts a new child.
//!
//! **What the child may do.** The language has no file, network, shell or clock functions
//! (`slurp`, `spit` and `sh` are not defined). The child runs with an empty environment, in the
//! temp folder, with no stderr and no way to ask for a file: `require` looks at no folder. Its
//! heap is the calculator's 256 KB (`mem::Scope`), its output is cut at `MAX_OUT` bytes, and its
//! time is `PLISP_MCP_TIMEOUT_MS` per call. A watchdog thread in the child ends the process when
//! a call runs past its limit by `WATCH_GRACE` (so an orphan whose server died stops too) or when
//! its resident memory passes `MAX_RSS` (Linux only). There is no other operating-system sandbox.
//! The screen tool runs in a child of its own, so it cannot spend the eval session's heap.
//! Nothing here opens a serial port, a network socket or a board: flashing and real devices are
//! not in this server.
use crate::run::{End, Session};
use calc_core::mem;
use calc_core::value::Gc;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The longest request line the server reads, in bytes.
const MAX_LINE: usize = 1 << 20;
/// The longest piece of code one call takes, in bytes.
const MAX_CODE: usize = 64 * 1024;
/// The longest text a call returns, in bytes (printed output, then the value).
const MAX_OUT: usize = 16 * 1024;
/// The longest reply line the server reads from the child.
const MAX_REPLY: usize = 256 * 1024;
const DEFAULT_TIMEOUT_MS: u64 = 10_000;
/// The child ends itself this long after the deadline of a call.
const WATCH_GRACE: Duration = Duration::from_millis(2_000);
/// The child ends itself past this much resident memory (Linux; elsewhere only the heap cap and time apply).
const MAX_RSS: u64 = 768 << 20;
/// Time the child gets to answer after its own limit, before the server kills it.
const GRACE: Duration = Duration::from_millis(3_000);
/// Protocol versions this server speaks, newest first.
const PROTOCOLS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

const ORIENTATION: &str = "\
p'lisp is a small Clojure for a pocket calculator. Most of clojure.core works (maps, vectors, seqs, \
atoms, let, loop, fn, macros with defmacro). It has no files, network, threads, refs, agents, \
records, protocols or multimethods, and no Java interop. Numbers: integers are 64-bit with \
promotion to big integers, and 1.5 is an exact decimal, not a double.\n\
Tools: plisp_eval runs code in a session that keeps definitions between calls; plisp_reset starts \
a fresh session; plisp_docs gives the doc of a name or searches names; plisp_screen shows the \
first screen of an app (defapp) in the simulator.\n\
Limits: 256 KB of heap, 10 seconds a call, 16 KB of output. If every call runs out of memory, \
call plisp_reset.";

// ---------------------------------------------------------------- the server

pub fn serve() -> i32 {
    let ms = std::env::var("PLISP_MCP_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(DEFAULT_TIMEOUT_MS, |v| v.clamp(50, 120_000));
    let mut host = Host::new(Duration::from_millis(ms));
    let mut input = BufReader::new(io::stdin().lock());
    loop {
        let line = match read_line(&mut input, MAX_LINE) {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong) => {
                if send(&error(
                    &Value::Null,
                    -32600,
                    "the request is longer than 1 MiB",
                ))
                .is_err()
                {
                    break;
                }
                continue;
            }
            Ok(Line::Text(t)) => t,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Some(reply) = handle(&mut host, &line)
            && send(&reply).is_err()
        {
            break;
        }
    }
    host.kill();
    0
}

fn send(v: &Value) -> io::Result<()> {
    let mut o = io::stdout().lock();
    o.write_all(v.to_string().as_bytes())?;
    o.write_all(b"\n")?;
    o.flush()
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result(id: &Value, r: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": r})
}

/// One request. None: a notification, which gets no reply.
fn handle(host: &mut Host, line: &[u8]) -> Option<Value> {
    let v: Value = match serde_json::from_slice(line) {
        Ok(v) => v,
        Err(e) => return Some(error(&Value::Null, -32700, &format!("not JSON: {e}"))),
    };
    let Some(obj) = v.as_object() else {
        let what = if v.is_array() {
            "batches are not supported"
        } else {
            "a request is a JSON object"
        };
        return Some(error(&Value::Null, -32600, what));
    };
    let id = match obj.get("id") {
        None => None,
        Some(i) if i.is_string() || i.is_number() => Some(i.clone()),
        Some(_) => return Some(error(&Value::Null, -32600, "id is a string or a number")),
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A reply from the client, or a broken request.
        return id.map(|i| error(&i, -32600, "a request has a method"));
    };
    // A notification (no id) never gets a reply, whatever it says.
    let id = id?;
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    Some(match method {
        "initialize" => {
            let want = params.get("protocolVersion").and_then(Value::as_str);
            let version = want
                .filter(|w| PROTOCOLS.contains(w))
                .unwrap_or(PROTOCOLS[0]);
            result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "plisp", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": ORIENTATION,
                }),
            )
        }
        "ping" => result(&id, json!({})),
        "tools/list" => result(&id, json!({"tools": tools()})),
        "tools/call" => call(host, &id, &params),
        _ => error(&id, -32601, &format!("no method {method}")),
    })
}

fn tools() -> Value {
    let code = |what: &str| json!({"type": "object", "properties": {"code": {"type": "string", "description": what}}, "required": ["code"], "additionalProperties": false});
    json!([
        {
            "name": "plisp_eval",
            "description": "Run p'lisp (Clojure) code in the simulator's evaluator. Definitions stay for later calls. The calculator's limits apply: 256 KB of heap, 10 seconds, 16 KB of output. Returns what the code printed and the value of its last form.",
            "inputSchema": code("p'lisp source: one or more forms, at most 64 KB"),
            "annotations": {"title": "Run p'lisp", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
        },
        {
            "name": "plisp_reset",
            "description": "Throw away the session (all definitions) and start a fresh one.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "annotations": {"title": "Reset the p'lisp session", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "plisp_docs",
            "description": "Look up p'lisp. With name: the doc text of a function or macro, for example map or clojure.string/join. With search: the supported names that contain the text. With neither: what p'lisp is and what it lacks.",
            "inputSchema": {"type": "object", "properties": {
                "name": {"type": "string", "description": "a name to look up, for example reduce"},
                "search": {"type": "string", "description": "part of a name, for example take"}
            }, "additionalProperties": false},
            "annotations": {"title": "p'lisp docs", "readOnlyHint": true, "openWorldHint": false}
        },
        {
            "name": "plisp_screen",
            "description": "Load an app in the calculator simulator and return its first screen as text (each character is two pixel rows: █ both lit, ▀ top, ▄ bottom). The code must define an app with defapp and an ns form. Needs a build with the simulator.",
            "inputSchema": code("source of one app file with an ns form and a defapp, at most 64 KB"),
            "annotations": {"title": "Read the simulator screen", "readOnlyHint": true, "openWorldHint": false}
        }
    ])
}

fn text(t: &str, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": is_error})
}

fn call(host: &mut Host, id: &Value, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return error(id, -32602, "tools/call needs a name");
    };
    let args = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(a) if a.is_object() => a.clone(),
        Some(_) => return error(id, -32602, "arguments is an object"),
    };
    let string = |k: &str| match args.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{k} is a string")),
    };
    let code = |k: &str| -> Result<String, String> {
        let c = string(k)?.ok_or_else(|| format!("{k} is needed"))?;
        if c.len() > MAX_CODE {
            return Err(format!(
                "the code is {} bytes; the most is {MAX_CODE}",
                c.len()
            ));
        }
        Ok(c)
    };
    let out = match name {
        "plisp_eval" => code("code").map(|c| host.run(json!({"op": "eval", "code": c}), 1)),
        "plisp_screen" => code("code").map(|c| {
            // A child of its own: the eval session keeps its heap and definitions.
            let mut one = Host::new(host.timeout);
            one.session = false;
            let r = one.run(json!({"op": "screen", "code": c}), 3);
            one.kill();
            r
        }),
        "plisp_reset" => {
            host.kill();
            Ok(Reply::ok("The session is new: no definitions."))
        }
        "plisp_docs" => match (string("name"), string("search")) {
            (Ok(n), Ok(s)) => match (n, s) {
                (None, None) => Ok(Reply::ok(ORIENTATION)),
                (Some(n), _) => Ok(host.run(json!({"op": "doc", "name": n}), 1)),
                (None, Some(s)) => Ok(host.run(json!({"op": "search", "text": s}), 1)),
            },
            (Err(e), _) | (_, Err(e)) => Err(e),
        },
        _ => return error(id, -32602, &format!("no tool {name}")),
    };
    match out {
        Ok(r) => result(id, text(&r.text, r.is_error)),
        Err(e) => result(id, text(&e, true)),
    }
}

/// What a tool call gives back.
struct Reply {
    text: String,
    is_error: bool,
}

impl Reply {
    fn ok(t: &str) -> Reply {
        Reply {
            text: t.into(),
            is_error: false,
        }
    }
    fn fail(t: String) -> Reply {
        Reply {
            text: t,
            is_error: true,
        }
    }
}

enum Line {
    Eof,
    TooLong,
    Text(Vec<u8>),
}

/// One line without its newline. A line over `max` bytes is read to its end and dropped.
fn read_line(r: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut buf = Vec::new();
    let mut too_long = false;
    loop {
        let avail = r.fill_buf()?;
        if avail.is_empty() {
            return Ok(if too_long {
                Line::TooLong
            } else if buf.is_empty() {
                Line::Eof
            } else {
                Line::Text(buf)
            });
        }
        let (used, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i, true),
            None => (avail.len(), false),
        };
        if !too_long {
            if buf.len() + used > max {
                too_long = true;
                buf = Vec::new();
            } else {
                buf.extend_from_slice(&avail[..used]);
            }
        }
        r.consume(used + usize::from(done));
        if done {
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(buf)
            });
        }
    }
}

/// The child process that runs the code, and the way to it.
struct Host {
    /// The eval session (its loss loses definitions); a screen child has none.
    session: bool,
    timeout: Duration,
    child: Option<Child>,
    to: Option<ChildStdin>,
    from: Option<Receiver<Option<Vec<u8>>>>,
}

impl Host {
    fn new(timeout: Duration) -> Host {
        Host {
            session: true,
            timeout,
            child: None,
            to: None,
            from: None,
        }
    }

    fn lost(&self) -> &'static str {
        if self.session {
            " The session was reset: definitions are gone."
        } else {
            ""
        }
    }

    fn kill(&mut self) {
        self.to = None;
        self.from = None;
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn spawn(&mut self) -> Result<(), String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot start the evaluator: {e}"))?;
        let mut cmd = Command::new(exe);
        cmd.args(["mcp", "--worker"])
            .env_clear()
            .env("PLISP_MCP_TIMEOUT_MS", self.timeout.as_millis().to_string())
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Windows programs need this one variable to start.
        if let Some(r) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", r);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("cannot start the evaluator: {e}"))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err("cannot reach the evaluator".into());
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                match read_line(&mut r, MAX_REPLY) {
                    Ok(Line::Text(t)) => {
                        if tx.send(Some(t)).is_err() {
                            return;
                        }
                    }
                    Ok(Line::TooLong) => {
                        let _ = tx.send(None);
                        return;
                    }
                    Ok(Line::Eof) | Err(_) => return,
                }
            }
        });
        self.child = Some(child);
        self.to = Some(stdin);
        self.from = Some(rx);
        Ok(())
    }

    /// Send one request to the child and wait `scale` times the limit for the answer.
    fn run(&mut self, req: Value, scale: u32) -> Reply {
        let fresh = self.child.is_none();
        if fresh && let Err(e) = self.spawn() {
            return Reply::fail(e);
        }
        let limit = self.timeout * scale + GRACE;
        let sent = match self.to.as_mut() {
            Some(w) => writeln!(w, "{req}").and_then(|()| w.flush()).is_ok(),
            None => false,
        };
        if !sent {
            self.kill();
            return Reply::fail("the evaluator stopped before it got the code. Try again.".into());
        }
        let got = match self.from.as_ref() {
            Some(rx) => rx.recv_timeout(limit),
            None => Err(RecvTimeoutError::Disconnected),
        };
        match got {
            Ok(Some(line)) => {
                match serde_json::from_slice::<Value>(&line) {
                    Ok(v) => reply(&v),
                    Err(_) => {
                        self.kill();
                        Reply::fail("the evaluator sent something that is not a reply. The session was reset.".into())
                    }
                }
            }
            Ok(None) => {
                self.kill();
                Reply::fail("the evaluator sent too much. The session was reset.".into())
            }
            Err(RecvTimeoutError::Timeout) => {
                self.kill();
                Reply::fail(format!(
                    "stopped: the evaluator did not answer in {} s.{}",
                    limit.as_secs(),
                    self.lost()
                ))
            }
            Err(RecvTimeoutError::Disconnected) => {
                // The child's own watchdog ends it with code 3 (time) or 4 (memory).
                let code = self
                    .child
                    .as_mut()
                    .and_then(|c| c.wait().ok())
                    .and_then(|s| s.code());
                self.kill();
                let why = match code {
                    Some(3) => {
                        "ran past the time limit (the step counter did not see it, for example a macro that never ends)"
                    }
                    Some(4) => "used too much memory",
                    _ => "stopped unexpectedly (out of memory or a crash)",
                };
                Reply::fail(format!("stopped: the evaluator {why}.{}", self.lost()))
            }
        }
    }
}

/// The child's answer, as the text of a tool result.
fn reply(v: &Value) -> Reply {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let mut t = String::new();
    t.push_str(s("out"));
    if !t.is_empty() && !t.ends_with('\n') {
        t.push('\n');
    }
    if v.get("truncated").and_then(Value::as_bool) == Some(true) {
        t.push_str(&format!("[output cut at {MAX_OUT} bytes]\n"));
    }
    let mut bad = false;
    match s("stop") {
        "" => {}
        "time" => {
            bad = true;
            t.push_str("Stopped: the code ran past the time limit. Definitions so far are kept.\n");
        }
        "output" => {
            bad = true;
            t.push_str("Stopped: the code printed more than the output limit. Definitions so far are kept.\n");
        }
        other => {
            bad = true;
            t.push_str(&format!("Stopped: {other}.\n"));
        }
    }
    let e = s("error");
    if !e.is_empty() {
        bad = true;
        t.push_str(e);
        t.push('\n');
        if e.contains("out of memory") {
            t.push_str("The heap is 256 KB, like the calculator's. plisp_reset frees it.\n");
        }
    }
    if let Some(val) = v.get("value").and_then(Value::as_str) {
        t.push_str("=> ");
        t.push_str(val);
        t.push('\n');
    }
    t.push_str(s("text"));
    if t.is_empty() {
        t.push_str("nil\n");
    }
    Reply {
        text: t.trim_end().to_string(),
        is_error: bad || v.get("ok").and_then(Value::as_bool) == Some(false),
    }
}

// ---------------------------------------------------------------- the child

/// 0: nothing; 1: the time ran out; 2: too much output.
static STOP: AtomicU8 = AtomicU8::new(0);
/// The deadline of this call, in nanoseconds after `base()`.
static DEADLINE: AtomicU64 = AtomicU64::new(u64::MAX);

fn base() -> Instant {
    static B: OnceLock<Instant> = OnceLock::new();
    *B.get_or_init(Instant::now)
}

thread_local! {
    static OUT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The child: a loop over request lines on stdin, answers on stdout.
pub fn worker() -> i32 {
    let ms = std::env::var("PLISP_MCP_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(DEFAULT_TIMEOUT_MS, |v| v.clamp(50, 120_000));
    base();
    watchdog();
    let t = std::thread::Builder::new()
        .stack_size(crate::STACK)
        .spawn(move || worker_loop(Duration::from_millis(ms)))
        .ok()
        .and_then(|t| t.join().ok());
    t.unwrap_or(1)
}

/// Ends the process when a call passes its deadline plus `WATCH_GRACE` (the hook did not see it:
/// a macro loop, the reader), or when memory outside the counted heap runs away.
fn watchdog() {
    let _ = std::thread::Builder::new().spawn(|| {
        loop {
            std::thread::sleep(Duration::from_millis(50));
            let d = DEADLINE.load(Ordering::Relaxed);
            if d != u64::MAX
                && base().elapsed().as_nanos() as u64 > d + WATCH_GRACE.as_nanos() as u64
            {
                std::process::exit(3);
            }
            if rss().is_some_and(|r| r > MAX_RSS) {
                std::process::exit(4);
            }
        }
    });
}

/// Resident bytes of this process, where /proc says.
fn rss() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: u64 = t.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096)
}

fn worker_loop(limit: Duration) -> i32 {
    // The calculator's memory, for everything the session allocates. Reading requests and writing
    // answers happen outside it.
    let _scope = mem::Scope::enter();
    let session = Session::new("<mcp>", &[]);
    session.env.set_hooks(
        Gc::new(|| {
            if STOP.load(Ordering::Relaxed) != 0 {
                return true;
            }
            if base().elapsed().as_nanos() as u64 >= DEADLINE.load(Ordering::Relaxed) {
                STOP.store(1, Ordering::Relaxed);
                return true;
            }
            false
        }),
        Gc::new(|| {}),
    );
    session.env.set_out(Some(Gc::new(|t: &str| {
        mem::uncounted(|| {
            OUT.with(|o| {
                let mut o = o.borrow_mut();
                let room = MAX_OUT.saturating_sub(o.len());
                if t.len() > room {
                    let mut n = room;
                    while !t.is_char_boundary(n) {
                        n -= 1;
                    }
                    o.push_str(&t[..n]);
                    STOP.store(2, Ordering::Relaxed);
                } else {
                    o.push_str(t);
                }
            });
        });
    })));
    let mut input = BufReader::new(io::stdin().lock());
    loop {
        let req = mem::uncounted(|| match read_line(&mut input, MAX_LINE) {
            Ok(Line::Text(t)) => serde_json::from_slice::<Value>(&t).ok(),
            _ => None,
        });
        let Some(req) = req else {
            return 0;
        };
        STOP.store(0, Ordering::Relaxed);
        OUT.with(|o| mem::uncounted(|| o.borrow_mut().clear()));
        let r = handle_op(&session, &req, limit);
        let line = mem::uncounted(|| r.to_string());
        let ok = mem::uncounted(|| {
            let mut o = io::stdout().lock();
            o.write_all(line.as_bytes())
                .and_then(|()| o.write_all(b"\n"))
                .and_then(|()| o.flush())
                .is_ok()
        });
        if !ok {
            return 0;
        }
    }
}

fn handle_op(session: &Session, req: &Value, limit: Duration) -> Value {
    let arg = |k: &str| req.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match req.get("op").and_then(Value::as_str) {
        Some("eval") => eval_code(session, &arg("code"), limit),
        Some("doc") => {
            let name = arg("name");
            let ok = !name.is_empty()
                && name.len() <= 100
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "*+!-_'?<>=/.&%".contains(c));
            if !ok {
                return json!({"ok": false, "error": "name is a symbol such as map or clojure.string/join"});
            }
            let r = eval_code(session, &format!("(clojure.repl/doc {name})"), limit);
            let empty = r["out"].as_str().is_none_or(|o| o.trim().is_empty());
            if r["error"]
                .as_str()
                .is_some_and(|e| e.contains("not defined") || e.contains("not in p'lisp"))
                || empty
            {
                let why = mem::uncounted(|| {
                    if crate::names::in_clojure(&name) {
                        format!("{name} is in Clojure but not in p'lisp yet.")
                    } else {
                        let all = crate::names::supported();
                        match crate::args::nearest(&name, all.iter().map(String::as_str)) {
                            Some(n) => format!("No doc for {name}. Did you mean {n}?"),
                            None => format!("No doc for {name}."),
                        }
                    }
                });
                return json!({"ok": false, "error": why});
            }
            let mut r = r;
            if let Some(o) = r.as_object_mut() {
                o.remove("value");
            }
            r
        }
        Some("search") => {
            let t = arg("text");
            if t.is_empty() || t.len() > 100 {
                return json!({"ok": false, "error": "search is part of a name, up to 100 characters"});
            }
            mem::uncounted(|| {
                let hits: Vec<String> = crate::names::supported()
                    .into_iter()
                    .filter(|n| n.contains(&t))
                    .take(60)
                    .collect();
                if hits.is_empty() {
                    json!({"ok": false, "error": format!("No supported name contains {t}.")})
                } else {
                    json!({"ok": true, "out": hits.join("\n")})
                }
            })
        }
        Some("screen") => {
            let code = arg("code");
            // The watchdog ends this child if the simulator runs on: 3 times the limit.
            DEADLINE.store(
                (base().elapsed() + limit * 3).as_nanos() as u64,
                Ordering::Relaxed,
            );
            // The simulator counts its own heap (it is the device), so it runs outside this scope.
            let r = std::thread::Builder::new()
                .stack_size(crate::STACK)
                .spawn(move || crate::sim::screen_text(&code))
                .ok()
                .and_then(|t| t.join().ok());
            DEADLINE.store(u64::MAX, Ordering::Relaxed);
            match r {
                Some(Ok(s)) => json!({"ok": true, "text": s}),
                Some(Err(e)) => json!({"ok": false, "error": e}),
                None => json!({"ok": false, "error": "the simulator stopped on this code"}),
            }
        }
        _ => json!({"ok": false, "error": "unknown op"}),
    }
}

fn eval_code(session: &Session, code: &str, limit: Duration) -> Value {
    let deadline = base().elapsed() + limit;
    DEADLINE.store(deadline.as_nanos() as u64, Ordering::Relaxed);
    let r = session.run(code, "<mcp>", &[]);
    DEADLINE.store(u64::MAX, Ordering::Relaxed);
    let stop = STOP.swap(0, Ordering::Relaxed);
    let value = match &r {
        Ok(End::Value(Some(v))) => Some(cut(calc_core::print(v), MAX_OUT)),
        Ok(End::Exit(_)) => Some("(exit is ignored here: the session stays open)".to_string()),
        _ => None,
    };
    mem::uncounted(|| {
        let (out, truncated) = OUT.with(|o| (o.borrow().clone(), o.borrow().len() >= MAX_OUT));
        let mut j = json!({"ok": true, "out": out});
        if truncated {
            j["truncated"] = json!(true);
        }
        if let Some(v) = value {
            j["value"] = json!(v);
        }
        match (stop, r) {
            (1, _) => j["stop"] = json!("time"),
            (2, _) => j["stop"] = json!("output"),
            (_, Err(f)) => j["error"] = json!(f.text),
            _ => {}
        }
        j
    })
}

fn cut(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut n = max;
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
        s.push_str("...");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_are_dropped_not_kept() {
        let mut data = vec![b'a'; 50];
        data.push(b'\n');
        data.extend_from_slice(b"ok\n");
        let mut r = BufReader::with_capacity(8, &data[..]);
        assert!(matches!(read_line(&mut r, 10).unwrap(), Line::TooLong));
        assert!(matches!(read_line(&mut r, 10).unwrap(), Line::Text(t) if t == b"ok"));
        assert!(matches!(read_line(&mut r, 10).unwrap(), Line::Eof));
    }

    #[test]
    fn notifications_get_no_reply_and_batches_are_refused() {
        let mut h = Host::new(Duration::from_secs(1));
        assert!(
            handle(
                &mut h,
                br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
            )
            .is_none()
        );
        assert!(handle(&mut h, br#"{"jsonrpc":"2.0","method":"tools/call"}"#).is_none());
        let r = handle(&mut h, b"[]").unwrap();
        assert_eq!(r["error"]["code"], -32600);
        let r = handle(&mut h, b"{").unwrap();
        assert_eq!(r["error"]["code"], -32700);
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":1,"method":"nope"}"#).unwrap();
        assert_eq!(r["error"]["code"], -32601);
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}"#).unwrap();
        assert_eq!(r["error"]["code"], -32600);
    }

    #[test]
    fn initialize_picks_a_known_version() {
        let mut h = Host::new(Duration::from_secs(1));
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999"}}"#).unwrap();
        assert_eq!(r["result"]["protocolVersion"], PROTOCOLS[0]);
    }

    #[test]
    fn bad_arguments_are_tool_errors() {
        let mut h = Host::new(Duration::from_secs(1));
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"plisp_eval","arguments":{"code":5}}}"#).unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = handle(
            &mut h,
            br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"plisp_eval"}}"#,
        )
        .unwrap();
        assert_eq!(r["result"]["isError"], true);
        let r = handle(&mut h, br#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"nothing","arguments":{}}}"#).unwrap();
        assert_eq!(r["error"]["code"], -32602);
        let big = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"plisp_eval","arguments":{{"code":"{}"}}}}}}"#,
            "a".repeat(MAX_CODE + 1)
        );
        let r = handle(&mut h, big.as_bytes()).unwrap();
        assert_eq!(r["result"]["isError"], true);
    }
}
