//! The command line (docs/design/plisp-command.md §2).

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Flags {
    pub interactive: bool,
    pub headless: bool,
    pub device_limits: bool,
    pub quiet: bool,
    pub verbose: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cmd {
    /// No file: a REPL at a terminal, a program from stdin otherwise.
    Default,
    Stdin(Vec<String>),
    File(String, Vec<String>),
    Eval(Vec<String>, Vec<String>),
    Check(Vec<String>),
    Sim(Option<String>),
    Device(crate::device::Device),
    Help(Option<String>),
    Version,
}

pub const COMMANDS: &[&str] = &["check", "device", "help", "sim", "version"];
/// Commands the design has and this build does not.
const PLANNED: &[&str] = &["doc", "nrepl-server"];
/// `plisp device` verbs (docs/design/plisp-command.md §13), built and planned.
pub const DEVICE_VERBS: &[&str] = &["apps", "install", "list", "uninstall"];
const DEVICE_PLANNED: &[&str] = &[
    "info",
    "run",
    "log",
    "repl",
    "push",
    "pull",
    "screenshot",
    "reboot",
    "update",
];
const OPTIONS: &[&str] = &[
    "--eval",
    "--headless",
    "--device-limits",
    "--quiet",
    "--verbose",
    "--no-color",
    "--help",
    "--version",
];

/// Err: a message for the usage error (exit 2).
pub fn parse(argv: &[String]) -> Result<(Flags, Cmd), String> {
    let mut f = Flags::default();
    let mut evals: Vec<String> = Vec::new();
    let mut i = 0;
    let mut dashes = false;
    while i < argv.len() {
        let a = argv[i].as_str();
        match a {
            "-h" | "--help" => return Ok((f, Cmd::Help(None))),
            "-v" | "-V" | "--version" => {
                f.verbose |= argv[i + 1..].iter().any(|x| x == "--verbose");
                return Ok((f, Cmd::Version));
            }
            "-e" | "--eval" => {
                let Some(form) = argv.get(i + 1) else {
                    return Err(format!("{a} needs a form, for example {a} '(+ 1 2)'"));
                };
                evals.push(form.clone());
                i += 1;
            }
            "-i" => f.interactive = true,
            "--headless" => f.headless = true,
            "--device-limits" => f.device_limits = true,
            "--quiet" => f.quiet = true,
            "--verbose" => f.verbose = true,
            "--no-color" => {}
            "--" => {
                dashes = true;
                i += 1;
                break;
            }
            "-" => break,
            _ if a.starts_with('-') => {
                let mut m = format!("unknown option {a}.");
                if let Some(s) = nearest(a, OPTIONS.iter().copied()) {
                    m.push_str(&format!(" Did you mean {s}?"));
                }
                return Err(m);
            }
            _ => break,
        }
        i += 1;
    }
    if !evals.is_empty() {
        return Ok((f, Cmd::Eval(evals, argv[i..].to_vec())));
    }
    let Some(word) = argv.get(i) else {
        return Ok((f, Cmd::Default));
    };
    let tail = argv[i + 1..].to_vec();
    if dashes {
        return Ok((f, Cmd::File(word.clone(), tail)));
    }
    if word == "-" {
        return Ok((f, Cmd::Stdin(tail)));
    }
    if COMMANDS.contains(&word.as_str()) && tail.iter().any(|x| x == "--help" || x == "-h") {
        return Ok((f, Cmd::Help(Some(word.clone()))));
    }
    Ok(match word.as_str() {
        "help" => (f, Cmd::Help(tail.first().cloned())),
        "version" => {
            f.verbose |= tail.iter().any(|x| x == "--verbose");
            (f, Cmd::Version)
        }
        "check" => {
            if let Some(o) = tail.iter().find(|x| x.starts_with('-')) {
                return Err(format!("unknown option {o} for check."));
            }
            if tail.is_empty() {
                return Err("check needs a file, for example plisp check game.clj".into());
            }
            (f, Cmd::Check(tail))
        }
        "sim" => {
            let mut file = None;
            for x in tail {
                match x.as_str() {
                    "--headless" => f.headless = true,
                    _ if x.starts_with('-') => return Err(format!("unknown option {x} for sim.")),
                    _ if file.is_some() => return Err("sim takes one file.".into()),
                    _ => file = Some(x),
                }
            }
            (f, Cmd::Sim(file))
        }
        "device" => return device(f, &tail),
        w if PLANNED.contains(&w) && !std::path::Path::new(w).exists() => {
            return Err(format!("{w} is planned and not in this version."));
        }
        w => (f, Cmd::File(w.to_string(), tail)),
    })
}

fn device(f: Flags, tail: &[String]) -> Result<(Flags, Cmd), String> {
    use crate::device::{Device, Verb};
    let (mut serial, mut yes, mut words) = (None, false, Vec::new());
    let mut i = 0;
    while i < tail.len() {
        match tail[i].as_str() {
            "-s" => {
                let Some(s) = tail.get(i + 1) else {
                    return Err("-s needs a device, for example -s sim".into());
                };
                serial = Some(s.clone());
                i += 1;
            }
            "-y" | "--yes" => yes = true,
            "-h" | "--help" => return Ok((f, Cmd::Help(Some("device".into())))),
            "--" => {
                words.extend(tail[i + 1..].iter().cloned());
                break;
            }
            o if o.starts_with('-') && o.len() > 1 => {
                return Err(format!("unknown option {o} for device."));
            }
            w => words.push(w.to_string()),
        }
        i += 1;
    }
    let Some(verb) = words.first() else {
        return Ok((f, Cmd::Help(Some("device".into()))));
    };
    let arg = |what: &str, eg: &str| -> Result<String, String> {
        match &words[1..] {
            [a] => Ok(a.clone()),
            [] => Err(format!(
                "{verb} needs {what}, for example plisp device {verb} {eg}"
            )),
            _ => Err(format!("{verb} takes one {what}.")),
        }
    };
    let none = || -> Result<(), String> {
        if words.len() > 1 {
            return Err(format!("{verb} takes nothing after it."));
        }
        Ok(())
    };
    let verb = match verb.as_str() {
        "list" => none().map(|()| Verb::List)?,
        "apps" => none().map(|()| Verb::Apps)?,
        "install" => Verb::Install(arg("a file", "snake.clj")?),
        "uninstall" => Verb::Uninstall(arg("an app", "me/snake")?),
        v if DEVICE_PLANNED.contains(&v) => {
            return Err(format!("device {v} is planned and not in this version."));
        }
        v if v.contains('.') || v.contains('/') || v.contains('\\') => {
            return Err(format!(
                "no verb {v}. Did you mean plisp device install {v}?"
            ));
        }
        v => {
            let mut m = format!("no verb {v} for device.");
            if let Some(n) = nearest(v, DEVICE_VERBS.iter().copied()) {
                m.push_str(&format!(" Did you mean {n}?"));
            }
            return Err(m);
        }
    };
    Ok((f, Cmd::Device(Device { serial, yes, verb })))
}

/// The closest name, at most two edits away (one for short names), or None.
pub fn nearest<'a>(word: &str, names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let max = if word.len() < 5 { 1 } else { 2 };
    names
        .filter_map(|n| {
            let d = if word.len() > 3 && n.starts_with(word) {
                1
            } else {
                distance(word, n)
            };
            (d > 0 && d <= max).then_some((d, n))
        })
        .min_by_key(|(d, n)| (*d, n.len()))
        .map(|(_, n)| n)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let sub = prev + usize::from(ca != *cb);
            prev = row[j + 1];
            row[j + 1] = sub.min(prev + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

pub const HELP: &str = "\
p'lisp: Clojure for a pocket calculator

Usage: plisp [options] [FILE | -] [args...]
       plisp -e FORM
       plisp COMMAND [args...]

With no FILE, starts a REPL. A FILE that defines an app opens the simulator.

Options:
  -e, --eval FORM      evaluate FORM and print the result
  -i                   start a REPL after running FILE
      --headless       load an app with no window
      --device-limits  run with the memory of the calculator
      --quiet          no banner
  -h, --help           show this help
  -v, --version        show the version

Commands:
  sim [FILE]           open the simulator
  check FILE           list what p'lisp does not support
  device VERB          install, uninstall and list apps (plisp help device)

https://playplisp.com
";

pub fn help(topic: Option<&str>) -> Result<String, String> {
    Ok(match topic {
        None => HELP.to_string(),
        Some("check") => "\
Usage: plisp check FILE...

Reads each file and lists what p'lisp does not support. Runs nothing.
Exit 0 when nothing was found, 1 when something was.
"
        .into(),
        Some("sim") => "\
Usage: plisp sim [--headless] [FILE]

Opens the simulator. With FILE, opens that app in it. The window loads the file
again when you save it, and opens a file you drop on it.
With --headless, loads the app and prints its first screen, with no window.
"
        .into(),
        Some("device") => "\
Usage: plisp device [-s DEVICE] [--yes] VERB [ARG]

Works with a p'lisp: the simulator now, a calculator over USB later.

  list             list the devices plisp can reach
  apps             list the installed apps, with their size
  install FILE     install the app that FILE defines, with the files it
                   requires beside it; it stays in the simulator's menu
  uninstall APP    remove an app, by its id or its name, after a question

  -s DEVICE        pick a device (or set PLISP_DEVICE); sim is the simulator
  -y, --yes        answer yes to every question

Installed apps live in PLISP_HOME (your data folder by default).
Guide: https://playplisp.com/docs/sideload
"
        .into(),
        Some("help") => "Usage: plisp help [COMMAND]\n".into(),
        Some("version") => "Usage: plisp version [--verbose]\n".into(),
        Some(t) => {
            return Err(match nearest(t, COMMANDS.iter().copied()) {
                Some(n) => format!("no command {t}. Did you mean {n}?"),
                None => format!("no command {t}."),
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<(Flags, Cmd), String> {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn help_fits_one_screen() {
        assert!(HELP.lines().count() <= 24);
        assert!(HELP.lines().all(|l| l.chars().count() <= 80));
    }

    #[test]
    fn options_end_at_the_file() {
        assert_eq!(
            p("a.clj --help -e").unwrap().1,
            Cmd::File("a.clj".into(), vec!["--help".into(), "-e".into()])
        );
        assert_eq!(
            p("-- -x.clj").unwrap().1,
            Cmd::File("-x.clj".into(), vec![])
        );
        assert_eq!(p("./sim").unwrap().1, Cmd::File("./sim".into(), vec![]));
    }

    #[test]
    fn words() {
        for v in ["-v", "-V", "--version", "version"] {
            assert_eq!(p(v).unwrap().1, Cmd::Version);
        }
        for h in ["-h", "--help", "help"] {
            assert_eq!(p(h).unwrap().1, Cmd::Help(None));
        }
        assert_eq!(p("sim --help").unwrap().1, Cmd::Help(Some("sim".into())));
        assert_eq!(p("").unwrap().1, Cmd::Default);
        assert!(p("--vers").unwrap_err().contains("Did you mean --version?"));
        assert!(p("--helpp").unwrap_err().contains("--help?"));
        assert!(p("-e").is_err());
        assert!(p("doc").is_err());
        assert_eq!(p("device").unwrap().1, Cmd::Help(Some("device".into())));
        assert_eq!(
            p("device --help").unwrap().1,
            Cmd::Help(Some("device".into()))
        );
    }

    #[test]
    fn device_verbs() {
        use crate::device::{Device, Verb};
        let d = |s: &str| match p(s).unwrap().1 {
            Cmd::Device(d) => d,
            c => panic!("{c:?}"),
        };
        assert_eq!(
            d("device -s sim install a.clj --yes"),
            Device {
                serial: Some("sim".into()),
                yes: true,
                verb: Verb::Install("a.clj".into())
            }
        );
        assert_eq!(d("device apps").verb, Verb::Apps);
        assert_eq!(
            d("device uninstall me/x").verb,
            Verb::Uninstall("me/x".into())
        );
        assert!(p("device install").unwrap_err().contains("needs a file"));
        assert!(p("device run x.clj").unwrap_err().contains("planned"));
        assert!(
            p("device snake.clj")
                .unwrap_err()
                .contains("plisp device install snake.clj")
        );
        assert!(
            p("device instal x")
                .unwrap_err()
                .contains("Did you mean install?")
        );
        assert!(p("device apps x").is_err());
    }
}
