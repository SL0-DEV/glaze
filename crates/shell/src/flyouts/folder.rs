//! A folder kept on the dock, opened: its newest things as pictures or as a list. A click opens
//! one, a drag takes it to another program, and a folder in it takes its place, with a way back.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use glaze_bars::config::FolderClick;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::theme::Radii;
use glaze_ui::{Entry, Frame, HitId, Image, Op, Rect, Role, Scroll, TextRole};

use super::kit::{Kit, header, note, note_height};
use super::launcher::actions;
use super::{Cx, Effect, Kind, LIST, Panel, PanelCommand, Reply};
use crate::bars::modules::ROWS;
use crate::shelf::Carry;

const VIEW: HitId = 1;
const OPEN: HitId = 2;
const ALL: HitId = 3;
/// The most things shown.
const MOST: usize = 60;
const ACROSS: usize = 3;
/// Design px.
const PICTURE: f32 = 64.0;
/// The icon of a file without a picture of its own.
const ICON: f32 = 48.0;
const SMALL: f32 = 30.0;
const GAP: f32 = 6.0;
/// How often an open folder is looked at again.
const AGAIN: Duration = Duration::from_secs(1);
/// How long the first picture of the panel waits for what is in the folder.
const PATIENCE: Duration = Duration::from_millis(60);
/// What browsers call a download that isn't done.
const UNFINISHED: [&str; 6] = ["crdownload", "part", "partial", "opdownload", "download", "tmp"];

thread_local! {
    /// The folders panels were asked for, by their number in [`Kind::Folder`].
    static KNOWN: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
}

/// The panel for `folder`.
pub fn kind(folder: &Path) -> Kind {
    KNOWN.with_borrow_mut(|known| {
        let at = known.iter().position(|path| path == folder).unwrap_or_else(|| {
            known.push(folder.to_owned());
            known.len() - 1
        });
        Kind::Folder(at as u16)
    })
}

/// Where browsers put what they download.
pub fn downloads() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: the string is copied and freed.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        text.map(PathBuf::from)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    pub path: PathBuf,
    pub folder: bool,
    pub size: u64,
    /// When it came here or was last changed.
    pub at: SystemTime,
}

impl Thing {
    fn name(&self) -> String {
        let shortcut = self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("url"));
        let name = if shortcut { self.path.file_stem() } else { self.path.file_name() };
        name.unwrap_or(self.path.as_os_str()).to_string_lossy().into_owned()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// When something last came or went, by which a second look knows that nothing did.
    pub changed: Option<SystemTime>,
    pub things: Vec<Thing>,
    /// How many there are, more than are shown.
    pub count: usize,
}

/// The newest things in `folder`. `None`: nothing came or went since `known`.
fn look(folder: &Path, known: Option<SystemTime>) -> std::io::Result<Option<Found>> {
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    let changed = std::fs::metadata(folder)?.modified().ok();
    if known.is_some() && known == changed {
        return Ok(None);
    }
    let mut things: Vec<Thing> = std::fs::read_dir(folder)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            // Comes with the entry: nothing is opened for it.
            let known = entry.metadata().ok()?;
            let path = entry.path();
            let unfinished = path.extension().is_some_and(|e| UNFINISHED.iter().any(|end| e.eq_ignore_ascii_case(end)));
            if known.file_attributes() & (HIDDEN | SYSTEM) != 0 || (unfinished && !known.is_dir()) {
                return None;
            }
            let at = known.created().into_iter().chain(known.modified()).max()?;
            Some(Thing { path, folder: known.is_dir(), size: known.len(), at })
        })
        .collect();
    let count = things.len();
    things.sort_by_key(|thing| Reverse(thing.at));
    things.truncate(MOST);
    Ok(Some(Found { changed, things, count }))
}

/// What the menu of a thing does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Open,
    ShowInFolder,
    Copy,
    Shelf,
    Delete,
}

pub struct Folder {
    path: PathBuf,
    rows: bool,
    found: Option<Result<Found, String>>,
    pictures: HashMap<PathBuf, Option<Arc<Image>>>,
    scroll: Scroll,
    menu: Vec<Entry<PanelCommand>>,
    said: Option<String>,
    /// When to look again; `None` while an answer is on its way.
    next: Option<Instant>,
    /// Pictures still to be made stop once this is gone.
    wanted: Arc<AtomicBool>,
}

impl Drop for Folder {
    fn drop(&mut self) {
        self.wanted.store(false, Ordering::Relaxed);
    }
}

impl Folder {
    /// `None`: no folder has that number.
    pub fn new(number: u16, cx: &mut Cx) -> Option<Self> {
        let path = KNOWN.with_borrow(|known| known.get(usize::from(number)).cloned())?;
        let mut folder = Self::of(path, cx.bars.config().dock.folders == FolderClick::List);
        folder.scroll = Scroll::new(&cx.look.theme().motion);
        // Nearly always there at once: then the panel opens as it stays. A share that is asleep
        // answers when it is awake.
        let (tell, told) = mpsc::channel();
        let path = folder.path.clone();
        cx.lanes.pictures(move || {
            let found = look(&path, None).map_err(|e| e.to_string());
            let _ = tell.send(found.clone());
            Reply::Folder(path, found)
        });
        if let Ok(found) = told.recv_timeout(PATIENCE) {
            folder.take(found, cx);
        }
        Some(folder)
    }

    fn of(path: PathBuf, rows: bool) -> Self {
        Self {
            path,
            rows,
            found: None,
            pictures: HashMap::new(),
            scroll: Scroll::default(),
            menu: Vec::new(),
            said: None,
            next: None,
            wanted: Arc::new(AtomicBool::new(true)),
        }
    }

    #[cfg(test)]
    pub fn with(path: &str, rows: bool, found: Result<Found, String>, pictures: &[Option<Arc<Image>>]) -> Self {
        let mut folder = Self::of(path.into(), rows);
        let things = found.as_ref().map(|found| found.things.as_slice()).unwrap_or_default();
        folder.pictures = things.iter().map(|thing| thing.path.clone()).zip(pictures.iter().cloned()).collect();
        folder.found = Some(found);
        folder
    }

    /// Takes over what a look at the folder found, and asks for the pictures of what is new.
    /// Whether that changed anything.
    fn take(&mut self, found: Result<Option<Found>, String>, cx: &mut Cx) -> bool {
        self.next = Some(Instant::now() + AGAIN);
        let Some(found) = found.transpose() else { return false };
        if self.found.as_ref() == Some(&found) {
            return false;
        }
        self.found = Some(found);
        let (side, icon) = ((PICTURE * 1.5 * cx.scale) as u32, (ICON * cx.scale) as u32);
        let new: Vec<PathBuf> = self.things().iter().map(|thing| &thing.path).filter(|path| !self.pictures.contains_key(*path)).cloned().collect();
        for path in new {
            let wanted = self.wanted.clone();
            self.pictures.insert(path.clone(), None);
            cx.lanes.pictures(move || {
                let picture = wanted.load(Ordering::Relaxed).then(|| super::launcher::preview(&path.to_string_lossy(), side, icon)).flatten();
                Reply::FilePicture(path, picture)
            });
        }
        true
    }

    fn things(&self) -> &[Thing] {
        match &self.found {
            Some(Ok(found)) => &found.things,
            _ => &[],
        }
    }

    fn at(&self, id: HitId) -> Option<&Thing> {
        self.things().get(id.checked_sub(LIST)? as usize)
    }

    fn open(&self, thing: &Thing) -> Effect {
        if thing.folder {
            return Effect::Turn(kind(&thing.path));
        }
        actions::open(&thing.path.to_string_lossy(), "");
        Effect::Close
    }

    fn open_folder(&self) -> Effect {
        actions::open(&self.path.to_string_lossy(), "");
        Effect::Close
    }

    fn picture(&self, f: &mut Frame, rect: Rect, thing: &Thing, glyph: f32) {
        match self.pictures.get(&thing.path).cloned().flatten() {
            Some(image) => whole(f, rect, image),
            None => f.icon(rect, if thing.folder { Icon::Folder } else { Icon::File }, glyph, f.theme.color.tertiary),
        }
    }

    fn tile(&self, f: &mut Frame, rect: Rect, id: HitId, thing: &Thing) {
        let c = f.theme.color;
        let radius = f.px(Radii::concentric(f.theme.radius.card, 2.0, f.theme.radius.small));
        f.wash(id, rect, radius, true);
        let inner = rect.inflate(-f.px(6.0));
        let picture = Rect { bottom: inner.top + f.px(PICTURE), ..inner };
        self.picture(f, picture, thing, 26.0);
        let name = thing.name();
        let line = f.line(TextRole::Caption);
        let style = f.font(TextRole::Caption);
        let mut names = Stack::column(Rect { top: picture.bottom + f.px(4.0), ..inner }, 0.0);
        // A line that just fits is a hair wider once it is measured by itself.
        for part in f.text.lines(&name, &style, inner.width() - f.px(2.0), 2) {
            f.text_in(names.next(line), &part, TextRole::Caption, c.label, Align::Center);
        }
        f.focus_ring(id, rect, radius);
        f.hit(id, rect, Role::Button, &name, true, None);
    }

    fn row(&self, f: &mut Frame, rect: Rect, id: HitId, thing: &Thing) {
        let c = f.theme.color;
        let radius = f.px(f.theme.radius.small);
        f.wash(id, rect, radius, true);
        let (picture, rest) = rect.inflate(-f.px(6.0)).take_left(f.px(SMALL), f.px(10.0));
        self.picture(f, picture, thing, 20.0);
        let lines = f.line(TextRole::Body) + f.line(TextRole::Caption);
        let mut words = Stack::column(rest.place(rest.width(), lines, Align::Start, Align::Center), 0.0);
        let name = thing.name();
        let (line, below) = (f.line(TextRole::Body), f.line(TextRole::Caption));
        f.text_in(words.next(line), &name, TextRole::Body, c.label, Align::Start);
        let mut says = super::launcher::when(thing.at);
        if !thing.folder {
            says = format!("{says} · {}", super::launcher::size(thing.size));
        }
        f.text_in(words.next(below), &says, TextRole::Caption, c.secondary, Align::Start);
        f.focus_ring(id, rect, radius);
        f.hit(id, rect, Role::Button, &name, true, None);
    }
}

/// All of a file's picture, in the middle of `rect` and never larger than it is.
pub(super) fn whole(f: &mut Frame, rect: Rect, image: Arc<Image>) {
    let (w, h) = (image.width as f32, image.height as f32);
    let fit = (rect.width() / w).min(rect.height() / h).min(1.0);
    let rect = rect.place((w * fit).round(), (h * fit).round(), Align::Center, Align::Center);
    f.push(Op::Image { rect, image, opacity: 1.0, source: None });
}

impl Panel for Folder {
    fn width(&self) -> f32 {
        340.0
    }

    fn view(&self, kit: &mut Kit) {
        let back = kit.back;
        kit.frame(|f, area| {
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            let title = self.path.file_name().unwrap_or(self.path.as_os_str()).to_string_lossy();
            let view = if self.rows { (VIEW, Icon::Apps, "Show pictures", false) } else { (VIEW, ROWS, "Show a list", false) };
            let buttons = [view, (OPEN, Icon::External, "Open the folder", false)];
            header(f, &mut column, &title, back, if self.things().is_empty() { &buttons[1..] } else { &buttons });
            let found = match &self.found {
                Some(Ok(found)) if !found.things.is_empty() => found,
                other => {
                    let (icon, title, why) = match other {
                        Some(Err(why)) => (Icon::Warning, "This folder can't be shown", Some(why.as_str())),
                        Some(Ok(_)) => (Icon::Folder, "Nothing in here", None),
                        None => (Icon::Folder, "One moment", None),
                    };
                    let height = f.empty(column.rest(), Some(icon), title, why);
                    column.next(height - gap);
                    return area.top + column.used();
                }
            };
            let between = f.px(if self.rows { 2.0 } else { GAP });
            let (across, high) = if self.rows {
                (1, f.px(SMALL + 12.0).max(f.line(TextRole::Body) + f.line(TextRole::Caption) + f.px(8.0)))
            } else {
                (ACROSS, f.px(PICTURE + 4.0 + 12.0) + 2.0 * f.line(TextRole::Caption))
            };
            let content = found.things.len().div_ceil(across) as f32 * (high + between) - between;
            let more = found.count > found.things.len();
            let below = if more { f.px(f.theme.metrics.control) + gap } else { 0.0 }
                + self.said.as_ref().map_or(0.0, |said| note_height(f, &column, said, gap));
            // A bit of the next one says that there is more.
            let shown = if self.rows { 8.4 } else { 3.4 };
            let most = (column.rest().height() - below).min(shown * (high + between)).max(high);
            let viewport = column.next(content.min(most));
            f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                let width = ((viewport.width() - (across as f32 - 1.0) * between) / across as f32).floor();
                for (i, thing) in found.things.iter().enumerate() {
                    let (x, y) = ((i % across) as f32, (i / across) as f32);
                    let place = Rect::new(at.x + x * (width + between), at.y + y * (high + between), width, high);
                    // What is far out of sight costs nothing.
                    if place.bottom < viewport.top - high || place.top > viewport.bottom + high {
                        continue;
                    }
                    let id = LIST + i as HitId;
                    if self.rows { self.row(f, place, id, thing) } else { self.tile(f, place, id, thing) }
                }
                content
            });
            if more {
                let row = column.next(f.px(f.theme.metrics.control));
                f.button(ALL, row, &format!("Show all {}", found.count), None, glaze_ui::ButtonKind::Gray, true);
            }
            if let Some(said) = &self.said {
                note(f, &mut column, said, f.theme.color.destructive);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        match id {
            VIEW => {
                self.rows = !self.rows;
                self.scroll = Scroll::new(&cx.look.theme().motion);
                cx.bars.set_folders(if self.rows { FolderClick::List } else { FolderClick::Grid });
                Effect::Redraw
            }
            OPEN | ALL => self.open_folder(),
            id => self.at(id).map_or(Effect::None, |thing| self.open(thing)),
        }
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(thing) = self.at(id) else { return Effect::None };
        let entry = |label: &str, act| Entry::action(label, PanelCommand::Folder(act, thing.path.clone()));
        self.menu = vec![
            entry("Open", Act::Open),
            entry("Show in folder", Act::ShowInFolder),
            Entry::Separator,
            entry("Copy", Act::Copy),
            entry("Put on the shelf", Act::Shelf),
            Entry::Separator,
            entry("Delete", Act::Delete),
        ];
        Effect::Menu
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu)
    }

    fn command(&mut self, command: PanelCommand, cx: &mut Cx) -> Effect {
        let PanelCommand::Folder(act, path) = command else { return Effect::None };
        let failed = match act {
            Act::Open => {
                return self.things().iter().find(|thing| thing.path == path).map_or(Effect::None, |thing| self.open(thing));
            }
            Act::ShowInFolder => {
                actions::show_in_folder(&path.to_string_lossy());
                return Effect::Close;
            }
            Act::Copy => glaze_desktop::drag::copy(&[path]).err().map(|e| format!("{e:#}")),
            Act::Shelf => crate::shelf::change(|shelf| shelf.add(vec![path])).err(),
            Act::Delete => {
                cx.lanes.pictures(move || match glaze_desktop::file_work::recycle(Default::default(), &[path]) {
                    Ok(_) => Reply::Done,
                    Err(e) => Reply::Failed(format!("{e:#}")),
                });
                None
            }
        };
        self.said = failed;
        Effect::Redraw
    }

    fn carry(&self, id: HitId) -> Option<(Carry, Option<Arc<Image>>)> {
        let path = &self.at(id)?.path;
        Some((Carry { ids: Vec::new(), files: vec![path.clone()] }, self.pictures.get(path).cloned().flatten()))
    }

    fn reply(&mut self, reply: &Reply, cx: &mut Cx) -> bool {
        match reply {
            Reply::Folder(path, found) if *path == self.path => self.take(found.clone(), cx),
            Reply::FilePicture(path, picture) if picture.is_some() => {
                self.pictures.insert(path.clone(), picture.clone()).is_some()
            }
            Reply::Failed(why) => {
                self.said = Some(why.clone());
                true
            }
            Reply::Done => {
                self.next = Some(Instant::now());
                false
            }
            _ => false,
        }
    }

    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) { Effect::Redraw } else { Effect::None }
    }

    fn tick(&mut self, now: Instant, cx: &mut Cx) -> (bool, Option<Instant>) {
        if self.next.take_if(|next| *next <= now).is_some() {
            let known = self.found.as_ref().and_then(|found| found.as_ref().ok()?.changed);
            let path = self.path.clone();
            cx.lanes.pictures(move || {
                let found = look(&path, known).map_err(|e| e.to_string());
                Reply::Folder(path, found)
            });
        }
        let (moved, scroll) = self.scroll.tick(now);
        (moved, scroll.into_iter().chain(self.next).min())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_things_come_first_and_unfinished_downloads_not_at_all() {
        let folder = std::env::temp_dir().join(format!("glaze-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("Trip")).unwrap();
        let day = Duration::from_secs(24 * 3600);
        let write = |name: &str, at: SystemTime| {
            let path = folder.join(name);
            std::fs::write(&path, name).unwrap();
            std::fs::File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
        };
        let now = SystemTime::now();
        // One that was changed later than it came, and one that came long after it was made.
        write("changed.txt", now + 2 * day);
        write("came.pdf", now - 400 * day);
        write("half.crdownload", now + 3 * day);
        let names = |found: &Found| found.things.iter().map(Thing::name).collect::<Vec<_>>();
        let found = look(&folder, None).unwrap().unwrap();
        assert_eq!((names(&found).remove(0), found.count), ("changed.txt".into(), 3));
        assert!(names(&found).contains(&"came.pdf".into()) && found.things.iter().any(|thing| thing.folder));
        let since_1970 = |thing: &Thing| thing.at > now - day;
        assert!(found.things.iter().all(since_1970), "by when a file came here, not when it was made");
        assert_eq!(look(&folder, found.changed).unwrap(), None, "nothing came or went");
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(look(&folder, None).is_err());
    }

    #[test]
    fn a_folder_keeps_its_number() {
        let (work, trip) = (kind(Path::new(r"C:\Work")), kind(Path::new(r"C:\Work\Trip")));
        assert!(work != trip && work == kind(Path::new(r"C:\Work")));
    }
}
