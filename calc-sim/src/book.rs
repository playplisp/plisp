//! Books in the simulator: the Reader app and the files of a converted book (PLI-360, slice 2).
//!
//! The simulator is the host that serves a book's files (`FileRead`, `calc_device::sim::SharedServices::set_app_file`).
//! A book load installs Reader once, so the app shows up in the menu only when there is a book to read,
//! then swaps the book's files. Make a book with `bb tools/book_convert.bb book.epub out`
//! (`docs/design/reader-book-format.md`).

use crate::app::CalcSimApp;

/// Reader's source: the same file the Linux station and the tests run.
const READER_SRC: &str = include_str!("../../apps/reader/src/plisp/bookreader.clj");
/// The app id the files belong to: `FileRead` asks for them by this id.
pub const READER_ID: &str = "user/reader";
/// A host file limit (`docs/CONTRACTS.md` §20.12): one file is at most 16 KB.
const FILE_MAX: usize = 16 * 1024;
/// All of a book: the larger test book (War and Peace) is 3.2 MB.
const BOOK_MAX: usize = 8 * 1024 * 1024;

/// The sample that ships with the simulator: chapter 1 of Alice's Adventures in Wonderland
/// (Lewis Carroll, 1865, public domain), converted by `tools/book_convert.bb --only-chapter 1`.
pub const SAMPLE: [(&str, &[u8]); 2] = [
    ("book.idx", include_bytes!("../sample-book/book.idx")),
    ("book.p000", include_bytes!("../sample-book/book.p000")),
];

/// A book's files: name and bytes.
pub type BookFiles = Vec<(String, Vec<u8>)>;

/// The sample as files.
pub fn sample_files() -> BookFiles {
    SAMPLE
        .iter()
        .map(|(n, b)| ((*n).to_string(), b.to_vec()))
        .collect()
}

/// Is `name` a file of a book (`book.idx`, `book.p000` ...)?
pub(crate) fn book_file(name: &str) -> bool {
    name == "book.idx"
        || name
            .strip_prefix("book.p")
            .is_some_and(|n| n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The text of one fact in a `book.idx` (`pages 36`).
fn idx_fact<'a>(idx: &'a str, key: &str) -> Option<&'a str> {
    idx.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(' '))
        .map(str::trim)
}

/// Check the files of a book, keeping only the book's own files (the base name: a dropped folder
/// or a pick may carry a path). Returns the files and the book's title, or what is wrong, in words
/// for a person.
pub fn check_book(files: BookFiles) -> Result<(BookFiles, String), String> {
    let mut keep: BookFiles = Vec::new();
    for (name, bytes) in files {
        let base = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
        if book_file(&base) && !keep.iter().any(|(n, _)| *n == base) {
            keep.push((base, bytes));
        }
    }
    let Some((_, idx)) = keep.iter().find(|(n, _)| n == "book.idx") else {
        return Err(
            "no book.idx: pick the book.idx and book.p000... files made by tools/book_convert.bb"
                .into(),
        );
    };
    let idx = String::from_utf8_lossy(idx).into_owned();
    if idx.lines().next() != Some("plbook 1") {
        return Err("book.idx is not a plbook 1 index".into());
    }
    let num = |k: &str| {
        idx_fact(&idx, k)
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|n| *n > 0)
    };
    let (Some(pages), Some(per), Some(_), Some(_)) =
        (num("pages"), num("per"), num("cols"), num("rows"))
    else {
        return Err("book.idx lacks pages, per, cols or rows".into());
    };
    for part in 0..pages.div_ceil(per) {
        let want = format!("book.p{part:03}");
        if !keep.iter().any(|(n, _)| *n == want) {
            return Err(format!("{want} is missing: add every part of the book"));
        }
    }
    if let Some((n, _)) = keep.iter().find(|(_, b)| b.len() > FILE_MAX) {
        return Err(format!("{n} is over 16 KB"));
    }
    if keep.iter().map(|(_, b)| b.len()).sum::<usize>() > BOOK_MAX {
        return Err("the book is over 8 MB".into());
    }
    let title = idx_fact(&idx, "title").unwrap_or("the book").to_string();
    Ok((keep, title))
}

/// A book folder on the computer (the native `--book DIR`), or `sample`.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_dir(path: &str) -> Result<BookFiles, String> {
    if path == "sample" {
        return Ok(sample_files());
    }
    let rd = std::fs::read_dir(path).map_err(|e| format!("{path}: {e}"))?;
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if book_file(&name) && e.metadata().is_ok_and(|m| m.len() <= FILE_MAX as u64) {
            out.push((
                name,
                std::fs::read(e.path()).map_err(|e| format!("{path}: {e}"))?,
            ));
        }
    }
    Ok(out)
}

impl CalcSimApp {
    /// Open a book: install Reader (the first time), replace the book's files, and remember the
    /// book's title. A resident Reader ends, so the next open shows the new book. Returns
    /// the title.
    pub fn load_book(&mut self, files: BookFiles) -> Result<String, String> {
        let (files, title) = check_book(files)?;
        if !self.reader_installed {
            self.install_app(
                READER_ID,
                "Reader".into(),
                vec![READER_SRC.to_string()],
                "plisp.bookreader/reader".into(),
            )?;
            self.reader_installed = true;
        }
        let svc = self.dev.services();
        // Reader reads book.idx once, when it starts. One that is still resident would page the old
        // index over the new parts, so it ends here and starts again on the next open.
        if self.book_title.is_some() {
            calc_core::mem::scoped(|| self.dev.evict_resident());
        }
        svc.clear_app_files(READER_ID);
        for (name, bytes) in files {
            svc.set_app_file(READER_ID, &name, bytes);
        }
        self.book_note = Some(format!("{title}: open Reader from the menu"));
        self.book_title = Some(title.clone());
        Ok(title)
    }

    /// Say something in the header line (a book that did not open).
    pub fn set_book_note(&mut self, note: String) {
        self.book_note = Some(note);
    }

    /// The title of the book that was loaded last, if any.
    pub fn book_title(&self) -> Option<&str> {
        self.book_title.as_deref()
    }

    /// Open the book at `src`: a folder on the computer, or `sample` (native `--book`, `?book=sample`).
    pub fn load_book_arg(&mut self, src: &str) -> Result<String, String> {
        #[cfg(not(target_arch = "wasm32"))]
        let files = read_dir(src)?;
        #[cfg(target_arch = "wasm32")]
        let files = if src == "sample" {
            sample_files()
        } else {
            return Err(format!("{src}: only `sample` is known here"));
        };
        self.load_book(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_book_replaces_the_first() {
        let mut app = CalcSimApp::new_embed(true);
        assert!(app.load_book(sample_files()).is_ok());
        let idx =
            b"plbook 1\ntitle Second\nauthor A\ncols 32\nrows 11\npages 1\nper 36\nchapters 0\n"
                .to_vec();
        let two = vec![
            ("book.idx".to_string(), idx),
            ("book.p000".to_string(), b"hello".to_vec()),
        ];
        assert_eq!(app.load_book(two).as_deref(), Ok("Second"));
        assert_eq!(app.book_title(), Some("Second"));
    }

    #[test]
    fn the_sample_is_a_whole_book() {
        let (files, title) = check_book(sample_files()).expect("the sample checks");
        assert_eq!(files.len(), 2);
        assert!(title.contains("Alice"), "{title}");
    }

    #[test]
    fn a_book_with_a_part_missing_says_which() {
        let idx = b"plbook 1\ntitle T\ncols 32\nrows 11\npages 40\nper 36\nchapters 0\n".to_vec();
        let err = check_book(vec![
            ("book.idx".into(), idx),
            ("dir/book.p000".into(), b"x".to_vec()),
        ])
        .unwrap_err();
        assert!(err.starts_with("book.p001 is missing"), "{err}");
    }

    #[test]
    fn other_files_are_ignored_and_a_missing_index_says_so() {
        assert!(
            check_book(vec![("notes.txt".into(), vec![1])])
                .unwrap_err()
                .starts_with("no book.idx")
        );
        assert!(
            check_book(vec![("book.idx".into(), b"hello".to_vec())])
                .unwrap_err()
                .contains("plbook 1")
        );
    }

    #[test]
    fn no_shipped_sample_file_names_the_source() {
        for (name, bytes) in SAMPLE {
            let text = String::from_utf8_lossy(bytes).to_lowercase();
            assert!(!text.contains("gutenberg"), "{name}");
        }
    }
}
