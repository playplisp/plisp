//! The rig's side of Services v6 (CADR-0215, `docs/CONTRACTS.md` §20.12): serial ports by logical
//! name, the app's own files and the export folder, named tools, and signing with the station key.
//!
//! Every name is the host's own: a port comes from `ports`, a tool from `tools`, a file is one plain
//! part in the app's folder. The app never gives a path or a command line, and every value is
//! checked again here against the tool's table.
//!
//! **The OTP write is the one guarded tool** (CADR-0215 decision 3). It runs only when the unit is
//! seated with the arm closed, both hold buttons are down, the chip on USB is the one asked, and
//! this host itself flashed that chip and heard it on the `unit` port since it was seated. The app
//! cannot reach those lines, and its own records count for nothing here.
use crate::pins::{Lines, RigPins};
use calc_core::services::{HOST_MAX_BYTES, HostDone, HostError, HostEvent, HostOp};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::PathBuf;

/// One open serial port.
pub trait Port {
    fn send(&mut self, line: &str) -> Result<(), HostError>;
    /// A whole line that came, without its end, or an error; `None` when nothing waits.
    fn poll(&mut self) -> Option<Result<String, HostError>>;
}

/// Opens the host's ports by logical name.
pub trait Ports {
    fn open(&mut self, port: &str) -> Result<Box<dyn Port>, HostError>;
}

/// A started command.
pub trait Pending {
    /// `Some((ok, output))` once it ended.
    fn poll(&mut self) -> Option<(bool, String)>;
    /// STOP: end it now. It reports nothing after this.
    fn kill(&mut self) {}
}

/// Runs commands for tools (a thread per command on the rig; at once in the harness).
pub trait Runner {
    fn start(&mut self, argv: Vec<String>) -> Box<dyn Pending>;
    /// Run to the end now (the guard's chip check).
    fn run_now(&mut self, argv: Vec<String>) -> (bool, String);
}

/// What a tool does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolKind {
    /// A command: `{key}` in the template is replaced by that option's value.
    Command(Vec<String>),
    /// The flash command: as `Command`, and on success the chip it reports is "flashed here".
    Flash(Vec<String>),
    /// The guarded OTP write (`{chip}` is the `:chip` option, which must be the chip seen).
    Otp(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub kind: ToolKind,
    /// Option keys this tool takes, each with the values it allows (`None`: any token).
    pub options: Vec<(String, Option<Vec<String>>)>,
    /// The station code when it fails (§13.3).
    pub code: Option<String>,
}

/// The rig's tool table. Data, so WS-FW and WS-FK set flags and images without a rebuild. Its
/// tools carry no error code: the station app picks one from `codes.toml` (`crate::codes`).
pub fn default_tools() -> BTreeMap<String, Tool> {
    let v = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    let mut t = BTreeMap::new();
    t.insert(
        "flash".into(),
        Tool {
            kind: ToolKind::Flash(v(
                "picotool load -v -x /var/lib/plisp-rig/images/{image}.uf2 -f",
            )),
            options: vec![("image".into(), Some(vec!["F".into(), "T1".into()]))],
            code: None,
        },
    );
    t.insert(
        "chip-id".into(),
        Tool {
            kind: ToolKind::Command(v("picotool info -d -f")),
            options: vec![],
            code: None,
        },
    );
    t.insert(
        "otp".into(),
        Tool {
            kind: ToolKind::Otp(v("picotool otp load /etc/plisp-rig/otp-rows.json -f")),
            options: vec![("chip".into(), None)],
            code: None,
        },
    );
    t.insert(
        "zip".into(),
        Tool {
            kind: ToolKind::Command(v("zip -j -X /var/lib/plisp-rig/export/{name}.zip /var/lib/plisp-rig/apps/{app}/{name}.edn /var/lib/plisp-rig/apps/{app}/{name}.csv /var/lib/plisp-rig/apps/{app}/{name}.sig")),
            options: vec![("name".into(), None)],
            code: None,
        },
    );
    t
}

/// The bench rig's tool table (WS-RT-25): the id is read from sysfs, read-only (no picotool, no
/// reboot), and `flash` names the board by that id (`:chip`), never `picotool ... -f`. There is no
/// OTP tool, so the OTP write is refused (fail closed). Chosen by `plisp-rig --bench`.
pub fn bench_tools() -> BTreeMap<String, Tool> {
    let v = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    let mut t = default_tools();
    t.remove("otp");
    t.insert(
        "flash".into(),
        Tool {
            kind: ToolKind::Flash(v(
                "/usr/local/lib/plisp-rig/bench-flash-uf2.sh {chip} /var/lib/plisp-rig/images/{image}.uf2",
            )),
            options: vec![
                ("image".into(), Some(vec!["F".into(), "T1".into()])),
                ("chip".into(), None),
            ],
            code: None,
        },
    );
    t.insert(
        "chip-id".into(),
        Tool {
            kind: ToolKind::Command(v("/usr/local/lib/plisp-rig/bench-chip-id.sh")),
            options: vec![],
            code: None,
        },
    );
    t
}

/// The chip ID in `picotool info` output (`chipid: 0x...`).
pub fn chip_in(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let k = k.trim().to_ascii_lowercase().replace(' ', "");
        (k == "chipid")
            .then(|| v.trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// A file name the contract allows: letters, digits and `-_.`, at most 64 bytes, no leading dot.
fn file_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// An option value: letters, digits and `-_.:`, at most 64 bytes, no leading dot.
fn token_ok(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && !v.starts_with('.')
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

/// The app id as one folder name (`rig/s3` → `rig_s3`); ids are letters, digits, `-`, `/`.
fn app_dir_name(app: &str) -> String {
    app.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

struct Job {
    app: String,
    id: u32,
    pending: Box<dyn Pending>,
    code: Option<String>,
    /// A flash job: on success, the chip it reports becomes the chip seen.
    flash: bool,
    /// A flash or OTP job.
    guarded: bool,
    /// Its app was released: it still runs (and still counts as busy), and tells no one.
    orphan: bool,
}

/// The chip this host flashed since the unit was seated, and whether it then spoke on `unit`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    chip: String,
    heard: bool,
}

pub struct Host {
    pub ports: Box<dyn Ports>,
    pub runner: Box<dyn Runner>,
    pub tools: BTreeMap<String, Tool>,
    /// `<root>/apps/<app>/` holds each app's files; `<root>/export/` is what goes to the stick and
    /// the gadget drive.
    pub root: PathBuf,
    /// The disk, or memory (WS-RT-20); the same store as the station's `LinuxServices`.
    pub fs: crate::vfs::Vfs,
    pub key: SigningKey,
    open: BTreeMap<(String, String), Box<dyn Port>>,
    jobs: Vec<Job>,
    next_job: u32,
    events: VecDeque<(String, HostEvent)>,
    seen: Option<Seen>,
    /// Read-only files the host gives every app, by name (`codes`, `host`): `FileRead` finds them
    /// before the app's own files, and no app may append to or export one.
    pub data: BTreeMap<String, Vec<u8>>,
    /// The bench tool table is loaded (`serve_host` then writes `:tools :bench`).
    bench: bool,
    /// STOP was pressed and the unit is still in: no flash, no OTP write until it comes out.
    stopped: bool,
}

/// The largest file an app may grow by appends (the eMMC is shared with the image).
const FILE_MAX_BYTES: u64 = 64 << 20;

/// Lines (or errors) taken from one port in one tick, at most.
const POLLS_PER_TICK: usize = 16;

/// At most this many events wait for all apps together; past it the oldest go.
const EVENTS_MAX: usize = 256;

impl Host {
    pub fn new(
        ports: Box<dyn Ports>,
        runner: Box<dyn Runner>,
        root: PathBuf,
        key: SigningKey,
    ) -> Host {
        Host::on(crate::vfs::Vfs::Disk, ports, runner, root, key)
    }

    /// A host keeping the apps' files in `fs` (memory for the browser's rig simulator, WS-RT-20).
    pub fn on(
        fs: crate::vfs::Vfs,
        ports: Box<dyn Ports>,
        runner: Box<dyn Runner>,
        root: PathBuf,
        key: SigningKey,
    ) -> Host {
        let mut h = Host {
            ports,
            runner,
            tools: default_tools(),
            root,
            fs,
            key,
            open: BTreeMap::new(),
            jobs: Vec::new(),
            next_job: 1,
            events: VecDeque::new(),
            seen: None,
            stopped: false,
            data: BTreeMap::new(),
            bench: false,
        };
        // Harnesses and the simulator start as S3 with the codes this crate was built with; the rig
        // (`plisp-rig`) serves the image's file instead, and a bad one serves none (fail closed).
        h.serve_codes(crate::codes::BUILT_IN, "S3").ok();
        h.serve_host("S3", false);
        h
    }

    /// Serve the station's codes from `codes.toml` text as the read-only file `codes`
    /// (`crate::codes`). A bad file serves nothing, so the app fails closed; the error is returned.
    pub fn serve_codes(&mut self, toml: &str, station: &str) -> Result<(), String> {
        self.data.remove("codes");
        let d = crate::codes::digit_of(station).ok_or(format!("no station {station}"))?;
        let all = crate::codes::parse(toml)?;
        self.data.insert(
            "codes".into(),
            crate::codes::for_station(&all, d).into_bytes(),
        );
        Ok(())
    }

    /// The read-only file `host`: `{:station "S3" :public false}`. `public` is true in a public
    /// build (the website's rig simulator), where the line's private touches stay off the screen.
    pub fn serve_host(&mut self, station: &str, public: bool) {
        self.data.insert(
            "host".into(),
            if self.bench {
                format!("{{:station \"{station}\" :public {public} :tools :bench}}")
            } else {
                format!("{{:station \"{station}\" :public {public}}}")
            }
            .into_bytes(),
        );
    }

    /// Load the bench tool table (WS-RT-25). Call before `serve_host`, which then writes
    /// `:tools :bench` into the `host` file; the S2 bench app refuses to touch a unit without it.
    pub fn use_bench_tools(&mut self) {
        self.tools = bench_tools();
        self.bench = true;
    }

    /// STOP (the peer has already cut the unit's power): kill every running tool, guarded ones
    /// too, and forget the chip seen. Killed jobs report nothing; the app hears STOP as `:k/c`.
    /// Flash and OTP stay refused until the unit is taken out.
    pub fn stop(&mut self) {
        for j in &mut self.jobs {
            j.pending.kill();
        }
        self.jobs.clear();
        self.seen = None;
        self.stopped = true;
    }

    /// True from STOP until the unit is taken out.
    pub fn stopped(&self) -> bool {
        self.stopped
    }

    pub fn app_folder(&self, app: &str) -> PathBuf {
        self.root.join("apps").join(app_dir_name(app))
    }

    pub fn export_folder(&self) -> PathBuf {
        self.root.join("export")
    }

    fn push(&mut self, app: &str, e: HostEvent) {
        if self.events.len() >= EVENTS_MAX {
            // Serial lines go first; a tool's end is never dropped (the app waits for it).
            match self
                .events
                .iter()
                .position(|(_, e)| !matches!(e, HostEvent::ToolDone { .. }))
            {
                Some(i) => {
                    self.events.remove(i);
                }
                None => {
                    self.events.pop_front();
                }
            }
        }
        self.events.push_back((app.to_string(), e));
    }

    /// Ports and tools moved on: read lines, end jobs. `seated` false forgets the chip seen.
    pub fn pump(&mut self, seated: bool) {
        if !seated {
            self.seen = None;
            self.stopped = false;
        }
        let mut got = Vec::new();
        for ((app, port), p) in self.open.iter_mut() {
            // A bounded number a tick, so a port that keeps failing cannot hold the station.
            for _ in 0..POLLS_PER_TICK {
                let Some(r) = p.poll() else { break };
                got.push((app.clone(), port.clone(), r));
            }
        }
        for (app, port, r) in got {
            match r {
                Ok(mut line) => {
                    if port == "unit"
                        && let Some(s) = self.seen.as_mut()
                    {
                        s.heard = true;
                    }
                    line.truncate(floor(&line, HOST_MAX_BYTES));
                    self.push(&app, HostEvent::SerialLine { port, line });
                }
                Err(error) => self.push(&app, HostEvent::SerialError { port, error }),
            }
        }
        let mut i = 0;
        while i < self.jobs.len() {
            if let Some((ok, mut out)) = self.jobs[i].pending.poll() {
                let j = self.jobs.remove(i);
                if j.flash && ok && !j.orphan {
                    self.seen = chip_in(&out).map(|chip| Seen { chip, heard: false });
                }
                if j.orphan {
                    continue;
                }
                out.truncate(floor(&out, HOST_MAX_BYTES));
                let code = if ok { None } else { j.code };
                self.push(
                    &j.app,
                    HostEvent::ToolDone {
                        job: j.id,
                        ok,
                        out,
                        code,
                    },
                );
            } else {
                i += 1;
            }
        }
    }

    pub fn poll(&mut self, app: &str) -> Option<HostEvent> {
        let i = self.events.iter().position(|(a, _)| a == app)?;
        self.events.remove(i).map(|(_, e)| e)
    }

    /// One call. `lines` and `pins` are for the OTP guard only.
    pub fn call<L: Lines>(
        &mut self,
        op: HostOp<'_>,
        lines: &mut L,
        pins: &RigPins,
    ) -> Result<HostDone, HostError> {
        match op {
            HostOp::SerialOpen { app, port } => {
                let key = (app.to_string(), port.to_string());
                self.open.remove(&key);
                let p = self.ports.open(port)?;
                self.open.insert(key, p);
                Ok(HostDone::Done)
            }
            HostOp::SerialSend { app, port, line } => {
                if line.len() > HOST_MAX_BYTES || line.contains(['\n', '\r']) {
                    return Err(HostError::BadArg);
                }
                let p = self
                    .open
                    .get_mut(&(app.to_string(), port.to_string()))
                    .ok_or(HostError::NoSuch)?;
                p.send(line).map(|_| HostDone::Done)
            }
            HostOp::SerialClose { app, port } => self
                .open
                .remove(&(app.to_string(), port.to_string()))
                .map(|_| HostDone::Done)
                .ok_or(HostError::NoSuch),
            HostOp::FileAppend { app, name, line } => {
                if !file_ok(name) || line.len() > HOST_MAX_BYTES || line.contains(['\n', '\r']) {
                    return Err(HostError::BadArg);
                }
                if self.data.contains_key(name) {
                    return Err(HostError::Refused);
                }
                let dir = self.app_folder(app);
                let size = self.fs.len(&dir.join(name)).unwrap_or(0);
                if size + line.len() as u64 + 1 > FILE_MAX_BYTES {
                    return Err(HostError::Failed);
                }
                self.fs
                    .create_dir_all(&dir)
                    .map_err(|_| HostError::Failed)?;
                // One write, synced: a power cut keeps whole lines.
                self.fs
                    .append(&dir.join(name), format!("{line}\n").as_bytes())
                    .map_err(|_| HostError::Failed)?;
                Ok(HostDone::Done)
            }
            HostOp::FileRead { app, name } => {
                if !file_ok(name) {
                    return Err(HostError::BadArg);
                }
                if let Some(d) = self.data.get(name) {
                    return Ok(HostDone::Data(d.clone()));
                }
                let p = self.app_folder(app).join(name);
                let len = self.fs.len(&p).map_err(|_| HostError::NoSuch)?;
                if len as usize > HOST_MAX_BYTES {
                    return Err(HostError::BadArg);
                }
                self.fs
                    .read(&p)
                    .map(HostDone::Data)
                    .map_err(|_| HostError::Failed)
            }
            HostOp::FileExport { app, name } => {
                if !file_ok(name) {
                    return Err(HostError::BadArg);
                }
                if self.data.contains_key(name) {
                    return Err(HostError::Refused);
                }
                let from = self.app_folder(app).join(name);
                let bytes = self.fs.read(&from).map_err(|_| HostError::NoSuch)?;
                let to = self.export_folder();
                self.fs.create_dir_all(&to).map_err(|_| HostError::Failed)?;
                self.fs
                    .write_atomic(&to.join(name), &bytes)
                    .map_err(|_| HostError::Failed)?;
                Ok(HostDone::Done)
            }
            HostOp::ToolRun { app, tool, args } => self.tool(app, tool, args, lines, pins),
            HostOp::Sign { app, bytes } => {
                if bytes.len() > HOST_MAX_BYTES {
                    return Err(HostError::BadArg);
                }
                let mut m = app.as_bytes().to_vec();
                m.push(0);
                m.extend_from_slice(bytes);
                Ok(HostDone::Data(self.key.sign(&m).to_bytes().to_vec()))
            }
            HostOp::Sha256 { bytes } => {
                if bytes.len() > HOST_MAX_BYTES {
                    return Err(HostError::BadArg);
                }
                Ok(HostDone::Data(Sha256::digest(bytes).to_vec()))
            }
            HostOp::Release { app } => {
                self.open.retain(|(a, _), _| a != app);
                // A running flash or OTP write can't be stopped half way: it runs on as busy.
                self.jobs.retain(|j| j.app != app || j.guarded);
                for j in self.jobs.iter_mut().filter(|j| j.app == app) {
                    j.orphan = true;
                }
                self.events.retain(|(a, _)| a != app);
                Ok(HostDone::Done)
            }
        }
    }

    fn tool<L: Lines>(
        &mut self,
        app: &str,
        name: &str,
        args: &[(&str, &str)],
        lines: &mut L,
        pins: &RigPins,
    ) -> Result<HostDone, HostError> {
        let tool = self.tools.get(name).cloned().ok_or(HostError::NoSuch)?;
        // One flash or OTP write at a time, whichever app asks.
        let guarded = matches!(tool.kind, ToolKind::Flash(_) | ToolKind::Otp(_));
        if guarded && self.stopped {
            return Err(HostError::Refused);
        }
        if guarded && self.jobs.iter().any(|j| j.guarded) {
            return Err(HostError::Busy);
        }
        let mut vals: BTreeMap<&str, String> = BTreeMap::new();
        for (k, v) in args {
            let allowed = tool
                .options
                .iter()
                .find(|(key, _)| key == k)
                .ok_or(HostError::BadArg)?;
            if !token_ok(v)
                || allowed
                    .1
                    .as_ref()
                    .is_some_and(|vs| !vs.iter().any(|x| x == v))
            {
                return Err(HostError::BadArg);
            }
            vals.insert(k, v.to_string());
        }
        vals.insert("app", app_dir_name(app));
        let fill = |t: &[String]| -> Result<Vec<String>, HostError> {
            t.iter()
                .map(|a| {
                    let mut a = a.clone();
                    while let Some(s) = a.find('{') {
                        let e = a[s..].find('}').ok_or(HostError::BadArg)? + s;
                        let v = vals.get(&a[s + 1..e]).ok_or(HostError::BadArg)?;
                        a.replace_range(s..=e, v);
                    }
                    Ok(a)
                })
                .collect()
        };
        let (argv, flash) = match &tool.kind {
            ToolKind::Command(t) => (fill(t)?, false),
            ToolKind::Flash(t) => {
                let argv = fill(t)?;
                // A new flash forgets the old one: only its own success makes a chip "flashed here".
                self.seen = None;
                (argv, true)
            }
            ToolKind::Otp(t) => {
                let chip = vals.get("chip").ok_or(HostError::BadArg)?.clone();
                self.otp_guard(&chip, lines, pins)?;
                let argv = fill(t)?;
                // One write per flash and test: the guard is used up.
                self.seen = None;
                (argv, false)
            }
        };
        let id = self.next_job;
        self.next_job = self.next_job.wrapping_add(1).max(1);
        let pending = self.runner.start(argv);
        self.jobs.push(Job {
            app: app.to_string(),
            id,
            pending,
            code: tool.code.clone(),
            flash,
            guarded,
            orphan: false,
        });
        Ok(HostDone::Started(id))
    }

    fn otp_guard<L: Lines>(
        &mut self,
        chip: &str,
        lines: &mut L,
        pins: &RigPins,
    ) -> Result<(), HostError> {
        let high = |lines: &mut L, l| lines.read(l).unwrap_or(false);
        if !high(lines, pins.seated) || !high(lines, pins.arm) {
            self.seen = None;
            return Err(HostError::Refused);
        }
        if !pins.otp_hold.iter().all(|l| high(lines, *l)) {
            return Err(HostError::Refused);
        }
        if self.seen.as_ref()
            != Some(&Seen {
                chip: chip.to_string(),
                heard: true,
            })
        {
            return Err(HostError::Refused);
        }
        let info = match self.tools.get("chip-id").map(|t| t.kind.clone()) {
            Some(ToolKind::Command(argv)) => argv,
            _ => return Err(HostError::Refused),
        };
        let (ok, out) = self.runner.run_now(info);
        if !ok || chip_in(&out).as_deref() != Some(chip) {
            return Err(HostError::Refused);
        }
        Ok(())
    }
}

/// The largest char boundary at or below `n`.
fn floor(s: &str, n: usize) -> usize {
    let mut n = n.min(s.len());
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    n
}

/// Commands as child processes (the rig): STOP can kill them.
pub struct ThreadRunner;

struct ChildPending {
    child: Option<std::process::Child>,
    out: Option<std::thread::JoinHandle<Vec<u8>>>,
    err: Option<std::thread::JoinHandle<Vec<u8>>>,
    failed: Option<String>,
}

fn drain<R: std::io::Read + Send + 'static>(
    r: Option<R>,
) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    r.map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    })
}

impl Pending for ChildPending {
    fn poll(&mut self) -> Option<(bool, String)> {
        if let Some(e) = self.failed.take() {
            return Some((false, e));
        }
        let status = self.child.as_mut()?.try_wait().ok()??;
        self.child = None;
        let take = |h: Option<std::thread::JoinHandle<Vec<u8>>>| {
            h.and_then(|h| h.join().ok()).unwrap_or_default()
        };
        let (o, e) = (take(self.out.take()), take(self.err.take()));
        Some((
            status.success(),
            String::from_utf8_lossy(&o).to_string() + &String::from_utf8_lossy(&e),
        ))
    }
    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn run_argv(argv: &[String]) -> (bool, String) {
    let Some((cmd, rest)) = argv.split_first() else {
        return (false, "no command".into());
    };
    match std::process::Command::new(cmd).args(rest).output() {
        Ok(o) => (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr),
        ),
        Err(e) => (false, format!("{cmd}: {e}")),
    }
}

impl Runner for ThreadRunner {
    fn start(&mut self, argv: Vec<String>) -> Box<dyn Pending> {
        use std::process::{Command, Stdio};
        let Some((cmd, rest)) = argv.split_first() else {
            return Box::new(ChildPending {
                child: None,
                out: None,
                err: None,
                failed: Some("no command".into()),
            });
        };
        match Command::new(cmd)
            .args(rest)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(mut c) => {
                let out = drain(c.stdout.take());
                let err = drain(c.stderr.take());
                Box::new(ChildPending {
                    child: Some(c),
                    out,
                    err,
                    failed: None,
                })
            }
            Err(e) => Box::new(ChildPending {
                child: None,
                out: None,
                err: None,
                failed: Some(format!("{cmd}: {e}")),
            }),
        }
    }
    fn run_now(&mut self, argv: Vec<String>) -> (bool, String) {
        run_argv(&argv)
    }
}

/// Serial ports on the rig: logical name to device path (`unit` → `/dev/serial/by-id/...`).
pub struct TtyPorts(pub BTreeMap<String, PathBuf>);

struct Tty {
    file: fs::File,
    buf: Vec<u8>,
}

impl Ports for TtyPorts {
    fn open(&mut self, port: &str) -> Result<Box<dyn Port>, HostError> {
        let path = self.0.get(port).ok_or(HostError::NoSuch)?;
        let p = path.to_string_lossy().to_string();
        // Raw, and reads return at once (min 0 time 0): the tick polls.
        let (ok, _) = run_argv(
            &[
                "stty", "-F", &p, "raw", "-echo", "115200", "min", "0", "time", "0",
            ]
            .map(String::from),
        );
        if !ok {
            return Err(HostError::Failed);
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| HostError::Failed)?;
        Ok(Box::new(Tty {
            file,
            buf: Vec::new(),
        }))
    }
}

impl Port for Tty {
    fn send(&mut self, line: &str) -> Result<(), HostError> {
        use std::io::Write;
        self.file
            .write_all(format!("{line}\n").as_bytes())
            .map_err(|_| HostError::Failed)
    }
    fn poll(&mut self) -> Option<Result<String, HostError>> {
        use std::io::Read;
        // Read only when no whole line waits, so `buf` stays near one line long.
        if !self.buf.contains(&b'\n') {
            let mut b = [0u8; 256];
            match self.file.read(&mut b) {
                Ok(n) => self.buf.extend_from_slice(&b[..n]),
                Err(_) => return Some(Err(HostError::Failed)),
            }
        }
        // A line with no end in sight is cut at the contract's limit, not kept forever.
        let i = match self.buf.iter().position(|c| *c == b'\n') {
            Some(i) => i,
            None if self.buf.len() >= HOST_MAX_BYTES => {
                let line: Vec<u8> = self.buf.drain(..HOST_MAX_BYTES).collect();
                return Some(Ok(String::from_utf8_lossy(&line).to_string()));
            }
            None => return None,
        };
        let line: Vec<u8> = self.buf.drain(..=i).collect();
        Some(Ok(String::from_utf8_lossy(&line[..i])
            .trim_end_matches('\r')
            .to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bench_table_reads_the_id_read_only_and_flashes_by_id() {
        let t = bench_tools();
        let flash = match &t["flash"].kind {
            ToolKind::Flash(a) => a.join(" "),
            k => panic!("{k:?}"),
        };
        assert!(flash.contains("{chip}") && !flash.contains("picotool") && !flash.contains(" -f"));
        assert!(t["flash"].options.iter().any(|(k, _)| k == "chip"));
        assert!(!t.contains_key("otp"), "no OTP write on the bench");
        match &t["chip-id"].kind {
            ToolKind::Command(a) => assert!(a.join(" ").ends_with("bench-chip-id.sh")),
            k => panic!("{k:?}"),
        }
        // Nothing in the table runs picotool at all.
        for tool in t.values() {
            if let ToolKind::Command(a) | ToolKind::Flash(a) | ToolKind::Otp(a) = &tool.kind {
                assert!(!a.iter().any(|x| x.contains("picotool")), "{a:?}");
            }
        }
    }

    #[test]
    fn serve_host_says_bench_only_when_the_bench_table_is_loaded() {
        let mk = || {
            Host::new(
                Box::new(NoPorts),
                Box::new(Forever),
                std::env::temp_dir().join(format!("calc-linux-bench-{}", std::process::id())),
                SigningKey::from_bytes(&[1; 32]),
            )
        };
        let mut h = mk();
        h.serve_host("S2", false);
        assert_eq!(h.data["host"], b"{:station \"S2\" :public false}");
        assert_eq!(h.tools, default_tools());
        let mut h = mk();
        h.use_bench_tools();
        h.serve_host("S2", false);
        assert_eq!(
            h.data["host"],
            b"{:station \"S2\" :public false :tools :bench}"
        );
        assert_eq!(h.tools, bench_tools());
    }

    #[test]
    fn bench_flash_needs_a_chip_and_refuses_a_bad_one() {
        let d = std::env::temp_dir().join(format!("calc-linux-bench2-{}", std::process::id()));
        let mut h = Host::new(
            Box::new(NoPorts),
            Box::new(Forever),
            d,
            SigningKey::from_bytes(&[1; 32]),
        );
        h.use_bench_tools();
        let (mut lines, pins) = (crate::pins::FakeLines::default(), RigPins::default());
        let mut go = |args: &[(&str, &str)]| {
            h.call(
                HostOp::ToolRun {
                    app: "a",
                    tool: "flash",
                    args,
                },
                &mut lines,
                &pins,
            )
        };
        assert_eq!(
            go(&[("image", "F")]),
            Err(HostError::BadArg),
            "no chip named"
        );
        assert_eq!(
            go(&[("image", "F"), ("chip", "$(reboot)")]),
            Err(HostError::BadArg)
        );
        assert!(matches!(
            go(&[("image", "F"), ("chip", "E48BFF57BB2B6A2F")]),
            Ok(HostDone::Started(_))
        ));
    }

    #[test]
    fn names_and_values_are_checked() {
        assert!(
            file_ok("s3-2026-11-29.edn")
                && !file_ok("../x")
                && !file_ok(".hidden")
                && !file_ok("a/b")
        );
        assert!(token_ok("0xe48b") && token_ok("F") && !token_ok("a b") && !token_ok("$(x)"));
        assert_eq!(
            chip_in(" chipid:  0xe48bff57bb2b6a2f\n").as_deref(),
            Some("0xe48bff57bb2b6a2f")
        );
        assert_eq!(app_dir_name("rig/s3"), "rig_s3");
    }

    /// A command that never ends (a flash in progress).
    struct Forever;
    struct Never;
    impl Pending for Never {
        fn poll(&mut self) -> Option<(bool, String)> {
            None
        }
    }
    impl Runner for Forever {
        fn start(&mut self, _: Vec<String>) -> Box<dyn Pending> {
            Box::new(Never)
        }
        fn run_now(&mut self, _: Vec<String>) -> (bool, String) {
            (false, String::new())
        }
    }
    struct NoPorts;
    impl Ports for NoPorts {
        fn open(&mut self, _: &str) -> Result<Box<dyn Port>, HostError> {
            Err(HostError::NoSuch)
        }
    }

    #[test]
    fn a_release_does_not_free_a_running_flash_and_appends_are_one_line() {
        let d = std::env::temp_dir().join(format!("calc-linux-hosted-{}", std::process::id()));
        fs::remove_dir_all(&d).ok();
        let mut h = Host::new(
            Box::new(NoPorts),
            Box::new(Forever),
            d,
            SigningKey::from_bytes(&[1; 32]),
        );
        let (mut lines, pins) = (crate::pins::FakeLines::default(), RigPins::default());
        let flash = |h: &mut Host, lines: &mut crate::pins::FakeLines| {
            h.call(
                HostOp::ToolRun {
                    app: "a",
                    tool: "flash",
                    args: &[("image", "F")],
                },
                lines,
                &pins,
            )
        };
        assert!(matches!(
            flash(&mut h, &mut lines),
            Ok(HostDone::Started(_))
        ));
        assert_eq!(flash(&mut h, &mut lines), Err(HostError::Busy));
        h.call(HostOp::Release { app: "a" }, &mut lines, &pins)
            .unwrap();
        // The app reloads; the first flash still runs.
        assert_eq!(flash(&mut h, &mut lines), Err(HostError::Busy));
        let append = |h: &mut Host, lines: &mut crate::pins::FakeLines, line: &str| {
            h.call(
                HostOp::FileAppend {
                    app: "a",
                    name: "log.edn",
                    line,
                },
                lines,
                &pins,
            )
        };
        assert_eq!(
            append(&mut h, &mut lines, "{:n 1}\n{:n 2 :forged true}"),
            Err(HostError::BadArg)
        );
        assert_eq!(append(&mut h, &mut lines, "{:n 1}"), Ok(HostDone::Done));
    }

    #[test]
    fn a_real_command_ends_with_its_output_and_stop_kills_a_long_one() {
        let mut r = ThreadRunner;
        let mut p = r.start(vec!["sh".into(), "-c".into(), "echo hi".into()]);
        let t = std::time::Instant::now();
        let got = loop {
            if let Some(x) = p.poll() {
                break x;
            }
            assert!(t.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert_eq!(got, (true, "hi\n".to_string()));
        let mut p = r.start(vec!["sleep".into(), "30".into()]);
        let t = std::time::Instant::now();
        p.kill();
        assert!(
            t.elapsed().as_secs() < 5,
            "kill does not wait for the command"
        );
        assert_eq!(p.poll(), None, "a killed command reports nothing");
        assert!(
            r.start(vec!["no-such-command-xyz".into()])
                .poll()
                .is_some_and(|(ok, _)| !ok)
        );
    }
}
