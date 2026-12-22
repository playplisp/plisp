//! `plisp-rig`: the factory rig's appliance. systemd starts it at boot (`image/plisp-rig.service`)
//! and restarts it if it stops; there is no desktop and no login on the screen.
//!
//! ```text
//! plisp-rig --app <file.clj>... --var <ns/app> [--state /var/lib/plisp-rig] [--pins pins.edn]
//!           [--fb /dev/fb0] [--fake] [--ppm out.ppm --ticks N] [--station S3]
//!           [--codes /etc/plisp-rig/codes.toml] [--bench] [--touch /dev/input/eventN [--touch-range 800x480]]
//! ```
//! `--bench` loads the bench tool table (read-only id, flash by id; WS-RT-25), writes `:tools :bench`
//! into the `host` file, and binds `unit` to `/run/plisp-rig/unit`, which the flash script points
//! at the board it flashed. `--fb` is written in the framebuffer's own depth and centred (16 or 32
//! bits, from `/sys/class/graphics/<fb>/`); `--touch` turns touches in the right-hand 80 px column
//! into the station's buttons (`docs/workstreams/WS-FK/pi4-rig-recipe.md`).
//!
//! `--fake` runs on the fakes (no rig needed): a unit that passes, the buttons pressed by
//! `--press <tick>:<line>`; `--ppm` writes the last frame, with the lamp strip, after `--ticks`.
use calc_linux::fake::Unit;
use calc_linux::frame::SCALE;
use calc_linux::host::{Station, TICK_MS, source};
use calc_linux::hosted::{Host, Ports, Runner};
use calc_linux::pins::{FakeLines, Lines, RigPins};
use calc_linux::services::LinuxServices;
use std::path::PathBuf;
use std::process::ExitCode;

struct Args {
    app: Vec<PathBuf>,
    var: String,
    state: PathBuf,
    pins: Option<PathBuf>,
    fb: Option<PathBuf>,
    fake: bool,
    ppm: Option<PathBuf>,
    ticks: u64,
    /// The unit's serial port on the rig (WS-FK-1 names the real one).
    unit_tty: PathBuf,
    press: Vec<(u64, u32, u32)>,
    /// The station this rig is (`S1`, `S2`, `S3`, `parts`): which codes the app gets.
    station: String,
    /// WS-FK's codes (`hw/factory/codes.toml`); `--fake` uses the copy built in when none is given.
    codes: Option<PathBuf>,
    /// The bench tool table (WS-RT-25).
    bench: bool,
    /// The touch panel's evdev device and its raw range (the official 7-inch: 800 x 480).
    touch: Option<PathBuf>,
    touch_range: (i32, i32),
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        app: vec![],
        var: String::new(),
        state: "/var/lib/plisp-rig".into(),
        pins: None,
        fb: None,
        fake: false,
        ppm: None,
        ticks: u64::MAX,
        unit_tty: "/dev/serial/by-id/plisp-unit".into(),
        press: vec![],
        station: "S3".into(),
        codes: None,
        bench: false,
        touch: None,
        touch_range: (800, 480),
    };
    let mut unit_given = false;
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut v = || it.next().ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "--app" => a.app.push(v()?.into()),
            "--var" => a.var = v()?,
            "--state" => a.state = v()?.into(),
            "--pins" => a.pins = Some(v()?.into()),
            "--fb" => a.fb = Some(v()?.into()),
            "--fake" => a.fake = true,
            "--station" => a.station = v()?,
            "--bench" => a.bench = true,
            "--touch" => a.touch = Some(v()?.into()),
            "--touch-range" => {
                let s = v()?;
                let bad = || format!("--touch-range is WxH, not {s}");
                let (w, h) = s.split_once('x').ok_or_else(bad)?;
                a.touch_range = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
            }
            "--codes" => a.codes = Some(v()?.into()),
            "--ppm" => a.ppm = Some(v()?.into()),
            "--unit-tty" => {
                a.unit_tty = v()?.into();
                unit_given = true;
            }
            "--ticks" => a.ticks = v()?.parse().map_err(|_| "--ticks is a number")?,
            // `<tick>:<line>[:<ticks held>]`
            "--press" => {
                let s = v()?;
                let p: Vec<u64> = s
                    .split(':')
                    .map(|n| n.parse().map_err(|_| format!("bad --press {s}")))
                    .collect::<Result<_, _>>()?;
                a.press.push((
                    p[0],
                    *p.get(1).ok_or("--press tick:line")? as u32,
                    p.get(2).copied().unwrap_or(2) as u32,
                ));
            }
            _ => return Err(format!("unknown argument {k}")),
        }
    }
    if a.app.is_empty() || a.var.is_empty() {
        return Err("needs --app and --var".into());
    }
    if a.bench && !unit_given {
        // The flash script links this to the board it flashed, so `unit` is bound to that id.
        a.unit_tty = "/run/plisp-rig/unit".into();
    }
    Ok(a)
}

/// The station's signing key, made once on first boot (§23: made when the CM5 is imaged).
fn key(state: &std::path::Path) -> std::io::Result<ed25519_dalek::SigningKey> {
    let p = state.join("station.key");
    // Made only when there is none: any other failure stops the rig rather than change its identity.
    let bytes = match std::fs::read(&p) {
        Ok(b) if b.len() == 32 => b,
        Ok(_) => return Err(std::io::Error::other("station.key is not 32 bytes")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut b = vec![0u8; 32];
            use std::io::Read;
            std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
            calc_linux::services::write_atomic(&p, &b)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
            }
            b
        }
        Err(e) => return Err(e),
    };
    Ok(ed25519_dalek::SigningKey::from_bytes(
        &bytes.try_into().unwrap_or([0; 32]),
    ))
}

/// The framebuffer's shape from `/sys/class/graphics/<name>/`; the CM5's SPI panel when the kernel
/// shows none (a fake run).
fn fb_format(fb: &std::path::Path) -> Result<calc_linux::frame::FbFormat, String> {
    let name = fb.file_name().and_then(|n| n.to_str()).unwrap_or("fb0");
    let dir = PathBuf::from("/sys/class/graphics").join(name);
    if dir.is_dir() {
        calc_linux::frame::FbFormat::from_sysfs(&dir)
    } else {
        Ok(calc_linux::frame::FbFormat::TFT)
    }
}

/// 2x on the 480 x 320 TFT, 3x where the panel is 720 or more wide (the 800 x 480 bench screen).
#[allow(non_snake_case)]
fn SCALE_FOR(fmt: &calc_linux::frame::FbFormat) -> i32 {
    if fmt.w >= 720 && fmt.h >= 480 {
        3
    } else {
        SCALE
    }
}

fn run_with<L: Lines>(
    a: &Args,
    lines: L,
    pins: RigPins,
    ports: Box<dyn Ports>,
    runner: Box<dyn Runner>,
    mut press: impl FnMut(&mut L, u64),
) -> Result<(), String> {
    let files: Vec<String> = a
        .app
        .iter()
        .map(|p| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display())))
        .collect::<Result<_, _>>()?;
    let mut svc = LinuxServices::new(&a.state, lines, pins).map_err(|e| e.to_string())?;
    let key = key(&a.state).map_err(|e| e.to_string())?;
    let mut host = Host::new(ports, runner, a.state.clone(), key);
    let codes = match (&a.codes, a.fake) {
        (Some(p), _) => std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display())),
        (None, true) => Ok(calc_linux::codes::BUILT_IN.to_string()),
        (None, false) => std::fs::read_to_string("/etc/plisp-rig/codes.toml")
            .map_err(|e| format!("/etc/plisp-rig/codes.toml: {e}")),
    };
    // No codes or bad ones: the app is told nothing and fails closed (it shows why, no START).
    if let Err(e) = codes.and_then(|t| host.serve_codes(&t, &a.station)) {
        eprintln!("plisp-rig: no station codes: {e}");
    }
    if a.bench {
        host.use_bench_tools();
    }
    host.serve_host(&a.station, false);
    svc.host = Some(host);
    let mut st = Station::start(source("rig/station", "Station", files, &a.var), svc);
    let mut tick = 0u64;
    let mut told = false;
    loop {
        press(&mut st.svc.lines, tick);
        st.step();
        if !st.error().is_empty() && !told {
            eprintln!("plisp-rig: app error: {}", st.error());
            told = true;
        }
        if let Some(fb) = &a.fb {
            let fmt = fb_format(fb)?;
            let bytes = st.frame().to_fb(SCALE_FOR(&fmt), &fmt)?;
            std::fs::write(fb, bytes).map_err(|e| format!("{}: {e}", fb.display()))?;
        }
        if tick == 0 {
            // The boot-time mark: seconds since the kernel started (the boot test and a stopwatch on
            // a real CM5 both read it; the Pi's firmware time comes before it).
            let up = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
            let up = up.split_whitespace().next().unwrap_or("?");
            eprintln!("plisp-rig: first frame at {up} s");
        }
        tick += 1;
        if tick >= a.ticks {
            break;
        }
        if !a.fake {
            std::thread::sleep(std::time::Duration::from_millis(TICK_MS));
        } else {
            st.svc.fake_now = Some(tick * TICK_MS);
        }
    }
    if let Some(p) = &a.ppm {
        std::fs::write(p, st.picture().to_ppm(SCALE)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Files on the gadget's 32 MB drive: the newest 180 (the station app's exports).
const DRIVE_FILES: usize = 180;

/// `plisp-rig gadget <state> <serial>`: put what the station app exported on the drive image and show the rig
/// as a USB device (a read-only drive and a serial port) on its OTG port. Run by
/// `plisp-rig-gadget.service` at boot and after each bundle.
fn gadget(state: &str, serial: &str) -> Result<(), String> {
    use calc_linux::gadget::Gadget;
    use std::process::Command;
    let state = PathBuf::from(state);
    let img = state.join("drive.img");
    let ok = |c: &mut Command| {
        c.status().map_err(|e| e.to_string()).and_then(|s| {
            if s.success() {
                Ok(())
            } else {
                Err(format!("{c:?} failed"))
            }
        })
    };
    ok(Command::new("modprobe").arg("libcomposite"))?;
    let g = Gadget {
        root: "/sys/kernel/config/usb_gadget/plisp-rig".into(),
    };
    g.unbind().ok();
    // A fresh 32 MB FAT drive holding the exports (the host only ever reads it).
    std::fs::remove_file(&img).ok();
    ok(Command::new("mkfs.vfat")
        .args(["-C", "-n", "PLISP-LOGS"])
        .arg(&img)
        .arg("32768"))?;
    // The newest files only, so the drive never fills.
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(state.join("export"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(DRIVE_FILES);
    for (_, e) in files.into_iter().skip(skip) {
        ok(Command::new("mcopy").arg("-i").arg(&img).arg(&e).arg("::/"))?;
    }
    g.build(serial, &img).map_err(|e| e.to_string())?;
    match g
        .bind("/sys/class/udc".as_ref())
        .map_err(|e| e.to_string())?
    {
        Some(udc) => eprintln!("plisp-rig: gadget on {udc}"),
        None => {
            return Err(
                "no USB device controller: is dtoverlay=dwc2,dr_mode=peripheral set?".into(),
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(String::as_str) == Some("gadget") {
        return match gadget(
            argv.get(2).map_or("/var/lib/plisp-rig", |s| s),
            argv.get(3).map_or("RIG", |s| s),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("plisp-rig gadget: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("plisp-rig: {e}");
            return ExitCode::from(2);
        }
    };
    let pins = match &a.pins {
        Some(p) => match std::fs::read_to_string(p)
            .map_err(|e| e.to_string())
            .and_then(|t| RigPins::from_edn(&t))
        {
            Ok(p) => p,
            Err(e) => {
                eprintln!("plisp-rig: pins: {e}");
                return ExitCode::from(2);
            }
        },
        None => RigPins::default(),
    };
    // Touch and a pogo-less pin file belong to the bench rig alone: another station must not take either.
    if (a.touch.is_some() || pins.pogo.is_empty()) && !a.bench {
        eprintln!("plisp-rig: --touch and an empty :pogo need --bench");
        return ExitCode::from(2);
    }
    let r = if a.fake {
        let mut lines = FakeLines::default();
        // A unit seated, the arm closed, every pogo pin touching.
        for l in [pins.seated, pins.arm].iter().chain(&pins.pogo) {
            lines.set(*l, true);
        }
        let press = a.press.clone();
        let unit = Unit::default();
        run_with(
            &a,
            lines,
            pins,
            Box::new(unit.clone()),
            Box::new(unit),
            move |l: &mut FakeLines, t| {
                for (at, line, held) in &press {
                    if t == *at {
                        l.set(*line, true);
                    } else if t == at + *held as u64 {
                        l.set(*line, false);
                    }
                }
            },
        )
    } else {
        #[cfg(all(feature = "hw", target_os = "linux"))]
        {
            let lines = calc_linux::pins::CdevLines::new(&pins.chip);
            let ports =
                calc_linux::hosted::TtyPorts([("unit".to_string(), a.unit_tty.clone())].into());
            match &a.touch {
                None => run_with(
                    &a,
                    lines,
                    pins,
                    Box::new(ports),
                    Box::new(calc_linux::hosted::ThreadRunner),
                    |_, _| {},
                ),
                Some(dev) => {
                    use std::os::unix::fs::OpenOptionsExt;
                    // O_NONBLOCK (0o4000 on Linux): a read with no touch waiting returns at once.
                    let f = std::fs::OpenOptions::new()
                        .read(true)
                        .custom_flags(0o4000)
                        .open(dev)
                        .map_err(|e| format!("{}: {e}", dev.display()));
                    f.and_then(|f| {
                        let zones = calc_linux::touch::bench_zones(&pins, 800, 480);
                        let lines = calc_linux::touch::TouchLines::new(
                            lines,
                            f,
                            zones,
                            a.touch_range,
                            (800, 480),
                        );
                        run_with(
                            &a,
                            lines,
                            pins,
                            Box::new(ports),
                            Box::new(calc_linux::hosted::ThreadRunner),
                            |_, _| {},
                        )
                    })
                }
            }
        }
        #[cfg(not(all(feature = "hw", target_os = "linux")))]
        Err("built without the rig's GPIO (--features hw); use --fake".to_string())
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("plisp-rig: {e}");
            ExitCode::FAILURE
        }
    }
}
