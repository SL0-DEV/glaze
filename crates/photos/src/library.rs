//! The library: the pictures in one place, newest first, in months.
use crate::{
    app::{Message, Photos},
    narrow::{self, Rule},
};
use glaze_app::{
    Handle, Pool, Window, files,
    glaze_ui::{
        Image, Role, TextRole,
        el::{self, Align, El, Handled, Justify, KeyCode, Transition, Tx, VirtualRows, col, row, text, token},
        icons::Icon,
    },
    kit::{Button, ButtonKind},
    parts::{self, TitleBar},
    picture, when,
    words,
};
use glaze_index::words::{File, Known, plain};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    ops::Range,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use windows::Win32::UI::Shell::{
    FOLDERID_CameraRoll, FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Pictures, FOLDERID_Screenshots,
};

/// More than this and a folder is somebody's archive, not a library to scroll.
const MOST: usize = 60_000;
const SIDEBAR: f32 = 224.0;
/// The line over a month or a day.
const MONTH: f32 = 52.0;
const PAD: f32 = 24.0;
const GAP: f32 = 8.0;
/// Tile sides to aim for; the columns then share the width exactly.
const SIZES: [f32; 3] = [116.0, 164.0, 232.0];

/// A picture file.
#[derive(Debug, Clone, PartialEq)]
pub struct Photo {
    pub path: PathBuf,
    pub changed: SystemTime,
    pub bytes: u64,
}
impl Photo {
    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }
    /// As the words read in it are kept.
    fn as_read(&self) -> File {
        File::new(self.path.clone(), self.bytes, self.changed)
    }
    /// One file, when it is there.
    pub fn read(path: &Path) -> std::io::Result<Self> {
        let meta = std::fs::metadata(path)?;
        Ok(Self {
            path: path.to_owned(),
            changed: meta.modified()?,
            bytes: meta.len(),
        })
    }
}

/// Somewhere pictures are kept.
#[derive(Debug, Clone)]
pub struct Place {
    glyph: Icon,
    pub name: String,
    pub folder: PathBuf,
    /// Whether its folders count too.
    deep: bool,
    /// All that the file index knows of, on every drive. It has no folder of its own.
    everywhere: bool,
}
impl Place {
    pub fn is_everywhere(&self) -> bool {
        self.everywhere
    }
    /// A folder the person chose.
    pub fn chosen(folder: PathBuf) -> Self {
        let name = folder.file_name().map_or_else(
            || folder.display().to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        Self {
            glyph: Icon::Folder,
            name,
            folder,
            deep: true,
            everywhere: false,
        }
    }
}

/// The places Windows and phones put pictures, without those this PC doesn't have. A drive that
/// takes long to say keeps its place: its pictures come when it answers.
pub fn places() -> Vec<Place> {
    use std::{sync::mpsc, time::{Duration, Instant}};
    let (asked, missing) = mpsc::channel();
    let ids = [FOLDERID_Pictures, FOLDERID_CameraRoll, FOLDERID_Screenshots, FOLDERID_Downloads, FOLDERID_Desktop];
    std::thread::spawn(move || ids.iter().try_for_each(|id| asked.send(files::known(id).is_none())));
    let until = Instant::now() + Duration::from_millis(300);
    let missing: Vec<bool> = ids
        .iter()
        .map(|_| missing.recv_timeout(until.saturating_duration_since(Instant::now())).unwrap_or(false))
        .collect();
    [
        (Icon::Images, "Pictures", &FOLDERID_Pictures, true),
        (Icon::Camera, "Camera Roll", &FOLDERID_CameraRoll, true),
        (Icon::Desktop, "Screenshots", &FOLDERID_Screenshots, true),
        (Icon::Download, "Downloads", &FOLDERID_Downloads, false),
        (Icon::Apps, "Desktop", &FOLDERID_Desktop, false),
    ]
    .into_iter()
    .zip(missing)
    .filter(|(_, missing)| !missing)
    .filter_map(|((glyph, name, id, deep), _)| {
        Some(Place {
            glyph,
            name: name.into(),
            folder: files::meant(id)?,
            deep,
            everywhere: false,
        })
    })
    .chain(indexed().then(|| Place {
        glyph: Icon::Images,
        name: "Everything".into(),
        folder: PathBuf::new(),
        deep: true,
        everywhere: true,
    }))
    .collect()
}

/// Whether the file index is there to ask. It says so at once when it isn't.
fn indexed() -> bool {
    glaze_index::pipe::request(&glaze_index::Request::Status, 100).is_ok_and(|status| status.entries > 0)
}

/// Every picture and video of the person's on this PC, by the file index, handed over as they
/// come: the newest at once, the rest in a few goes. Small ones are icons. Stops when `wanted`
/// says so.
fn everywhere(without: &[PathBuf], wanted: impl Fn() -> bool, mut more: impl FnMut(Vec<Photo>)) -> anyhow::Result<()> {
    use std::time::{Duration, Instant};
    const PAGE: usize = 1000;
    const LEAST: u64 = 24 * 1024;
    /// The index looks through every folder for the first page, and may be busy just then.
    const PATIENCE: u32 = 20_000;
    const EVERY: Duration = Duration::from_millis(600);
    let endings: Vec<String> = picture::ENDINGS
        .iter()
        .chain(glaze_app::media::VIDEO)
        .filter(|ending| **ending != "ico")
        .map(|ending| (*ending).to_owned())
        .collect();
    let without: Vec<String> = without.iter().map(|folder| folder.to_string_lossy().into_owned()).collect();
    let (mut skip, mut found, mut shown) = (0, Vec::new(), None::<Instant>);
    while wanted() {
        let page = glaze_index::Request::Newest {
            endings: endings.clone(),
            least: LEAST,
            skip,
            limit: PAGE,
            without: without.clone(),
        };
        let page = glaze_index::pipe::request(&page, PATIENCE)?;
        let hits = page.hits.len();
        found.extend(page.hits.into_iter().map(|hit| Photo {
            changed: SystemTime::UNIX_EPOCH + Duration::from_secs(hit.modified.into()),
            bytes: hit.size,
            path: hit.path.into(),
        }));
        skip += PAGE;
        // An index from before `total` says it is over with a short page.
        let over = skip >= MOST || page.total.map_or(hits < PAGE, |total| skip >= total);
        if over || shown.is_none_or(|at| at.elapsed() >= EVERY) {
            more(std::mem::take(&mut found));
            shown = Some(Instant::now());
        }
        if over {
            break;
        }
    }
    Ok(())
}

/// The pictures in a folder, newest first. Folders it may not read, hidden files and links are
/// passed over.
pub fn scan(folder: &Path, deep: bool) -> Vec<Photo> {
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    let (mut found, mut folders) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let (Ok(kind), Ok(meta)) = (entry.file_type(), entry.metadata()) else {
                continue;
            };
            if meta.file_attributes() & HIDDEN_OR_SYSTEM != 0 || kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                if deep {
                    folders.push(path);
                }
            } else if (picture::is_picture(&path) || video(&path))
                && let Ok(changed) = meta.modified()
            {
                found.push(Photo {
                    path,
                    changed,
                    bytes: meta.len(),
                });
                if found.len() == MOST {
                    folders.clear();
                    break;
                }
            }
        }
    }
    newest_first(&mut found);
    found
}

fn newest_first(photos: &mut [Photo]) {
    photos.sort_by(|a, b| b.changed.cmp(&a.changed).then_with(|| a.path.cmp(&b.path)));
}

/// One row of the grid.
#[derive(Debug, Clone, PartialEq)]
enum Line {
    Month(String, usize),
    Tiles(Range<usize>),
}

/// Rows of `columns` pictures under their months. `month` names the one a time is in.
fn lines(photos: &[Photo], columns: usize, month: impl Fn(SystemTime) -> String) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < photos.len() {
        let name = month(photos[start].changed);
        let end = start + photos[start..].partition_point(|p| month(p.changed) == name);
        lines.push(Line::Month(name, end - start));
        for first in (start..end).step_by(columns) {
            lines.push(Line::Tiles(first..(first + columns).min(end)));
        }
        start = end;
    }
    lines
}

/// Small pictures of files, made when one is first in sight and kept while it is likely to be
/// seen again.
pub struct Thumbs {
    pool: Pool<(PathBuf, u32, bool)>,
    pub contain: bool,
    kept: RefCell<Kept>,
}
#[derive(Clone)]
pub enum Small {
    Waiting,
    Ready(Arc<Image>),
    /// The file has no picture to show.
    Nothing,
}
#[derive(Default)]
struct Kept {
    /// Each with when it was last in sight.
    small: HashMap<PathBuf, (Small, u64)>,
    side: u32,
    bytes: usize,
    clock: u64,
}
impl Thumbs {
    const BUDGET: usize = 20 << 20;
    /// Scrolling fast passes hundreds of pictures; only the last ones are still in sight.
    const WAITING: usize = 240;

    pub fn new(handle: &Handle<Message>, threads: usize) -> Self {
        let pool = Pool::new(
            handle,
            "glaze-thumbs",
            threads,
            |(path, side, contain): (PathBuf, u32, bool), handle| {
                let image = picture::thumbnail(&path, side * 2)
                    .or_else(|| picture::open(&path).ok().map(|p| p.image))
                    .map(|image| {
                        if !contain {
                            return picture::cover(&image, side, side);
                        }
                        let k = side as f32 / image.width.max(image.height) as f32;
                        picture::cover(
                            &image,
                            (image.width as f32 * k).round().max(1.) as u32,
                            (image.height as f32 * k).round().max(1.) as u32,
                        )
                    });
                handle.send(Message::Small { path, side, image });
            },
        );
        Self {
            pool,
            contain: false,
            kept: RefCell::default(),
        }
    }
    /// Pictures are wanted `side` device pixels across from now on.
    pub fn size(&self, side: u32) {
        let mut kept = self.kept.borrow_mut();
        if kept.side != side {
            *kept = Kept {
                side,
                clock: kept.clock,
                ..Kept::default()
            };
            drop(kept);
            self.pool.keep(0);
        }
    }
    /// The picture as far as it is. Asks for it the first time.
    pub fn get(&self, path: &Path) -> Small {
        let mut kept = self.kept.borrow_mut();
        let clock = kept.clock;
        if let Some((image, used)) = kept.small.get_mut(path) {
            *used = clock;
            return image.clone();
        }
        kept.small.insert(path.to_owned(), (Small::Waiting, clock));
        self.pool.push((path.to_owned(), kept.side, self.contain));
        for (path, _, _) in self.pool.keep(Self::WAITING) {
            kept.small.remove(&path);
        }
        Small::Waiting
    }
    /// Takes a finished picture, and lets go of those out of sight the longest when it is over
    /// its budget.
    pub fn put(&self, path: PathBuf, side: u32, image: Option<Image>) {
        let mut kept = self.kept.borrow_mut();
        if kept.side != side {
            return;
        }
        let clock = kept.clock;
        let Some(image) = image else {
            kept.small.insert(path, (Small::Nothing, clock));
            return;
        };
        kept.bytes += image.pixels.len();
        kept.small.insert(path, (Small::Ready(Arc::new(image)), clock));
        if kept.bytes <= Self::BUDGET {
            return;
        }
        let mut old: Vec<_> = kept
            .small
            .iter()
            .filter(|(_, (small, used))| matches!(small, Small::Ready(_)) && used + 2 < clock)
            .map(|(path, (_, used))| (*used, path.clone()))
            .collect();
        old.sort();
        for (_, path) in old {
            if kept.bytes <= Self::BUDGET * 3 / 4 {
                break;
            }
            if let Some((Small::Ready(image), _)) = kept.small.remove(&path) {
                kept.bytes -= image.pixels.len();
            }
        }
    }
    /// A file is gone or has changed.
    pub fn forget(&self, path: &Path) {
        let mut kept = self.kept.borrow_mut();
        if let Some((Small::Ready(image), _)) = kept.small.remove(path) {
            kept.bytes -= image.pixels.len();
        }
    }
    /// A new view is being made: what it uses counts as in sight.
    pub fn tick(&self) {
        self.kept.borrow_mut().clock += 1;
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Filter {
    #[default]
    Pictures,
    Recent,
    Stars,
    Videos,
    Screenshots,
}

pub fn video(path: &Path) -> bool {
    glaze_app::media::classify(path) == Some(glaze_app::media::Kind::Video)
}

pub const FAVORITES: &str = "photos-favorites.json";
pub const LEFT_OUT: &str = "photos-left-out.json";

/// The paths kept in one of Photos' files.
fn kept(name: &str) -> BTreeSet<PathBuf> {
    glaze_config::dir()
        .ok()
        .and_then(|dir| std::fs::read(dir.join(name)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Pictures that were never read for the words in them: how many a search has met, and how many
/// of them were read since. A few are read at once, more when that is asked for: thousands take a
/// while.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Inside {
    asked: bool,
    unread: usize,
    read: usize,
}
impl Inside {
    fn reads(self) -> bool {
        self.asked || self.unread <= 100
    }
}

pub struct Library {
    pub history: bool,
    /// How far it is with looking for words inside pictures.
    pub inside: Inside,
    pub source: Arc<Vec<Photo>>,
    pub filter: Filter,
    /// What narrows that down further, and what else could.
    pub rules: Vec<Rule>,
    pub choices: Vec<(Rule, usize)>,
    pub selected: BTreeSet<usize>,
    pub favorites: BTreeSet<PathBuf>,
    pub search: String,
    pub days: bool,
    bursts: HashMap<PathBuf, Vec<Photo>>,
    expanded: bool,
    pub dragging: bool,
    pub generation: u64,
    pub pending: bool,
    pub places: Vec<Place>,
    pub here: usize,
    pub photos: Vec<Photo>,
    pub loading: bool,
    /// It has taken long enough to say so.
    slow: bool,
    /// Why the pictures couldn't be looked up.
    pub failed: bool,
    /// Which scan is the current one.
    pub scan: u64,
    /// The same, for the scans themselves: an older one stops.
    latest: Arc<std::sync::atomic::AtomicU64>,
    /// Everything there is, to have it at once the next time.
    whole: Option<Arc<Vec<Photo>>>,
    /// Folders whose pictures "Everything" is without.
    pub left_out: BTreeSet<PathBuf>,
    size: usize,
    /// The picture the arrow keys are on.
    cursor: usize,
    /// What is shown next isn't the same pictures with more behind them.
    fresh: bool,
    /// The grid begins at its top the next time it is laid out.
    top: bool,
    lines: Vec<Line>,
    dates: Vec<(f32, String)>,
    sticky: usize,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rows: VirtualRows,
    columns: usize,
    side: f32,
}
impl Library {
    pub fn new() -> Self {
        Self {
            places: places(),
            history: false,
            inside: Inside::default(),
            favorites: kept(FAVORITES),
            left_out: kept(LEFT_OUT),
            source: Arc::default(),
            filter: Filter::Pictures,
            rules: Vec::new(),
            choices: Vec::new(),
            selected: BTreeSet::new(),
            search: String::new(),
            days: false,
            bursts: HashMap::new(),
            expanded: false,
            dragging: false,
            generation: 0,
            pending: false,
            here: 0,
            photos: Vec::new(),
            loading: false,
            slow: false,
            failed: false,
            scan: 0,
            latest: Arc::default(),
            whole: None,
            size: 1,
            cursor: 0,
            fresh: true,
            top: true,
            lines: Vec::new(),
            dates: vec![],
            sticky: 0,
            cancel: Arc::default(),
            rows: VirtualRows::new(88.),
            columns: 1,
            side: SIZES[1],
        }
    }
    pub fn place(&self) -> Option<&Place> {
        self.places.get(self.here)
    }
    /// Shows a folder, adding it to the sidebar when it isn't there.
    pub fn go(&mut self, folder: PathBuf) {
        self.here = self.places.iter().position(|p| p.folder == folder).unwrap_or_else(|| {
            self.places.push(Place::chosen(folder));
            self.places.len() - 1
        });
    }
    /// The place with every picture on this PC, while the file index runs.
    pub fn everything(&self) -> Option<usize> {
        self.places.iter().position(|place| place.everywhere)
    }
    pub fn copy_reading(&self, path: PathBuf, handle: &Handle<Message>, owner: isize) {
        handle.spawn("copy-history-text", move |h| {
            let result = (|| -> anyhow::Result<()> {
                let value = glaze_app::ocr::text(&glaze_app::ocr::quick(&picture::open(&path)?.image)?);
                anyhow::ensure!(!value.is_empty(), "No text found. Try a clearer picture.");
                picture::copy_text(windows::Win32::Foundation::HWND(owner as _), &value)
            })();
            h.send(match result {
                Ok(()) => Message::Say(Icon::Copy, "Copied text".into(), None),
                Err(e) => Message::Say(Icon::Warning, e.to_string(), None),
            });
        });
    }
    pub fn load(&mut self, handle: &Handle<Message>) {
        use std::sync::atomic::Ordering;
        let Some(place) = self.place().cloned() else { return };
        self.scan += 1;
        (self.loading, self.slow, self.failed) = (true, false, false);
        let scan_id = self.scan;
        self.latest.store(scan_id, Ordering::Relaxed);
        if !place.everywhere {
            return handle.spawn("glaze-scan", move |handle| {
                let photos = scan(&place.folder, place.deep);
                handle.send(Message::Scanned { scan: scan_id, first: true, photos: Some(photos), last: true });
            });
        }
        let known = self.whole.clone().filter(|_| self.source.is_empty());
        if let Some(whole) = &known {
            self.source = whole.clone();
            self.filter(handle);
        }
        let (latest, without) = (self.latest.clone(), self.left_out.iter().cloned().collect::<Vec<_>>());
        // What is there already is only replaced once all of the new is known.
        let whole = !self.source.is_empty();
        handle.spawn("glaze-scan", move |handle| {
            let wanted = || latest.load(Ordering::Relaxed) == scan_id;
            let (mut first, mut all) = (true, Vec::new());
            let result = everywhere(&without, wanted, |photos| {
                if whole {
                    all.extend(photos);
                } else {
                    let first = std::mem::take(&mut first);
                    handle.send(Message::Scanned { scan: scan_id, first, photos: Some(photos), last: false });
                }
            });
            if let Err(error) = &result {
                log::warn!("asking the file index for pictures: {error:#}");
            }
            let photos = match result {
                Ok(()) if whole => Some(all),
                Ok(()) => Some(Vec::new()),
                Err(_) => None,
            };
            handle.send(Message::Scanned { scan: scan_id, first: whole, photos, last: true });
        });
    }
    /// Takes what a scan has found so far; `first` begins anew, `None` is a failed scan.
    pub fn scanned(&mut self, first: bool, photos: Option<Vec<Photo>>, last: bool, handle: &Handle<Message>) {
        self.loading = !last;
        self.failed = photos.is_none() && self.source.is_empty();
        let Some(photos) = photos else { return };
        if first {
            // The same pictures as before are still there: nothing to move for.
            if *self.source == photos && !photos.is_empty() {
                return;
            }
            self.source = Arc::new(photos);
        } else if !photos.is_empty() {
            Arc::make_mut(&mut self.source).extend(photos);
        } else if !self.source.is_empty() {
            self.remember();
            return;
        }
        if last {
            self.remember();
        }
        self.fresh |= first;
        self.sift(handle);
    }
    fn remember(&mut self) {
        if self.place().is_some_and(|place| place.everywhere) {
            self.whole = Some(self.source.clone());
        }
    }
    /// Takes a folder's pictures out of "Everything", or back in.
    pub fn leave_out(&mut self, folder: PathBuf, handle: &Handle<Message>) {
        if self.left_out.remove(&folder) {
            // They have to be looked up again.
            self.whole = None;
            return self.load(handle);
        }
        Arc::make_mut(&mut self.source).retain(|photo| !photo.path.starts_with(&folder));
        // A folder in it needs no line of its own any more.
        self.left_out.retain(|inner| !inner.starts_with(&folder));
        self.left_out.insert(folder);
        self.remember();
        self.selected.clear();
        self.sift(handle);
    }
    /// The folders a picture is in that can be left out, the nearest first, and how many of the
    /// pictures each has.
    pub fn folders_of(&self, path: &Path) -> Vec<(PathBuf, usize)> {
        // A drive and a person's own folder hold everything.
        let person = files::known(&windows::Win32::UI::Shell::FOLDERID_Profile);
        path.ancestors()
            .skip(1)
            .take_while(|folder| folder.parent().is_some() && person.as_deref().is_none_or(|p| !p.starts_with(folder)))
            .take(6)
            .map(|folder| (folder.to_owned(), self.source.iter().filter(|p| p.path.starts_with(folder)).count()))
            .collect()
    }
    pub fn filter(&mut self, handle: &Handle<Message>) {
        self.fresh = true;
        self.sift(handle);
    }
    fn sift(&mut self, handle: &Handle<Message>) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        self.cancel = Arc::default();
        let cancel = self.cancel.clone();
        self.pending = false;
        self.generation += 1;
        let (generation, source, filter, query, stars) = (
            self.generation,
            self.source.clone(),
            self.filter,
            self.search.to_lowercase(),
            self.favorites.clone(),
        );
        let (history, rules) = (self.history, self.rules.clone());
        self.inside = Inside { asked: self.inside.asked && !query.is_empty(), ..Inside::default() };
        let asked = self.inside.asked;
        handle.spawn("filter-photos", move |h| {
            let mut photos = if filter == Filter::Stars {
                stars.iter().filter_map(|p| Photo::read(p).ok()).collect()
            } else {
                source.as_ref().clone()
            };
            if history {
                photos.truncate(100);
            }
            let phrase = Some(plain(&query)).filter(|phrase| phrase.chars().count() >= 3);
            let mut known = phrase.as_ref().map(|phrase| Known::new(None, phrase));
            let mut unread = Vec::new();
            photos.retain(|photo| {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return false;
                }
                let is_video = video(&photo.path);
                if !history && (filter == Filter::Videos) != is_video {
                    return false;
                }
                if filter == Filter::Screenshots && !photo.name().to_lowercase().contains("screenshot") {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                if photo.name().to_lowercase().contains(&query) {
                    return true;
                }
                let t = when::local(photo.changed);
                if format!("{:04}-{:02}-{:02} {}", t.wYear, t.wMonth, t.wDay, when::month(&t))
                    .to_lowercase()
                    .contains(&query)
                {
                    return true;
                }
                if is_video {
                    return false;
                }
                let camera = |photo: &Photo| picture::metadata(&photo.path).ok()?.camera;
                if !history && query.len() >= 3 && camera(photo).is_some_and(|s| s.to_lowercase().contains(&query)) {
                    return true;
                }
                let Some(known) = &mut known else { return false };
                known.found(&photo.as_read()).unwrap_or_else(|| {
                    if words::readable(&photo.path, Some(photo.bytes)) {
                        unread.push(photo.as_read());
                    }
                    false
                })
            });
            let cancelled = || cancel.load(std::sync::atomic::Ordering::Relaxed);
            let show = |mut photos: Vec<Photo>, inside| {
                newest_first(&mut photos);
                if filter == Filter::Recent {
                    photos.truncate(200);
                }
                let choices = narrow::narrow(&mut photos, &rules, SystemTime::now());
                if !cancelled() {
                    h.send(Message::Filtered(generation, photos, choices, inside));
                }
            };
            let mut inside = Inside { asked, unread: unread.len(), read: 0 };
            let Some(phrase) = phrase.filter(|_| inside.reads() && !unread.is_empty()) else { return show(photos, inside) };
            show(photos.clone(), inside);
            unread.sort_by_key(|file| std::cmp::Reverse(file.modified));
            let mut told = Instant::now();
            words::read_all(&unread, &cancelled, |file, words| {
                inside.read += 1;
                if words.is_some_and(|words| words.contains(&phrase)) {
                    photos.extend(Photo::read(&file.path));
                }
                // The grid is laid out again with each.
                if told.elapsed() > Duration::from_millis(400) || inside.read == inside.unread {
                    told = Instant::now();
                    show(photos.clone(), inside);
                }
                true
            });
        });
    }
    /// Shows these. More of the same behind what is there leaves the place in the grid and what
    /// is selected alone.
    pub fn set_results(&mut self, photos: Vec<Photo>) {
        self.bursts.clear();
        self.photos.clear();
        if std::mem::take(&mut self.fresh) {
            self.selected.clear();
            self.cursor = 0;
            self.top = true;
        }
        for p in photos {
            if !self.expanded
                && !video(&p.path)
                && let Some(first) = self.photos.last()
                && one_burst(first, &p)
            {
                self.bursts
                    .entry(first.path.clone())
                    .or_insert_with(|| vec![first.clone()])
                    .push(p);
            } else {
                self.photos.push(p);
            }
        }
    }
    pub fn resize(&mut self, delta: i16, window: &Window, thumbs: &Thumbs) {
        let size = (self.size as i32 + delta.signum() as i32).clamp(0, 2) as usize;
        if size != self.size {
            self.size = size;
            self.arrange(window, thumbs);
        }
    }
    pub fn scrolled(&mut self, offset: f32) -> bool {
        let index = self.dates.partition_point(|(top, _)| *top <= offset);
        std::mem::replace(&mut self.sticky, index) != index
    }
    pub fn focused(&self) -> Option<&Photo> {
        self.photos.get(self.selected.first().copied().unwrap_or(self.cursor))
    }
    pub fn chosen(&self) -> Vec<Photo> {
        self.selected
            .iter()
            .filter_map(|i| self.photos.get(*i).cloned())
            .collect()
    }
    pub fn burst(&self, index: usize) -> Option<Vec<Photo>> {
        self.bursts.get(&self.photos.get(index)?.path).cloned()
    }
    pub fn show_history(&mut self, dir: PathBuf) {
        self.places = vec![Place::chosen(dir)];
        self.history = true;
        self.expanded = true;
        self.days = true;
    }
    /// Lays the grid out again for new pictures or another width.
    pub fn arrange(&mut self, window: &Window, thumbs: &Thumbs) {
        let rail = if self.photos.len() >= 20 { 38. } else { 0. };
        let sidebar = if self.history { parts::SHEET_GAP } else { SIDEBAR } + parts::SHEET_GAP;
        let room = (window.size().0 - sidebar - PAD * 2.0 - rail).max(SIZES[0]);
        self.columns = ((room + GAP) / (SIZES[self.size] + GAP)).round().max(1.0) as usize;
        self.side = ((room + GAP) / self.columns as f32 - GAP).floor();
        thumbs.size((self.side * window.scale()).ceil().max(1.0) as u32);
        self.lines = lines(&self.photos, self.columns, |at| {
            if self.days {
                when::date(&when::local(at))
            } else {
                when::month(&when::local(at))
            }
        });
        self.dates.clear();
        self.sticky = 0;
        let mut offset = 0.;
        for line in &self.lines {
            match line {
                Line::Month(date, _) => {
                    offset += MONTH;
                    self.dates.push((offset, date.clone()));
                }
                Line::Tiles(_) => offset += self.side + GAP,
            }
        }
        self.rows.set_keys(self.lines.iter().map(|line| match line {
            Line::Month(name, _) => format!("month/{name}"),
            Line::Tiles(range) => row_key(range.start),
        }));
        self.rows.invalidate();
        if std::mem::take(&mut self.top)
            && let Some(Line::Month(name, _)) = self.lines.first()
        {
            self.rows.reveal(format!("month/{name}"));
        }
        self.cursor = self.cursor.min(self.photos.len().saturating_sub(1));
    }
    /// Puts the grid where picture `index` can be seen, for coming back from it.
    pub fn reveal(&mut self, index: usize) {
        self.cursor = index;
        let line = self.lines.iter().find_map(|line| match line {
            Line::Tiles(range) if range.contains(&index) => Some(range.start),
            _ => None,
        });
        if let Some(first) = line {
            self.rows.reveal(row_key(first));
        }
    }
    /// The picture above or below in the grid, which months interrupt.
    fn vertical(&self, down: bool) -> usize {
        let tiles: Vec<&Range<usize>> = self
            .lines
            .iter()
            .filter_map(|line| {
                if let Line::Tiles(range) = line {
                    Some(range)
                } else {
                    None
                }
            })
            .collect();
        let Some(at) = tiles.iter().position(|range| range.contains(&self.cursor)) else {
            return 0;
        };
        let column = self.cursor - tiles[at].start;
        let next = if down { at + 1 } else { at.wrapping_sub(1) };
        tiles
            .get(next)
            .map_or(self.cursor, |range| (range.start + column).min(range.end - 1))
    }
}

fn row_key(first: usize) -> String {
    format!("row/{first}")
}
fn tile_key(photo: &Photo) -> String {
    format!("photo/{}", photo.path.display())
}

pub fn view(m: &Photos) -> El<Photos> {
    let library = &m.library;
    m.thumbs.tick();
    let mut side = parts::sidebar(SIDEBAR);
    let everything = library.everything();
    if let Some(at) = everything {
        side = side.child(parts::place(
            Icon::Images,
            "Everything",
            None,
            library.here == at && library.filter == Filter::Pictures,
            move |m: &mut Photos| m.visit(at),
        ));
    }
    for (filter, glyph, name) in [
        (Filter::Recent, Icon::Clock, "Recent"),
        (Filter::Stars, Icon::Heart, "Favorites"),
        (Filter::Screenshots, Icon::Desktop, "Screenshots"),
        (Filter::Videos, Icon::Video, "Videos"),
    ] {
        side = side.child(parts::place(
            glyph,
            name,
            None,
            library.filter == filter,
            // These are about the whole PC, where the file index knows it.
            move |m: &mut Photos| {
                if let Some(at) = everything.filter(|at| *at != m.library.here) {
                    m.visit(at);
                }
                m.library.filter = filter;
                m.library.filter(&m.handle);
            },
        ));
    }
    side = side.child(parts::heading("Folders"));
    // With the whole PC known, "Screenshots" above has that folder's pictures too.
    let twice = |place: &Place| everything.is_some() && place.name == "Screenshots";
    for (i, place) in library.places.iter().enumerate().filter(|(_, place)| !place.everywhere && !twice(place)) {
        side = side.child(
            parts::place(
                place.glyph,
                place.name.clone(),
                None,
                i == library.here && library.filter == Filter::Pictures,
                move |m: &mut Photos| m.visit(i),
            )
            // An opened folder may be called "Pictures" too.
            .key(format!("place/{i}")),
        );
    }
    let mut side = side.child(el::el().h(8.0)).child(parts::place(
        Icon::Add,
        "Open folder…",
        None,
        false,
        Photos::pick_folder,
    ));
    if everything.is_some() && !library.left_out.is_empty() {
        side = side.child(
            parts::place(glaze_app::icons::EYE_OFF, "Left out", Some(library.left_out.len()), false, |m: &mut Photos| {
                m.leaving = Some(Leaving::Back)
            })
            .key("left-out")
            .tooltip("Folders whose pictures aren't shown"),
        );
    }
    let search = glaze_app::kit::SearchField::new("")
        .key("search")
        .placeholder("Name, date or words")
        .value(library.search.clone())
        .on_input(|m: &mut Photos, value| {
            m.library.search = value.into();
            m.library.generation += 1;
            m.library.pending = true;
        })
        .build()
        .w(SIDEBAR - 20.);
    let side = col()
        .w(SIDEBAR)
        .h_full()
        .pad_y(10.)
        .align(Align::Center)
        .child(search)
        .child(
            side.fill(el::Paint::Theme(|t| t.color.surface.with_alpha(0.)))
                .h(0.)
                .grow(1.),
        );
    let mut title = TitleBar::new(if library.history { "Capture history" } else { "Photos" })
        .trailing(parts::tool(Icon::Refresh, "Look again (F5)", |m: &mut Photos| {
            m.reload()
        }))
        .trailing(parts::tool(Icon::Photo, "Open a picture (Ctrl+O)", Photos::pick_file));
    let selected = library.selected.len();
    if library.history {
        title = title.centre(
            glaze_app::kit::SearchField::new("")
                .key("search")
                .placeholder("Name or text")
                .value(library.search.clone())
                .on_input(|m: &mut Photos, value| {
                    m.library.search = value.into();
                    m.library.generation += 1;
                    m.library.pending = true;
                })
                .build()
                .w(if m.window.size().0 < 900. { 198. } else { 318. }),
        );
    }
    if selected > 0 {
        title = title.detail(format!("{selected} selected")).trailing(parts::tool(
            Icon::Close,
            "Clear selection (Esc)",
            |m: &mut Photos| m.library.selected.clear(),
        ));
        if library.filter != Filter::Videos && !library.history {
            title = title.trailing(parts::tool(Icon::Download, "Save copies (Ctrl+S)", Photos::save_copy));
        }
        if selected == 2 && !library.history && library.filter != Filter::Videos {
            title = title.centre(Button::new("Compare").key("compare").on_press(Photos::compare).build());
        }
    }
    let mut tools = row().h(58.).align(Align::Center).pad_x(PAD).gap(8.);
    let name = match library.filter {
        Filter::Pictures => library.place().map(|p| p.name.clone()).unwrap_or_default(),
        Filter::Recent => "Recent".into(),
        Filter::Videos => "Videos".into(),
        Filter::Stars => "Favorites".into(),
        Filter::Screenshots => "Screenshots".into(),
    };
    let name = if library.sticky > 0 {
        library.dates[library.sticky - 1].1.clone()
    } else {
        name
    };
    tools = tools
        .child(text(name).font(TextRole::Title3).min_w(0.))
        .child(
            text(match (library.photos.len(), library.loading) {
                (0, true) => "Looking…".into(),
                // More come in below.
                (n, true) => format!("{}…", parts::count(n)),
                (n, false) => parts::count(n),
            })
            .color(token::SECONDARY)
            .grow(1.),
        )
        .children(look_inside(library.inside))
        .child(narrow::button(m))
        // Ctrl and the wheel do the same.
        .children((m.window.size().0 >= 700.).then(|| size_switch(library.size)))
        .child(parts::chosen(
            parts::tool(Icon::Layers, "Stack bursts", |m: &mut Photos| {
                m.library.expanded = !m.library.expanded;
                m.library.filter(&m.handle);
            }),
            !library.expanded,
        ))
        .child(
            glaze_app::kit::Segmented::new("Group by", ["Month", "Day"], library.days as usize)
                .on_change(|m: &mut Photos, i| {
                    m.library.days = i == 1;
                    m.library.arrange(&m.window, &m.thumbs);
                })
                .build()
                .w(140.),
        );
    let mut body = col()
        .h_full()
        .min_w(0.)
        .grow(1.)
        .children((!library.history).then_some(tools))
        .child(
            row()
                .h(0.)
                .grow(1.)
                .child(content(m).grow(1.).min_w(0.))
                .child(scrubber(library)),
        );
    if library.pending {
        body = body.child(
            el::el()
                .absolute(0., 0.)
                .key(format!("search/{}", library.generation))
                .on_timeout(std::time::Duration::from_millis(280), |m: &mut Photos| {
                    m.library.filter(&m.handle)
                }),
        );
    }
    parts::page(
        &m.window,
        title,
        row()
            .h_full()
            .children((!library.history).then_some(side))
            .child(parts::sheet(body, !library.history)),
    )
}

fn scrubber(library: &Library) -> El<Photos> {
    if library.photos.len() < 20 {
        return el::el();
    }
    let mut rail = col().w(38.).pad_y(14.).justify(Justify::Between);
    let n = library.photos.len();
    let date = |at: usize| when::local(library.photos[at].changed);
    // Years when the pictures cover several, months otherwise. A stop in the same one is a dash.
    let years = date(0).wYear != date(n - 1).wYear;
    let mut last = String::new();
    for i in 0..8 {
        let at = (n - 1) * i / 7;
        let date = date(at);
        let name = if years { date.wYear.to_string() } else { when::month(&date).chars().take(3).collect() };
        let mark = if name == last {
            el::el().w(12.).h(2.).fill(token::TERTIARY)
        } else {
            text(name.clone()).font(TextRole::Caption).color(token::SECONDARY)
        };
        last = name;
        rail = rail.child(
            row()
                .h(26.)
                .align(Align::Center)
                .justify(Justify::Center)
                .key(format!("date/{i}"))
                .tooltip(format!("{} {}", date.wDay, when::month(&date)))
                .role(Role::Button)
                .on_press(move |m: &mut Photos| m.library.reveal(at))
                .child(mark),
        );
    }
    rail.on_drag(|m: &mut Photos, _, y| {
        let at = (m.library.photos.len().saturating_sub(1) as f32 * y).round() as usize;
        m.library.reveal(at);
    })
}

fn size_switch(size: usize) -> El<Photos> {
    let step = |glyph, label: &'static str, to: Option<usize>| {
        let tool = parts::tool(glyph, label, move |m: &mut Photos| {
            if let Some(size) = to {
                m.library.size = size;
                m.library.arrange(&m.window, &m.thumbs);
            }
        });
        parts::enabled(tool, to.is_some())
    };
    row()
        .child(step(Icon::Remove, "Smaller", size.checked_sub(1)))
        .child(step(Icon::Add, "Larger", Some(size + 1).filter(|s| *s < SIZES.len())))
}

fn content(m: &Photos) -> El<Photos> {
    let library = &m.library;
    if library.history && library.photos.is_empty() && !library.loading && library.search.is_empty() {
        return parts::empty(
            Icon::Camera,
            "No saved captures",
            "Save a screenshot or recording and refresh with F5.",
            None,
        );
    }
    if library.photos.is_empty() && !library.search.is_empty() {
        return parts::empty(
            Icon::Search,
            "No matches",
            "Try another name, date, file type, camera or words inside.",
            (!library.rules.is_empty()).then(unfiltered),
        );
    }
    if library.photos.is_empty() && !library.loading && !library.rules.is_empty() {
        return parts::empty(
            glaze_app::icons::FUNNEL,
            "Nothing fits the filter",
            "There are no such pictures here.",
            Some(unfiltered()),
        );
    }
    if library.photos.is_empty() {
        return if library.loading {
            waiting(library)
        } else if library.failed {
            parts::empty(
                Icon::Images,
                "Couldn't look through this PC",
                "The file index didn't answer. It may still be starting.",
                Some(Button::new("Try again").key("again").kind(ButtonKind::Gray).on_press(Photos::reload).build()),
            )
        } else {
            let (title, note) = match library.filter {
                Filter::Stars => ("No favorites yet", "Press the heart on a picture to keep it here."),
                Filter::Videos => ("No videos here", "Recordings and films show up here once there are some."),
                Filter::Screenshots => ("No screenshots yet", "Take one with Win+Shift+S."),
                _ => (
                    "No pictures here",
                    "Pictures saved to this folder show up here. Drop one on the window to open it.",
                ),
            };
            parts::empty(
                Icon::Images,
                title,
                note,
                Some(
                    Button::new("Open folder…")
                        .key("open-folder")
                        .kind(ButtonKind::Gray)
                        .on_press(Photos::pick_folder)
                        .build(),
                ),
            )
        };
    }
    el::variable_list("grid", &library.rows, |i| match &library.lines[i] {
        Line::Month(name, count) => row()
            .h(MONTH)
            .pad_x(PAD)
            .gap(10.0)
            .align(Align::Center)
            .child(
                text(name.clone())
                    .font(TextRole::Headline)
                    .role(Role::Heading)
                    .label(name.clone()),
            )
            .child(text(count.to_string()).font(TextRole::Footnote).color(token::TERTIARY)),
        Line::Tiles(range) => row()
            .h(library.side + GAP)
            .pad_x(PAD)
            .gap(GAP)
            .children(range.clone().map(|index| tile(m, index))),
    })
    .w_full()
    .h_full()
    .on_key(keys)
}

/// Offers to look for the words inside pictures nobody read yet, and says how far that is.
fn look_inside(inside: Inside) -> Option<El<Photos>> {
    let Inside { unread, read, .. } = inside;
    if inside.reads() {
        let going = format!("Reading {} of {}…", parts::count(read), parts::count(unread));
        return (read < unread).then(|| text(going).font(TextRole::Footnote).color(token::SECONDARY));
    }
    let look = Button::new(format!("Look inside {}", parts::counted(unread, "picture", "pictures")))
        .key("look-inside")
        .kind(ButtonKind::Gray)
        .on_press(|m: &mut Photos| {
            m.library.inside.asked = true;
            m.library.sift(&m.handle);
        })
        .build();
    Some(look.tooltip("Looks for the words inside these pictures too. Each is read once, on this PC"))
}

fn unfiltered() -> El<Photos> {
    Button::new("Take the filter off").key("unfiltered").kind(ButtonKind::Gray).on_press(narrow::clear).build()
}

/// Where the pictures will be, while they are looked up. Most folders are read before anyone
/// sees this: it only shows after a moment.
fn waiting(library: &Library) -> El<Photos> {
    if !library.slow {
        return el::el().key(format!("wait/{}", library.scan)).on_timeout(
            std::time::Duration::from_millis(180),
            |m: &mut Photos| m.library.slow = true,
        );
    }
    let tile = || el::el().size(library.side).radius(6.0).fill(token::FILL);
    let rows = (0..3).map(|n| {
        let left = 1.0 - n as f32 * 0.3;
        row().gap(GAP).opacity(left).children((0..library.columns).map(|_| tile()))
    });
    col()
        .key("waiting")
        .w_full()
        .h_full()
        .clip()
        .pad_x(PAD)
        .gap(GAP)
        .label("Looking for pictures")
        .transition(Transition::fade())
        .child(el::el().h(MONTH - GAP))
        .children(rows)
}

/// The end of a long path, which says the most.
fn ending(path: &Path) -> String {
    const MOST: usize = 44;
    let path = path.to_string_lossy();
    let n = path.chars().count();
    if n <= MOST { path.into_owned() } else { format!("…{}", path.chars().skip(n - MOST).collect::<String>()) }
}

/// The list of folders to leave out for a picture, or of those left out.
#[derive(Debug, Clone)]
pub enum Leaving {
    /// The folders to choose from, how many pictures each has, and where the picture's menu was.
    Out(Vec<(PathBuf, usize)>, (f32, f32)),
    Back,
}
pub fn leaving(m: &Photos) -> Option<el::Overlay<Photos>> {
    use glaze_app::kit::{Menu, MenuItem};
    let mut menu = Menu::new().on_dismiss(|m: &mut Photos| m.leaving = None);
    let item = |name: String, folder: PathBuf, count: Option<usize>| {
        let item = MenuItem::new(name).icon(Icon::Folder).on_press(move |m: &mut Photos| m.leave_out(folder.clone()));
        match count {
            Some(count) => item.shortcut(parts::count(count)),
            None => item,
        }
    };
    let name = |folder: &Path| folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
    Some(match m.leaving.as_ref()? {
        Leaving::Out(folders, (x, y)) => {
            menu = menu.section("Leave out the pictures in");
            for (folder, count) in folders {
                menu = menu.item(item(name(folder), folder.clone(), Some(*count)));
            }
            menu.overlay().at(*x, *y)
        }
        Leaving::Back => {
            menu = menu.section("Show again");
            for folder in &m.library.left_out {
                menu = menu.item(item(ending(folder), folder.clone(), None));
            }
            menu.overlay().anchor("left-out")
        }
    })
}

fn tile(m: &Photos, index: usize) -> El<Photos> {
    let photo = &m.library.photos[index];
    let side = m.library.side;
    let path = photo.path.clone();
    let selected = m.library.selected.contains(&index);
    let mut tile = el::el()
        .key(tile_key(photo))
        .size(side)
        .radius(6.0)
        .fill(token::FILL)
        .role(Role::Button)
        .label(photo.name())
        .selected(selected)
        .on_press_with(move |m: &mut Photos, tx| {
            if std::mem::take(&mut m.library.dragging) {
                return;
            }
            let l = &mut m.library;
            if tx.modifiers().shift {
                l.selected.extend(l.cursor.min(index)..=l.cursor.max(index));
            } else if tx.modifiers().ctrl || !l.selected.is_empty() {
                if !l.selected.insert(index) {
                    l.selected.remove(&index);
                }
                l.cursor = index;
            } else {
                m.open_at(index);
            }
        })
        .on_pointer(move |m: &mut Photos, e, _| {
            use el::PointerPhase::*;
            if e.button != glaze_app::glaze_ui::Button::Left {
                return false;
            }
            let l = &mut m.library;
            match e.phase {
                Down => {
                    l.dragging = false;
                    false
                }
                Move if e.travel().x.hypot(e.travel().y) > 6. && e.mods.shift && !l.photos.is_empty() => {
                    l.dragging = true;
                    let by = (e.travel().y / (l.side + GAP)).round() as isize * l.columns as isize
                        + (e.travel().x / (l.side + GAP)).round() as isize;
                    let end = index.saturating_add_signed(by).min(l.photos.len() - 1);
                    let next: BTreeSet<_> = (index.min(end)..=index.max(end)).collect();
                    if l.selected == next {
                        return false;
                    }
                    l.selected = next;
                    true
                }
                Move if !l.dragging && e.travel().x.hypot(e.travel().y) > 6. => {
                    l.dragging = true;
                    let Some(p) = l.photos.get(index) else {
                        return false;
                    };
                    let paths = if l.selected.contains(&index) {
                        l.chosen().into_iter().map(|p| p.path).collect()
                    } else {
                        vec![p.path.clone()]
                    };
                    let thumbnail = match m.thumbs.get(&p.path) {
                        Small::Ready(i) => Some(i),
                        _ => None,
                    };
                    m.window.modal(move |_| {
                        let _ = glaze_app::drag::pictures(&paths, thumbnail.as_deref());
                    });
                    true
                }
                _ => false,
            }
        })
        .on_context_menu(move |m: &mut Photos, x, y| m.menu = Some((path.clone(), (x, y))));
    tile = match m.thumbs.get(&photo.path) {
        Small::Waiting => tile,
        Small::Ready(image) if m.library.history => {
            let k = side / image.width.max(image.height) as f32;
            let (w, h) = (image.width as f32 * k, image.height as f32 * k);
            tile.child(
                el::image(image)
                    .key("small")
                    .absolute((side - w) / 2., (side - h) / 2.)
                    .w(w)
                    .h(h)
                    .radius(4.),
            )
        }
        Small::Ready(image) => tile.child(
            el::image(image)
                .key("small")
                .absolute(0.0, 0.0)
                .size(side)
                .radius(6.0)
                .transition(Transition::fade()),
        ),
        Small::Nothing => tile
            .align(Align::Center)
            .justify(Justify::Center)
            .child(el::icon(Icon::Photo).size(24.0).color(token::TERTIARY)),
    };
    if video(&photo.path) {
        tile = tile.child(
            el::icon(Icon::Play)
                .absolute(8., 8.)
                .size(24.)
                .pad(4.)
                .radius(12.)
                .fill(token::SURFACE)
                .color(token::LABEL),
        );
    }
    if let Some(group) = m.library.bursts.get(&photo.path) {
        tile = tile.child(
            row()
                .absolute(8., 8.)
                .pad_x(7.)
                .pad_y(3.)
                .radius(6.)
                .fill(token::SURFACE)
                .color(token::LABEL)
                .cascade_ink()
                .child(text(format!("{} shots", group.len())).font(TextRole::Footnote)),
        );
    }
    if selected || m.library.favorites.contains(&photo.path) {
        tile = tile.child(
            el::icon(if selected { Icon::Check } else { Icon::Heart })
                .size(24.)
                .absolute(side - 32., 8.)
                .pad(4.)
                .radius(12.)
                .fill(token::SURFACE)
                .color(token::ACCENT),
        );
    }
    if selected { tile.border(3., token::ACCENT) } else { tile }
}

/// Puts the focus on the picture the arrows are on.
pub fn first(m: &mut Photos, tx: &mut Tx) -> Handled {
    let at = m.library.cursor;
    let Some(photo) = m.library.photos.get(at) else {
        return Handled::No;
    };
    tx.focus(tile_key(photo));
    m.library.reveal(at);
    Handled::Yes
}

fn keys(m: &mut Photos, key: KeyCode, tx: &mut Tx) -> Handled {
    let library = &m.library;
    let last = library.photos.len().saturating_sub(1);
    let to = match key {
        KeyCode::LEFT => library.cursor.saturating_sub(1),
        KeyCode::RIGHT => (library.cursor + 1).min(last),
        KeyCode::UP => library.vertical(false),
        KeyCode::DOWN => library.vertical(true),
        KeyCode::HOME => 0,
        KeyCode::END => last,
        _ => return Handled::No,
    };
    let Some(photo) = library.photos.get(to) else {
        return Handled::No;
    };
    tx.focus(tile_key(photo));
    m.library.reveal(to);
    Handled::Yes
}

/// Taken within a second of each other and named alike but for their numbers, as a camera does.
/// Different pictures that were copied at once share only the time.
fn one_burst(newer: &Photo, older: &Photo) -> bool {
    let words = |photo: &Photo| -> String {
        let name = photo.path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        name.chars().filter(|c| !c.is_ascii_digit() && !"() _-".contains(*c)).collect()
    };
    newer.changed.duration_since(older.changed).is_ok_and(|delta| delta.as_millis() <= 1000)
        && newer.path.parent() == older.path.parent()
        && words(newer) == words(older)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn photo(name: &str, day: u64) -> Photo {
        Photo {
            path: name.into(),
            changed: SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86_400),
            bytes: 1,
        }
    }

    #[test]
    fn burst_members_remain_accessible_and_expansion_is_reversible() {
        let mut library = Library::new();
        let photos = vec![photo("IMG_0013.jpg", 5), photo("IMG_0012.jpg", 5), photo("IMG_0011.jpg", 3)];
        library.set_results(photos.clone());
        assert_eq!(library.burst(0).unwrap(), photos[..2]);
        assert_eq!(library.photos.len(), 2);
        library.expanded = true;
        library.set_results(photos.clone());
        assert_eq!(library.photos, photos);

        // Copied in one go, these aren't one burst.
        library.expanded = false;
        let copied = vec![photo("lake.jpg", 5), photo("forest.jpg", 5)];
        library.set_results(copied.clone());
        assert_eq!(library.photos, copied);
    }

    #[test]
    fn more_pictures_leave_the_place_and_the_choice_alone() {
        let mut library = Library::new();
        library.set_results(vec![photo("a.jpg", 9), photo("b.jpg", 8)]);
        (library.cursor, library.top) = (1, false);
        library.selected.insert(1);
        library.set_results(vec![photo("a.jpg", 9), photo("b.jpg", 8), photo("c.jpg", 1)]);
        assert_eq!((library.photos.len(), library.cursor, library.top), (3, 1, false));
        assert_eq!(library.selected.len(), 1);
        // Another place or filter begins at the top, with nothing chosen.
        library.fresh = true;
        library.set_results(vec![photo("z.jpg", 9)]);
        assert_eq!((library.cursor, library.top, library.selected.len()), (0, true, 0));
    }

    #[test]
    fn a_picture_can_be_left_out_by_any_folder_it_is_in_but_the_drive() {
        let mut library = Library::new();
        library.source = Arc::new(vec![photo(r"D:\a\b\1.jpg", 2), photo(r"D:\a\2.jpg", 1), photo(r"D:\c\3.jpg", 1)]);
        assert_eq!(
            library.folders_of(Path::new(r"D:\a\b\1.jpg")),
            [(PathBuf::from(r"D:\a\b"), 1), (PathBuf::from(r"D:\a"), 2)]
        );
    }

    #[test]
    fn months_start_a_new_row_and_every_picture_is_shown_once() {
        // 7 pictures in one "month", 3 in the next.
        let photos: Vec<Photo> = (0..10).rev().map(|d| photo(&d.to_string(), d)).collect();
        let month = |at: SystemTime| {
            let day = at.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() / 86_400;
            if day >= 3 { "new" } else { "old" }.to_owned()
        };
        let lines = lines(&photos, 4, month);
        assert_eq!(
            lines,
            [
                Line::Month("new".into(), 7),
                Line::Tiles(0..4),
                Line::Tiles(4..7),
                Line::Month("old".into(), 3),
                Line::Tiles(7..10),
            ]
        );
        let mut library = Library::new();
        (library.photos, library.lines, library.cursor) = (photos, lines, 3);
        // Down from the fourth column lands on the short row's end, then on the next month.
        library.cursor = library.vertical(true);
        assert_eq!(library.cursor, 6);
        library.cursor = library.vertical(true);
        assert_eq!(library.cursor, 9);
        assert_eq!(library.vertical(true), 9);
        assert_eq!(library.vertical(false), 6);
    }

    #[test]
    fn a_scan_finds_pictures_newest_first_and_only_goes_deep_when_asked() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(format!("glaze-scan-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inner"))?;
        for (name, day) in [("a.PNG", 3), ("b.jpg", 5), ("notes.txt", 9), ("inner/c.webp", 7)] {
            let file = std::fs::File::create(root.join(name))?;
            file.set_modified(photo("", day).changed)?;
        }
        let names = |deep| -> Vec<String> { scan(&root, deep).iter().map(Photo::name).collect() };
        assert_eq!(names(false), ["b.jpg", "a.PNG"]);
        assert_eq!(names(true), ["c.webp", "b.jpg", "a.PNG"]);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }
}
