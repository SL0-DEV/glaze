//! Window layouts: which windows are where, kept under a name and brought back later. An app that
//! isn't open then is started, and its window goes to its place once it shows. Where windows were
//! before Glaze moved them is kept the same way, so that can be taken back.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use glaze_desktop::{Monitor, Rect};
use serde::{Deserialize, Serialize};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_TOP, IsIconic, IsZoomed, SW_MAXIMIZE, SW_SHOWMINNOACTIVE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SetWindowPos, ShowWindowAsync,
};

use crate::apps::{Apps, file_stem, monitor_handle, program_of, stacking};
use crate::arrange::{self, Shape};
use crate::{files, icons, system};

/// How long apps get to show their windows.
const WAIT: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(200);
/// Many apps put a new window where it was last, just after showing it: it is looked at again
/// this many looks later.
const AGAIN: [u8; 2] = [4, 10];

/// The newest restoring. An older one that still waits for its apps stops.
static TURN: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub name: String,
    /// The topmost first.
    pub windows: Vec<Kept>,
}

/// A window and where it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// Its handle, which finds it for as long as it is open.
    pub window: isize,
    /// The app's name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aumid: Option<String>,
    /// Lowercase.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exe: Option<String>,
    /// Kept only for apps with several windows, to tell them apart.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The display's device name.
    pub display: String,
    /// What is seen of it: left, top, width and height, in fractions of the display's work area.
    pub area: [f32; 4],
    pub state: State,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Normal,
    Maximized,
    Minimized,
}

/// What came of bringing a layout back.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub moved: usize,
    pub started: usize,
    /// Apps whose windows are not in their place: they didn't start, or run as administrator.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    layouts: Vec<Layout>,
    /// Where windows were before Glaze moved them last.
    before: Vec<Kept>,
}

impl Store {
    fn path() -> Result<PathBuf> {
        files::local("window-layouts.json")
    }

    fn read() -> Result<Self> {
        match std::fs::read(Self::path()?) {
            Ok(json) => serde_json::from_slice(&json).context("the saved window layouts can't be read"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).context("the saved window layouts can't be read"),
        }
    }

    fn write(&self) -> Result<()> {
        files::write_atomic(&Self::path()?, &serde_json::to_vec_pretty(self)?)
    }

    fn at(&self, name: &str) -> Option<usize> {
        self.layouts.iter().position(|l| l.name.eq_ignore_ascii_case(name.trim()))
    }
}

/// The saved layouts, the newest last.
pub fn all() -> Vec<Layout> {
    Store::read().inspect_err(|e| log::warn!("{e:#}")).unwrap_or_default().layouts
}

/// Keeps where the windows are now as `name`, in place of an earlier layout of that name. Those
/// that are minimized stay out.
pub fn save(name: &str) -> Result<Layout> {
    let name = name.trim();
    ensure!(!name.is_empty(), "A layout needs a name.");
    let mut windows = Open::default().read();
    windows.retain(|w| w.state != State::Minimized);
    ensure!(!windows.is_empty(), "No windows are open.");
    windows.iter_mut().for_each(Kept::find_name);
    let layout = Layout { name: name.to_owned(), windows: lean(windows) };
    let mut store = Store::read()?;
    match store.at(name) {
        Some(at) => store.layouts[at] = layout.clone(),
        None => store.layouts.push(layout.clone()),
    }
    store.write()?;
    Ok(layout)
}

/// The open windows with their apps' names, the topmost first.
pub fn windows() -> Vec<Kept> {
    let mut windows = Open::default().read();
    windows.iter_mut().for_each(Kept::find_name);
    windows
}

/// Forgets the layout `name`.
pub fn remove(name: &str) -> Result<()> {
    let mut store = Store::read()?;
    let at = store.at(name).with_context(|| format!("There is no layout “{name}”."))?;
    store.layouts.remove(at);
    store.write()
}

/// Brings the layout `name` back and starts what isn't open. Takes as long as those apps take:
/// not on a thread that draws. `front` gives the keyboard to its topmost window.
pub fn restore(name: &str, front: bool) -> Result<Outcome> {
    let mut store = Store::read()?;
    let at = store.at(name).with_context(|| format!("There is no layout “{name}”."))?;
    let mut open = Open::default();
    let now = open.read();
    store.before = lean(now.clone());
    store.write()?;
    Ok(bring(&store.layouts[at].windows, &mut open, &now, true, front))
}

/// Notes where `window` is, just before Glaze moves it.
pub fn remember(window: isize) {
    if let Some(now) = Kept::of(window) {
        now.remember();
    }
}

/// Whether [`put_back`] has something to do.
pub fn any_moved() -> bool {
    Store::read().is_ok_and(|store| !store.before.is_empty())
}

/// Puts the windows that Glaze moved last back where they were. A second time undoes that.
pub fn put_back(front: bool) -> Result<Outcome> {
    let mut store = Store::read()?;
    ensure!(!store.before.is_empty(), "No windows were moved.");
    let mut open = Open::default();
    let now = open.read();
    let back = std::mem::take(&mut store.before);
    let moved: Vec<_> = matched(&back, &now).into_iter().flatten().collect();
    store.before = lean(now.iter().enumerate().filter(|(i, _)| moved.contains(i)).map(|(_, w)| w.clone()).collect());
    store.write()?;
    Ok(bring(&back, &mut open, &now, false, front))
}

/// The app windows, read again and again without asking for their processes each time.
#[derive(Default)]
struct Open(Apps);

impl Open {
    /// The topmost first.
    fn read(&mut self) -> Vec<Kept> {
        self.0.refresh();
        let displays = glaze_desktop::monitor_infos();
        let order = stacking();
        let mut windows: Vec<_> = self
            .0
            .groups
            .iter()
            .flat_map(|g| &g.windows)
            .filter_map(|w| {
                let window = system::hwnd(w.hwnd);
                let display = displays.iter().find(|m| monitor_handle(m.rect) == w.monitor)?;
                // SAFETY: a read-only query; a stale handle isn't maximized.
                let state = match unsafe { IsZoomed(window) }.as_bool() {
                    _ if w.minimized => State::Minimized,
                    true => State::Maximized,
                    false => State::Normal,
                };
                Some(Kept {
                    window: w.hwnd,
                    name: String::new(),
                    aumid: w.aumid.clone(),
                    exe: w.exe.clone(),
                    title: Some(w.title.clone()),
                    display: display.device.clone(),
                    area: part(Shape::of(window)?.seen(), display.work),
                    state,
                })
            })
            .collect();
        windows.sort_by_key(|w| order.iter().position(|o| *o == w.window));
        windows
    }
}

impl Kept {
    /// `window` as it is now, known by its handle and its program alone.
    pub fn of(window: isize) -> Option<Self> {
        let handle = system::hwnd(window);
        let display = arrange::display_of(handle)?;
        // SAFETY: read-only queries; a stale handle is neither.
        let state = match unsafe { (IsIconic(handle).as_bool(), IsZoomed(handle).as_bool()) } {
            (true, _) => State::Minimized,
            (_, true) => State::Maximized,
            _ => State::Normal,
        };
        Some(Self {
            window,
            exe: program_of(handle),
            area: part(Shape::of(handle)?.seen(), display.work),
            display: display.device,
            state,
            ..Self::default()
        })
    }

    /// Makes this what [`put_back`] brings back.
    pub fn remember(self) {
        let kept = Store::read().and_then(|mut store| {
            store.before = vec![self];
            store.write()
        });
        if let Err(e) = kept {
            log::warn!("{e:#}");
        }
    }

    fn find_name(&mut self) {
        let about = icons::app(self.aumid.clone(), self.exe.clone());
        self.name = about.name.unwrap_or_else(|| self.exe.as_deref().map(file_stem).unwrap_or_default());
    }

    fn same_app(&self, other: &Self) -> bool {
        match (&self.aumid, &other.aumid) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => self.exe.is_some() && self.exe == other.exe,
        }
    }

    fn start(&self) -> bool {
        let about = icons::app(self.aumid.clone(), self.exe.clone());
        let Some(path) = about.path.or_else(|| self.exe.clone()) else { return false };
        glaze_desktop::opening::open("open", &path, None, system::folder_of(&path).as_ref())
            .inspect_err(|e| log::info!("a layout's app did not start: {e}"))
            .is_ok()
    }

    /// Puts `window` where this one was; whether Windows allowed that.
    fn put(&self, window: isize) -> bool {
        let window = system::hwnd(window);
        let show = |how| {
            // SAFETY: asks another window's thread; a stale handle just fails.
            let _ = unsafe { ShowWindowAsync(window, how) };
        };
        if self.state == State::Minimized {
            show(SW_SHOWMINNOACTIVE);
            return true;
        }
        let displays = glaze_desktop::monitor_infos();
        let own = displays.iter().find(|m| m.device == self.display);
        let Some(display) = own.or_else(|| displays.iter().find(|m| m.primary)) else { return false };
        let Some(shape) = Shape::of(window) else { return false };
        if !shape.go(window, target(self.area, display, own.is_some())) {
            return false;
        }
        if self.state == State::Maximized {
            show(SW_MAXIMIZE);
        }
        true
    }

    /// Whether `now` is where this one was, as near as a window can be told.
    fn there(&self, now: &Self) -> bool {
        self.state == now.state
            && (self.state == State::Minimized
                || self.display == now.display
                    && (self.state == State::Maximized || self.area.iter().zip(now.area).all(|(a, b)| (a - b).abs() < 0.005)))
    }
}

/// `seen` in fractions of `work`.
fn part(seen: Rect, work: Rect) -> [f32; 4] {
    let (width, height) = (work.width.max(1) as f32, work.height.max(1) as f32);
    [
        (seen.x - work.x) as f32 / width,
        (seen.y - work.y) as f32 / height,
        seen.width as f32 / width,
        seen.height as f32 / height,
    ]
}

/// Where `area` is on `display`. On another one than its `own`, all of it is on the screen.
fn target(area: [f32; 4], display: &Monitor, own: bool) -> Rect {
    let work = display.work;
    let of = |span: i32, share: f32| (span as f32 * share).round() as i32;
    let (mut width, mut height) = (of(work.width, area[2]), of(work.height, area[3]));
    let (mut x, mut y) = (work.x + of(work.width, area[0]), work.y + of(work.height, area[1]));
    if !own {
        (width, height) = (width.min(work.width), height.min(work.height));
        x = x.clamp(work.x, work.x + work.width - width);
        y = y.clamp(work.y, work.y + work.height - height);
    }
    Rect { x, y, width, height }
}

/// Without the titles nobody needs: a file should not say more about a person than it has to.
fn lean(mut windows: Vec<Kept>) -> Vec<Kept> {
    let alone: Vec<bool> = windows.iter().map(|w| windows.iter().filter(|o| w.same_app(o)).count() < 2).collect();
    for (window, _) in windows.iter_mut().zip(alone).filter(|(_, alone)| *alone) {
        window.title = None;
    }
    windows
}

/// Which of `open` each of `kept` is. Every open window is taken once.
fn matched(kept: &[Kept], open: &[Kept]) -> Vec<Option<usize>> {
    let program = |w: &Kept| w.exe.as_deref().and_then(|exe| exe.rsplit('\\').next().map(str::to_owned));
    let ways: [&dyn Fn(&Kept, &Kept) -> bool; 4] = [
        &|k, o| k.window == o.window && k.same_app(o),
        &|k, o| k.title.is_some() && k.title == o.title && k.same_app(o),
        &|k, o| k.same_app(o),
        // Some apps live in a new folder after each update.
        &|k, o| k.aumid.is_none() && o.aumid.is_none() && program(k).is_some() && program(k) == program(o),
    ];
    let mut found = vec![None; kept.len()];
    let mut taken = vec![false; open.len()];
    for way in ways {
        for (kept, found) in kept.iter().zip(&mut found).filter(|(_, found)| found.is_none()) {
            *found = open.iter().enumerate().position(|(i, o)| !taken[i] && way(kept, o));
            if let Some(i) = *found {
                taken[i] = true;
            }
        }
    }
    found
}

fn bring(kept: &[Kept], open: &mut Open, now: &[Kept], start: bool, front: bool) -> Outcome {
    let turn = TURN.fetch_add(1, Ordering::Relaxed) + 1;
    let mut outcome = Outcome::default();
    let mut waiting = Vec::new();
    let mut placed = Vec::new();
    for (i, found) in matched(kept, now).into_iter().enumerate() {
        match found.map(|at| &now[at]) {
            Some(window) if kept[i].there(window) || kept[i].put(window.window) => placed.push((i, window.window)),
            Some(_) => outcome.left_out.push(kept[i].name.clone()),
            None => waiting.push(i),
        }
    }
    outcome.moved = placed.len();
    stack(kept, &placed, front);
    if !start {
        return outcome;
    }

    let mut known: HashSet<isize> = now.iter().map(|w| w.window).collect();
    let mut begun: HashSet<usize> = HashSet::new();
    // One window of an app at a time: the next is asked for when this one is there.
    let mut begin = |waiting: &mut Vec<usize>, begun: &mut HashSet<usize>| {
        waiting.retain(|&i| {
            let busy = begun.contains(&i) || begun.iter().any(|&b| kept[b].same_app(&kept[i]));
            if busy {
                return true;
            }
            let started = kept[i].start();
            if started {
                begun.insert(i);
            } else {
                outcome.left_out.push(kept[i].name.clone());
            }
            started
        });
    };
    begin(&mut waiting, &mut begun);
    let until = Instant::now() + WAIT;
    // New windows, and how often each was looked at.
    let mut fresh: Vec<(usize, isize, u8)> = Vec::new();
    let mut started = 0;
    while !(waiting.is_empty() && fresh.is_empty()) && Instant::now() < until && TURN.load(Ordering::Relaxed) == turn {
        std::thread::sleep(LOOK);
        let now = open.read();
        fresh.retain_mut(|(i, window, looks)| {
            let Some(at) = now.iter().find(|w| w.window == *window) else {
                // It only said that the app was starting.
                waiting.push(*i);
                started -= 1;
                return false;
            };
            *looks += 1;
            if AGAIN.contains(looks) && !kept[*i].there(at) {
                kept[*i].put(*window);
            }
            *looks < AGAIN[1]
        });
        let new: Vec<_> = now.into_iter().filter(|w| !known.contains(&w.window)).collect();
        let wanted: Vec<_> = waiting.iter().map(|&i| kept[i].clone()).collect();
        let found: Vec<_> = matched(&wanted, &new).into_iter().zip(&waiting).filter_map(|(at, &i)| Some((i, new[at?].window))).collect();
        for (i, window) in found {
            known.insert(window);
            kept[i].put(window);
            fresh.push((i, window, 0));
            started += 1;
            waiting.retain(|&w| w != i);
            begun.remove(&i);
        }
        begin(&mut waiting, &mut begun);
    }
    outcome.started = started;
    outcome.left_out.extend(waiting.iter().map(|&i| kept[i].name.clone()));
    outcome
}

/// Puts the windows that were placed over the others, in their old order.
fn stack(kept: &[Kept], placed: &[(usize, isize)], front: bool) {
    let shown: Vec<_> = placed.iter().filter(|(i, _)| kept[*i].state != State::Minimized).map(|(_, w)| system::hwnd(*w)).collect();
    for window in shown.iter().rev() {
        let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
        // SAFETY: asks another window's thread; a stale handle just fails.
        let _ = unsafe { SetWindowPos(*window, Some(HWND_TOP), 0, 0, 0, 0, how) };
    }
    if let (true, Some(window)) = (front, shown.first()) {
        system::activate(*window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(window: isize, exe: &str, title: &str) -> Kept {
        Kept { window, exe: Some(exe.into()), title: Some(title.into()), ..Default::default() }
    }

    #[test]
    fn windows_are_found_again_by_handle_title_and_app() {
        let open = [
            window(1, r"c:\notes\notes.exe", "Shopping"),
            window(2, r"c:\notes\notes.exe", "Plans"),
            window(3, r"c:\chat\app-1.2\chat.exe", "Chat"),
            Kept { aumid: Some("Web.Work".into()), ..window(4, r"c:\web\web.exe", "Work") },
        ];
        let kept = [
            window(90, r"c:\notes\notes.exe", "Plans"),
            window(91, r"c:\notes\notes.exe", "Gone"),
            // It was updated since.
            window(3, r"c:\chat\app-1.1\chat.exe", "Chat"),
            // The same browser, another person.
            Kept { aumid: Some("Web.Home".into()), ..window(92, r"c:\web\web.exe", "Home") },
            window(93, r"c:\notes\notes.exe", "One too many"),
        ];
        assert_eq!(matched(&kept, &open), [Some(1), Some(0), Some(2), None, None]);
        // A handle that another app has now finds nothing.
        assert_eq!(matched(&[window(1, r"c:\paint\paint.exe", "Shopping")], &open), [None]);
    }

    #[test]
    fn a_window_goes_back_to_its_part_of_the_screen() {
        let rect = |x, y, width, height| Rect { x, y, width, height };
        let display = |device: &str, work: Rect| Monitor { device: device.into(), rect: work, work, dpi: 96, primary: true };
        let own = display("1", rect(1920, 30, 2560, 1410));
        let seen = rect(3200, 30, 1280, 1410);
        let area = part(seen, own.work);
        assert_eq!(target(area, &own, true), seen);
        // Partly outside: only another display needs all of it.
        let over = part(rect(1900, 1000, 800, 600), own.work);
        assert_eq!(target(over, &own, true), rect(1900, 1000, 800, 600));
        let small = display("2", rect(0, 0, 1280, 720));
        let there = target(over, &small, false);
        assert_eq!((there.x, there.y + there.height), (0, 720));
    }

    #[test]
    fn titles_are_kept_only_where_they_tell_windows_apart() {
        let kept = lean(vec![window(1, "a.exe", "One"), window(2, "a.exe", "Two"), window(3, "b.exe", "Private")]);
        assert_eq!(kept.iter().map(|w| w.title.as_deref()).collect::<Vec<_>>(), [Some("One"), Some("Two"), None]);
    }
}
