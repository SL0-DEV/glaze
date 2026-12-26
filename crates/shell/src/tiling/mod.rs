//! Windows that arrange themselves, if the person wants that (docs/tiling.md): `glaze-tiling` says
//! where each belongs, and this keeps the real ones there. The shell's window events tell what
//! happens to them; what waits for a moment has its time in [`Tiler::due`]. No code gets into other
//! programs, and all windows are where they were when it ends.

mod animation;
mod glide;
pub mod indicator;
mod overview;
mod parking;
mod picture;
mod platform;
mod projection;
mod rules;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_config::tiling::{Axis, Command, Constraints, Direction, Layout, Rect, Settings, Style, Suspended, WindowId};
use glaze_desktop::tiling_recovery::{Identity, Journal};
use glaze_desktop::win_events::{self, Arranged, Event, Subscription};
use glaze_desktop::{Monitor, Rect as Screen};
use glaze_bars::flyouts::winkey::WinKey;
use glaze_ui::{SurfaceId, Theme, Ui};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::*;

use animation::{Actor, Animator, Scene};
use overview::{Act, Overview};
use parking::{area, park};
use platform::{Placement, hwnd, id, near};
use rules::Rules;

/// A window that was moved is looked at after this: did it do what it was told?
const SETTLES: Duration = Duration::from_millis(350);
/// One that moved by itself is, when it has stood still for this long.
const STILL: Duration = Duration::from_millis(120);
/// New windows get their style and title in their first moments: how often they are looked at, and
/// how many times.
const YOUNG: Duration = Duration::from_millis(150);
const LOOKS: u8 = 5;
/// Displays that change do it in several steps.
const DISPLAYS: Duration = Duration::from_millis(150);
/// After one is closed, Windows brings another one to the front. The view doesn't follow it.
const CLOSES: Duration = Duration::from_millis(500);
/// How often a dragged window is looked at, and how often the row moves on under one that is held at
/// its end.
const DRAG: Duration = Duration::from_millis(16);
const SCROLL: Duration = Duration::from_millis(400);

/// What the thread of the window events leaves for this one.
#[derive(Default)]
struct Heard {
    events: Vec<Event>,
    /// The windows that are arranged.
    known: HashSet<isize>,
}

impl Heard {
    fn hear(&mut self, e: Event) {
        let h = HWND(e.window as _);
        let wanted = match e.event {
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_FOREGROUND | EVENT_SYSTEM_MINIMIZEEND => {
                self.known.contains(&e.window) || platform::could_be(h)
            }
            EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED | EVENT_OBJECT_LOCATIONCHANGE
            | EVENT_SYSTEM_MINIMIZESTART | EVENT_SYSTEM_MOVESIZESTART | EVENT_SYSTEM_MOVESIZEEND => {
                self.known.contains(&e.window)
            }
            _ => false,
        };
        // Only the last of many moves counts, but not across other events.
        let again = self.events.last().is_some_and(|l| (l.event, l.window) == (e.event, e.window));
        if wanted && !again {
            self.events.push(e);
            win_events::notify();
        }
    }
}

fn lock(heard: &Mutex<Heard>) -> MutexGuard<'_, Heard> {
    heard.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A window that is arranged.
struct Managed {
    identity: Identity,
    exe: String,
    border: [f64; 4],
    /// The one of Windows' virtual desktops that it is on.
    desktop: u128,
    /// Where it was told to be, and what it made of that, if it was something else.
    told: Option<Rect>,
    made: Option<Rect>,
    /// Where its picture ended when it left the screen.
    left: Option<Rect>,
    /// It was told a place and hasn't been looked at since.
    fresh: bool,
    check: Option<Instant>,
    /// How often it wasn't where it was told to be.
    tries: u8,
    /// How often it moved by itself, and when it last did.
    moves: (u8, Option<Instant>),
    /// Its place among the others, while it is minimized.
    away: Option<Suspended>,
    /// Maximized or in full screen: it isn't touched, and has its place among the others.
    alone: bool,
    /// It came maximized, and that ends with its first place.
    restore: bool,
    /// It draws itself in its new size, and then it leaves the screen.
    draws: bool,
    /// Its small windows that left the screen with it, and where they were.
    bubbles: Vec<(HWND, Rect)>,
}

/// A window in its first moments.
struct Young {
    window: WindowId,
    left: u8,
    at: Instant,
}

/// The person drags a window or one of its sides.
struct Drag {
    window: WindowId,
    from: Rect,
    last: Rect,
    /// A side is pulled.
    sized: bool,
    landing: Option<Rect>,
    next: Instant,
    scrolls: Instant,
}

/// While windows arrange themselves: the program of one, and whether those of it do so too. None for
/// a window that never does.
pub fn is_arranged(h: HWND) -> Option<(String, bool)> {
    let settings = glaze_config::Config::load().ok()?.tiling;
    if settings.style == Style::Off {
        return None;
    }
    let exe = platform::choosable(h)?;
    let on = !settings.float.contains(&exe);
    Some((exe, on))
}

/// Where a dragged window goes.
pub struct Landing {
    pub window: HWND,
    pub area: Screen,
    pub scale: f32,
}

pub struct Tiler {
    settings: Settings,
    /// By virtual desktop.
    layouts: HashMap<u128, Layout>,
    current: u128,
    windows: HashMap<WindowId, Managed>,
    heard: Arc<Mutex<Heard>>,
    _subscription: Subscription,
    followed: Arranged,
    journal: Journal,
    rules: Rules,
    /// None without Explorer, and there is only one desktop then.
    desktops: Option<IVirtualDesktopManager>,
    displays: Vec<Monitor>,
    animator: Animator,
    overview: Option<Overview>,
    /// It is to open or to close.
    asked: bool,
    /// Something was arranged that it doesn't show yet.
    changed: bool,
    /// Whether windows slide.
    pub slides: bool,
    young: Vec<Young>,
    drag: Option<Drag>,
    displays_at: Option<Instant>,
    closed: Option<Instant>,
    paused: bool,
}

impl Tiler {
    pub fn start(settings: Settings) -> Result<Self> {
        let mut journal = Journal::begin()?;
        journal.stop_snap()?;
        let heard = Arc::new(Mutex::new(Heard::default()));
        let ears = heard.clone();
        let mut tiler = Self {
            settings,
            layouts: HashMap::new(),
            current: 0,
            windows: HashMap::new(),
            heard,
            _subscription: Subscription::new(move |e| lock(&ears).hear(e)),
            followed: Arranged::default(),
            journal,
            rules: Rules::load(),
            // SAFETY: a public object of Windows' in this process.
            desktops: unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER) }.ok(),
            displays: Vec::new(),
            animator: Animator::default(),
            overview: None,
            asked: false,
            changed: false,
            slides: false,
            young: Vec::new(),
            drag: None,
            displays_at: None,
            closed: None,
            paused: false,
        };
        tiler.look_around();
        tiler.arrange(false);
        log::info!("{} windows are arranged ({:?})", tiler.windows.len(), tiler.settings.style);
        Ok(tiler)
    }

    pub fn update(&mut self, settings: Settings) {
        if self.settings == settings {
            return;
        }
        let old = std::mem::replace(&mut self.settings, settings);
        for l in self.layouts.values_mut() {
            l.configure(self.settings.clone());
        }
        let (was, is) = (&old.float, &self.settings.float);
        let other = |exe: &String| was.contains(exe) != is.contains(exe);
        let again: Vec<_> = self.windows.iter().filter(|(_, w)| other(&w.exe)).map(|(id, _)| *id).collect();
        again.into_iter().for_each(|w| self.meet_again(w));
        self.arrange(true);
    }

    /// While a game is played nothing here moves a window.
    pub fn pause(&mut self, on: bool) {
        if on == self.paused {
            return;
        }
        self.paused = on;
        self.animator.stop();
        self.shut();
        self.drag = None;
        if !on {
            lock(&self.heard).events.clear();
            self.look_around();
            self.arrange(false);
        }
    }

    pub fn displays_changed(&mut self) {
        self.shut();
        self.displays_at = Some(Instant::now() + DISPLAYS);
    }

    /// When [`Self::process`] has something to do that nobody will tell.
    pub fn due(&self) -> Option<Instant> {
        if self.paused {
            return None;
        }
        let checks = self.windows.values().filter_map(|w| w.check);
        let young = self.young.iter().map(|y| y.at);
        let shows = self.asked || self.overview.as_ref().is_some_and(|o| o.moves() || self.changed);
        let next = [self.drag.as_ref().map(|d| d.next), self.displays_at, shows.then(Instant::now)];
        checks.chain(young).chain(next.into_iter().flatten()).min()
    }

    /// Opens, follows and closes the overview.
    pub fn show(&mut self, ui: &mut Ui, theme: impl FnOnce() -> Theme) {
        let (asked, changed) = (std::mem::take(&mut self.asked), std::mem::take(&mut self.changed));
        let Some(l) = self.layouts.get(&self.current).filter(|_| !self.paused) else { return };
        match &mut self.overview {
            Some(open) if asked && !open.is_leaving() => open.leave(ui, l),
            _ if asked => {
                self.animator.stop();
                match Overview::open(ui, l, theme(), self.slides) {
                    Ok(open) => self.overview = Some(open),
                    Err(e) => log::warn!("no overview: {e:#}"),
                }
            }
            Some(open) if changed => open.follow(ui, l),
            _ => {}
        }
        if self.overview.as_mut().is_some_and(|open| !open.tick(ui, l)) {
            self.overview = None;
        }
        WinKey::set_overview(self.overview.as_ref().is_some_and(|open| !open.is_leaving()));
    }

    fn shut(&mut self) {
        if self.overview.take().is_some() {
            WinKey::set_overview(false);
        }
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.overview.as_ref().is_some_and(|open| open.owns(id))
    }

    /// The pointer in the overview.
    pub fn pointed(&mut self, ui: &mut Ui, event: &glaze_ui::Event) {
        let (Some(open), Some(l)) = (&mut self.overview, self.layouts.get_mut(&self.current)) else { return };
        let act = open.event(ui, l, event);
        if let Some(act) = act {
            log::debug!("in the overview: {act:?}");
        }
        match act {
            None => return,
            Some(Act::Close(window)) => return glaze_bars::system::close(hwnd(window)),
            Some(Act::Take(window)) => _ = l.focus(window),
            Some(Act::Show(workspace)) => _ = l.show(workspace),
            Some(Act::Drop { window, to, at, picture }) => {
                l.drop_in(window, to, at, picture);
                if let Some(w) = self.windows.get_mut(&window) {
                    w.told = None;
                }
                self.to_the_front();
                return self.arrange(false);
            }
        }
        self.asked = true;
        self.to_the_front();
        self.arrange(false);
    }

    /// The window with the focus of the layout gets that of Windows.
    fn to_the_front(&self) {
        let chosen = self.layouts.get(&self.current).and_then(Layout::focused);
        match chosen {
            Some(w) if hwnd(w) != platform::front() => _ = glaze_bars::system::activate(hwnd(w)),
            // SAFETY: no preconditions; without a desktop it does nothing.
            None => _ = unsafe { SetForegroundWindow(GetShellWindow()) },
            _ => {}
        }
    }

    pub fn landing(&self) -> Option<Landing> {
        let drag = self.drag.as_ref()?;
        let r = drag.landing?;
        let round = |v: f64| v.round() as i32;
        let screen = Screen { x: round(r.x), y: round(r.y), width: round(r.w), height: round(r.h) };
        let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let display = self.displays.iter().find(|d| area(d.rect).contains(x, y));
        Some(Landing {
            window: hwnd(drag.window),
            area: screen,
            scale: display.map_or(1.0, |d| d.dpi.max(96) as f32 / 96.0),
        })
    }

    pub fn process(&mut self, now: Instant) {
        let events = std::mem::take(&mut lock(&self.heard).events);
        if self.paused {
            return;
        }
        let mut changed = false;
        for e in events {
            changed |= self.event(e, now);
        }
        if self.displays_at.is_some_and(|at| at <= now) {
            self.displays_at = None;
            self.look_around();
            changed = true;
        }
        changed |= self.look_at_young(now);
        let due: Vec<_> = self.windows.iter().filter(|(_, w)| w.check.is_some_and(|at| at <= now)).map(|(id, _)| *id).collect();
        for window in due {
            changed |= self.check(window, now);
        }
        if self.drag.as_ref().is_some_and(|d| d.next <= now) {
            self.dragged(now);
        }
        if changed {
            self.arrange(true);
        }
    }

    /// Whether something is to be moved after it.
    fn event(&mut self, e: Event, now: Instant) -> bool {
        let h = HWND(e.window as _);
        let window = id(h);
        let known = self.windows.contains_key(&window);
        log::debug!("window event {:#x} of {window:?} (known: {known})", e.event);
        match e.event {
            EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                let destroyed = !platform::is_there(h);
                let gone = destroyed || !platform::is_shown(h) || platform::is_put_away(h);
                gone && self.let_go(window, destroyed)
            }
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED if known => self.is_on(window),
            EVENT_SYSTEM_FOREGROUND if known => {
                let other = self.is_on(window);
                let Some(w) = self.windows.get(&window) else { return false };
                let seen = platform::frame(h).is_some_and(|r| self.is_seen(r));
                let closing = self.closed.is_some_and(|at| now.saturating_duration_since(at) < CLOSES);
                if w.alone || w.away.is_some() || closing && seen {
                    return other;
                }
                if let Some(l) = self.layouts.get_mut(&w.desktop) {
                    l.focus(window);
                }
                true
            }
            EVENT_SYSTEM_MINIMIZESTART => {
                let Some(w) = self.windows.get_mut(&window).filter(|w| w.away.is_none()) else { return false };
                self.closed = Some(now);
                w.away = self.layouts.get_mut(&w.desktop).and_then(|l| l.suspend(window));
                true
            }
            EVENT_SYSTEM_MINIMIZEEND if known => self.comes_back(window),
            EVENT_SYSTEM_MOVESIZESTART => {
                let Some(from) = platform::frame(h).filter(|_| known) else { return false };
                self.animator.stop();
                self.drag =
                    Some(Drag { window, from, last: from, sized: false, landing: None, next: now + DRAG, scrolls: now + SCROLL });
                false
            }
            EVENT_SYSTEM_MOVESIZEEND => self.let_drop(window),
            EVENT_OBJECT_LOCATIONCHANGE => {
                let dragged = self.drag.as_ref().is_some_and(|d| d.window == window);
                if let Some(w) = self.windows.get_mut(&window).filter(|w| !w.fresh && !dragged) {
                    w.check = Some(now + STILL);
                }
                false
            }
            // Shown, back on the screen or in front, and unknown.
            _ if known => false,
            _ => {
                self.young.retain(|y| y.window != window);
                self.young.push(Young { window, left: LOOKS, at: now + YOUNG });
                self.admit(h, platform::front() == h)
            }
        }
    }

    /// Every window there is, for what happened while nobody listened, and every display.
    fn look_around(&mut self) {
        self.displays = glaze_desktop::monitor_infos();
        let monitors = self.monitors();
        for l in self.layouts.values_mut() {
            let gone = |m: &&String| !monitors.iter().any(|(id, ..)| id == *m);
            let gone: Vec<_> = l.monitors.iter().map(|m| &m.id).filter(gone).cloned().collect();
            for (id, area, full, scale) in monitors.clone() {
                l.add_monitor(id, area, full, scale);
            }
            for id in gone {
                l.remove_monitor(&id);
            }
        }
        let known: Vec<_> = self.windows.keys().copied().collect();
        for window in known {
            let h = hwnd(window);
            let (minimized, away) = (platform::is_minimized(h), self.windows[&window].away.is_some());
            if !platform::is_there(h) || !platform::is_shown(h) || platform::is_put_away(h) {
                self.let_go(window, !platform::is_there(h));
            } else if minimized && !away {
                let w = self.windows.get_mut(&window).expect("known");
                w.away = self.layouts.get_mut(&w.desktop).and_then(|l| l.suspend(window));
            } else if !minimized && away {
                self.comes_back(window);
            } else if let Some(w) = self.windows.get_mut(&window) {
                w.alone = platform::is_on_its_own(h);
            }
        }
        // In the order in which they are on the screen.
        let mut new: Vec<_> = platform::all()
            .into_iter()
            .filter(|h| !self.windows.contains_key(&id(*h)) && platform::could_be(*h) && !platform::is_minimized(*h))
            .filter_map(|h| platform::frame(h).map(|r| (h, r)))
            .collect();
        new.sort_by(|(_, a), (_, b)| (a.x, a.y).partial_cmp(&(b.x, b.y)).unwrap_or(std::cmp::Ordering::Equal));
        for (h, _) in new {
            self.admit(h, true);
        }
        let front = id(platform::front());
        if let Some(l) = self.windows.get(&front).and_then(|w| self.layouts.get_mut(&w.desktop)) {
            l.focus(front);
        }
    }

    /// Each display's name, which stays with it, what windows may cover of it, all of it, and its scale.
    fn monitors(&self) -> Vec<(String, Rect, Rect, f64)> {
        let paths = glaze_desktop::display_paths();
        let named = |m: &Monitor| {
            let path = paths.iter().find(|(device, _)| *device == m.device).map(|(_, path)| path);
            path.unwrap_or(&m.device).clone()
        };
        self.displays.iter().map(|m| (named(m), area(m.work), area(m.rect), f64::from(m.dpi.max(96)) / 96.0)).collect()
    }

    fn is_seen(&self, r: Rect) -> bool {
        self.displays.iter().any(|d| r.meets(area(d.rect)))
    }

    /// Windows doesn't know it yet for a very new window: that one is on the current one.
    fn desktop_of(&self, h: HWND) -> u128 {
        // SAFETY: a read-only query.
        let known = self.desktops.as_ref().and_then(|d| unsafe { d.GetWindowDesktopId(h) }.ok());
        known.map(|id| id.to_u128()).filter(|id| *id != 0).unwrap_or(self.current)
    }

    /// Another desktop may be in front now, or the window is on another one.
    fn is_on(&mut self, window: WindowId) -> bool {
        let h = hwnd(window);
        if platform::is_elsewhere(h) {
            return false;
        }
        let desktop = self.desktop_of(h);
        let switched = std::mem::replace(&mut self.current, desktop) != desktop;
        self.make_layout();
        let Some(w) = self.windows.get_mut(&window) else { return switched };
        if w.desktop == desktop {
            return switched;
        }
        let from = std::mem::replace(&mut w.desktop, desktop);
        let floats = self.layouts.get(&from).is_some_and(|l| l.is_floating(window));
        if w.away.is_none()
            && self.layouts.get_mut(&from).and_then(|l| l.suspend(window)).is_some()
            && let Some(l) = self.layouts.get_mut(&desktop)
        {
            let at = platform::frame(h).filter(|_| floats);
            l.insert(window, Constraints::default(), None, at, platform::front() == h);
        }
        true
    }

    fn make_layout(&mut self) {
        if !self.layouts.contains_key(&self.current) {
            let mut layout = Layout::new(self.settings.clone());
            for (id, area, full, scale) in self.monitors() {
                layout.add_monitor(id, area, full, scale);
            }
            self.layouts.insert(self.current, layout);
        }
    }

    /// Takes a window in, if it is one that is arranged.
    fn admit(&mut self, h: HWND, activate: bool) -> bool {
        let window = id(h);
        if self.windows.contains_key(&window) {
            return false;
        }
        let Some(found) = platform::find(h, &self.rules) else { return false };
        // Its place is written down before it is moved, or it isn't moved.
        if let Err(e) = self.journal.remember(found.identity) {
            log::warn!("a window isn't arranged: {e:#}");
            return false;
        }
        self.current = self.desktop_of(h);
        self.make_layout();
        let Some(layout) = self.layouts.get_mut(&self.current) else { return false };
        let frame = found.frame;
        let (x, y) = (frame.x + frame.w / 2.0, frame.y + frame.h / 2.0);
        let before = layout.focused_monitor.clone();
        let here = layout.monitors.iter().find(|m| m.full.contains(x, y)).map(|m| m.id.clone());
        if here.is_some() {
            layout.focused_monitor.clone_from(&here);
        }
        let floats = found.floating || self.settings.float.contains(&found.exe);
        let floating = floats.then(|| {
            let m = layout.monitors.iter().find(|m| Some(&m.id) == layout.focused_monitor.as_ref());
            // A window that opens where no display is comes to the middle of one.
            let middle = |a: Rect| Rect { x: a.x + (a.w - frame.w) / 2.0, y: a.y + (a.h - frame.h) / 2.0, ..frame };
            m.filter(|_| here.is_none()).map_or(frame, |m| middle(m.area))
        });
        let (min_w, min_h) = found.least;
        let least = Constraints { min_w, min_h, ..Default::default() };
        let had = layout.focused().is_some();
        layout.insert(window, least, found.owner, floating, activate);
        if !activate && had {
            layout.focused_monitor = before;
        }
        let maximized = platform::is_maximized(h);
        self.windows.insert(
            window,
            Managed {
                identity: found.identity,
                exe: found.exe,
                border: found.border,
                desktop: self.current,
                told: floating,
                made: None,
                left: None,
                fresh: false,
                check: None,
                tries: 0,
                moves: (0, None),
                away: None,
                alone: maximized && floats,
                restore: maximized && !floats,
                draws: false,
                bubbles: Vec::new(),
            },
        );
        lock(&self.heard).known.insert(window.0 as isize);
        self.follow();
        true
    }

    /// The window is closed or hidden: the others get its room.
    fn let_go(&mut self, window: WindowId, destroyed: bool) -> bool {
        let Some(w) = self.windows.remove(&window) else { return false };
        lock(&self.heard).known.remove(&(window.0 as isize));
        self.follow();
        if destroyed {
            self.journal.forget(w.identity);
        }
        if self.drag.as_ref().is_some_and(|d| d.window == window) {
            self.drag = None;
        }
        self.closed = Some(Instant::now());
        self.layouts.get_mut(&w.desktop).is_some_and(|l| {
            l.remove(window);
            true
        })
    }

    /// Puts a window back, to look at it anew: it is treated in another way from now on.
    fn meet_again(&mut self, window: WindowId) {
        let Some(identity) = self.windows.get(&window).map(|w| w.identity) else { return };
        self.animator.stop();
        self.let_go(window, false);
        self.journal.give_back(identity);
        self.young.retain(|y| y.window != window);
        self.young.push(Young { window, left: LOOKS, at: Instant::now() + YOUNG });
    }

    fn comes_back(&mut self, window: WindowId) -> bool {
        let front = platform::front() == hwnd(window);
        let Some(w) = self.windows.get_mut(&window) else { return false };
        let Some(saved) = w.away.take() else { return false };
        w.told = None;
        w.alone = platform::is_on_its_own(hwnd(window));
        if let Some(l) = self.layouts.get_mut(&w.desktop) {
            l.resume(saved, front);
        }
        true
    }

    fn follow(&mut self) {
        self.followed.follow(self.windows.values().map(|w| w.identity.pid));
    }

    fn look_at_young(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for mut y in std::mem::take(&mut self.young) {
            if y.at > now {
                self.young.push(y);
                continue;
            }
            let h = hwnd(y.window);
            (y.left, y.at) = (y.left - 1, now + YOUNG);
            if let Some(w) = self.windows.get(&y.window) {
                // Its title may only be there now.
                let rule = self.rules.of(&w.exe, &glaze_bars::apps::class_name(h), &platform::title(h));
                let floats = self.layouts.get(&w.desktop).is_some_and(|l| l.is_floating(y.window));
                if rule.ignore || rule.float && !floats {
                    self.meet_again(y.window);
                    changed = true;
                    continue;
                }
            } else {
                if !platform::could_be(h) {
                    continue;
                }
                changed |= self.admit(h, platform::front() == h);
            }
            if y.left > 0 {
                self.young.push(y);
            }
        }
        changed
    }

    /// What a browser asks in a small window of its own doesn't stay on the screen without it.
    fn take_bubbles(&mut self, window: WindowId, is: Rect) {
        let seen = self.is_seen(is);
        let on: Vec<_> = platform::bubbles(hwnd(window)).into_iter().map(|(h, r)| (h, r, self.is_seen(r))).collect();
        let Some(w) = self.windows.get_mut(&window) else { return };
        if seen {
            for (h, was) in w.bubbles.drain(..) {
                // Most programs bring them back themselves.
                if on.iter().any(|(b, _, on)| *b == h && !on) {
                    platform::put(h, was.x, was.y);
                }
            }
            return;
        }
        for (h, r, _) in on.into_iter().filter(|b| b.2) {
            platform::put(h, is.x, is.y);
            w.bubbles.push((h, r));
        }
    }

    /// Looks at a window that was moved, or that moved.
    fn check(&mut self, window: WindowId, now: Instant) -> bool {
        let h = hwnd(window);
        let Some(w) = self.windows.get_mut(&window) else { return false };
        w.check = None;
        let fresh = std::mem::take(&mut w.fresh);
        let draws = std::mem::take(&mut w.draws);
        if w.away.is_some() || platform::is_elsewhere(h) || platform::is_minimized(h) {
            return false;
        }
        let alone = platform::is_on_its_own(h);
        if alone != w.alone {
            w.alone = alone;
            w.told = None;
            return !alone;
        }
        let (Some(l), Some(is)) = (self.layouts.get_mut(&w.desktop), platform::frame(h)) else { return false };
        if alone {
            return false;
        }
        let Some(told) = w.told else { return true };
        if near(is, w.made.unwrap_or(told)) {
            w.tries = 0;
            self.take_bubbles(window, is);
            return draws;
        }
        if l.is_floating(window) {
            l.move_floating(window, is);
            w.told = Some(is);
            return false;
        }
        if !fresh {
            // Its program moves it. Once or twice that is an accident.
            let often = w.moves.1.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(3));
            w.moves = (if often { w.moves.0 + 1 } else { 1 }, Some(now));
            if w.moves.0 >= 3 {
                log::info!("{} moves its window by itself: it isn't arranged", w.exe);
                l.float_at(window, is);
            }
            w.told = None;
            return true;
        }
        w.tries += 1;
        if w.tries == 1 {
            // On a display of another scale it gave itself another size, say.
            w.border = platform::border(h).unwrap_or(w.border);
            w.told = None;
            return true;
        }
        let scale = platform::scale(h);
        let (more, less) = (|a: f64, b: f64| a > b + 16.0, |a: f64, b: f64| a < b - 64.0 * scale);
        if more(is.w, told.w) || more(is.h, told.h) {
            let least = |is: f64, told: f64| if more(is, told) { is / scale } else { 0.0 };
            l.learn_minimum(window, least(is.w, told.w), least(is.h, told.h));
            w.made = Some(is);
            return true;
        }
        if less(is.w, told.w) || less(is.h, told.h) || w.tries > 3 {
            log::info!("a window of {} doesn't take its place: it isn't arranged", w.exe);
            l.float_at(window, is);
            w.told = Some(is);
            return true;
        }
        // Whole lines of a terminal, say.
        w.made = Some(is);
        false
    }

    /// The window that is dragged, every moment.
    fn dragged(&mut self, now: Instant) {
        let Some(d) = &mut self.drag else { return };
        d.next = now + DRAG;
        let window = d.window;
        let Some(is) = platform::frame(hwnd(window)) else { return };
        // One that is held at the end of a row moves the row on.
        if near(is, d.last) && self.settings.style != Style::Scroll {
            return;
        }
        d.last = is;
        let stay = |a: f64, b: f64| usize::from((a - b).abs() < 2.0);
        let f = d.from;
        let sides = stay(is.x, f.x) + stay(is.y, f.y) + stay(is.x + is.w, f.x + f.w) + stay(is.y + is.h, f.y + f.h);
        // Straight up, down or along keeps two sides too, and the size.
        d.sized = sides >= 2 && ((is.w - f.w).abs() >= 2.0 || (is.h - f.h).abs() >= 2.0);
        let Some(l) = self.layouts.get_mut(&self.current).filter(|l| !l.is_floating(window)) else { return };
        if d.sized {
            d.landing = None;
            l.resize(window, is);
            self.arrange(false);
            return;
        }
        let Some((x, y)) = platform::pointer() else { return };
        d.landing = l.landing(window, x, y).filter(|_| sides < 4);
        if d.scrolls > now || self.settings.style != Style::Scroll {
            return;
        }
        let end = l.monitors.iter().find(|m| m.full.contains(x, y)).and_then(|m| {
            let (row, a, reach) = (m.axis == Axis::Horizontal, m.full, 24.0 * m.scale);
            let (at, first, last) = if row { (x, a.x, a.x + a.w) } else { (y, a.y, a.y + a.h) };
            match (at < first + reach, at > last - reach, row) {
                (true, _, true) => Some(Direction::Left),
                (true, _, false) => Some(Direction::Up),
                (_, true, true) => Some(Direction::Right),
                (_, true, false) => Some(Direction::Down),
                _ => None,
            }
        });
        if let Some(end) = end {
            d.scrolls = now + SCROLL;
            l.command(Command::Focus(end));
            self.arrange(true);
        }
    }

    fn let_drop(&mut self, window: WindowId) -> bool {
        self.dragged(Instant::now());
        let Some(d) = self.drag.take_if(|d| d.window == window) else { return false };
        let h = hwnd(window);
        let (Some(w), Some(is)) = (self.windows.get_mut(&window), platform::frame(h)) else { return false };
        w.alone = platform::is_on_its_own(h);
        let Some(l) = self.layouts.get_mut(&w.desktop).filter(|_| !w.alone) else { return false };
        if l.is_floating(window) {
            l.move_floating(window, is);
            w.told = Some(is);
            return false;
        }
        w.told = None;
        log::debug!("let go: {:?} -> {is:?}, a side: {}, to {:?}", d.from, d.sized, d.landing);
        if !d.sized
            && !near(is, d.from)
            && let Some((x, y)) = platform::pointer()
        {
            l.drop_at(window, x, y);
        }
        true
    }

    pub fn command(&mut self, command: Command) {
        if self.paused {
            return;
        }
        log::debug!("{command:?}");
        if command == Command::Overview {
            self.asked = true;
            return;
        }
        self.process(Instant::now());
        let front = id(platform::front());
        if self.windows.contains_key(&front) {
            self.is_on(front);
        }
        let Some(l) = self.layouts.get_mut(&self.current) else { return };
        // In the overview it is the marked one that counts.
        if self.overview.is_none() && self.windows.get(&front).is_some_and(|w| w.away.is_none()) {
            l.focus(front);
        }
        // Another virtual desktop is in front, without a window on it.
        if l.focused().is_some_and(|w| platform::is_elsewhere(hwnd(w))) {
            return;
        }
        l.command(command);
        // First to the front, so that nothing comes up over what moves.
        self.to_the_front();
        self.arrange(true);
    }

    /// Tells every window its place that isn't there.
    fn arrange(&mut self, slide: bool) {
        self.make_layout();
        self.changed = true;
        let (Some(l), Some(all)) = (self.layouts.get(&self.current), parking::all(&self.displays)) else { return };
        indicator::publish(l, &self.displays);
        let slide = slide && self.slides && self.overview.is_none() && !glaze_desktop::fullscreen_app_in_front();
        let dragged = self.drag.as_ref().map(|d| d.window);
        let mut scene = Scene::default();
        let now = Instant::now();
        for t in l.targets() {
            let h = hwnd(t.window);
            let is = platform::frame(h);
            let seen = is.filter(|r| self.is_seen(*r));
            let Some(w) = self.windows.get_mut(&t.window) else { continue };
            if w.alone || dragged == Some(t.window) || platform::is_elsewhere(h) {
                continue;
            }
            // Programs draw nothing beyond the screen, so there a window keeps the size it has, and one
            // that has never been arranged gets its size before it leaves.
            let waiting = is.filter(|_| seen.is_none() && !t.visible);
            let other = seen.filter(|r| (r.w - t.rect.w).abs() > 2.0 || (r.h - t.rect.h).abs() > 2.0);
            let first = other.filter(|_| !t.visible && w.told.is_none());
            w.draws = first.is_some();
            let to = match (first, waiting) {
                (Some(r), _) => {
                    let area = l.locate(t.window).map_or(all, |(m, _)| l.monitors[m].area);
                    Rect { x: r.x.min(area.x + area.w - t.rect.w).max(area.x), ..t.rect }
                }
                (_, Some(r)) => park(all, r),
                _ if t.visible => t.rect,
                _ => park(all, t.rect),
            };
            let same = w.told.is_some_and(|told| near(told, to));
            let end = projection::end(l, &t);
            let before = w.left.replace(end);
            if same && (w.fresh || is.is_some_and(|is| near(is, w.made.unwrap_or(to)))) {
                continue;
            }
            log::debug!("{:?} goes from {is:?} to {to:?}", t.window);
            (w.told, w.made) = (Some(to), None);
            (w.fresh, w.check) = (true, Some(now + SETTLES));
            scene.places.push(Placement { window: t.window, rect: to, border: w.border, restore: std::mem::take(&mut w.restore) });
            let from = seen.or(before).unwrap_or(end);
            if t.visible || seen.is_some() {
                scene.actors.push(Actor { window: t.window, from, to: end });
            }
        }
        if scene.places.is_empty() {
            return;
        }
        if slide && !scene.actors.is_empty() {
            self.animator.play(scene);
        } else {
            self.animator.stop();
            scene.places.iter().for_each(Placement::apply);
        }
    }
}

impl Drop for Tiler {
    fn drop(&mut self) {
        self.animator.stop();
        indicator::clear();
        // The journal puts all windows back.
    }
}
