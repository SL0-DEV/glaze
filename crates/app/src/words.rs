//! Reads the words in pictures and PDFs. Windows does it on this PC: what a PDF carries as text,
//! and what is drawn on pictures and scanned pages. `glaze_index::words` keeps them.
use crate::{ocr, pdf, picture};
use anyhow::Result;
use glaze_index::words::{File, keep, plain};
use glaze_ui::Image;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

/// Words kept of one file: a book of 500 pages has about this many.
const MOST: usize = 1 << 20;
/// Pages read of a PDF without any text of its own.
const PAGES: usize = 20;
/// A photo is read at this many pixels; a screenshot at its own size, where words are small.
const PIXELS: u64 = 12_000_000;
/// Files larger than this are left alone.
const LARGEST: u64 = 256 << 20;

/// Whether a file is one whose words are read here.
pub fn readable(path: &Path, size: Option<u64>) -> bool {
    (is_pdf(path) || picture::is_picture(path) && !ends(path, "ico")) && size.is_none_or(|n| n <= LARGEST)
}

fn is_pdf(path: &Path) -> bool {
    ends(path, "pdf")
}

fn ends(path: &Path, ending: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(ending))
}

/// Reads a file's words ([`plain`]). `None` when `stop` came first.
fn read(path: &Path, stop: &AtomicBool) -> Result<Option<String>> {
    let text = if !is_pdf(path) {
        in_picture(&picture::open_within(path, PIXELS)?.image)?
    } else {
        // A PDF this reader can't take may still be drawn.
        let written = pdf::written(path, MOST).unwrap_or_default();
        if written.trim().is_empty() {
            let Some(document) = pdf::load(path, None)? else { return Ok(Some(String::new())) };
            let mut scanned = String::new();
            for page in 0..document.pages().min(PAGES) {
                if stop.load(Relaxed) {
                    return Ok(None);
                }
                scanned.push_str(&ocr::text(&ocr::quick(&document.draw(page, pdf::READ_AT)?)?));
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

fn in_picture(image: &Image) -> Result<String> {
    // Windows' recognition has nothing to say about a few pixels.
    if image.width.min(image.height) < 16 { Ok(String::new()) } else { Ok(ocr::text(&ocr::quick(image)?)) }
}

fn step_back() {
    // SAFETY: this thread's own priority, for its short life.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
}

/// Keeps the words of a picture that was just saved, on a thread of its own, and forgets those of
/// pictures that are gone from its folder.
pub fn remember(path: &Path, image: &Image) -> Result<()> {
    step_back();
    let _apartment = ocr::Apartment::enter();
    keep(&File::at(path)?, &plain(&in_picture(image)?))?;
    glaze_index::words::tidy(path.parent().unwrap_or(path))
}

/// Reads files on a few threads that give way to everything else, and keeps their words. `report`
/// hears of each with its words, `None` for one that can't be read, and ends it with `false`.
pub fn read_all(files: &[File], cancelled: &impl Fn() -> bool, mut report: impl FnMut(&File, Option<&str>) -> bool) {
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() / 4).clamp(1, 3).min(files.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (tx, next, stop) = (tx.clone(), &next, &stop);
            scope.spawn(move || {
                step_back();
                let _apartment = ocr::Apartment::enter();
                while !stop.load(Relaxed)
                    && let Some(file) = files.get(next.fetch_add(1, Relaxed))
                    && tx.send((file, read(&file.path, stop))).is_ok()
                {}
            });
        }
        drop(tx);
        while !cancelled() {
            let (file, words) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok((_, Ok(None))) | Err(RecvTimeoutError::Timeout) => continue,
                Ok((file, words)) => (file, words.ok().flatten()),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if let Some(words) = &words
                && let Err(e) = keep(file, words)
            {
                log::warn!("keeping words: {e:#}");
            }
            if !report(file, words.as_deref()) {
                break;
            }
        }
        stop.store(true, Relaxed);
    });
}
