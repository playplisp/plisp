//! Command lines and what they print (docs/design/plisp-command.md §2, §5).
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Out {
    stdout: String,
    stderr: String,
    code: i32,
}

fn plisp(dir: &Path, args: &[&str], input: &str) -> Out {
    let mut c = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that never reads its input closes the pipe.
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap().replace("\r\n", "\n");
    Out {
        stdout: s(o.stdout),
        stderr: s(o.stderr),
        code: o.status.code().unwrap(),
    }
}

/// A folder of its own, with files in it.
fn dir(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    std::fs::create_dir_all(&d).unwrap();
    for (f, t) in files {
        let p = d.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, t).unwrap();
    }
    d
}

#[test]
fn version_and_help() {
    let d = dir("help", &[]);
    for a in ["--version", "-v", "-V", "version"] {
        let o = plisp(&d, &[a], "");
        let want = concat!("p'lisp ", env!("CARGO_PKG_VERSION"), "\n");
        assert_eq!((o.stdout.as_str(), o.code), (want, 0), "{a}");
    }
    for a in ["--help", "-h", "help"] {
        let o = plisp(&d, &[a], "");
        assert!(o.stdout.starts_with("p'lisp: Clojure for a pocket"), "{a}");
        assert_eq!((o.stderr.as_str(), o.code), ("", 0));
    }
    let o = plisp(&d, &["check", "--help"], "");
    assert!(o.stdout.starts_with("Usage: plisp check"));
}

#[test]
fn eval_prints_the_last_value() {
    let d = dir("eval", &[]);
    let eval = |f: &str| plisp(&d, &["-e", f], "").stdout;
    assert_eq!(eval("(+ 1 2)"), "3\n");
    assert_eq!(eval("(def x 4) (inc x)"), "5\n");
    assert_eq!(eval("nil"), "");
    assert_eq!(eval("1 nil"), "");
    assert_eq!(eval("1 #_2"), "1\n");
    assert_eq!(eval("(/ 1 3)"), "1/3\n");
    let o = plisp(&d, &["-e", "*command-line-args*", "a", "b c"], "");
    assert_eq!(o.stdout, "(\"a\" \"b c\")\n");
    assert_eq!(plisp(&d, &["-e", "(exit 3)"], "").code, 3);
    let o = plisp(&d, &["-e", "(def a 1)", "-e", "(inc a)"], "");
    assert_eq!(o.stdout.lines().last(), Some("2"));
}

#[test]
fn a_file_runs_with_its_neighbours() {
    let d = dir(
        "files",
        &[
            (
                "main.clj",
                "#!/usr/bin/env plisp\r\n(ns main (:require [my.art :as art]))\r\n#_(nope)\r\n(art/n)\r\n(System/exit 0)",
            ),
            ("my/art.clj", "(ns my.art)\n(defn n [] 21)\n"),
            ("my/broken.clj", "(ns my.broken)\n(oops)\n"),
            ("uses-broken.clj", "(require 'my.broken)"),
            (
                "wrong.clj",
                "(ns wrong (:require [my.art :as art]))\n(art/nope)",
            ),
            (
                "deep/pkg/core.clj",
                "(ns pkg.core (:require [pkg.other :as o]))\n(inc o/x)",
            ),
            ("deep/pkg/other.clj", "(ns pkg.other)\n(def x 1)"),
        ],
    );
    let o = plisp(&d, &["main.clj"], "");
    assert_eq!((o.stdout.as_str(), o.stderr.as_str(), o.code), ("", "", 0));
    let o = plisp(&d, &["uses-broken.clj"], "");
    assert_eq!(o.code, 1);
    assert!(o.stderr.contains("broken.clj:2:2"), "{}", o.stderr);
    assert!(o.stderr.contains("oops is not defined."), "{}", o.stderr);
    let o = plisp(&d, &["wrong.clj"], "");
    assert!(
        o.code == 1 && o.stderr.contains("wrong.clj:2:"),
        "{}",
        o.stderr
    );
    let o = plisp(&d, &["deep/pkg/core.clj"], "");
    assert_eq!((o.stderr.as_str(), o.code), ("", 0));
}

#[test]
fn piped_input_is_a_program() {
    let d = dir("pipe", &[]);
    assert_eq!(plisp(&d, &[], "(def a 1)\n(exit 4)").code, 4);
    assert_eq!(plisp(&d, &["-"], "(exit 4)").code, 4);
    let o = plisp(&d, &[], "(+ 1 2)\n(inc :a)\n");
    assert_eq!((o.stdout.as_str(), o.code), ("", 1));
    assert!(o.stderr.contains("<stdin>:2:1"), "{}", o.stderr);
}

#[test]
fn mistakes_are_explained() {
    let d = dir(
        "errors",
        &[("a.clj", "(+ 1 2)\n  (prinln 1)\n"), ("open.clj", "(+ 1\n")],
    );
    let o = plisp(&d, &["--vers"], "");
    assert_eq!(o.code, 2);
    assert!(o.stderr.contains("Did you mean --version?"));
    let o = plisp(&d, &["missing.clj"], "");
    let want = "plisp: can't open missing.clj: no such file\n";
    assert_eq!((o.stderr.as_str(), o.code), (want, 2));
    let o = plisp(&d, &["a.clj"], "");
    assert!(o.stderr.contains("a.clj:2:4"), "{}", o.stderr);
    assert!(o.stderr.contains("Did you mean println?"), "{}", o.stderr);
    let o = plisp(&d, &["open.clj"], "");
    assert!(o.stderr.contains("open.clj:1:1"), "{}", o.stderr);
    assert!(o.stderr.contains("never closed"), "{}", o.stderr);
    let o = plisp(&d, &["-e", "(gen-class)"], "");
    assert!(o.stderr.contains("gen-class is not in p'lisp yet."));
}

#[test]
fn memory_has_no_limit_unless_asked() {
    let d = dir("memory", &[]);
    let form = "(count (vec (range 200000)))";
    assert_eq!(plisp(&d, &["-e", form], "").stdout, "200000\n");
    let o = plisp(&d, &["--device-limits", "-e", form], "");
    assert!(
        o.code == 1 && o.stderr.contains("out of memory"),
        "{}",
        o.stderr
    );
}

#[test]
fn check_lists_what_is_missing() {
    let d = dir(
        "check",
        &[
            (
                "bad.clj",
                "(ns m)\n(gen-class)\n(defn g [slurp] (slurp 1))\n(.foo (Math/abs 1))\n",
            ),
            (
                "good.clj",
                "(ns g)\n(defn f [x] (map inc x))\n*command-line-args*\n",
            ),
        ],
    );
    let o = plisp(&d, &["check", "bad.clj"], "");
    assert_eq!(o.code, 1);
    assert!(o.stdout.contains("bad.clj:2:2: gen-class"), "{}", o.stdout);
    assert!(o.stdout.contains("Math/abs is Java"));
    assert!(
        !o.stdout.contains("slurp"),
        "a parameter is not a Clojure function"
    );
    let o = plisp(&d, &["check", "good.clj"], "");
    assert_eq!(o.code, 0, "{}", o.stdout);
}

#[test]
fn review_cases() {
    let d = dir(
        "review",
        &[
            (
                "disc.clj",
                "#_(slurp 1)\n(comment (slurp \"(\") #_x)\n(inc #_(spit) 1)\n",
            ),
            ("cyc/a.clj", "(ns cyc.a (:require [cyc.b :as b]))"),
            ("cyc/b.clj", "(ns cyc.b (:require [cyc.a :as a]))"),
            ("art.clj", "(ns art)\n(def n 4)"),
            ("inner.clj", "(do (require '[art :as a]) nil)\n(inc a/n)"),
            ("body.clj", "(defn f []\n  ; zork\n  (zork 1))\n\n(f)"),
            ("own.clj", "(defn exit [] 1)\n(exit)\n(inc :a)"),
        ],
    );
    let o = plisp(&d, &["check", "disc.clj"], "");
    assert_eq!(o.code, 0, "{}", o.stdout);
    let o = plisp(&d, &["cyc/a.clj"], "");
    assert!(
        o.code == 1 && o.stderr.contains("require each other"),
        "{}",
        o.stderr
    );
    let o = plisp(&d, &["inner.clj"], "");
    assert_eq!((o.stderr.as_str(), o.code), ("", 0));
    let o = plisp(&d, &["body.clj"], "");
    assert!(o.stderr.contains("body.clj:3:4"), "{}", o.stderr);
    let o = plisp(&d, &["own.clj"], "");
    assert!(
        o.code == 1 && o.stderr.contains("own.clj:3:1"),
        "{}",
        o.stderr
    );
    let o = plisp(&d, &["check", "nofile.clj", "disc.clj"], "");
    assert!(o.code == 2 && o.stdout.contains("disc.clj"));
    let long = "(".repeat(50_000);
    let o = plisp(&d, &["-"], &long);
    assert!(o.code == 1 && o.stderr.len() < 1000, "{}", o.stderr.len());
}

#[test]
fn printing_and_exceptions() {
    let d = dir(
        "print",
        &[(
            "hello.clj",
            "(ns hello)
(println \"Hello,\" (first *command-line-args*))
(println (try (throw (ex-info \"x\" {:a 1})) (catch Exception e (ex-data e))))
(prn (re-seq #\"a\" \"aa\"))
(throw (ex-info \"gone wrong\" {}))
",
        )],
    );
    let o = plisp(&d, &["hello.clj", "Ada"], "");
    assert_eq!(
        o.stdout,
        "Hello, Ada
{:a 1}
(\"a\" \"a\")
",
        "{}",
        o.stderr
    );
    assert!(
        o.code == 1 && o.stderr.contains("gone wrong"),
        "{}",
        o.stderr
    );
    assert!(o.stderr.contains("hello.clj:5:1"), "{}", o.stderr);
    assert_eq!(
        plisp(&d, &["-e", "(println 1)"], "").stdout,
        "1
"
    );
    assert_eq!(
        plisp(&d, &[], "(println (+ 1 2))").stdout,
        "3
"
    );
    let o = plisp(&d, &["check", "hello.clj"], "");
    assert_eq!(o.code, 0, "{}", o.stdout);
}

/// `plisp device` with its installed apps in `home` (docs/design/plisp-command.md §13).
fn device(dir: &Path, home: &Path, args: &[&str]) -> Out {
    let o = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .arg("device")
        .args(args)
        .current_dir(dir)
        .env("PLISP_HOME", home)
        .env_remove("PLISP_DEVICE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap().replace("\r\n", "\n");
    Out {
        stdout: s(o.stdout),
        stderr: s(o.stderr),
        code: o.status.code().unwrap(),
    }
}

#[test]
fn install_list_and_uninstall_an_app() {
    let app = |n: &str| {
        format!(
            "(ns my.game (:require [plisp.app :refer [defapp]] [my.art :as art]))\n\
             (defn init [cx] [{{}} []])\n(defn step [m e cx] [m []])\n\
             (defn draw [m s] [[:clear] [:text 0 0 art/hello]])\n\
             (defapp game {{:id :me/game :name \"{n}\"}})\n"
        )
    };
    let d = dir(
        "device",
        &[
            ("my/game.clj", &app("Game")),
            ("my/art.clj", "(ns my.art)\n(def hello \"hi\")\n"),
            ("plain.clj", "(+ 1 2)\n"),
            (
                "theirs.clj",
                "(ns x (:require [plisp.app :refer [defapp]]))\n(defapp a {:id :plisp/snake})\n",
            ),
            (
                "noid.clj",
                "(ns y (:require [plisp.app :refer [defapp]]))\n(defapp go? {:name \"Go\"})\n",
            ),
            (
                "you/game.clj",
                "(ns you.game (:require [plisp.app :refer [defapp]]))\n(defn init [cx] [{} []])\n(defn step [m e cx] [m []])\n(defn draw [m s] [[:clear]])\n(defapp game {:id :you/game})\n",
            ),
        ],
    );
    let home = d.join("home");
    let _ = std::fs::remove_dir_all(&home);

    let o = device(&d, &home, &["apps"]);
    assert!(o.stdout.starts_with("No apps installed"), "{}", o.stdout);

    let o = device(&d, &home, &["install", "my/game.clj"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(
        o.stdout.starts_with("Installed Game (me/game, "),
        "{}",
        o.stdout
    );
    let pkg = std::fs::read_to_string(home.join("sim/apps/me/game.json")).unwrap();
    assert!(
        pkg.contains(r#""path":"my/art.clj""#) && pkg.contains(r#""main":"my.game/game""#),
        "{pkg}"
    );

    // The same package again changes nothing; another version asks first.
    let o = device(&d, &home, &["install", "my/game.clj"]);
    assert!(o.stdout.contains("already installed"), "{}", o.stdout);
    std::fs::write(d.join("my/game.clj"), app("Game 2")).unwrap();
    let o = device(&d, &home, &["install", "my/game.clj"]);
    assert_eq!(o.code, 2, "with no terminal and no --yes it stops");
    let o = device(&d, &home, &["install", "--yes", "my/game.clj"]);
    assert!(o.stdout.starts_with("Replaced Game 2"), "{}", o.stdout);

    let o = device(&d, &home, &["apps"]);
    assert!(o.stdout.contains("Game 2  me/game"), "{}", o.stdout);

    for (f, want) in [
        ("plain.clj", "does not define an app"),
        ("theirs.clj", "keeps for its own apps"),
        (
            "noid.clj",
            "has no :id. Add one of your own, for example {:id :me/go",
        ),
    ] {
        let o = device(&d, &home, &["install", f]);
        assert!(o.code == 2 && o.stderr.contains(want), "{f}: {}", o.stderr);
    }
    let o = device(&d, &home, &["-s", "A1B2", "apps"]);
    assert!(
        o.code == 1 && o.stderr.contains("no device A1B2"),
        "{}",
        o.stderr
    );

    let o = device(&d, &home, &["uninstall", "Game 2"]);
    assert_eq!(o.code, 2, "it asks before it removes");
    // Two apps called game: the bare word is not enough, the full id is.
    assert_eq!(device(&d, &home, &["install", "you/game.clj"]).code, 0);
    let o = device(&d, &home, &["uninstall", "-y", "game"]);
    assert!(
        o.code == 2 && o.stderr.contains("me/game or you/game"),
        "{}",
        o.stderr
    );
    let o = device(&d, &home, &["uninstall", "-y", "me/game"]);
    assert!(
        o.stdout.starts_with("Removed Game 2 (me/game)"),
        "{}",
        o.stdout
    );
    let o = device(&d, &home, &["uninstall", "-y", "me/game"]);
    assert!(
        o.code == 1 && o.stderr.contains("no app me/game"),
        "{}",
        o.stderr
    );
}

/// `plisp devices` is `plisp device list` (CADR-0293): the simulator is always listed, boards when they answer.
#[test]
fn devices_lists_the_simulator_and_says_how_to_reach_boards() {
    let d = dir("devices", &[]);
    let home = d.join("home");
    let o = device(&d, &home, &["list"]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let mut lines = o.stdout.lines();
    assert!(lines.next().unwrap().starts_with("NAME"), "{}", o.stdout);
    assert!(
        o.stdout.contains("this computer") && o.stdout.contains("simulator"),
        "{}",
        o.stdout
    );
    let all = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .arg("devices")
        .env("PLISP_HOME", &home)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&all.stdout).contains("simulator"));
    let o = device(&d, &home, &["name", "Not OK"]);
    assert_eq!(o.code, 2);
    let o = device(&d, &home, &["name", "Kitchen"]);
    assert!(
        o.code == 2 && o.stderr.contains("can't be a board name"),
        "{}",
        o.stderr
    );
    let o = device(&d, &home, &["-s", "sim", "repl"]);
    assert!(
        o.code == 2 && o.stderr.contains("plisp with no arguments"),
        "{}",
        o.stderr
    );
}

/// `plisp device startup` refuses a file named main.clj before it looks for a board (CADR-0311 item 2).
#[test]
fn startup_refuses_main_clj_and_bad_names() {
    let d = dir(
        "startup",
        &[("main.clj", "(def x 1)"), ("Rainbow.clj", "(def y 2)")],
    );
    let home = d.join("home");
    let o = device(&d, &home, &["startup", "main.clj"]);
    assert!(
        o.code == 2 && o.stderr.contains("its own name keeps it safe"),
        "{}",
        o.stderr
    );
    let o = device(&d, &home, &["startup", "Rainbow.clj"]);
    assert!(
        o.code == 2 && o.stderr.contains("can't be a file on the board"),
        "{}",
        o.stderr
    );
    let o = device(&d, &home, &["startup", "--none", "a.clj"]);
    assert!(
        o.code == 2 && o.stderr.contains("files or --none"),
        "{}",
        o.stderr
    );
}

#[test]
fn build_explains_its_usage_mistakes() {
    let d = dir(
        "build-usage",
        &[("blink.clj", "(defn ^:aot/micro tick [] 0)")],
    );
    let r = plisp(&d, &["build", "blink.clj"], "");
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("build needs a target"), "{}", r.stderr);
    let r = plisp(&d, &["build", "--target", "rp2040", "blink.clj"], "");
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("The target that exists is: avr"),
        "{}",
        r.stderr
    );
    let r = plisp(&d, &["build", "--target", "avr"], "");
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("build needs a file"), "{}", r.stderr);
    let r = plisp(
        &d,
        &["build", "--target", "avr", "--bogus", "blink.clj"],
        "",
    );
    assert_eq!(r.code, 2);
    assert!(
        r.stderr.contains("unknown option --bogus for build"),
        "{}",
        r.stderr
    );
    let r = plisp(&d, &["help", "build"], "");
    assert_eq!(r.code, 0);
    assert!(r.stdout.contains("never flashes a board"), "{}", r.stdout);
}

#[test]
fn build_outside_the_source_folder_says_where_to_run_it() {
    let d = dir(
        "build-nosrc",
        &[("blink.clj", "(defn ^:aot/micro tick [] 0)")],
    );
    let c = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .args(["build", "--target", "avr", "blink.clj"])
        .current_dir(&d)
        .env("PLISP_REPO", &d)
        .output()
        .unwrap();
    assert_eq!(c.status.code(), Some(1));
    let e = String::from_utf8_lossy(&c.stderr);
    assert!(e.contains("needs the p'lisp source folder"), "{e}");
}

/// Kills the child if a test fails before it stops it.
#[cfg(unix)]
struct Kill(std::process::Child);
#[cfg(unix)]
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(unix)]
fn start_server(d: &Path) -> (Kill, u16) {
    let child = Command::new(env!("CARGO_BIN_EXE_plisp"))
        .arg("nrepl-server")
        .current_dir(d)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let k = Kill(child);
    for _ in 0..200 {
        if let Some(port) = std::fs::read_to_string(d.join(".nrepl-port"))
            .ok()
            .and_then(|t| t.trim().parse::<u16>().ok())
        {
            return (k, port);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("no .nrepl-port written");
}

#[cfg(unix)]
fn read_until(s: &mut std::net::TcpStream, want: &str) -> String {
    use std::io::Read;
    let mut got = String::new();
    let mut buf = vec![0u8; 4096];
    for _ in 0..40 {
        let n = s.read(&mut buf).unwrap_or(0);
        got.push_str(&String::from_utf8_lossy(&buf[..n]));
        if got.contains(want) || n == 0 {
            break;
        }
    }
    got
}

/// `plisp nrepl-server` (docs/design/plisp-command.md §2): finds a free port on this computer only, writes
/// `.nrepl-port`, answers an editor's `eval`, and on Ctrl-C stops a running eval, removes the file and exits 0.
#[cfg(unix)]
#[test]
fn nrepl_server_serves_an_editor_and_stops_on_ctrl_c() {
    use std::net::TcpStream;
    let d = dir("nrepl-server", &[]);
    let _ = std::fs::remove_file(d.join(".nrepl-port"));
    let (mut k, port) = start_server(&d);
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    s.write_all(b"d2:id1:12:op5:clonee").unwrap();
    assert!(read_until(&mut s, "new-session").contains("new-session"));
    s.write_all(b"d4:code7:(+ 1 2)2:id1:22:op4:evale").unwrap();
    let got = read_until(&mut s, "done");
    assert!(got.contains("5:value1:3"), "eval answer: {got}");
    // An endless loop: Ctrl-C stops it at once, not when the step budget ends.
    s.write_all(b"d4:code17:(loop [] (recur))2:id1:32:op4:evale")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let t = std::time::Instant::now();
    assert!(
        Command::new("kill")
            .args(["-INT", &k.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let status = k.0.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    assert!(
        t.elapsed() < std::time::Duration::from_secs(5),
        "took {:?}",
        t.elapsed()
    );
    assert!(!d.join(".nrepl-port").exists(), ".nrepl-port left behind");
}

/// A second server in the same folder refuses to start, and leaves the first one's file alone.
#[cfg(unix)]
#[test]
fn nrepl_server_refuses_a_second_start_in_one_folder() {
    let d = dir("nrepl-server-twice", &[]);
    let _ = std::fs::remove_file(d.join(".nrepl-port"));
    let (_k, port) = start_server(&d);
    let o = plisp(&d, &["nrepl-server"], "");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(
        o.stderr
            .contains(&format!("already runs in this folder, on port {port}")),
        "{}",
        o.stderr
    );
    assert_eq!(
        std::fs::read_to_string(d.join(".nrepl-port"))
            .unwrap()
            .trim(),
        port.to_string()
    );
}

#[test]
fn nrepl_server_rejects_a_bad_port() {
    let d = dir("nrepl-server-bad", &[]);
    let o = plisp(&d, &["nrepl-server", "abc"], "");
    assert_eq!(o.code, 2, "{}", o.stderr);
    assert!(o.stderr.contains("one port number"), "{}", o.stderr);
}

/// SIGTERM ends a run that is not a server (a REPL or script under `docker stop`) at once, with exit code 143.
#[cfg(unix)]
#[test]
fn sigterm_ends_a_running_script() {
    let d = dir("sigterm-script", &[]);
    let mut k = Kill(
        Command::new(env!("CARGO_BIN_EXE_plisp"))
            .args(["-e", "(loop [] (recur))"])
            .current_dir(&d)
            .stdin(Stdio::null())
            .spawn()
            .unwrap(),
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(
        Command::new("kill")
            .args(["-TERM", &k.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    let t = std::time::Instant::now();
    assert_eq!(k.0.wait().unwrap().code(), Some(143));
    assert!(t.elapsed() < std::time::Duration::from_secs(5));
}

/// Many endless evals queued by an editor: SIGTERM and Ctrl-C still stop the server within seconds (`docker stop`
/// waits 10 s), because the server answers one message at a time and a signal stops the eval in progress.
#[cfg(unix)]
#[test]
fn nrepl_server_stops_fast_with_evals_queued() {
    use std::net::TcpStream;
    for sig in ["-TERM", "-INT"] {
        let d = dir("nrepl-server-queued", &[]);
        let _ = std::fs::remove_file(d.join(".nrepl-port"));
        let (mut k, port) = start_server(&d);
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        s.write_all(b"d2:id1:12:op5:clonee").unwrap();
        read_until(&mut s, "new-session");
        for i in 0..12 {
            let id = format!("q{i}");
            s.write_all(
                format!(
                    "d4:code17:(loop [] (recur))2:id{}:{id}2:op4:evale",
                    id.len()
                )
                .as_bytes(),
            )
            .unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let t = std::time::Instant::now();
        assert!(
            Command::new("kill")
                .args([sig, &k.0.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(k.0.wait().unwrap().code(), Some(0), "{sig}");
        assert!(
            t.elapsed() < std::time::Duration::from_secs(5),
            "{sig} took {:?}",
            t.elapsed()
        );
        assert!(
            !d.join(".nrepl-port").exists(),
            "{sig}: .nrepl-port left behind"
        );
    }
}
