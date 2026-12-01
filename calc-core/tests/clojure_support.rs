//! CLJ1-REF1 (CADR-0051 Decision 1): the generated Clojure reference.
//!
//! `docs/reference/clojure-support.md` lists every var the evaluator supports, from the two
//! registries (`calc_core::forms::TABLES`, `calc_core::corelib::TABLES` and `NATIVE_NS`), with the
//! `h1` oracle status of each var (from `tests/transcripts/*.toml`) and the `docs/DIVERGENCES.md`
//! rows that name it. This test regenerates the text and fails when the committed file differs.
//!
//! Regenerate: `UPDATE_CLOJURE_SUPPORT=1 cargo test -p calc-core --test clojure_support`. With the
//! variable set, a stale file is rewritten and the test still FAILS ("regenerated ...; commit
//! it"). Run again without the variable: it passes. Commit the file.
//!
//! No TOML parser is available to the tests (the only dev-dependency is `proptest`), so the
//! transcripts are read by a line scanner over `[[case]]` / `[[session.case]]` blocks.

use calc_core::corelib;
use calc_core::forms::{self, FormFn};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const REGEN_VAR: &str = "UPDATE_CLOJURE_SUPPORT";

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("calc-core has a parent")
        .to_path_buf()
}

/// One transcript case, reduced to what the reference needs.
struct Case {
    /// The heads (`(head ...`) found in its `form` and `setup` text.
    heads: BTreeSet<String>,
    /// `oracle = "divergence: N"`.
    divergence: bool,
    /// A `pending = "..."` line.
    pending: bool,
}

impl Case {
    fn new() -> Case {
        Case {
            heads: BTreeSet::new(),
            divergence: false,
            pending: false,
        }
    }
}

/// Every token that follows a `(` in `text`: `(inc x)` gives `inc`. A token ends at whitespace or
/// at one of `()[]{}",'\`.
fn add_heads(text: &str, heads: &mut BTreeSet<String>) {
    let chars: Vec<char> = text.chars().collect();
    let stop = |c: char| c.is_whitespace() || "()[]{}\",\\`".contains(c);
    for (i, &c) in chars.iter().enumerate() {
        if c != '(' {
            continue;
        }
        let tok: String = chars[i + 1..].iter().take_while(|&&c| !stop(c)).collect();
        if !tok.is_empty() {
            heads.insert(tok);
        }
    }
}

/// The cases of one transcript file, by the line scanner.
fn scan_transcript(src: &str) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    let mut in_setup = false;
    // Inside a multi-line string: its closing delimiter, and whether its text is code.
    let mut ml: Option<(&str, bool)> = None;
    for raw in src.lines() {
        let line = raw.trim();
        if let Some((delim, code)) = ml {
            if code {
                if let Some(case) = cur.as_mut() {
                    add_heads(line, &mut case.heads);
                }
            }
            if line.contains(delim) {
                ml = None;
            }
            continue;
        }
        if line.starts_with("[[") {
            cases.extend(cur.take());
            in_setup = false;
            if line == "[[case]]" || line == "[[session.case]]" {
                cur = Some(Case::new());
            }
            continue;
        }
        let Some(case) = cur.as_mut() else { continue };
        if in_setup {
            add_heads(line, &mut case.heads);
            if let Some(d) = ["\"\"\"", "'''"]
                .into_iter()
                .find(|d| line.matches(d).count() == 1)
            {
                ml = Some((d, true));
            }
            if line == "]" {
                in_setup = false;
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if let Some(d) = ["\"\"\"", "'''"].into_iter().find(|d| value.starts_with(d)) {
            if !value[3..].contains(d) {
                ml = Some((d, matches!(key, "form" | "setup")));
            }
        }
        match key {
            "form" => add_heads(value, &mut case.heads),
            "setup" => {
                add_heads(value, &mut case.heads);
                in_setup = value == "[";
            }
            "pending" => case.pending = true,
            "oracle" => case.divergence = value.contains("divergence:"),
            _ => {}
        }
    }
    cases.extend(cur.take());
    cases
}

fn load_cases(root: &Path) -> Vec<Case> {
    let dir = root.join("tests").join("transcripts");
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    let mut cases = Vec::new();
    for f in files {
        let src = fs::read_to_string(&f).unwrap_or_else(|e| panic!("read {}: {e}", f.display()));
        cases.extend(scan_transcript(&src));
    }
    cases
}

/// A `docs/DIVERGENCES.md` row: its number and the tokens of the backtick spans of its Behaviour
/// column.
struct Row {
    num: u32,
    tokens: BTreeSet<String>,
}

fn load_rows(root: &Path) -> Vec<Row> {
    let path = root.join("docs").join("DIVERGENCES.md");
    let src = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut rows = Vec::new();
    for line in src.lines() {
        let cells: Vec<&str> = line.split('|').collect();
        if cells.len() < 3 {
            continue;
        }
        let Ok(num) = cells[1].trim().parse::<u32>() else {
            continue;
        };
        let mut tokens = BTreeSet::new();
        for (i, span) in cells[2].split('`').enumerate() {
            if i % 2 == 1 {
                for t in span.split(|c: char| c.is_whitespace() || "()[]{}\",".contains(c)) {
                    if !t.is_empty() {
                        tokens.insert(t.to_string());
                    }
                }
            }
        }
        rows.push(Row { num, tokens });
    }
    rows
}

/// One supported var.
struct Var {
    ns: &'static str,
    /// The name a symbol uses inside its namespace (`join`).
    name: String,
    /// The registry name (`clojure.string/join`; the plain name for `clojure.core`).
    full: String,
    kind: &'static str,
}

impl Var {
    /// Does `token` (a list head or a backtick token) name this var? A native-namespace var is
    /// named by its qualified name or by any `alias/name`.
    fn named_by(&self, token: &str) -> bool {
        if self.full == self.name {
            token == self.name
        } else {
            token == self.full
                || token
                    .strip_suffix(self.name.as_str())
                    .is_some_and(|p| p.ends_with('/'))
        }
    }
}

/// A name a user can write as a symbol: the forms registry has no `is_internal`, so this also
/// drops internal rows such as `" for-step"` (a leading space) and qualified internal names.
fn is_user_symbol(name: &str) -> bool {
    !name.is_empty()
        && !corelib::is_internal(name)
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && !name
            .chars()
            .any(|c| c.is_whitespace() || "()[]{}\",`;@^~\\".contains(c))
}

fn forms_vars() -> Vec<Var> {
    let mut v: Vec<Var> = forms::TABLES
        .iter()
        .flat_map(|t| t.iter())
        .filter(|d| is_user_symbol(d.name))
        .map(|d| Var {
            // `doc` `dir` `source` work unqualified, but they are `clojure.repl`'s.
            ns: if corelib::repl::MACROS.contains(&d.name) {
                "clojure.repl"
            } else {
                "clojure.core"
            },
            name: d.name.to_string(),
            full: d.name.to_string(),
            kind: match d.f {
                FormFn::Special(_) => "special form",
                FormFn::Macro(_) => "macro",
            },
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Calculator built-ins with no Clojure var (`docs/DIVERGENCES.md` row 32). The registry does not
/// mark them, so this list is kept here; they are shown in the namespace `calc`.
const CALC_ONLY: &[&str] = &["%", "sq", "pow", "sqrt"];

/// Easter eggs: not listed (`(thank "you")`, `corelib/output.rs`).
const UNLISTED: &[&str] = &["thank"];

fn fn_vars() -> Vec<Var> {
    let mut v: Vec<Var> = corelib::TABLES
        .iter()
        .flat_map(|t| t.iter())
        .filter(|r| is_user_symbol(r.name) && !UNLISTED.contains(&r.name))
        // `apropos` `find-doc` `pst`: listed once, under `clojure.repl` (the native rows).
        .filter(|r| !corelib::repl::CORE_FNS.iter().any(|c| c.name == r.name))
        .map(|r| Var {
            ns: if CALC_ONLY.contains(&r.name) {
                "calc"
            } else {
                "clojure.core"
            },
            name: r.name.to_string(),
            full: r.name.to_string(),
            kind: "function",
        })
        .collect();
    for n in corelib::NATIVE_NS {
        for r in n.fns {
            let name = r
                .name
                .strip_prefix(n.name)
                .and_then(|s| s.strip_prefix('/'))
                .unwrap_or(r.name);
            v.push(Var {
                ns: n.name,
                name: name.to_string(),
                full: r.name.to_string(),
                kind: "function",
            });
        }
    }
    v.sort_by(|a, b| (a.ns, &a.name).cmp(&(b.ns, &b.name)));
    v
}

fn table(out: &mut String, vars: &[Var], cases: &[Case], rows: &[Row], with_kind: bool) {
    if with_kind {
        out.push_str(
            "| Var | Namespace | Kind | Cases | Compared | Divergence | Pending | DIVERGENCES rows |\n",
        );
        out.push_str("|---|---|---|---:|---:|---:|---:|---|\n");
    } else {
        out.push_str(
            "| Var | Namespace | Cases | Compared | Divergence | Pending | DIVERGENCES rows |\n",
        );
        out.push_str("|---|---|---:|---:|---:|---:|---|\n");
    }
    for v in vars {
        let (mut total, mut div, mut pend) = (0, 0, 0);
        for c in cases
            .iter()
            .filter(|c| c.heads.iter().any(|h| v.named_by(h)))
        {
            total += 1;
            if c.divergence {
                div += 1;
            } else if c.pending {
                pend += 1;
            }
        }
        let compared = total - div - pend;
        let nums: Vec<String> = rows
            .iter()
            .filter(|r| r.tokens.iter().any(|t| v.named_by(t)))
            .map(|r| r.num.to_string())
            .collect();
        let nums = if nums.is_empty() {
            "-".to_string()
        } else {
            nums.join(", ")
        };
        let name = format!("`{}`", v.name);
        if with_kind {
            out.push_str(&format!(
                "| {name} | {} | {} | {total} | {compared} | {div} | {pend} | {nums} |\n",
                v.ns, v.kind
            ));
        } else {
            out.push_str(&format!(
                "| {name} | {} | {total} | {compared} | {div} | {pend} | {nums} |\n",
                v.ns
            ));
        }
    }
}

fn generate(root: &Path) -> String {
    let cases = load_cases(root);
    let rows = load_rows(root);
    let forms = forms_vars();
    let fns = fn_vars();
    let mut out = String::new();
    out.push_str(
        "\
# Clojure support

<!-- GENERATED by calc-core/tests/clojure_support.rs. Do not edit by hand. -->

Every var the calc-core evaluator supports, with its `h1` oracle status and the
`docs/DIVERGENCES.md` rows that name it. This is the supported-functions list of the rt-ap
contract (`docs/integration-contracts/rt-ap-contract.md` §2) and CADR-0051 Decision 1
(`docs/adr/0051-the-clojure-working-set-is-chosen-from-real-code.md`).

**How it is generated.** The test `calc-core/tests/clojure_support.rs` reads the registries
(`calc_core::forms::TABLES` for the special forms and built-in macros, `calc_core::corelib::TABLES`
and `calc_core::corelib::NATIVE_NS` for the functions; internal rows such as `plisp.lazy/map-step`
are left out), `tests/transcripts/*.toml` and `docs/DIVERGENCES.md`, builds this text, and fails
when the committed file differs. `cargo test` is the staleness check.

**How to regenerate.** After a registry, a transcript or a DIVERGENCES row changes, run:

```
UPDATE_CLOJURE_SUPPORT=1 cargo test -p calc-core --test clojure_support
```

The run writes the file and fails (\"regenerated; commit it\"), even with the variable set: a stale
file never passes. Run the test again without the variable; it passes. Then commit the rewritten
file. Anyone may regenerate it, in any workstream or lane: a merge that
adds a transcript case or a DIVERGENCES backtick token changes it. A merge conflict in this file is
fixed by regenerating it, never by editing it by hand.

**Heuristics (they are textual, not a parse of the Clojure).**

- *Cases.* A transcript case (`[[case]]` or `[[session.case]]`) calls a var when a list head
  `(name` appears in its `form` or `setup` text. A head is the token after a `(`. A native-namespace
  var (`clojure.string`) matches its qualified name or any `alias/name`. A case counts once per
  var. A var used only as a value (`(map inc xs)` does not count `inc`) is not counted.
  The scanner reads the TOML lines by hand (no TOML parser is available to the tests).
- *Status.* Each case counts in exactly one column: **Divergence** when it has
  `oracle = \"divergence: N\"` (calc-core only; the oracle skips it), else **Pending** when it has
  a `pending` reason (it still runs the oracle row; the pending reason covers the calc-core paths),
  else **Compared** (`lab run h1` checks it against the oracle). Cases = Compared + Divergence +
  Pending.
- *DIVERGENCES rows.* A row names a var when the var appears as a token inside a backtick span of
  the row's Behaviour column. A row can name a var only in passing, and a row about a var in prose
  without backticks is missed.
- *Namespace.* `clojure.core` and `clojure.string` are Clojure vars. `calc` marks the calculator
  built-ins that have no Clojure var (`%`, `sq`, `pow`, `sqrt`; DIVERGENCES row 32).
- The calculator memory functions of `prelude.rs` (`m+`, `m-`, `mc`) are Clojure source, not
  registry rows, and are not listed.

",
    );
    out.push_str(&format!(
        "Totals: {} special forms and macros, {} functions.\n\n",
        forms.len(),
        fns.len()
    ));
    out.push_str("## Special forms and macros\n\n");
    table(&mut out, &forms, &cases, &rows, true);
    out.push_str("\n## Functions\n\n");
    table(&mut out, &fns, &cases, &rows, false);
    out.push_str("\n## Dynamic vars\n\n");
    out.push_str("The vars of `clojure.core` that `binding` and `set!` take (`calc_core::Env::core_var_names`), and `*ns*`.\n\n");
    let mut vars: Vec<Var> = calc_core::Env::core_var_names()
        .iter()
        .chain(["*ns*"].iter())
        .map(|n| Var { ns: "clojure.core", name: n.to_string(), full: n.to_string(), kind: "var" })
        .collect();
    vars.sort_by(|a, b| a.name.cmp(&b.name));
    table(&mut out, &vars, &cases, &rows, false);
    out
}

#[test]
fn scanner_reads_multi_line_strings() {
    let src = "\
[[case]]
name = \"a\"
form = \"\"\"\\
(foo 1
  x = (bar 2)
)\"\"\"
expect = \"1\"

[[case]]
name = \"b\"
form = '''
(baz
  oracle = (qux)
)'''
oracle = \"divergence: 9\"

[[case]]
name = \"c\"
form = \"(one-line)\"
pending = \"later\"
";
    let cases = scan_transcript(src);
    assert_eq!(cases.len(), 3);
    for h in ["foo", "bar"] {
        assert!(cases[0].heads.contains(h), "{h}");
    }
    assert!(!cases[0].divergence && !cases[0].pending);
    for h in ["baz", "qux"] {
        assert!(cases[1].heads.contains(h), "{h}");
    }
    assert!(cases[1].divergence, "a continuation line is never a key");
    assert!(cases[2].pending && cases[2].heads.contains("one-line"));
}

#[test]
fn no_listed_name_is_internal() {
    for v in forms_vars().iter().chain(fn_vars().iter()) {
        assert!(
            !v.name.starts_with(' '),
            "internal name listed: {:?}",
            v.name
        );
        assert!(is_user_symbol(&v.name), "not a user symbol: {:?}", v.name);
    }
}

#[test]
fn clojure_support_reference_is_current() {
    let root = repo_root();
    let want = generate(&root);
    let path = root
        .join("docs")
        .join("reference")
        .join("clojure-support.md");
    let have = fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if std::env::var_os(REGEN_VAR).is_some() && have != want {
        // The variable never turns a stale file into a pass: write it, then fail, so a gate
        // that sets the variable still reports the stale commit.
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &want).unwrap();
        panic!("regenerated docs/reference/clojure-support.md; commit it");
    }
    assert!(
        have == want,
        "docs/reference/clojure-support.md is stale. Regenerate it with:\n  \
         {REGEN_VAR}=1 cargo test -p calc-core --test clojure_support\nand commit the file. Anyone may regenerate it; fix a merge conflict in it by regenerating, \
         never by hand."
    );
}
