//! `plisp mcp` over its real stdio: the protocol, the limits and the refusals (PLI-105).
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Server {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    next: i64,
}

impl Server {
    fn start(timeout_ms: u32) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plisp"))
            .arg("mcp")
            .env("PLISP_MCP_TIMEOUT_MS", timeout_ms.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let to = child.stdin.take().unwrap();
        let from = BufReader::new(child.stdout.take().unwrap());
        let mut s = Server {
            child,
            to,
            from,
            next: 1,
        };
        let r = s.rpc(
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}),
        );
        assert_eq!(r["result"]["serverInfo"]["name"], "plisp");
        s.raw(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        s
    }

    fn raw(&mut self, line: &str) {
        writeln!(self.to, "{line}").unwrap();
        self.to.flush().unwrap();
    }

    fn read(&mut self) -> Value {
        let mut l = String::new();
        assert!(self.from.read_line(&mut l).unwrap() > 0, "server closed");
        serde_json::from_str(&l).unwrap()
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.raw(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        let r = self.read();
        assert_eq!(r["id"], id);
        r
    }

    /// (text, isError) of a tool call.
    fn tool(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({"name": name, "arguments": args}));
        let res = &r["result"];
        assert!(res.is_object(), "{r}");
        (
            res["content"][0]["text"].as_str().unwrap().to_string(),
            res["isError"].as_bool().unwrap(),
        )
    }

    fn eval(&mut self, code: &str) -> (String, bool) {
        self.tool("plisp_eval", json!({"code": code}))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn lists_four_tools() {
    let mut s = Server::start(5000);
    let r = s.rpc("tools/list", json!({}));
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["plisp_eval", "plisp_reset", "plisp_docs", "plisp_screen"]
    );
    assert_eq!(s.rpc("ping", json!({}))["result"], json!({}));
}

#[test]
fn eval_keeps_definitions_and_reset_drops_them() {
    let mut s = Server::start(5000);
    assert_eq!(
        s.eval("(def x 20) (println \"hi\") (+ x 22)"),
        ("hi\n=> 42".into(), false)
    );
    assert_eq!(s.eval("x"), ("=> 20".into(), false));
    let (t, bad) = s.eval("(+ 1");
    assert!(bad && t.contains("never closed"), "{t}");
    s.tool("plisp_reset", json!({}));
    let (t, bad) = s.eval("x");
    assert!(bad && t.contains("not defined"), "{t}");
}

#[test]
fn an_endless_loop_stops_and_the_session_lives() {
    let mut s = Server::start(300);
    s.eval("(def kept 7)");
    let (t, bad) = s.eval("(loop [] (recur))");
    assert!(bad && t.contains("time limit"), "{t}");
    assert_eq!(s.eval("kept").0, "=> 7");
    // A lazy sequence that never ends, forced.
    let (t, bad) = s.eval("(count (range))");
    assert!(bad, "{t}");
    assert_eq!(s.eval("(+ 1 1)").0, "=> 2");
}

#[test]
fn a_huge_allocation_is_refused_by_the_heap_cap() {
    let mut s = Server::start(5000);
    for code in [
        "(count (vec (range 100000000)))",
        "(apply str (repeat 100000000 \"x\"))",
        "(into {} (map (fn [i] [i i]) (range 10000000)))",
        "(def a (atom [])) (loop [] (swap! a conj (range 1000)) (recur))",
    ] {
        let (t, bad) = s.eval(code);
        assert!(bad && t.contains("out of memory"), "{code}: {t}");
        s.tool("plisp_reset", json!({}));
    }
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

#[test]
fn deep_recursion_is_an_error_not_a_crash() {
    let mut s = Server::start(5000);
    let (t, bad) = s.eval("(defn f [n] (+ 1 (f (+ n 1)))) (f 0)");
    assert!(bad, "{t}");
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

#[test]
fn a_flood_of_output_is_cut() {
    let mut s = Server::start(5000);
    let (t, bad) = s.eval("(loop [] (println \"spam spam spam spam\") (recur))");
    assert!(bad && t.contains("output limit"), "stopped");
    assert!(t.len() < 17_000, "{} bytes", t.len());
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

#[test]
fn no_files_no_shell_no_network() {
    let mut s = Server::start(5000);
    for code in [
        "(slurp \"/etc/passwd\")",
        "(spit \"/tmp/plisp-mcp-test\" \"x\")",
        "(sh \"id\")",
        "(clojure.java.shell/sh \"id\")",
        "(System/getenv \"HOME\")",
        "(java.io.File. \"/etc/passwd\")",
        "(require 'evil.thing)",
        "(load-file \"/etc/passwd\")",
        "(slurp \"http://example.com\")",
        "(.exec (Runtime/getRuntime) \"id\")",
    ] {
        let (t, bad) = s.eval(code);
        assert!(bad, "{code} ran: {t}");
        assert!(!t.contains("root:") && !t.contains("uid="), "{code}: {t}");
    }
    assert!(!std::path::Path::new("/tmp/plisp-mcp-test").exists());
    // `exit` does not end the session.
    let (t, _) = s.eval("(exit 3)");
    assert!(t.contains("session stays open"), "{t}");
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

#[test]
fn malformed_requests_get_errors_and_the_server_goes_on() {
    let mut s = Server::start(5000);
    s.raw("this is not json");
    assert_eq!(s.read()["error"]["code"], -32700);
    s.raw("[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}]");
    assert_eq!(s.read()["error"]["code"], -32600);
    s.raw("42");
    assert_eq!(s.read()["error"]["code"], -32600);
    s.raw(r#"{"jsonrpc":"2.0","id":9,"params":{}}"#);
    let r = s.read();
    assert_eq!(
        (r["id"].clone(), r["error"]["code"].clone()),
        (json!(9), json!(-32600))
    );
    s.raw(r#"{"jsonrpc":"2.0","id":[1],"method":"ping"}"#);
    assert_eq!(s.read()["error"]["code"], -32600);
    s.raw(r#"{"jsonrpc":"2.0","id":10,"method":"no/such"}"#);
    assert_eq!(s.read()["error"]["code"], -32601);
    // Wrong shapes of arguments.
    for args in [
        json!({"code": 5}),
        json!({"code": null}),
        json!({}),
        json!({"code": ["a"]}),
    ] {
        let (_, bad) = s.eval_args(args);
        assert!(bad);
    }
    let r = s.rpc(
        "tools/call",
        json!({"name": "plisp_eval", "arguments": "nope"}),
    );
    assert_eq!(r["error"]["code"], -32602);
    let r = s.rpc("tools/call", json!({"arguments": {}}));
    assert_eq!(r["error"]["code"], -32602);
    let r = s.rpc("tools/call", json!({"name": "rm_rf", "arguments": {}}));
    assert_eq!(r["error"]["code"], -32602);
    // Code and lines over the limits.
    let big = "a".repeat(70_000);
    assert!(s.eval(&big).1);
    s.raw(&"x".repeat(2 << 20));
    assert_eq!(s.read()["error"]["code"], -32600);
    // Notifications get no reply: the next answer is for the next request.
    s.raw(r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"plisp_eval","arguments":{"code":"(+ 1 1)"}}}"#);
    assert_eq!(s.eval("(+ 2 2)").0, "=> 4");
    // Strange code text is data, not protocol.
    let (t, _) = s.eval("\u{0}\u{1b}[31m \"unclosed");
    assert!(!t.is_empty());
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

impl Server {
    fn eval_args(&mut self, args: Value) -> (String, bool) {
        self.tool("plisp_eval", args)
    }
}

#[test]
fn docs_by_name_and_search() {
    let mut s = Server::start(5000);
    let (t, bad) = s.tool("plisp_docs", json!({"name": "map"}));
    assert!(!bad && t.contains("Calls f on each item"), "{t}");
    let (t, bad) = s.tool("plisp_docs", json!({"search": "take-"}));
    assert!(!bad && t.contains("take-while"), "{t}");
    let (t, bad) = s.tool("plisp_docs", json!({"name": "slurp"}));
    assert!(bad && t.contains("not in p'lisp"), "{t}");
    // A name is a name, never code.
    let (_, bad) = s.tool("plisp_docs", json!({"name": "map) (def pwned 1"}));
    assert!(bad);
    assert!(s.eval("pwned").1);
    let (t, bad) = s.tool("plisp_docs", json!({}));
    assert!(!bad && t.contains("Limits"), "{t}");
}

#[cfg(target_os = "linux")]
#[test]
fn a_frozen_child_is_killed_and_replaced() {
    let mut s = Server::start(200);
    s.eval("(def kept 1)");
    let pid = s.child.id();
    let out = Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .output()
        .unwrap();
    let kids = String::from_utf8(out.stdout).unwrap();
    let kid = kids.trim().to_string();
    assert!(
        !kid.is_empty() && !kid.contains('\n'),
        "children of {pid}: {kids:?}"
    );
    assert!(
        Command::new("kill")
            .args(["-STOP", &kid])
            .status()
            .unwrap()
            .success()
    );
    // Wait until the kernel shows it stopped.
    let mut state = String::new();
    for _ in 0..100 {
        state = std::fs::read_to_string(format!("/proc/{kid}/stat")).unwrap_or_default();
        if state
            .rsplit(')')
            .next()
            .is_some_and(|r| r.trim_start().starts_with('T'))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(
        state
            .rsplit(')')
            .next()
            .is_some_and(|r| r.trim_start().starts_with('T')),
        "child {kid} did not stop: {state:?}"
    );
    let (t, bad) = s.eval("(+ 1 2)");
    assert!(bad && t.contains("did not answer"), "{t}");
    let (t, bad) = s.eval("kept");
    assert!(bad && t.contains("not defined"), "fresh session: {t}");
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
}

#[cfg(not(feature = "sim"))]
#[test]
fn screen_without_a_simulator_says_so() {
    let mut s = Server::start(5000);
    let (t, bad) = s.tool("plisp_screen", json!({"code": "(ns a)"}));
    assert!(bad && !t.is_empty(), "{t}");
}

#[cfg(feature = "sim")]
#[test]
fn screen_shows_an_app() {
    let mut s = Server::start(10_000);
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../docs/guides/examples/first-app/src/my/counter.clj"),
    )
    .unwrap();
    let (t, bad) = s.tool("plisp_screen", json!({"code": src}));
    assert!(!bad && t.contains('█') || t.contains('▀'), "{t}");
    let (t, bad) = s.tool("plisp_screen", json!({"code": "(+ 1 2)"}));
    assert!(bad && t.contains("no defapp"), "{t}");
}

#[test]
fn work_the_step_hook_cannot_see_ends_by_the_watchdog() {
    let mut s = Server::start(300);
    let (t, bad) = s.eval("(defmacro m [] (loop [] (recur))) (m)");
    assert!(
        bad && (t.contains("time limit") || t.contains("cancelled")),
        "{t}"
    );
    assert_eq!(s.eval("(+ 1 2)").0, "=> 3");
    // A very long unknown name does not make the error text slow.
    let started = std::time::Instant::now();
    let (_, bad) = s.eval(&"z".repeat(20_000));
    assert!(bad && started.elapsed().as_secs() < 3);
}

#[cfg(feature = "sim")]
fn counter() -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../docs/guides/examples/first-app/src/my/counter.clj"),
    )
    .unwrap()
}

#[cfg(feature = "sim")]
#[test]
fn a_screen_call_cannot_spend_the_eval_session() {
    let mut s = Server::start(1000);
    s.eval("(def kept 5)");
    // A leaking app, then a macro that grows a string without end.
    let leak = counter().replace(
        "(defn init",
        "(def lk (atom nil)) (reset! lk [lk (vec (range 200))])\n(defn init",
    );
    let (_, bad) = s.tool("plisp_screen", json!({"code": leak}));
    assert!(!bad);
    let grow = counter().replace(
        "(defn init",
        "(defmacro m [] (loop [s \"xxxxxxxxxxxxxxxx\"] (recur (str s s))))\n(def x (m))\n(defn init",
    );
    let started = std::time::Instant::now();
    let (t, bad) = s.tool("plisp_screen", json!({"code": grow}));
    assert!(bad, "{t}");
    assert!(started.elapsed().as_secs() < 10);
    assert_eq!(s.eval("kept").0, "=> 5");
    assert_eq!(s.eval("(count (vec (range 3000)))").0, "=> 3000");
}
