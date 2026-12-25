//! Files, pictures, links and text dragged onto the bars from any program. A dock icon opens
//! them, and brings its window forward when the pointer stays, so that they can be dropped there.
//! The Recycle Bin and a pinned folder take them, programs become pins, and everything else goes
//! on the shelf.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use glaze_bars::actions::BarKind;
use glaze_bars::apps::Item;
use glaze_bars::config::{Extra, Module, ModuleRef, Pinned};
use glaze_bars::system;
use glaze_desktop::dropping::{self, Answer, Sign, Step};
use glaze_desktop::file_work;
use glaze_ui::{Point, Ui};

use super::{Bars, pin_drop_slot, view::Target};

/// How long the pointer stays before a window comes forward.
const STAY: Duration = Duration::from_millis(500);

/// What a drop does where the pointer is.
#[derive(Debug, Clone, PartialEq)]
enum Zone {
    /// An app's icon, but nothing it could open.
    Nothing,
    Open(Item),
    /// The file manager's icon: the folder the file is in, with the file selected.
    Show(String),
    Into(PathBuf),
    Pin,
    Bin,
    Shelf,
}

#[derive(Debug, Clone, PartialEq)]
enum Forward {
    App(usize, String),
    Window(isize),
}

/// The drag that is over the bars now.
pub(super) struct Dragged {
    /// The bar and what in it the pointer is over.
    over: Option<(usize, Option<u32>)>,
    /// The window and the place on the screen that was last said.
    at: (isize, (i32, i32)),
    zone: Zone,
    /// The window that comes forward when the pointer stays.
    forward: Option<(Instant, Forward)>,
}

impl Dragged {
    /// The bar the pointer is over.
    pub fn bar(&self) -> Option<usize> {
        Some(self.over?.0)
    }

    pub fn due(&self) -> Option<Instant> {
        self.forward.as_ref().map(|(at, _)| *at)
    }
}

fn is_program(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("lnk"))
}

/// Explorer or Glaze Files, which open folders and not files.
fn manages_files(app: &Item) -> bool {
    let program = Path::new(app.exe.as_ref().unwrap_or(&app.path));
    let name = program.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    // Windows' own shortcut, which says nothing else as long as Explorer has no window.
    let shortcut = app.aumid.as_ref().is_some_and(|id| id.eq_ignore_ascii_case("Microsoft.Windows.Explorer"));
    shortcut || name == "explorer.exe" || name == "glaze-files.exe"
}

/// The folder `item` is, if it is one.
pub(super) fn folder(item: &Item) -> Option<&Path> {
    let path = Path::new(&item.path);
    (path.is_absolute() && !is_program(path) && path.is_dir()).then_some(path)
}

fn zone(kind: BarKind, target: Option<&Target>, files: &[PathBuf]) -> Zone {
    let programs = !files.is_empty() && files.iter().all(|path| is_program(path));
    match target {
        Some(Target::Extra(Extra::Trash) | Target::Module(ModuleRef::Builtin(Module::Trash))) if !files.is_empty() => Zone::Bin,
        Some(Target::Dock(_)) if programs => Zone::Pin,
        Some(Target::Dock(_)) if files.is_empty() => Zone::Nothing,
        Some(Target::Dock(item)) => {
            if let Some(folder) = folder(item) {
                Zone::Into(folder.to_owned())
            } else if manages_files(item) {
                Zone::Show(item.name.clone())
            } else {
                Zone::Open(item.clone())
            }
        }
        // Between the icons; a program for the shelf goes on its module or on the other bar.
        None if programs && kind == BarKind::Dock => Zone::Pin,
        _ => Zone::Shelf,
    }
}

impl Zone {
    fn says(&self, files: &[PathBuf]) -> Option<Answer> {
        let (sign, words, place) = match self {
            Self::Nothing => return None,
            Self::Open(item) => (Sign::Link, "Open with %1", item.name.clone()),
            Self::Show(name) => (Sign::Link, "Show in %1", name.clone()),
            Self::Into(folder) => {
                let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned();
                if files.iter().all(|path| file_work::moves(path, folder)) {
                    (Sign::Move, "Move to %1", name)
                } else {
                    (Sign::Copy, "Copy to %1", name)
                }
            }
            Self::Pin => (Sign::Link, "Keep in the %1", "dock".into()),
            Self::Bin => (Sign::Move, "Move to the %1", "Recycle Bin".into()),
            Self::Shelf => (Sign::Copy, "Keep on the %1", "shelf".into()),
        };
        Some(Answer { sign, words, place })
    }
}

impl Bars {
    /// The windows that take drops: every bar and the previews.
    pub(super) fn follow_drops(&mut self) {
        let mut windows: Vec<isize> = self.bars.iter().flat_map(|b| b.windows_of()).map(|hwnd| hwnd.0 as isize).collect();
        windows.extend(self.preview.as_ref().map(|p| p.surface.hwnd().0 as isize));
        if windows != self.drop_windows {
            dropping::follow(windows.iter().copied());
            self.drop_windows = windows;
        }
    }

    pub fn dragged(&mut self, ui: &mut Ui, step: Step) {
        match step {
            Step::Over { window, at } => self.drag_over(ui, window, at),
            Step::Left => self.drag_ends(),
            Step::Dropped { window, at, files } => {
                // Where it fell may be a step further than where it last was.
                self.drag_over(ui, window, at);
                let zone = self.drag.as_ref().map_or(Zone::Nothing, |drag| drag.zone.clone());
                let bar = self.drag.as_ref().and_then(Dragged::bar);
                if let Some(bar) = bar {
                    self.drop_files(bar, zone, at, files);
                }
                self.drag_ends();
            }
        }
    }

    fn drag_over(&mut self, ui: &mut Ui, window: isize, at: (i32, i32)) {
        let now = Instant::now();
        let hwnd = system::hwnd(window);
        let drag = self.drag.get_or_insert(Dragged { over: None, at: (window, at), zone: Zone::Nothing, forward: None });
        drag.at = (window, at);
        if let Some(preview) = self.preview.as_mut().filter(|p| p.surface.hwnd() == hwnd) {
            self.preview_close = None;
            let origin = preview.origin();
            let p = Point::new((at.0 - origin.0) as f32, (at.1 - origin.1) as f32);
            preview.hover(ui, Some(p));
            let forward = preview.hit(p).map(|(window, _)| Forward::Window(window));
            drag.wait_for(forward, now);
            drag.over = None;
            drag.zone = Zone::Nothing;
            dropping::answer(None);
            return;
        }
        let Some(index) = self.bars.iter().position(|b| b.owns_hwnd(hwnd)) else { return };
        let b = &mut self.bars[index];
        if b.edge_surface.as_ref().is_some_and(|s| s.hwnd() == hwnd) {
            b.reveal(now);
            return;
        }
        let origin = b.origin();
        let p = Point::new((at.0 - origin.0) as f32, (at.1 - origin.1) as f32);
        b.enter(p);
        b.zoom_to(Some(p), now);
        let over = b.frame.target(p);
        let hit = over.as_ref().map(|(hit, _)| *hit);
        if b.hover != hit {
            b.hover = hit;
            b.dirty = true;
        }
        if drag.over == Some((index, hit)) {
            return;
        }
        let left = drag.over.replace((index, hit)).map(|over| over.0).filter(|old| *old != index);
        let files = dropping::carried();
        let target = over.map(|(_, target)| target);
        drag.zone = zone(b.kind, target.as_ref(), &files);
        let app = match &target {
            Some(Target::Dock(app)) if !app.windows.is_empty() => Some(app.key.clone()),
            _ => None,
        };
        if self.preview.as_ref().is_some_and(|preview| Some(&preview.key) != app.as_ref()) {
            self.preview_close = Some(now + Duration::from_millis(280));
        }
        drag.wait_for(app.map(|key| Forward::App(index, key)), now);
        dropping::answer(drag.zone.says(&files));
        if let Some(old) = left.and_then(|old| self.bars.get_mut(old)) {
            old.leave(now);
        }
    }

    fn drag_ends(&mut self) {
        let now = Instant::now();
        if self.drag.take().is_some_and(|drag| drag.over.is_some()) {
            for b in &mut self.bars {
                b.leave(now);
            }
        }
        if self.preview.is_some() {
            self.preview_close = Some(now + Duration::from_millis(280));
        }
    }

    /// The pointer stayed: the app's window comes forward, or its previews when it has several.
    pub(super) fn drag_tick(&mut self, ui: &mut Ui, now: Instant) {
        // The icons of a magnifying dock move under a pointer that rests.
        if let Some(drag) = &self.drag
            && let Some((bar, was)) = drag.over
            && let Some(b) = self.bars.get(bar)
        {
            let ((window, at), origin) = (drag.at, b.origin());
            let hit = b.frame.target(Point::new((at.0 - origin.0) as f32, (at.1 - origin.1) as f32)).map(|(hit, _)| hit);
            if hit != was {
                self.drag_over(ui, window, at);
            }
        }
        let Some((_, forward)) = self.drag.as_mut().and_then(|drag| drag.forward.take_if(|(at, _)| *at <= now)) else { return };
        match forward {
            Forward::Window(window) => {
                self.preview = None;
                system::bring(system::hwnd(window));
            }
            Forward::App(index, key) => {
                let windows = self.bars.get(index).and_then(|b| b.items.iter().find(|item| item.key == key)).map(|item| &item.windows);
                match windows.map(Vec::as_slice) {
                    None | Some([]) => {}
                    Some([only]) => _ = system::bring(system::hwnd(only.hwnd)),
                    Some(_) => self.show_preview(ui, index, &key),
                }
            }
        }
    }

    fn drop_files(&mut self, bar: usize, zone: Zone, at: (i32, i32), files: Vec<PathBuf>) {
        match zone {
            Zone::Nothing => {}
            Zone::Open(item) => {
                if item.windows.is_empty() {
                    self.bars[bar].animate_item(item.key, true, Instant::now());
                }
                system::open_with(item.path, item.aumid, files);
            }
            Zone::Show(_) => aside(move || Ok(files.first().map_or(Ok(()), |file| glaze_desktop::opening::show_in_folder(file))?)),
            Zone::Into(folder) => aside(move || file_work::put(&files, &folder)),
            Zone::Bin => aside(move || file_work::recycle(Default::default(), &files).map(drop)),
            Zone::Pin => {
                let b = &self.bars[bar];
                let origin = b.origin();
                let p = Point::new((at.0 - origin.0) as f32, (at.1 - origin.1) as f32);
                let (before, _) = pin_drop_slot(&b.frame, b.horizontal(), "", p);
                self.edit_pins(move |pins| {
                    for path in files.into_iter().rev() {
                        let path = path.display().to_string();
                        pins.retain(|p| !p.path.eq_ignore_ascii_case(&path));
                        pins.insert(before.min(pins.len()), Pinned { path, name: None });
                    }
                });
            }
            Zone::Shelf => {
                if let Err(e) = crate::shelf::change(|shelf| shelf.add(files)) {
                    log::warn!("the shelf: {e}");
                }
            }
        }
    }
}

impl Dragged {
    fn wait_for(&mut self, forward: Option<Forward>, now: Instant) {
        if self.forward.as_ref().map(|(_, forward)| forward) != forward.as_ref() {
            self.forward = forward.map(|forward| (now + STAY, forward));
        }
    }
}

/// Windows' own work on files, which may ask something or take long.
fn aside(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    let started = std::thread::Builder::new().name("dropped-files".into()).spawn(move || {
        let _com = glaze_desktop::desktop_wallpaper::Apartment::enter();
        if let Err(e) = work() {
            log::warn!("dropped files: {e:#}");
        }
    });
    if let Err(e) = started {
        log::warn!("dropped files: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(path: &str) -> Target {
        Target::Dock(Item {
            key: path.into(),
            name: "Paint".into(),
            path: path.into(),
            icon: None,
            pinned: true,
            windows: Vec::new(),
            aumid: None,
            exe: None,
        })
    }

    #[test]
    fn a_drop_does_what_its_place_is_for() {
        let files = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (pictures, programs, nothing) = (files(&[r"C:\a.png", r"C:\b.lnk"]), files(&[r"C:\a.exe", r"C:\b.LNK"]), files(&[]));
        let paint = app(r"C:\Windows\paint.exe");
        let on = |kind, target: Option<&Target>, files: &[PathBuf]| zone(kind, target, files).says(files).map(|a| a.words);
        let (dock, top) = (BarKind::Dock, BarKind::Top);
        assert_eq!(on(dock, Some(&paint), &pictures), Some("Open with %1"));
        assert_eq!(on(dock, Some(&paint), &programs), Some("Keep in the %1"));
        assert_eq!(on(dock, Some(&paint), &nothing), None);
        assert_eq!(on(dock, Some(&app(r"C:\Windows\explorer.exe")), &pictures), Some("Show in %1"));
        assert_eq!(on(dock, None, &programs), Some("Keep in the %1"));
        assert_eq!(on(top, None, &programs), Some("Keep on the %1"));
        assert_eq!(on(dock, None, &nothing), Some("Keep on the %1"));
        let bin = Target::Module(ModuleRef::Builtin(Module::Trash));
        assert_eq!(on(top, Some(&bin), &pictures), Some("Move to the %1"));
        assert_eq!(on(top, Some(&bin), &nothing), Some("Keep on the %1"));
        // A folder in the dock takes files as Explorer does.
        let folder = std::env::temp_dir();
        let same_drive = [folder.join("a.png")];
        assert_eq!(on(dock, Some(&app(&folder.display().to_string())), &same_drive), Some("Move to %1"));
        assert_eq!(on(dock, Some(&app(&folder.display().to_string())), &files(&[r"\\server\share\a.png"])), Some("Copy to %1"));
    }

    #[test]
    fn a_window_comes_forward_only_when_the_pointer_stays_on_its_icon() {
        let mut drag = Dragged { over: None, at: (0, (0, 0)), zone: Zone::Nothing, forward: None };
        let start = Instant::now();
        let forward = |key: &str| Some(Forward::App(0, key.into()));
        drag.wait_for(forward("a"), start);
        drag.wait_for(forward("a"), start + STAY / 2);
        assert_eq!(drag.due(), Some(start + STAY));
        drag.wait_for(forward("b"), start + STAY / 2);
        assert_eq!(drag.due(), Some(start + STAY / 2 + STAY));
        drag.wait_for(None, start + STAY);
        assert_eq!(drag.due(), None);
    }
}
