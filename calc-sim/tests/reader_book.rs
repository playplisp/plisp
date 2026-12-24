//! The Reader app (`apps/reader`) in the simulator's own app host, with a book on disk: it opens a book, pages
//! forward and back, remembers its place after a close and a reopen, and stays inside the 256 KB meter.
//!
//! What this is and is not: the app host is the real one (`ClojureApp`, the same code the sim and the firmware
//! run) and the screen is rendered by the real renderer. The files come from a `Services` that reads a folder
//! (the sim window has no file store yet), so this is not a click-through of the sim window and not hardware.
//!
//! The book is `apps/reader/test/fixtures/tiny` (our own words). Set `PLBOOK_DIR` to a folder made by
//! `bb tools/book_convert.bb book.epub DIR` to run a real book through it; set `READER_SHOTS` to a folder to
//! get each screen as a `.pgm` picture (dark dots 0, paper 255). One test per binary: the meter is process-wide.
use calc_core::MemoryServices;
use calc_core::app::{App, AppId};
use calc_core::clojure_app::{AppSource, ClojureApp};
use calc_core::keys::{Input, Key};
use calc_core::mem::{self, Metered};
use calc_core::palette16::PAPER;
use calc_core::services::{HostDone, HostError, HostOp, Services};
use calc_core::view::{AppView, DrawCmd};
use calc_core::wheel::{Side, Wheel};
use calc_device::screen::render_draw16;
use std::borrow::Cow;
use std::path::PathBuf;
use std::rc::Rc;

#[global_allocator]
static HEAP: Metered<std::alloc::System> = Metered::new(std::alloc::System);

/// A `MemoryServices` that also answers `FileRead` from a folder: one plain file part per name, as the host does.
struct BookServices {
    mem: MemoryServices,
    dir: PathBuf,
    reads: Vec<String>,
}

impl Services for BookServices {
    fn load_state(&mut self) -> Option<Vec<u8>> {
        self.mem.load_state()
    }
    fn save_state(&mut self, bytes: &[u8]) {
        self.mem.save_state(bytes)
    }
    fn now_ms(&mut self) -> u64 {
        self.mem.now_ms()
    }
    fn store_get(&mut self, app: &str, key: &str) -> Option<Vec<u8>> {
        self.mem.store_get(app, key)
    }
    fn store_commit(
        &mut self,
        app: &str,
        writes: &mut dyn Iterator<
            Item = Result<calc_core::services::StoreWrite, calc_core::services::SaveError>,
        >,
    ) -> Result<(), calc_core::services::SaveError> {
        self.mem.store_commit(app, writes)
    }
    fn host(&mut self, op: HostOp<'_>) -> Result<HostDone, HostError> {
        match op {
            HostOp::FileRead { name, .. } => {
                // The host's own buffer is storage, not the app's heap.
                mem::uncounted(|| {
                    self.reads.push(name.to_string());
                    std::fs::read(self.dir.join(name))
                        .map(HostDone::Data)
                        .map_err(|_| HostError::NoSuch)
                })
            }
            _ => Err(HostError::Unsupported),
        }
    }
}

fn book_dir() -> PathBuf {
    match std::env::var("PLBOOK_DIR") {
        Ok(d) => PathBuf::from(d),
        Err(_) => {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../apps/reader/test/fixtures/tiny")
        }
    }
}

fn source() -> Rc<AppSource> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../apps/reader/src/plisp/bookreader.clj");
    let text = std::fs::read_to_string(path).unwrap();
    let src = AppSource {
        id: AppId::from_static("user/pending"),
        name: Cow::Borrowed("Reader"),
        files: vec![Cow::Owned(text)].into(),
        app_var: Cow::Borrowed("plisp.bookreader/reader"),
        screen: (
            calc_sim::panel::FRAME.0 as i32,
            calc_sim::panel::FRAME.1 as i32,
        ),
        check_manifest: false,
    };
    ClojureApp::check(&src).expect("the Reader installs");
    Rc::new(src)
}

fn lines_of(app: &dyn App) -> Vec<String> {
    let AppView::Draw(cmds) = app.view() else {
        panic!("not a draw list")
    };
    cmds.iter()
        .filter_map(|c| match c {
            DrawCmd::Text { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

fn shot(app: &dyn App, name: &str) {
    let Ok(dir) = std::env::var("READER_SHOTS") else {
        return;
    };
    let (w, h) = calc_sim::panel::FRAME;
    let AppView::Draw(cmds) = app.view() else {
        panic!("not a draw list")
    };
    let f = render_draw16(cmds, w, h);
    let mut out = format!("P5\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            out.push(if f.get(x as i32, y as i32).is_some_and(|p| p != PAPER) {
                0
            } else {
                255
            });
        }
    }
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(PathBuf::from(dir).join(format!("{name}.pgm")), out).unwrap();
}

fn settle(app: &mut ClojureApp, svc: &mut BookServices) {
    for _ in 0..4 {
        svc.mem.tick(50);
        app.tick(svc);
    }
}

fn page_text(app: &dyn App) -> String {
    lines_of(app).join("|")
}

fn pages_in_idx(dir: &std::path::Path) -> usize {
    let idx = std::fs::read_to_string(dir.join("book.idx")).unwrap();
    idx.lines()
        .find_map(|l| l.strip_prefix("pages "))
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn reader_opens_pages_remembers_and_fits_the_meter() {
    let dir = book_dir();
    let total = pages_in_idx(&dir);
    let src = source();
    let mut svc = BookServices {
        mem: MemoryServices::default(),
        dir: dir.clone(),
        reads: vec![],
    };
    let (live, peak, first, third, back, again, last_reads) = mem::scoped(|| {
        mem::reset_peak();
        let base = mem::in_use();
        let mut app = ClojureApp::installed(src.clone());
        app.on_resume(&mut svc);
        settle(&mut app, &mut svc);
        let live = mem::in_use().saturating_sub(base);
        assert!(!app.failed(), "app error: {}", app.error_text());
        shot(&app, "help");
        // The help screen comes first; = plays.
        app.on_key(Input::Key(Key::Eq), &mut svc);
        settle(&mut app, &mut svc);
        let first = page_text(&app);
        shot(&app, "page-1");
        // Forward by the + key, by the wheel, back by the - key.
        app.on_key(Input::Key(Key::Add), &mut svc);
        settle(&mut app, &mut svc);
        let second = page_text(&app);
        assert_ne!(first, second, "+ turns to a new page");
        app.on_wheel(Wheel::Turn(1), Side::Right, &mut svc);
        settle(&mut app, &mut svc);
        let third = page_text(&app);
        assert_ne!(second, third, "the wheel turns a page");
        shot(&app, "page-3");
        app.on_key(Input::Key(Key::Sub), &mut svc);
        settle(&mut app, &mut svc);
        assert_eq!(page_text(&app), second, "- goes back exactly one page");
        // Chapter forward, and across part boundaries when the book has them (a part is 36 pages).
        app.on_key(Input::Key(Key::Close), &mut svc);
        settle(&mut app, &mut svc);
        shot(&app, "chapter-2");
        app.on_wheel(Wheel::Turn(total as i16), Side::Right, &mut svc);
        settle(&mut app, &mut svc);
        assert!(
            page_text(&app).contains(&format!("{total}/{total}")),
            "the wheel cannot pass the last page: {}",
            page_text(&app)
        );
        shot(&app, "last-page");
        let last_reads = svc.reads.len();
        // Go to a known page by the wheel from the top, close, reopen.
        app.on_wheel(Wheel::Turn(-(total as i16)), Side::Right, &mut svc);
        settle(&mut app, &mut svc);
        let back = page_text(&app);
        assert_eq!(back, first, "the top of the book again");
        app.on_wheel(Wheel::Turn(40.min(total as i16 - 1)), Side::Right, &mut svc);
        settle(&mut app, &mut svc);
        let mark = page_text(&app);
        app.on_suspend(&mut svc);
        drop(app);
        // A second launch: same store, fresh app.
        let mut app2 = ClojureApp::installed(src.clone());
        app2.on_resume(&mut svc);
        settle(&mut app2, &mut svc);
        app2.on_key(Input::Key(Key::Eq), &mut svc);
        settle(&mut app2, &mut svc);
        let again = page_text(&app2);
        assert_eq!(again, mark, "reopened on the page you left");
        shot(&app2, "reopened");
        (
            live,
            mem::peak().saturating_sub(base),
            first,
            third,
            back,
            again,
            last_reads,
        )
    });
    eprintln!("book: {total} pages, dir {}", dir.display());
    eprintln!(
        "heap: live after open {live} B, peak {peak} B (installed from source, 64-bit host meter)"
    );
    eprintln!(
        "file reads while paging: {} (idx + parts), at the last page {last_reads}",
        svc.reads.len()
    );
    eprintln!("first page: {first}\nthird page: {third}\nback at top: {back}\nreopened: {again}");
    assert!(peak < 256 * 1024, "peak {peak} B is over the 256 KB meter");
}
