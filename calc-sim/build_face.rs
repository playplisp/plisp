//! The flat simulator's geometry, read from the shell (the maintainer, 2026-11-27: PCB -> shell -> flat sim, automated).
//! `hw/enclosure/board3d.json` is what `board3d.py` echoes from `calc.scad` (its `--check` is in the hw gate), so the
//! case outline, the bezel, the panel's window, the keys and the wheel axis come from the one source. This writes
//! them as constants (mm, the board frame: origin at the board's lower left, y up) into OUT_DIR/face_geom.rs.
//! Nothing here is a number of the case: a missing field fails the build.

#[derive(Debug)]
enum J {
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
    Lit,
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }
    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(
            self.s.get(self.i),
            Some(&c),
            "board3d.json: expected '{}' at {}",
            c as char,
            self.i
        );
        self.i += 1;
    }
    fn str(&mut self) -> String {
        self.eat(b'"');
        let mut out = Vec::new();
        while self.s[self.i] != b'"' {
            if self.s[self.i] == b'\\' {
                self.i += 1;
                // Only the escapes board3d.py can write as is; anything else would be decoded wrongly.
                assert!(
                    matches!(self.s[self.i], b'"' | b'\\' | b'/'),
                    "board3d.json: an escape this reader does not decode at {}",
                    self.i
                );
            }
            out.push(self.s[self.i]);
            self.i += 1;
        }
        self.i += 1;
        String::from_utf8(out).expect("utf-8")
    }
    fn val(&mut self) -> J {
        self.ws();
        match self.s[self.i] {
            b'{' => {
                self.i += 1;
                let mut kv = Vec::new();
                self.ws();
                if self.s[self.i] == b'}' {
                    self.i += 1;
                    return J::Obj(kv);
                }
                loop {
                    let k = self.str();
                    self.eat(b':');
                    kv.push((k, self.val()));
                    self.ws();
                    self.i += 1;
                    if self.s[self.i - 1] == b'}' {
                        return J::Obj(kv);
                    }
                }
            }
            b'[' => {
                self.i += 1;
                let mut v = Vec::new();
                self.ws();
                if self.s[self.i] == b']' {
                    self.i += 1;
                    return J::Arr(v);
                }
                loop {
                    v.push(self.val());
                    self.ws();
                    self.i += 1;
                    if self.s[self.i - 1] == b']' {
                        return J::Arr(v);
                    }
                }
            }
            b'"' => J::Str(self.str()),
            b't' | b'f' | b'n' => {
                while self.s[self.i].is_ascii_alphabetic() {
                    self.i += 1;
                }
                J::Lit
            }
            _ => {
                let at = self.i;
                while self.i < self.s.len()
                    && matches!(
                        self.s[self.i],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.i += 1;
                }
                let t = std::str::from_utf8(&self.s[at..self.i]).unwrap();
                J::Num(
                    t.parse()
                        .unwrap_or_else(|_| panic!("board3d.json: not a number at {at}: {t:?}")),
                )
            }
        }
    }
}

impl J {
    fn get(&self, path: &str) -> &J {
        let mut at = self;
        for k in path.split('.') {
            at = match at {
                J::Obj(kv) => &kv
                    .iter()
                    .find(|(n, _)| n == k)
                    .unwrap_or_else(|| {
                        panic!(
                            "hw/enclosure/board3d.json has no `{path}` (contract request WS-HW-10)"
                        )
                    })
                    .1,
                _ => panic!("board3d.json: `{path}` is not an object"),
            };
        }
        at
    }
    fn n(&self, path: &str) -> f64 {
        match self.get(path) {
            J::Num(x) => *x,
            other => panic!("board3d.json: `{path}` is not a number: {other:?}"),
        }
    }
}

pub fn write(out: &std::path::Path) {
    // CALC_SIM_BOARD3D: another copy, to preview a shell before its board3d.json lands (never in CI).
    println!("cargo:rerun-if-env-changed=CALC_SIM_BOARD3D");
    let src =
        std::env::var("CALC_SIM_BOARD3D").unwrap_or_else(|_| "../hw/enclosure/board3d.json".into());
    println!("cargo:rerun-if-changed={src}");
    let text = std::fs::read_to_string(&src).expect("hw/enclosure/board3d.json");
    let d = P {
        s: text.as_bytes(),
        i: 0,
    }
    .val();
    let f = |x: f64| format!("{x:?}_f32");
    let mut o = String::from(
        "// Generated by calc-sim/build_face.rs from hw/enclosure/board3d.json (calc.scad by board3d.py). Do not edit:\n\
         // change calc.scad, run board3d.py, and the sim follows. mm, board frame: origin at the board's lower left, y up.\n",
    );
    let s = |k: &str| d.n(&format!("shell.{k}"));
    o += &format!(
        "pub const SHELL: Shell = Shell {{ x: {}, y: {}, w: {}, h: {}, r: {}, arc: {} }};\n",
        f(s("x")),
        f(s("y")),
        f(s("w")),
        f(s("h")),
        f(s("r")),
        f(s("arc"))
    );
    let b = |k: &str| d.n(&format!("bezel.{k}"));
    o += &format!(
        "pub const BEZEL: Mm = Mm {{ x: {}, y: {}, w: {}, h: {} }};\npub const BEZEL_R: f32 = {};\n",
        f(b("x")),
        f(b("y")),
        f(b("w")),
        f(b("h")),
        f(b("r"))
    );
    // board3d's panel.x/y is the module's centre; the window sits win_dx, win_dy off it (calc.scad, panel.scad).
    o += &format!(
        "pub const WINDOW: Mm = Mm {{ x: {}, y: {}, w: {}, h: {} }};\n",
        f(d.n("panel.x") + d.n("panel.win_dx")),
        f(d.n("panel.y") + d.n("panel.win_dy")),
        f(d.n("panel.win_w")),
        f(d.n("panel.win_h"))
    );
    let J::Arr(keys) = d.get("keys") else {
        panic!("board3d.json: keys is not a list")
    };
    o += &format!("pub const KEYS: [Mm; {}] = [\n", keys.len());
    let mut caps = String::new();
    for k in keys {
        o += &format!(
            "    Mm {{ x: {}, y: {}, w: {}, h: {} }},\n",
            f(k.n("x")),
            f(k.n("y")),
            f(k.n("w")),
            f(k.n("h"))
        );
        let J::Str(c) = k.get("cap") else {
            panic!("board3d.json: a key's cap is not text")
        };
        caps += &format!("{c:?}, ");
    }
    o += "];\n";
    o += &format!("pub const KEY_CAPS: [&str; {}] = [{caps}];\n", keys.len());
    o += &format!("pub const WHEEL_Y: f32 = {};\n", f(d.n("wheels.y")));
    std::fs::write(out.join("face_geom.rs"), o).expect("write face_geom.rs");
}
