//! `plisp device` (docs/design/plisp-command.md §13, CADR-0123): apps you install yourself.
//!
//! The simulator is the one device this version reaches: `plisp sim` is the device named `sim`
//! (§13, "the same words work for the simulator"). Its installed apps are packages in the shape of
//! CADR-0089, one file each, in `<plisp home>/sim/apps/<ns>/<name>.json`, and `plisp sim` puts them
//! in its menu. A calculator over USB waits for the device's USB interface (§13 "Not yet possible").
use crate::{out, sim, source};
use calc_core::clojure_app::top_level_forms;
use calc_core::value::Form;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// The device that is always there.
pub const SIM: &str = "sim";

/// Options for `plisp device bud` (CADR-0298, `docs/design/budding.md` §4.1).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct BudArgs {
    pub board: Option<String>,
    pub name: Option<String>,
    pub image: Option<String>,
    pub unsigned: bool,
    pub rebud: bool,
    pub dry_run: bool,
    pub wait_secs: Option<u64>,
    pub offline: bool,
    pub allow_downgrade: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verb {
    List,
    Bud(BudArgs),
    Repl,
    Name(Option<String>),
    Pair,
    Startup(Vec<String>, bool),
    Apps,
    Install(String),
    Uninstall(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// `--all`: `list` also asks generic USB serial adapters (CADR-0293).
    pub all: bool,
    /// `-s SERIAL`, or `PLISP_DEVICE`.
    pub serial: Option<String>,
    /// `--yes`: the answer to every question.
    pub yes: bool,
    pub verb: Verb,
}

/// An installed app, as `apps` lists it.
#[derive(Debug, Clone)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub hash: String,
    /// The bytes of its code.
    pub size: usize,
    pub file: PathBuf,
    /// The package: the `install` fields come from it.
    #[cfg_attr(not(feature = "sim"), allow(dead_code))]
    pub pkg: Value,
}

/// Where p'lisp keeps its files on this computer: `PLISP_HOME`, else the platform's place for
/// an application's data.
pub fn home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("PLISP_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join("plisp"))
}

fn apps_dir() -> Result<PathBuf, String> {
    home()
        .map(|h| h.join("sim").join("apps"))
        .ok_or_else(|| "can't find a folder for installed apps. Set PLISP_HOME to one.".into())
}

/// `ns/name`, each part of lower-case letters, digits, `.`, `_` and `-` (as calc-sim's `install_id_ok`).
fn valid_id(id: &str) -> bool {
    let ok = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.len() <= 64
            && p.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
    };
    matches!(id.split_once('/'), Some((a, b)) if ok(a) && ok(b))
}

/// The menu id in the simulator: under `user/`, since the embed refuses `plisp/` and `system/`,
/// in lower case, as the embed's ids are (calc-sim `install_id_ok`), at most 64 characters.
pub fn menu_id(id: &str) -> String {
    format!("user/{}", id.replace('/', "."))
        .chars()
        .take(64)
        .collect()
}

/// A word for an example id: lower case, other characters as `-`.
fn safe_part(w: &str) -> String {
    let s: String = w
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "app".into() } else { s }
}

/// The package path of a namespace (CADR-0199): `my.cool-game` is `my/cool_game.clj`.
fn ns_path(ns: &str) -> String {
    format!("{}.clj", ns.replace('-', "_").replace('.', "/"))
}

/// The balanced form after `key` in `text` (a vector, a set or a map), as the site reads `:requires`.
fn balanced_after(text: &str, key: &str) -> Option<String> {
    let at = text.find(key)? + key.len();
    let rest = &text[at..];
    let start = at + (rest.len() - rest.trim_start().len());
    let b = text.as_bytes();
    let mut i = start;
    if b.get(i) == Some(&b'#') {
        i += 1;
    }
    if !matches!(b.get(i), Some(b'[' | b'{')) {
        return None;
    }
    let (mut depth, mut in_str) = (0i32, false);
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
        } else if c == b'[' || c == b'{' {
            depth += 1;
        } else if c == b']' || c == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some(text[start..=i].to_string());
            }
        }
        i += 1;
    }
    None
}

/// The defapp's map: `:id`, `:name` and `:requires`, as the site reads them (`package.js`
/// `manifestOf`): a name of 1 to 40 characters on one line, else none.
fn defapp_fields(text: &str) -> (Option<String>, Option<String>, Option<String>) {
    let (mut id, mut name) = (None, None);
    for part in top_level_forms(text) {
        let Ok(Form::List(items)) = calc_core::read(part) else {
            continue;
        };
        let is_defapp = matches!(items.first(), Some(Form::Symbol(s)) if &**s == "defapp" || s.ends_with("/defapp"));
        if !is_defapp {
            continue;
        }
        for f in items.iter() {
            if let Form::Map(m) = f {
                for (k, v) in m.iter() {
                    match (k, v) {
                        (Form::Keyword(k), Form::Keyword(v)) if &**k == "id" => {
                            id = Some(v.to_string())
                        }
                        (Form::Keyword(k), Form::Str(v))
                            if &**k == "name"
                                && (1..=40).contains(&v.chars().count())
                                && !v.contains('\n') =>
                        {
                            name = Some(v.to_string())
                        }
                        _ => {}
                    }
                }
            }
        }
        let requires = balanced_after(part, ":requires");
        return (id, name, requires);
    }
    (None, None, None)
}

/// The canonical JSON (keys sorted, no spaces), as `web/public/js/package.js` `canonical`.
fn canonical(pkg: &Value) -> String {
    // serde_json's map keeps its keys sorted.
    serde_json::to_string(pkg).unwrap_or_default()
}

fn hash_of(pkg: &Value) -> String {
    let d = Sha256::digest(canonical(pkg).as_bytes());
    let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256-{hex}")
}

/// The package for the app that FILE defines, with the files it requires beside it (CADR-0089).
pub fn package(file: &Path) -> Result<Value, String> {
    let app = match sim::collect(file)? {
        Some(a) => a,
        None => {
            return Err(format!(
                "{} does not define an app (no defapp). Only an app can be installed.",
                file.display()
            ));
        }
    };
    let main_text = app.files.last().cloned().unwrap_or_default();
    // Each file must read, so a typo stops here and not on the device.
    for (text, path) in app.files.iter().zip(&app.paths) {
        for part in top_level_forms(text) {
            if let Err(e) = calc_core::read(part) {
                let (line, _) = source::line_col(text, source::offset(text, part));
                return Err(format!("{}:{line}: {e}", path.display()));
            }
        }
    }
    let (declared, name, requires) = defapp_fields(&main_text);
    let Some(id) = declared.clone() else {
        return Err(format!(
            "{}: the defapp has no :id. Add one of your own, for example {{:id :me/{} ...}}, so the app keeps \
             its place and its saves.",
            file.display(),
            safe_part(app.main.rsplit('/').next().unwrap_or("app"))
        ));
    };
    if !valid_id(&id) {
        return Err(format!(
            "the app's :id {id} is not one a device takes. Use :namespace/name in lower case, with letters, \
             digits, . _ and -, for example :me/snake."
        ));
    }
    if id.starts_with("plisp/") || id.starts_with("system/") {
        return Err(format!(
            "the app's :id {id} starts with a name the calculator keeps for its own apps. Use your own, \
             for example :me/{}.",
            id.split_once('/').map_or("app", |(_, b)| b)
        ));
    }
    let files: Vec<Value> = app
        .files
        .iter()
        .zip(&app.paths)
        .map(|(text, p)| {
            let path = source::ns_name(text)
                .map(|ns| ns_path(&ns))
                .unwrap_or_else(|| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            json!({ "path": path, "text": text })
        })
        .collect();
    Ok(json!({
        "v": 1,
        "manifest": {
            "id": id,
            "name": name,
            "version": 1,
            "main": app.main,
            "requires": requires,
        },
        "files": files,
        "assets": [],
    }))
}

/// The manifest's name, else the name part of the id.
fn display_name(pkg: &Value, id: &str) -> String {
    pkg["manifest"]["name"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| id.split('/').nth(1).unwrap_or(id).to_string())
}

fn read_installed(path: &Path) -> Option<Installed> {
    let text = std::fs::read_to_string(path).ok()?;
    let pkg: Value = serde_json::from_str(&text).ok()?;
    let m = pkg.get("manifest")?;
    let id = m.get("id")?.as_str()?.to_string();
    if !valid_id(&id) {
        return None;
    }
    let files = pkg.get("files")?.as_array()?;
    let size = files
        .iter()
        .filter_map(|f| f.get("text").and_then(Value::as_str))
        .map(str::len)
        .sum();
    Some(Installed {
        name: display_name(&pkg, &id),
        hash: hash_of(&pkg),
        id,
        size,
        file: path.to_path_buf(),
        pkg,
    })
}

/// The installed apps, oldest install first.
pub fn installed() -> Vec<Installed> {
    let Ok(dir) = apps_dir() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for ns in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(ns.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "json")
                && let Some(app) = read_installed(&p)
            {
                let t = f.metadata().and_then(|m| m.modified()).ok();
                found.push((t, app));
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    found.into_iter().map(|(_, a)| a).collect()
}

/// The `install` fields of an installed app: menu id, name, files in load order, main.
#[cfg_attr(not(feature = "sim"), allow(dead_code))]
pub fn install_fields(app: &Installed) -> (String, String, Vec<String>, String) {
    let files = app.pkg["files"]
        .as_array()
        .map(|fs| {
            fs.iter()
                .filter_map(|f| f["text"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let main = app.pkg["manifest"]["main"]
        .as_str()
        .unwrap_or("")
        .to_string();
    // As the site's `installFields`: printable ASCII, at most 21 characters.
    let menu: String = app
        .name
        .chars()
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .take(21)
        .collect();
    (menu_id(&app.id), menu, files, main)
}

fn store_path(id: &str) -> Result<PathBuf, String> {
    let (ns, name) = id.split_once('/').ok_or("bad id")?;
    Ok(apps_dir()?.join(ns).join(format!("{name}.json")))
}

/// Write `text` beside `path` and move it into place, so a stop half way leaves the old one.
fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("json.part");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

fn size_text(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else {
        format!("{:.1} KB", n as f64 / 1024.0)
    }
}

/// Ask a yes or no question on the terminal. `--yes` answers yes; with no terminal it stops.
pub(crate) fn ask(question: &str, yes: bool) -> Result<bool, i32> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        crate::errln!("plisp: {question} Add --yes to answer yes with no terminal.");
        return Err(2);
    }
    let mut e = std::io::stderr();
    let _ = write!(e, "{question} [y/N] ");
    let _ = e.flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes" | "YES"))
}

/// Run a `plisp device` command; the exit code.
pub fn run(d: &Device) -> i32 {
    let serial = d
        .serial
        .clone()
        .or_else(|| std::env::var("PLISP_DEVICE").ok().filter(|s| !s.is_empty()));
    match &d.verb {
        Verb::List => return crate::board_cmd::list(d.all),
        Verb::Bud(b) => return crate::bud_cmd::bud(serial.as_deref(), d.yes, b),
        Verb::Repl => return crate::board_cmd::repl(serial.as_deref()),
        Verb::Name(n) => return crate::board_cmd::name(serial.as_deref(), n.as_deref()),
        Verb::Pair => return crate::board_cmd::pair(serial.as_deref()),
        Verb::Startup(files, none) => {
            return crate::board_cmd::startup(serial.as_deref(), files, *none);
        }
        _ => {}
    }
    if let Some(s) = serial.as_deref()
        && s != SIM
    {
        crate::errln!("plisp: no device {s}. plisp device list shows the ones it can reach.");
        return 1;
    }
    match &d.verb {
        Verb::List | Verb::Bud(_) | Verb::Repl | Verb::Name(_) | Verb::Pair | Verb::Startup(..) => {
            unreachable!("handled above")
        }
        Verb::Apps => {
            let apps = installed();
            if apps.is_empty() {
                out("No apps installed on sim. plisp device install FILE installs one.\n");
                return 0;
            }
            let w = apps
                .iter()
                .map(|a| a.name.chars().count())
                .max()
                .unwrap_or(4)
                .max(4);
            let wi = apps.iter().map(|a| a.id.len()).max().unwrap_or(2).max(2);
            out(&format!("{:<w$}  {:<wi$}  SIZE\n", "NAME", "ID"));
            for a in &apps {
                out(&format!(
                    "{:<w$}  {:<wi$}  {}\n",
                    a.name,
                    a.id,
                    size_text(a.size)
                ));
            }
            0
        }
        Verb::Install(file) => install(Path::new(file), d.yes),
        Verb::Uninstall(name) => uninstall(name, d.yes),
    }
}

fn install(file: &Path, yes: bool) -> i32 {
    let pkg = match package(file) {
        Ok(p) => p,
        Err(e) => {
            crate::errln!("plisp: {e}");
            return 2;
        }
    };
    let id = pkg["manifest"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let name = display_name(&pkg, &id);
    let hash = hash_of(&pkg);
    let path = match store_path(&id) {
        Ok(p) => p,
        Err(e) => {
            crate::errln!("plisp: {e}");
            return 1;
        }
    };
    // Two ids that the simulator's menu would show as one (`a.b/c`, `a/b.c`).
    if let Some(other) = installed()
        .into_iter()
        .find(|a| a.id != id && menu_id(&a.id) == menu_id(&id))
    {
        crate::errln!(
            "plisp: {id} would take the place of {} in the simulator's menu. Remove that one first, or pick another :id.",
            other.id
        );
        return 1;
    }
    let old = read_installed(&path);
    if let Some(o) = &old {
        if o.hash == hash {
            out(&format!(
                "{name} ({id}) is already installed on sim. Nothing changed.\n"
            ));
            return 0;
        }
        let q = if o.name == name {
            format!("Replace {name} on sim with this version?")
        } else {
            format!("{id} on sim is {}. Replace it with {name}?", o.name)
        };
        match ask(&q, yes) {
            Ok(true) => {}
            Ok(false) => {
                out("Nothing changed.\n");
                return 1;
            }
            Err(code) => return code,
        }
    }
    if let Err(e) = write_atomic(&path, &canonical(&pkg)) {
        crate::errln!("plisp: can't write {}: {e}", path.display());
        return 1;
    }
    let size = pkg["files"]
        .as_array()
        .map(|fs| {
            fs.iter()
                .filter_map(|f| f["text"].as_str())
                .map(str::len)
                .sum()
        })
        .unwrap_or(0);
    let verb = if old.is_some() {
        "Replaced"
    } else {
        "Installed"
    };
    out(&format!(
        "{verb} {name} ({id}, {}) on sim.\n{hash}\nplisp sim opens the simulator with it in the menu.\n",
        size_text(size)
    ));
    0
}

fn uninstall(want: &str, yes: bool) -> i32 {
    let apps = installed();
    let key = want.to_lowercase();
    // A file name (`doom.clj`) stands for its stem.
    let key = match key
        .strip_suffix(".clj")
        .or_else(|| key.strip_suffix(".cljc"))
    {
        Some(stem) => stem.rsplit(['/', '\\']).next().unwrap_or(stem).to_string(),
        None => key,
    };
    let part = |a: &Installed| a.id.split('/').nth(1).map(str::to_lowercase);
    // The full id wins over everything else.
    let exact: Vec<&Installed> = apps.iter().filter(|a| a.id == key).collect();
    let found: Vec<&Installed> = if exact.is_empty() {
        apps.iter()
            .filter(|a| a.name.to_lowercase() == key || part(a).as_deref() == Some(&*key))
            .collect()
    } else {
        exact
    };
    let app = match found.as_slice() {
        [a] => *a,
        [] => {
            crate::errln!(
                "plisp: no app {want} on sim. plisp device apps lists the installed apps."
            );
            return 1;
        }
        many => {
            let ids: Vec<&str> = many.iter().map(|a| a.id.as_str()).collect();
            crate::errln!(
                "plisp: {want} could be {}. Say which, by its id.",
                ids.join(" or ")
            );
            return 2;
        }
    };
    match ask(&format!("Remove {} ({}) from sim?", app.name, app.id), yes) {
        Ok(true) => {}
        Ok(false) => {
            out("Nothing changed.\n");
            return 1;
        }
        Err(code) => return code,
    }
    if let Err(e) = std::fs::remove_file(&app.file) {
        crate::errln!("plisp: can't remove {}: {e}", app.file.display());
        return 1;
    }
    if let Some(d) = app.file.parent() {
        let _ = std::fs::remove_dir(d); // only when it is empty
    }
    out(&format!("Removed {} ({}) from sim.\n", app.name, app.id));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(valid_id("me/snake-2"));
        assert!(valid_id("my.games/doom_1"));
        for bad in [
            "snake",
            "me/",
            "/x",
            "me/../x",
            "../x",
            "a/b/c",
            "me/sn ake",
            "me/..",
        ] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert_eq!(menu_id("me/snake"), "user/me.snake");
    }

    #[test]
    fn defapp_map() {
        let t = "(ns my.x (:require [plisp.app :refer [defapp]]))\n\
                 (defapp x {:id :my/x :name \"X\" :version 3 :requires [:sound \"a]b\"]})";
        assert_eq!(
            defapp_fields(t),
            (
                Some("my/x".into()),
                Some("X".into()),
                Some("[:sound \"a]b\"]".into())
            )
        );
        assert_eq!(defapp_fields("(def a 1)"), (None, None, None));
    }

    #[test]
    fn canonical_is_sorted_and_compact() {
        let v = json!({"v": 1, "files": [{"text": "a\"\n", "path": "p"}], "assets": []});
        assert_eq!(
            canonical(&v),
            r#"{"assets":[],"files":[{"path":"p","text":"a\"\n"}],"v":1}"#
        );
        assert!(hash_of(&v).starts_with("sha256-") && hash_of(&v).len() == 71);
    }

    /// The same app gives the same name by content here and on the site (`package.js`
    /// `buildPackage` with the file at `my/counter.clj`, then `packageHash`).
    #[test]
    fn hash_matches_the_site() {
        let f = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../docs/guides/examples/first-app/src/my/counter.clj");
        assert_eq!(
            hash_of(&package(&f).unwrap()),
            "sha256-6e96ea36310cc0363c6a58285a3357ec224398b05dbb75b64f3bda2d357b9e83"
        );
    }
}
