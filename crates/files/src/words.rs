//! The words in pictures and PDFs, for `text:` searches. Windows reads them on this PC: what a PDF
//! carries as text, and what is drawn on pictures and scanned pages. That takes a moment for each,
//! so what was read stays in `%LOCALAPPDATA%\glaze\words.jsonl` and the next search only reads
//! what is new. Words of files that are gone leave it with the next search in their folder.
use crate::model::{Entry, Size};
use anyhow::Result;
use glaze_app::{ocr, pdf, picture};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// Words kept of one file: a book of 500 pages has about this many.
const MOST: usize = 1 << 20;
/// How large the file of words may get before the oldest go.
const KEPT: usize = 64 << 20;
/// Pages read of a PDF without any text of its own.
const PAGES: usize = 20;
/// A photo is read at this many pixels; a screenshot at its own size, where words are small.
const PIXELS: u64 = 12_000_000;
/// Files larger than this are left alone.
const LARGEST: u64 = 256 << 20;

/// What was read of a file, one line of JSON each. A later line about the same file counts.
#[derive(Serialize, Deserialize)]
struct Line<'a> {
    #[serde(borrow)]
    path: Cow<'a, str>,
    size: u64,
    modified: u64,
    #[serde(borrow)]
    words: Cow<'a, str>,
}

/// The files read so far in one folder, and whether the words looked for are in them.
pub struct Known {
    folder: String,
    files: HashMap<String, Seen>,
}
struct Seen {
    size: u64,
    modified: u64,
    found: bool,
    /// Met again by this search, unchanged.
    here: bool,
}

/// Whether a file is one whose words are read here.
pub fn readable(entry: &Entry) -> bool {
    let path = Path::new(&entry.path);
    (is_pdf(path) || picture::is_picture(path) && !ends(path, "ico"))
        && entry.size.and_then(Size::exact).is_none_or(|n| n <= LARGEST)
}

fn is_pdf(path: &Path) -> bool {
    ends(path, "pdf")
}

fn ends(path: &Path, ending: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

fn file() -> Result<PathBuf> {
    Ok(glaze_tweaks::palette::local_dir()?.join("words.jsonl"))
}

/// Text as it is looked through: small letters, one space between words.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word.to_lowercase());
    }
    out
}

/// Every line of the file of words. Half a line, from a PC that went off, is passed over.
fn lines(mut each: impl FnMut(&[u8], Line)) {
    let Ok(file) = file().and_then(|f| Ok(fs::File::open(f)?)) else { return };
    let mut reader = BufReader::with_capacity(1 << 18, file);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        if let Ok(read) = serde_json::from_slice(&line) {
            each(&line, read);
        }
        line.clear();
    }
}

impl Known {
    /// Looks for `phrase` ([`plain`]) in what was read below `folder` before.
    pub fn new(folder: &Path, phrase: &str) -> Self {
        let mut folder = folder.to_string_lossy().to_lowercase();
        if !folder.ends_with('\\') {
            folder.push('\\');
        }
        let mut files = HashMap::new();
        lines(|_, line| {
            let path = line.path.to_lowercase();
            if path.starts_with(&folder) {
                let found = line.words.contains(phrase);
                files.insert(path, Seen { size: line.size, modified: line.modified, found, here: false });
            }
        });
        Self { folder, files }
    }

    /// Whether the words are in `entry`. `None` when it has to be read first.
    pub fn found(&mut self, entry: &Entry) -> Option<bool> {
        let seen = self.files.get_mut(&entry.path.to_lowercase())?;
        seen.here = (Some(seen.size), seen.modified) == (entry.size.and_then(Size::exact), entry.modified);
        seen.here.then_some(seen.found)
    }

    /// After a search met every file in the folder: forgets those that are gone or changed.
    pub fn tidy(self) -> Result<()> {
        let path = file()?;
        let large = fs::metadata(&path).is_ok_and(|m| m.len() > KEPT as u64);
        if !large && self.files.values().all(|seen| seen.here) {
            return Ok(());
        }
        let stays = |line: &Line| {
            let path = line.path.to_lowercase();
            let same = |seen: &Seen| seen.here && (seen.size, seen.modified) == (line.size, line.modified);
            !path.starts_with(&self.folder) || self.files.get(&path).is_some_and(same)
        };
        let mut size = 0;
        lines(|raw, line| size += if stays(&line) { raw.len() } else { 0 });
        let half = path.with_extension(format!("{}.new", std::process::id()));
        let mut out = BufWriter::new(fs::File::create(&half)?);
        let mut written = Ok(());
        lines(|raw, line| {
            if !stays(&line) || written.is_err() {
                return;
            }
            // The oldest stand first. Some room is left, or every search would be back here.
            if large && size > KEPT / 4 * 3 {
                size -= raw.len();
            } else {
                written = out.write_all(raw);
            }
        });
        written?;
        out.into_inner().map_err(|e| e.into_error())?;
        fs::rename(&half, &path)?;
        Ok(())
    }
}

/// Keeps what was read of `entry`.
pub fn keep(entry: &Entry, words: &str) -> Result<()> {
    let Some(size) = entry.size.and_then(Size::exact) else { return Ok(()) };
    let line = Line { path: entry.path.as_str().into(), size, modified: entry.modified, words: words.into() };
    let mut line = serde_json::to_vec(&line)?;
    line.push(b'\n');
    let path = file()?;
    fs::create_dir_all(path.parent().unwrap_or(&path))?;
    // In one go: another window may be adding its own.
    fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(&line)?;
    Ok(())
}

/// Reads a file's words ([`plain`]). `None` when `stop` came first.
pub fn read(path: &Path, stop: &AtomicBool) -> Result<Option<String>> {
    let text = if !is_pdf(path) {
        let image = picture::open_within(path, PIXELS)?.image;
        // Windows' recognition has nothing to say about a few pixels.
        if image.width.min(image.height) < 16 { String::new() } else { ocr::text(&ocr::recognize(&image)?) }
    } else {
        // A PDF this reader can't take may still be drawn.
        let written = pdf::written(path, MOST).unwrap_or_default();
        if written.trim().is_empty() {
            let Some(document) = pdf::load(path, None)? else { return Ok(Some(String::new())) };
            let mut scanned = String::new();
            for page in 0..document.pages().min(PAGES) {
                if stop.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                scanned.push_str(&ocr::text(&ocr::recognize(&document.draw(page, pdf::READ_AT)?)?));
                scanned.push('\n');
            }
            scanned
        } else {
            written
        }
    };
    let mut words = plain(&text);
    words.truncate(words.floor_char_boundary(MOST));
    Ok(Some(words))
}
