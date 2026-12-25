//! `plisp build --target avr FILE` (PLI-107): one p'lisp file in, an Arduino Uno firmware file out.
//!
//! The compiler is the micro AOT pipeline in `tools/micro_aot/` (Babashka plus avr-gcc), so this
//! command finds a p'lisp source folder and `bb`, and runs `tools/micro_aot/build_avr.bb`. The
//! script writes every message in plain words. This command never flashes a board.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq)]
pub struct BuildArgs {
    pub file: String,
    pub board: Option<String>,
    pub out: Option<String>,
    pub simulate: bool,
    pub f_cpu: Option<String>,
}

const SCRIPT: &str = "tools/micro_aot/build_avr.bb";

/// Targets `plisp build` knows. Boards and chips for other targets come later.
pub const TARGETS: &[&str] = &["avr"];

/// The folder that holds `tools/micro_aot/build_avr.bb`: `PLISP_REPO`, else the current folder or
/// one above it, else a folder above this program.
fn find_repo() -> Option<PathBuf> {
    let has = |d: &Path| d.join(SCRIPT).is_file();
    if let Ok(r) = std::env::var("PLISP_REPO") {
        let p = PathBuf::from(r);
        return has(&p).then_some(p);
    }
    let starts = [
        std::env::current_dir().ok(),
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(Path::to_path_buf)),
    ];
    starts
        .into_iter()
        .flatten()
        .find_map(|s| s.ancestors().find(|d| has(d)).map(Path::to_path_buf))
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

pub fn run(a: &BuildArgs) -> i32 {
    let Some(repo) = find_repo() else {
        crate::errln!(
            "plisp: `plisp build --target avr` needs the p'lisp source folder (it holds tools/micro_aot).\n\
             Run it from inside that folder, or set PLISP_REPO to the folder's path."
        );
        return 1;
    };
    if !on_path("bb") {
        crate::errln!(
            "plisp: `plisp build --target avr` needs Babashka (`bb`) on your PATH.\n\
             Install it: `brew install borkdude/brew/babashka` (macOS), or see https://babashka.org."
        );
        return 1;
    }
    let mut cmd = Command::new("bb");
    cmd.arg(repo.join(SCRIPT)).arg(&a.file);
    if let Some(b) = &a.board {
        cmd.args(["--board", b]);
    }
    if let Some(o) = &a.out {
        cmd.args(["--out", o]);
    }
    if let Some(f) = &a.f_cpu {
        cmd.args(["--f-cpu", f]);
    }
    if a.simulate {
        cmd.arg("--simulate");
    }
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            crate::errln!("plisp: could not start bb: {e}");
            1
        }
    }
}
