//! A search has its own worker so slow folders and index requests can't queue behind each other.
use crate::{backend::{Reply, matches_here}, model::{Entry, Size, Sort}};
use glaze_app::words;
use glaze_index::{Progress, Request, pipe, query::Query, words::{File, Known, plain}};
use std::{collections::{HashMap, HashSet}, io::Read, os::windows::fs::MetadataExt, path::Path,
    sync::Arc, time::{Duration, Instant}};

#[derive(Clone, Debug)]
pub enum Notice {
    Searching,
    Index(Progress),
    Text(usize),
    /// Words in pictures and PDFs: how many were read, of how many.
    Reading(usize, usize),
    Limited,
    ChooseFolder,
    Skipped(usize),
}

impl Notice {
    pub fn message(&self) -> String {
        use glaze_app::parts::count;
        match self {
            Self::Searching => "Searching…".into(),
            Self::Text(n) => format!("Looking inside files · {} checked", count(*n)),
            Self::Reading(done, all) => format!("Reading pictures and PDFs · {} of {}", count(*done), count(*all)),
            Self::Limited => "Showing the first 2,000 matches. Narrow your search.".into(),
            Self::ChooseFolder => "Open a folder to search inside files.".into(),
            Self::Skipped(n) => format!("Couldn’t read {} items. Results may be missing.", count(*n)),
            Self::Index(progress) => match progress {
                Progress::Starting => "Starting file search…".into(),
                Progress::Loading { checked, total } if *total > 0 => format!("Loading saved names, {}%. Results may be missing.", checked * 100 / total),
                Progress::Loading { .. } => "Loading saved names. Results may be missing.".into(),
                Progress::Reading { drive, files, total } => {
                    if total.is_some() {
                        format!("Saving {drive} · {} files", count(*files))
                    } else {
                        format!("Still reading drive {drive} · {} files so far. Results may be missing.", count(*files))
                    }
                }
                Progress::Updating => "Checking for changes. Results may be missing.".into(),
                Progress::Off => "Indexing is off. Searching this folder only.".into(),
                Progress::NoRoom => "Indexing paused. Free up disk space to continue.".into(),
                Progress::Failed => "Index unavailable. Results may be missing.".into(),
                Progress::Ready => String::new(),
            }
        }
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Searching | Self::Text(_) | Self::Reading(..)) || matches!(self, Self::Index(p) if p.busy())
    }
}

pub struct Task {
    pub epoch: u64,
    pub query: u64,
    pub folder: Option<String>,
    pub text: String,
    pub entries: Arc<Vec<Entry>>,
    pub sort: Sort,
    pub sizes: HashMap<String, Size>,
}

fn matches(entry: &Entry, query: &Query) -> bool {
    let name = entry.name.to_lowercase();
    query.directory.is_none_or(|d| entry.directory == d)
        && query.terms.iter().all(|t| name.contains(t))
        && (query.extensions.is_empty() || (!entry.directory && name.rsplit_once('.')
            .is_some_and(|(_, ext)| query.extensions.iter().any(|e| e == ext))))
        && query.paths.iter().all(|p| entry.path.to_lowercase().contains(p))
}

fn merge(local: &[Entry], indexed: &[Entry]) -> Vec<Entry> {
    let mut seen = HashSet::new();
    indexed.iter().chain(local).filter(|e| seen.insert(e.path.to_lowercase())).cloned().collect()
}

impl Task {
    pub fn run(self, cancelled: impl Fn() -> bool, send: impl Fn(Reply)) {
        let show = |mut entries: Vec<Entry>, indexed, notice| {
            if cancelled() { return; }
            self.sort.apply(&mut entries);
            send(Reply::Search { epoch: self.epoch, query: self.query, entries: Arc::new(entries), indexed, notice });
        };
        let text = self.text.trim();
        if cancelled() { return; }
        if let Some(phrase) = text.strip_prefix("text:") {
            let Some(folder) = &self.folder else {
                show(vec![], false, Some(Notice::ChooseFolder));
                return;
            };
            let phrase = phrase.trim().trim_matches('"');
            if phrase.is_empty() {
                show(vec![], false, None);
                return;
            }
            // Avoid opening files for every keystroke.
            std::thread::sleep(Duration::from_millis(150));
            let mut rows = Vec::new();
            let mut at = Instant::now();
            let skipped = contents(Path::new(folder), phrase, &cancelled, |entry, notice| {
                let entry_found = entry.is_some();
                if let Some(entry) = entry { rows.push(entry); }
                if (entry_found && rows.len() == 1) || at.elapsed().as_millis() > 180 {
                    show(rows.clone(), true, Some(notice));
                    at = Instant::now();
                }
                rows.len() < 2000
            });
            let notice = if rows.len() >= 2000 { Some(Notice::Limited) }
                else { (skipped > 0).then_some(Notice::Skipped(skipped)) };
            show(rows, true, notice);
            return;
        }
        let here = text.strip_prefix("here:").map(|t| t.trim().to_lowercase());
        let query = Query::parse(text);
        let mut local: Vec<_> = self.entries.iter()
            .filter(|e| here.as_ref().map_or_else(|| matches(e, &query), |t| matches_here(&e.name, e.directory, t)))
            .cloned().collect();
        for entry in &mut local {
            if entry.directory { entry.size = self.sizes.get(&entry.path).copied().or(entry.size); }
        }
        if here.is_some() || text.is_empty() {
            show(local, false, None);
            return;
        }
        if !local.is_empty() { show(local.clone(), false, Some(Notice::Searching)); }
        let request = Request::Search { query: text.into(), limit: 100 };
        let mut folder = self.folder.as_deref();
        let mut walk = None;
        let mut failures = 0;
        let mut indexed = Vec::new();
        let mut last = None;
        let mut check_only = false;
        while !cancelled() {
            // While a journal is replayed or space is low, a status request
            // costs no scan. Refresh once the generation is ready.
            let next = if check_only { &Request::Status } else { &request };
            let progress = match pipe::request(next, if failures == 0 { 350 } else { 1500 }) {
                Ok(response) if response.error.is_none() => {
                    failures = 0;
                    let progress = response.progress.unwrap_or(if response.scanning { Progress::Updating } else { Progress::Ready });
                    if check_only {
                        if !matches!(progress, Progress::Updating | Progress::NoRoom) {
                            check_only = false;
                            continue;
                        }
                    } else {
                        indexed = response.hits.into_iter().map(|hit| Entry {
                            name: hit.name, path: hit.path, directory: hit.directory,
                            size: Some(Size::indexed(hit.size, hit.size_unknown, hit.excluded)),
                            modified: (u64::from(hit.modified) + 11_644_473_600) * 10_000_000,
                            kind: if hit.directory { "Folder" } else { "File" }.into(),
                            hidden: false, from: None,
                        }).collect();
                    }
                    progress
                }
                _ => {
                    failures += 1;
                    if !glaze_config::Config::load().is_ok_and(|c| c.experimental.file_index) {
                        Progress::Off
                    } else if failures < 6 { Progress::Starting } else { Progress::Failed }
                }
            };
            if progress == Progress::Ready {
                show(indexed, true, None);
                break;
            }
            check_only = matches!(progress, Progress::Updating | Progress::NoRoom);
            let busy = progress.busy();
            let notice = Some(Notice::Index(progress.clone()));
            // A full page can change rank while its length stays the same.
            if !check_only || last.as_ref() != Some(&progress) {
                last = Some(progress);
                show(merge(&local, &indexed), !indexed.is_empty() || busy, notice.clone());
            }
            if !busy && !check_only { break; }
            if let Some(path) = folder.take() {
                walk = Some(Walk::new(Path::new(path)));
            }
            let at = Instant::now();
            let mut published = local.len();
            let interval = match notice {
                Some(Notice::Index(Progress::Starting | Progress::Loading { .. })) => 120,
                Some(Notice::Index(Progress::NoRoom)) => 5000,
                _ => 800,
            };
            while at.elapsed() < Duration::from_millis(interval) && !cancelled() {
                if local.len() < 2000 && let Some(w) = walk.as_mut() {
                    if let Some(entry) = w.next(&cancelled) {
                        if matches(&entry, &query) {
                            local.push(entry);
                            if published == 0 || local.len() >= published + 64 {
                                show(merge(&local, &indexed), true, notice.clone());
                                published = local.len();
                            }
                        }
                        continue;
                    }
                    walk = None;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            if published != local.len() { show(merge(&local, &indexed), true, notice); }
        }
    }
}

// Keep just the current directory stack. Never chase junctions or hydrate cloud placeholders.
struct Walk {
    stack: Vec<std::fs::ReadDir>,
    hidden: bool,
    protected: bool,
    skipped: usize,
}

impl Walk {
    fn new(root: &Path) -> Self {
        let (hidden, protected) = crate::shell::hidden_settings();
        let stack: Vec<_> = std::fs::read_dir(root).into_iter().collect();
        Self { skipped: usize::from(stack.is_empty()), stack, hidden, protected }
    }

    fn next(&mut self, cancelled: &impl Fn() -> bool) -> Option<Entry> {
        while !cancelled() {
            let Some(child) = self.stack.last_mut()?.next() else { self.stack.pop(); continue; };
            let Ok((file, meta)) = child.and_then(|f| Ok((f.path(), f.metadata()?))) else {
                self.skipped += 1;
                continue;
            };
            use windows::Win32::Storage::FileSystem::*;
            let flags = meta.file_attributes();
            let skip = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
            if flags & skip.0 != 0
                || (!self.hidden && flags & FILE_ATTRIBUTE_HIDDEN.0 != 0)
                || (!self.protected && flags & FILE_ATTRIBUTE_SYSTEM.0 != 0) { continue; }
            if meta.is_dir() && self.stack.len() < 96 {
                match std::fs::read_dir(&file) {
                    Ok(dir) => self.stack.push(dir),
                    Err(_) => self.skipped += 1,
                }
            }
            return Some(Entry {
                name: file.file_name()?.to_string_lossy().into_owned(),
                path: file.to_string_lossy().into_owned(), directory: meta.is_dir(),
                size: meta.is_file().then_some(Size::Exact(meta.len())), modified: meta.last_write_time(),
                kind: if meta.is_dir() { "Folder" } else { "File" }.into(),
                hidden: flags & FILE_ATTRIBUTE_HIDDEN.0 != 0, from: None,
            });
        }
        None
    }
}

/// Files below `root` with `phrase` in them, as they are found. Text and Office documents come
/// first, with the pictures and PDFs read by an earlier search; then the others are read, the
/// newest first. `report` hears of every file looked at, and ends the search with `false`.
/// Returns how many could not be read.
pub fn contents(root: &Path, phrase: &str, cancelled: &impl Fn() -> bool,
    mut report: impl FnMut(Option<Entry>, Notice) -> bool) -> usize {
    let mut walk = Walk::new(root);
    let mut bytes = Vec::new();
    let words = plain(phrase);
    let phrase = phrase.to_lowercase();
    let mut count = 0;
    let mut known = None;
    let mut unread = Vec::new();
    const MAX: u64 = 8 << 20;
    while let Some(entry) = walk.next(cancelled) {
        if entry.directory { continue; }
        let found = if words::readable(Path::new(&entry.path), entry.size.and_then(Size::exact)) {
            match known.get_or_insert_with(|| Known::new(Some(root), &words)).found(&as_read(&entry)) {
                Some(found) => found,
                None => { unread.push(entry); continue; }
            }
        } else {
            if entry.size.and_then(Size::exact).is_some_and(|n| n > MAX) { continue; }
            bytes.clear();
            match std::fs::File::open(&entry.path).and_then(|file| file.take(MAX + 1).read_to_end(&mut bytes)) {
                Ok(n) if n > MAX as usize => false,
                Ok(_) => match crate::document::contains(Path::new(&entry.path), &bytes, &phrase, cancelled) {
                    Some(Ok(found)) => found,
                    Some(Err(_)) => { walk.skipped += 1; false }
                    None => !bytes.contains(&0)
                        && std::str::from_utf8(&bytes).is_ok_and(|s| s.to_lowercase().contains(&phrase)),
                },
                Err(_) => { walk.skipped += 1; false }
            }
        };
        count += 1;
        if !report(found.then_some(entry), Notice::Text(count)) { return walk.skipped; }
    }
    if cancelled() { return walk.skipped; }
    if let Some(known) = known && let Err(e) = known.tidy() {
        log::warn!("the words read earlier: {e:#}");
    }
    unread.sort_by_key(|e| std::cmp::Reverse(e.modified));
    walk.skipped + read(&unread, &words, cancelled, report)
}

/// Reads pictures and PDFs, and keeps their words. Returns how many could not be read.
fn read(entries: &[Entry], phrase: &str, cancelled: &impl Fn() -> bool,
    mut report: impl FnMut(Option<Entry>, Notice) -> bool) -> usize {
    let files: Vec<_> = entries.iter().map(as_read).collect();
    let (mut done, mut skipped) = (0, 0);
    words::read_all(&files, cancelled, |file, words| {
        done += 1;
        skipped += usize::from(words.is_none());
        let found = words.is_some_and(|words| words.contains(phrase));
        let entry = found.then(|| entries.iter().find(|entry| Path::new(&entry.path) == file.path)).flatten();
        report(entry.cloned(), Notice::Reading(done, files.len()))
    });
    skipped
}

fn as_read(entry: &Entry) -> File {
    // Windows counts tenths of microseconds, from 1601.
    let modified = (entry.modified / 10_000_000).saturating_sub(11_644_473_600);
    File { path: (&entry.path).into(), size: entry.size.and_then(Size::exact).unwrap_or_default(), modified }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_app::{picture, pdf, glaze_ui::Image};

    /// A PDF of one page: words, or a picture (JPEG) over all of it.
    fn sheet(words: &str, scan: Option<(&Image, &[u8])>) -> Vec<u8> {
        let draw = match scan {
            Some(_) => "q 595 0 0 842 0 0 cm /P Do Q".to_owned(),
            None => format!("BT /F1 28 Tf 60 700 Td ({words}) Tj ET"),
        };
        let mut objects: Vec<Vec<u8>> = vec![
            b"<</Type/Catalog/Pages 2 0 R>>".into(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
            b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<</Font<</F1 5 0 R>>/XObject<</P 6 0 R>>>>/Contents 4 0 R>>".into(),
            format!("<</Length {}>>stream\n{draw}\nendstream", draw.len()).into(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
        ];
        if let Some((image, jpeg)) = scan {
            let mut object = format!("<</Type/XObject/Subtype/Image/Width {}/Height {}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode/Length {}>>stream\n",
                image.width, image.height, jpeg.len()).into_bytes();
            object.extend(jpeg);
            object.extend(b"\nendstream");
            objects.push(object);
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut places = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            places.push(out.len());
            out.extend(format!("{} 0 obj", i + 1).bytes());
            out.extend(object);
            out.extend(b"endobj\n");
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for place in places { out.extend(format!("{place:010} 00000 n \n").bytes()); }
        out.extend(format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF", objects.len() + 1).bytes());
        out
    }

    /// The names found, and how many files had to be read for it.
    fn search(root: &Path, phrase: &str) -> (Vec<String>, usize) {
        let (mut names, mut read) = (Vec::new(), 0);
        let skipped = contents(root, phrase, &|| false, |entry, notice| {
            names.extend(entry.map(|e| e.name));
            if let Notice::Reading(done, _) = notice { read = done; }
            true
        });
        assert_eq!(skipped, 0);
        names.sort();
        (names, read)
    }

    /// With Windows' real components, on files made here.
    #[test]
    fn words_in_pdfs_and_pictures_are_found_and_read_only_once() -> anyhow::Result<()> {
        let root = std::env::temp_dir().join(format!("glaze-words-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inside"))?;
        std::fs::write(root.join("report.pdf"), sheet("Quarterly Winter report", None))?;
        // Its page, drawn, is a picture with the same words, and that picture in a PDF is a scan.
        let page = pdf::load(&root.join("report.pdf"), None)?.unwrap().draw(0, 1200)?;
        picture::save(&page, &root.join("inside").join("page.png"))?;
        let jpeg = picture::encode(&page, picture::Format::Jpeg)?;
        std::fs::write(root.join("scan.pdf"), sheet("", Some((&page, &jpeg))))?;

        let all = vec!["page.png".to_owned(), "report.pdf".into(), "scan.pdf".into()];
        assert_eq!(search(&root, "winter REPORT"), (all.clone(), 3));
        assert_eq!(search(&root, "Quarterly"), (all.clone(), 0), "read once");
        assert_eq!(search(&root, "summer"), (vec![], 0));

        // A changed file is read again, and one that is gone leaves nothing behind.
        std::fs::write(root.join("report.pdf"), sheet("Another Summer", None))?;
        std::fs::remove_file(root.join("scan.pdf"))?;
        assert_eq!(search(&root, "summer"), (vec!["report.pdf".into()], 1));
        assert_eq!(search(&root, "quarterly"), (vec!["page.png".into()], 0));
        let kept = std::fs::read_to_string(glaze_tweaks::palette::local_dir()?.join("words.jsonl"))?;
        let ours = kept.lines().filter(|l| l.contains(&format!("glaze-words-{}", std::process::id()))).count();
        assert_eq!(ours, 2, "{kept}");
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
