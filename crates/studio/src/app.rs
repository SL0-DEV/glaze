//! Studio's state and behaviour: where the user is, what's focused and hovered, drags, the
//! overlays, and what every action does. Views (`view.rs`, `pages/`) read it to build each frame;
//! input from the window comes back through [`App::event`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use glaze_ui::controls::{Behavior, Input, Key, ScrollArea, Target, key};
use glaze_ui::{Button, Event, Point, Rect};
use serde_json::{Value, json};

use crate::actions::{Action, Bar, Choices, Edit, FieldId, Page, Panel, Section, Slot, Source};
use crate::docs::{DocId, Docs, Op, Saved};
use crate::library::Library;
use crate::settings::{Kind, Place, Setting};
use crate::system::System;
use crate::theme::Theme;

/// Everything the views read about where the user is.
#[derive(Debug, Clone, Default)]
pub struct Nav {
    pub page: Option<Page>,
    pub section: Option<Section>,
    pub wallpaper: Option<usize>,
    /// The display a wallpaper is chosen for. `None` is all of them.
    pub wallpaper_display: Option<usize>,
    pub filter: crate::actions::Filter,
    /// The wallpapers page shows those to get, not those on this PC.
    pub discover: bool,
    pub look_windows: bool,
    /// Look edits the look the wallpaper brings (its theme file), not the user's.
    pub look_theme: bool,
    pub display: usize,
    pub widget: Option<String>,
    pub bar: Option<Bar>,
    pub module: Option<Slot>,
    pub panel: Option<Panel>,
    pub integration: usize,
    pub plugins: bool,
    pub more: HashSet<Key>,
    pub scroll: HashMap<Key, f32>,
}

impl Nav {
    pub fn page(&self) -> Page {
        self.page.unwrap_or(Page::Home)
    }

    pub fn scroll(&self, key: Key) -> f32 {
        self.scroll.get(&key).copied().unwrap_or(0.0)
    }
}

/// What one built frame said: the targets (hit id - 1), scroll views, title-area parts, the
/// regions F6 moves between, and where each setting row is (for the palette's deep links).
#[derive(Default)]
pub struct Frame {
    pub targets: Vec<Target<Action>>,
    pub scrolls: Vec<ScrollArea>,
    pub regions: Vec<Rect>,
    pub anchors: HashMap<&'static str, (Key, f32)>,
    /// Targets from here on belong to the open overlay (modal for the keyboard).
    pub overlay_from: usize,
}

/// A drag in progress.
#[derive(Debug, Clone)]
pub enum Drag {
    Inspector { from: f32, width: f32 },
    Slider {
        edit: Edit,
        track: Rect,
        min: f64,
        max: f64,
        step: f64,
    },
    Thumb {
        view: Key,
        track: Rect,
        content: f32,
        grab: f32,
        start: f32,
    },
}

/// A wheel notch still gliding to where the page will rest.
#[derive(Debug, Clone, Copy)]
struct Glide {
    view: Key,
    to: f32,
    at: Instant,
}

/// How fast a glide closes in: 90 % of the way after about 125 ms.
const GLIDE: f32 = 18.0;
/// How long a setting that was looked for by name keeps its outline.
const FLASH: Duration = Duration::from_millis(1500);

/// The overlay over the page (one at a time).
#[derive(Debug, Clone, PartialEq)]
pub enum Overlay {
    T3Pair,
    PluginConsent,
    PluginUninstall(String),
    Palette { selected: usize },
    AddWallpaper { source: Option<Source>, picked: Option<String> },
    AddWidget,
    AddModule { bar: Bar },
    FirstRun { step: u8, starter: Option<usize>, taskbar: usize },
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    /// The action button's label and what it does ("Undo").
    pub action: Option<(String, Action)>,
    pub until: Instant,
}

/// The one live text field (windowless RichEdit) and what it edits.
pub struct Field {
    pub id: FieldId,
    pub field: glaze_ui::TextField,
}

/// Messages from Studio's worker threads and the file watcher.
pub enum Msg {
    Document(Box<crate::docs::Done>),
    Finished(Box<dyn FnOnce(&mut App) + Send>),
    Resolved(u64, Box<Theme>),
    HistoryFailed(u64),
    DesktopRestored(Result<crate::system::RestoreResult, String>),
    PluginPrepared(Result<glaze_widgets::plugin_manager::Package, String>),
    PluginInstalled(Result<String, String>),
    T3Machines(Result<crate::editing::plugins::Machines, String>),
    Assistant(glaze_config::AssistantProvider, crate::panel::assistant::Found),
    Agents(crate::panel::agents::Done),
    /// What the assistant made of a description, by question.
    Described(u64, Result<crate::describe::Answer, String>),
    Files(Vec<crate::watch::Change>),
    Image(crate::images::Loaded),
    Places(u64, Result<Vec<serde_json::Value>, String>),
    Workshop(crate::editing::workshop::Done),
    PeekEnded,
    /// The wallpaper has new colours.
    Look,
}

/// What the image workers post back to wake the loop.
pub const WM_STUDIO: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 41;

pub struct App {
    /// Shared page state; `windowed` selects the standalone host instead of docking.
    pub panel: Option<crate::panel::State>,
    pub plugins: crate::editing::plugins::State,
    pub workshop: crate::editing::workshop::State,
    pub online: crate::editing::online::State,
    pub docs: Docs,
    pub theme: Theme,
    /// The window's surface while Windows blurs what is behind it; opaque without it.
    pub frost: Option<glaze_ui::Rgba>,
    pub scale: f32,
    pub size: (u32, u32),
    pub nav: Nav,
    pub library: Library,
    resolver: crate::theme::Resolver,
    scanning: bool,
    pub(crate) library_ready: bool,
    scan_again: bool,
    pub(crate) library_busy: bool,
    pub(crate) after_scan: Option<crate::editing::wallpapers::Added>,
    pub(crate) folders: RefCell<HashMap<std::path::PathBuf, Option<std::path::PathBuf>>>,
    /// How far Glaze is with the files of a wallpaper in use, and when to look again.
    pub(crate) getting: Option<glaze_theme::media::Progress>,
    pub(crate) files_due: Option<Instant>,
    pub system: System,
    pub registry: glaze_widgets::registry::Registry,
    pub monitors: Vec<glaze_desktop::Monitor>,
    /// What `config.display_themes` calls each of `monitors`.
    pub display_ids: Vec<String>,
    pub input: Input,
    pub frame: Frame,
    pub drag: Option<Drag>,
    pub overlay: Option<Overlay>,
    pub toast: Option<Toast>,
    pub images: RefCell<crate::images::Images>,
    pub stage: RefCell<crate::stage::Cache>,
    pub flash: Option<(&'static str, Instant)>,
    /// A setting the palette opened: scrolled to once its row is drawn.
    pub pending_reveal: Option<&'static str>,
    /// A drag on a value Studio writes only at the end (a wallpaper's own file).
    pub pending_value: Option<(Edit, Value)>,
    slider_preview_due: Option<Instant>,
    glide: Option<Glide>,
    /// Where setting rows were drawn this frame (moved into `frame` after it).
    pub anchors: RefCell<HashMap<&'static str, (Key, f32)>>,
    pub field: Option<Field>,
    /// Search texts by field (palette, wallpapers, widgets, places…).
    pub texts: HashMap<FieldId, String>,
    pub places: Vec<Value>,
    pub places_query: u64,
    pub window: Option<windows::Win32::Foundation::HWND>,
    /// A select asked for its menu: the control's rect (client pixels) and its options. The
    /// window's loop opens the kit's menu there and answers with [`App::chose`].
    pub picking: Option<(Rect, Choices)>,
    /// An action menu asked to open under its control; the loop opens it like a select's.
    pub menu: Option<(Rect, Vec<crate::actions::MenuItem>)>,
    pub dirty: bool,
    pub quit: bool,
    /// Goldens fix the clock and leave out live data.
    pub fixture: bool,
    pub peeking: bool,
    pub inbox: Option<std::sync::mpsc::Sender<Msg>>,
    /// The thread to wake with [`WM_STUDIO`].
    pub thread: u32,
}

impl App {
    /// Studio as it opens: the files, the wallpapers, the machine.
    pub fn new(text: &glaze_ui::Text, scale: f32, size: (u32, u32)) -> Self {
        let docs = Docs::load();
        let docked = crate::panel::enabled();
        let theme = Theme::initial(&docs, glaze_ui::controls::Type::new(text));
        let library = Library::default();
        let mut app = Self::with(docs, theme, library, scale, size, false);
        app.read_monitors();
        app.system = System::probe();
        app.panel = Some(crate::panel::State::default());
        app.panel.as_mut().unwrap().windowed = !docked;
        app.nav.display = app.monitors.iter().position(|m| m.primary).unwrap_or(0);
        app.system.gpus();
        if !docked && let Some(step) = first_screen(&app.docs) {
            app.panel.as_mut().unwrap().page = crate::panel::Page::FirstRun;
            app.overlay = Some(Overlay::FirstRun { step, starter: None, taskbar: 0 });
        }

        app
    }

    /// Studio with fixed files, wallpapers and monitors, for golden images.
    #[cfg(test)]
    pub fn fixture(docs: Docs, theme: Theme, library: Library, size: (u32, u32)) -> Self {
        let mut app = Self::with(docs, theme, library, 1.0, size, true);
        app.monitors = vec![
            glaze_desktop::Monitor {
                device: "\\\\.\\DISPLAY1".into(),
                rect: glaze_desktop::Rect {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                work: glaze_desktop::Rect {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                dpi: 96,
                primary: true,
            },
            glaze_desktop::Monitor {
                device: "\\\\.\\DISPLAY2".into(),
                rect: glaze_desktop::Rect {
                    x: -2560,
                    y: 9,
                    width: 2560,
                    height: 1440,
                },
                work: glaze_desktop::Rect {
                    x: -2560,
                    y: 9,
                    width: 2560,
                    height: 1440,
                },
                dpi: 96,
                primary: false,
            },
        ];
        app.display_ids = app.monitors.iter().map(|m| m.device.clone()).collect();
        app.system = System::fixture();
        app
    }

    fn with(docs: Docs, theme: Theme, library: Library, scale: f32, size: (u32, u32), fixture: bool) -> Self {
        Self {
            panel: None,
            plugins: Default::default(),
            workshop: Default::default(),
            online: Default::default(),
            docs,
            theme,
            frost: None,
            scale,
            size,
            nav: Nav::default(),
            library,
            resolver: Default::default(),
            scanning: false,
            library_ready: fixture,
            scan_again: false,
            library_busy: false,
            after_scan: None,
            folders: Default::default(),
            getting: None,
            files_due: None,
            system: System::default(),
            registry: glaze_widgets::registry::builtins(),
            monitors: Vec::new(),
            display_ids: Vec::new(),
            input: Input::default(),
            frame: Frame::default(),
            drag: None,
            overlay: None,
            toast: None,
            images: RefCell::new(crate::images::Images::default()),
            stage: RefCell::new(crate::stage::Cache::default()),
            flash: None,
            pending_reveal: None,
            pending_value: None,
            slider_preview_due: None,
            glide: None,
            anchors: RefCell::new(HashMap::new()),
            field: None,
            texts: HashMap::new(),
            places: Vec::new(),
            places_query: 0,
            window: None,
            picking: None,
            menu: None,
            dirty: true,
            quit: false,
            fixture,
            peeking: false,
            inbox: None,
            thread: 0,
        }
    }

    // --- Reading ------------------------------------------------------------------------------

    pub fn wallpaper_enabled(&self) -> bool {
        self.get(DocId::Config, "/wallpaper_enabled").and_then(Value::as_bool).unwrap_or(true)
    }

    pub fn get(&self, doc: DocId, path: &str) -> Option<&Value> {
        self.docs.get(doc, path)
    }

    /// A setting's current value, its default when unset.
    pub fn value(&self, s: &Setting) -> Value {
        if let Some(v) = self.get(s.doc, s.path)
            && !v.is_null()
        {
            return v.clone();
        }
        match s.kind {
            Kind::Switch { default } => json!(default),
            Kind::Choice { default, .. } | Kind::Select { default, .. } => {
                serde_json::from_str(default).unwrap_or(Value::Null)
            }
            Kind::Slider { default, .. } => json!(default),
            Kind::Text { .. } | Kind::Color => json!(""),
            Kind::Custom => Value::Null,
        }
    }

    pub fn text(&self, id: &FieldId) -> &str {
        self.texts.get(id).map_or("", String::as_str)
    }

    pub fn px(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn read_monitors(&mut self) {
        self.monitors = glaze_desktop::monitor_infos();
        let paths = glaze_desktop::display_paths();
        // Without a path Windows keeps no lasting name for it; its number is the best there is.
        self.display_ids = self.monitors.iter()
            .map(|m| paths.iter().find(|(name, _)| *name == m.device).map_or(&m.device, |(_, path)| path).clone())
            .collect();
    }

    /// The display the stages show.
    pub fn display(&self) -> Option<&glaze_desktop::Monitor> {
        self.monitors
            .get(self.nav.display)
            .or_else(|| self.monitors.iter().find(|m| m.primary))
            .or(self.monitors.first())
    }

    pub fn is_open(&self, more: Key) -> bool {
        self.nav.more.contains(&more)
    }

    // --- Input --------------------------------------------------------------------------------

    /// The target under `p`, topmost first.
    pub(crate) fn target_at(&self, p: Point) -> Option<&Target<Action>> {
        self.frame
            .targets
            .iter()
            .rev()
            .find(|t| t.visible.is_some_and(|r| r.contains(p)))
    }

    fn target(&self, key: Key) -> Option<&Target<Action>> {
        self.frame.targets.iter().find(|t| t.key == key)
    }

    /// Pointer and keyboard share the wallpaper card's kit menu and existing actions.
    fn wallpaper_menu(&mut self, target: Option<Target<Action>>, at: Option<Point>) -> bool {
        let Some(target) = target else { return false };
        let index = match target.action {
            Action::Panel(crate::panel::Command::Wallpaper(i))
            | Action::Panel(crate::panel::Command::Builder(crate::builder::Command::Edit(i)))
            | Action::UseWallpaper(i) => i,
            _ => return false,
        };
        if index >= self.library.items.len() { return false }
        let rows = crate::panel::editors::wallpapers::card_menu(self, index);
        self.input.focus = Some(target.key);
        self.input.focus_visible = at.is_none();
        self.menu = Some((at.map_or(target.rect, |p| Rect::new(p.x, p.y, 0.0, 0.0)), rows));
        self.dirty = true;
        true
    }

    /// Handles one window event. Sets `dirty` when the next frame differs.
    pub fn event(&mut self, event: Event) {
        if self.overlay == Some(Overlay::T3Pair) {
            if matches!(event, Event::Wheel(..) | Event::Press(_, Button::Right)) { return; }
        } else if crate::panel::event(self, &event) { return; }
        match event {
            Event::Move(p) => self.pointer_move(p.at),
            Event::Leave => {
                if self.drag.is_none() && self.input.hover.take().is_some() {
                    self.dirty = true;
                }
                self.input.pointer = None;
            }
            Event::Press(p, Button::Left) => self.press(p.at),
            Event::Release(p, Button::Left) => self.release(p.at),
            Event::Press(p, Button::Right) => {
                if self.wallpaper_menu(self.target_at(p.at).cloned(), Some(p.at)) {
                    return;
                }
                // Right-clicking the bare wallpaper on Home: the desktop menu's settings.
                if self.nav.page() == Page::Home
                    && let Some(Action::Nav(Page::Wallpapers)) = self.target_at(p.at).map(|t| t.action.clone())
                {
                    self.go(Page::Settings);
                    self.nav.section = Some(Section::Desktop);
                }
            }
            Event::Wheel(p, delta) => self.wheel(p.at, delta),
            Event::FilesDropped(p) => {
                let files = glaze_ui::take_dropped_files();
                if !crate::builder::drop_files(self, &files, p.at) {
                    crate::editing::wallpapers::add_files(self, files);
                }
            }
            Event::Key(vk) => self.key(vk),
            Event::CaptureLost => {
                if self.drag.is_some() {
                    self.end_drag();
                }
            }
            Event::Invoke(id) => {
                if let Some(t) = self.frame.targets.get(id as usize - 1) {
                    let action = t.action.clone();
                    self.run(action);
                }
            }
            Event::Focus(id) => {
                if let Some(t) = self.frame.targets.get(id as usize - 1) {
                    self.input.focus = Some(t.key);
                    self.input.focus_visible = true;
                    self.dirty = true;
                }
            }
            Event::TextChanged => self.text_changed(),
            Event::TextSubmit => self.text_submit(),
            Event::Resized(w, h) => {
                self.size = (w, h);
                self.dirty = true;
            }
            Event::SettingChanged => {
                self.retheme();
                self.read_monitors();
            }
            Event::Close => self.quit = true,
            _ => {}
        }
    }

    fn pointer_move(&mut self, p: Point) {
        self.input.pointer = Some(p);
        if let Some(drag) = self.drag.clone() {
            self.drag_to(drag, p);
            return;
        }
        let hover = self.target_at(p).map(|t| t.key);
        if hover != self.input.hover {
            self.input.hover = hover;
            self.dirty = true;
        }
    }

    fn press(&mut self, p: Point) {
        let Some(t) = self.target_at(p) else {
            self.blur_field();
            if let Some(area) = self.track_at(p) {
                let thumb = glaze_ui::controls::key((area.key, "thumb"));
                let above = self.target(thumb).is_some_and(|t| p.y < t.rect.top);
                self.scroll_page(area, if above { -1.0 } else { 1.0 });
            }
            return;
        };
        let (key, behavior, action) = (t.key, t.behavior.clone(), t.action.clone());
        self.input.pressed = Some(key);
        self.input.focus = Some(key);
        self.input.focus_visible = false;
        self.dirty = true;
        match behavior {
            Behavior::Slider {
                track,
                min,
                max,
                step,
                value,
            } => {
                if let Action::Slider(edit) = action {
                    // A thumb grab preserves the pointer offset. A track press seeks immediately.
                    let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0) as f32;
                    let offset = p.x - (track.left + fraction * track.width());
                    let mut track = track;
                    if offset.abs() <= self.px(9.0) {
                        track.left += offset;
                        track.right += offset;
                    }
                    let drag = Drag::Slider {
                        edit,
                        track,
                        min,
                        max,
                        step,
                    };
                    self.capture(true);
                    self.drag = Some(drag.clone());
                    self.drag_to(drag, p);
                }
            }
            Behavior::Thumb {
                view,
                track,
                content,
            } => {
                self.capture(true);
                self.drag = Some(Drag::Thumb {
                    view,
                    track,
                    content,
                    grab: p.y,
                    start: self.nav.scroll(view),
                });
            }
            Behavior::Field => {
                if let Action::Field(id) = action {
                    self.focus_field(id);
                }
            }
            Behavior::Drag => self.start_drag(&action, p),
            _ => {
                if !matches!(action, Action::Field(_)) {
                    self.blur_field_soft();
                }
            }
        }
    }

    fn release(&mut self, p: Point) {
        if let Some(drag) = self.drag.clone() {
            // The up event can be ahead of the last coalesced move.
            if matches!(drag, Drag::Slider { .. }) {
                self.drag_to(drag, p);
            }
            self.end_drag();
            return;
        }
        let pressed = self.input.pressed.take();
        self.dirty = true;
        if let Some(t) = self.target_at(p)
            && Some(t.key) == pressed
            && !matches!(t.behavior, Behavior::Field | Behavior::Slider { .. } | Behavior::Thumb { .. })
        {
            let action = t.action.clone();
            self.run(action);
        }
    }

    fn wheel(&mut self, p: Point, delta: i16) {
        // The innermost scroll view under the pointer (views are listed outer before inner).
        let Some(area) = self
            .frame
            .scrolls
            .iter()
            .rev()
            .find(|a| a.viewport.contains(p))
            .copied()
        else {
            return;
        };
        // A touchpad already sends small steps; a notch glides, and more notches carry it on.
        self.scroll_by(area, glaze_ui::scroll::wheel_step(delta, self.scale, area.viewport.height()), delta % 120 == 0);
    }

    fn scroll_by(&mut self, area: ScrollArea, by: f32, glides: bool) {
        let now = self.nav.scroll(area.key);
        if self.fixture || !glides || glaze_ui::el::reduced_motion() {
            self.glide = None;
            self.scroll_to(area.key, now + by, area);
            return;
        }
        let glide = self.glide.filter(|g| g.view == area.key);
        let max = (area.content - area.viewport.height()).max(0.0);
        let to = (glide.map_or(now, |g| g.to) + by).clamp(0.0, max);
        self.glide = Some(Glide { view: area.key, to, at: glide.map_or_else(Instant::now, |g| g.at) });
    }

    /// Most of a page up or down, so that a line or two stays in sight.
    fn scroll_page(&mut self, area: ScrollArea, pages: f32) {
        self.scroll_by(area, pages * area.viewport.height() * 0.9, true);
    }

    /// The scroll view Page Down and End are for: the focused control's, else the one under the
    /// pointer, else the largest.
    fn page_area(&self) -> Option<ScrollArea> {
        let scrolls = || self.frame.scrolls.iter().filter(|a| a.content > a.viewport.height() + 0.5);
        let focused = self.input.focus.and_then(|k| self.target(k)).and_then(|t| t.scroll);
        scrolls()
            .find(|a| Some(a.key) == focused)
            .or_else(|| scrolls().rev().find(|a| self.input.pointer.is_some_and(|p| a.viewport.contains(p))))
            .or_else(|| scrolls().max_by(|a, b| {
                let size = |r: Rect| r.width() * r.height();
                size(a.viewport).total_cmp(&size(b.viewport))
            }))
            .copied()
    }

    /// The scroll view whose scrollbar track is at `p`.
    fn track_at(&self, p: Point) -> Option<ScrollArea> {
        let wide = self.px(11.0);
        self.frame.scrolls.iter().rev().copied().find(|a| {
            a.content > a.viewport.height() + 0.5 && a.viewport.contains(p) && p.x >= a.viewport.right - wide
        })
    }

    /// Moves a wheel's glide on to this frame.
    fn glide(&mut self) {
        let Some(glide) = self.glide else { return };
        let area = self.frame.scrolls.iter().find(|a| a.key == glide.view).copied();
        let Some(area) = area.filter(|_| self.drag.is_none()) else {
            self.glide = None;
            return;
        };
        let now = Instant::now();
        let from = self.nav.scroll(glide.view);
        let left = glide.to - from;
        let step = left * (1.0 - (-GLIDE * (now - glide.at).as_secs_f32()).exp());
        if left.abs() < 0.5 {
            self.glide = None;
            self.scroll_to(glide.view, glide.to, area);
        } else {
            self.glide = Some(Glide { at: now, ..glide });
            self.scroll_to(glide.view, from + step, area);
        }
    }

    /// Whether the next display frame differs without any input.
    pub fn animating(&self) -> bool {
        self.glide.is_some()
    }

    fn scroll_to(&mut self, key: Key, offset: f32, area: ScrollArea) {
        let max = (area.content - area.viewport.height()).max(0.0);
        let offset = offset.clamp(0.0, max);
        if (self.nav.scroll(key) - offset).abs() > 0.1 {
            self.nav.scroll.insert(key, offset);
            self.dirty = true;
            // The pointer now sits over something else.
            if let Some(p) = self.input.pointer {
                self.input.hover = None;
                self.pointer_move(p);
            }
        }
    }

    fn capture(&self, on: bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
        if let Some(hwnd) = self.window {
            // SAFETY: capture of our own window, released at the drag's end.
            unsafe {
                if on {
                    SetCapture(hwnd);
                } else {
                    let _ = ReleaseCapture();
                }
            }
        }
    }

    fn drag_to(&mut self, drag: Drag, p: Point) {
        match drag {
            Drag::Inspector { from, width } => {
                self.panel.as_mut().unwrap().window.inspector_drag = Some(width + (from - p.x) / self.scale);
                self.dirty = true;
            }
            Drag::Slider {
                edit,
                track,
                min,
                max,
                step,
                ..
            } => {
                let t = ((p.x - track.left) / track.width().max(1.0)).clamp(0.0, 1.0) as f64;
                let value = round_step(min + (max - min) * t, step, min);
                self.set_live(&edit, number(value));
            }
            Drag::Thumb {
                view,
                track,
                content,
                grab,
                start,
            } => {
                if let Some(area) = self.frame.scrolls.iter().find(|a| a.key == view).copied() {
                    let ratio = content / track.height().max(1.0);
                    self.scroll_to(view, start + (p.y - grab) * ratio, area);
                }
            }
        }
    }

    fn start_drag(&mut self, action: &Action, p: Point) {
        match action {
            Action::Panel(crate::panel::Command::ResizeInspector) => {
                let width = crate::view::inspector_width(self) / self.scale;
                self.capture(true);
                self.panel.as_mut().unwrap().window.inspector_drag = Some(width);
                self.drag = Some(Drag::Inspector { from: p.x, width });
            }
            other => {
                let other = other.clone();
                self.run(other);
            }
        }
    }

    pub(crate) fn end_drag(&mut self) {
        self.slider_preview_due = None;
        let drag = self.drag.take();
        let history_label = match &drag {
            Some(Drag::Slider { edit, .. }) => Some(edit.label.to_string()),
            _ => None,
        };
        self.capture(false);
        self.input.pressed = None;
        self.dirty = true;
        match drag {
            Some(Drag::Inspector { .. }) => {
                let width = crate::view::inspector_width(self) / self.scale;
                self.panel.as_mut().unwrap().window.inspector_drag = None;
                self.apply("Inspector width", vec![Op {
                    doc: DocId::Studio, path: crate::view::INSPECTOR_SETTING.into(), value: Some(json!(width)),
                }]);
            }
            Some(Drag::Slider { edit, .. }) => {
                if let Some((edit, value)) = self.pending_value.take() {
                    // Release is its own drag transaction, even after another drag of this
                    // wallpaper knob; only consecutive list picks coalesce.
                    if let Some(panel) = &self.panel { panel.history.borrow_mut().end_picks(); }
                    self.set(&edit, value);
                    return;
                }
                if let Err(e) = self.docs.commit_live(&edit.label) {
                    self.alert(format!("{e:#}"));
                }
                self.after_edit(&[edit.doc]);
            }
            _ => {}
        }
        if let Some(label) = history_label { crate::panel::record_drag(self, &label); }
    }

    // --- Keyboard -----------------------------------------------------------------------------

    fn key(&mut self, vk: u16) {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
        // SAFETY: plain key-state queries for the message being handled.
        let down = |vk: i32| unsafe { GetKeyState(vk) } < 0;
        self.key_with(vk, (down(0x11), down(0x10), down(0x12)));
    }

    /// One key press with its modifiers (Ctrl, Shift, Alt).
    pub fn key_with(&mut self, vk: u16, (ctrl, shift, alt): (bool, bool, bool)) {
        self.dirty = true;
        if self.overlay == Some(Overlay::T3Pair) {
            match vk {
                0x1B => self.run(Action::Dismiss),
                0x09 => self.tab(if shift { -1 } else { 1 }),
                0x0D => self.activate(false),
                0x20 if self.input.focus != Some(glaze_ui::controls::key("pair-code")) => self.activate(true),
                _ => crate::editing::plugins::pairing::key_down(self, vk, ctrl, shift),
            }
            return;
        }
        if self.field.is_none() && (vk == 0x5D || (shift && vk == 0x79)) {
            if self.wallpaper_menu(self.input.focus.and_then(|k| self.target(k)).cloned(), None) {
                return;
            }
        }
        if self.panel.is_some() && crate::panel::on_key(self, vk, (ctrl, shift, alt)) {
            return;
        }
        match (ctrl, vk) {
            (true, 0x4B) => return self.run(Action::Palette), // K
            (true, 0x5A) if !shift => return self.run(Action::Undo), // Z
            (true, 0x5A) | (true, 0x59) => return self.run(Action::Redo), // Shift+Z, Y
            (true, 0x44) if !shift => return self.run(Action::Peek), // D
            (true, 0x44) => return self.run(Action::DuplicateWidget), // Ctrl+Shift+D
            (true, 0xBC) => return self.run(Action::Nav(Page::Settings)), // ,
            (true, 0x31..=0x36) => {
                return self.run(Action::Nav(Page::ALL[usize::from(vk - 0x31)]));
            }
            (true, 0x46) => {
                // Ctrl+F: the page's search.
                let id = match self.nav.page() {
                    Page::Wallpapers => Some(FieldId::WallpaperSearch),
                    Page::Integrations => Some(FieldId::IntegrationSearch),
                    _ if self.overlay == Some(Overlay::AddWidget) => Some(FieldId::WidgetSearch),
                    _ => None,
                };
                if let Some(id) = id {
                    self.focus_field(id);
                }
                return;
            }
            _ => {}
        }
        if self.peeking {
            return;
        }
        match vk {
            0x1B => self.escape(),
            0x09 => self.tab(if shift { -1 } else { 1 }),
            0x75 => self.region(if shift { -1 } else { 1 }), // F6
            0x0D | 0x20 => self.activate(vk == 0x20),
            0x25..=0x28 => {
                if alt {
                    self.reorder(if matches!(vk, 0x26 | 0x25) { -1 } else { 1 });
                } else if !crate::editing::key(self, vk, shift) {
                    self.arrows(vk, shift);
                }
            }
            0x24 | 0x23 if self.on_slider() => self.slider_key(if vk == 0x24 { f64::MIN } else { f64::MAX }),
            0x21..=0x24 => {
                if let Some(area) = self.page_area() {
                    match vk {
                        0x21 | 0x22 => self.scroll_page(area, if vk == 0x21 { -1.0 } else { 1.0 }),
                        _ => self.scroll_by(area, if vk == 0x24 { -area.content } else { area.content }, true),
                    }
                }
            }
            _ => {
                crate::editing::key(self, vk, shift);
            }
        }
    }

    fn escape(&mut self) {
        if self.field.is_some() && !matches!(self.overlay, Some(Overlay::Palette { .. })) {
            self.blur_field();
            return;
        }
        if self.overlay.is_some() {
            self.run(Action::Dismiss);
            return;
        }
        self.run(Action::Back);
    }

    /// Targets the keyboard moves through: in the open overlay, else everywhere.
    fn focusable(&self) -> Vec<usize> {
        let modal = self.overlay.is_some();
        let first_overlay = self.frame.overlay_start();
        let chooser = self.panel.as_ref().and_then(|state| state.chooser.borrow().open);
        self.frame
            .targets
            .iter()
            .enumerate()
            .filter(|(i, t)| {
                !matches!(t.action, Action::None | Action::Dismiss)
                    && !matches!(t.behavior, Behavior::Thumb { .. })
                    && (!modal || *i >= first_overlay)
                    && chooser.is_none_or(|id| t.group == Some(id)
                        || t.action == Action::More(id) && t.key != glaze_ui::controls::key((id, "outside")))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn region_of(&self, rect: Rect) -> usize {
        let c = Point::new((rect.left + rect.right) / 2.0, (rect.top + rect.bottom) / 2.0);
        self.frame
            .regions
            .iter()
            .position(|r| r.contains(c))
            .unwrap_or(usize::MAX)
    }

    fn tab(&mut self, delta: i32) {
        let list = self.focusable();
        if list.is_empty() {
            return;
        }
        let at = self
            .input
            .focus
            .and_then(|k| list.iter().position(|&i| self.frame.targets[i].key == k));
        let next = match at {
            Some(i) => list[(i as i32 + delta).rem_euclid(list.len() as i32) as usize],
            None if delta > 0 => list[0],
            None => list[list.len() - 1],
        };
        self.focus_target(next);
    }

    fn region(&mut self, delta: i32) {
        let list = self.focusable();
        if list.is_empty() || self.frame.regions.is_empty() {
            return;
        }
        let current = self
            .input
            .focus
            .and_then(|k| self.target(k))
            .map_or(usize::MAX, |t| self.region_of(t.rect));
        let count = self.frame.regions.len() as i32;
        for step in 1..=count {
            let want = if current == usize::MAX {
                if delta > 0 { step - 1 } else { count - step }
            } else {
                (current as i32 + delta * step).rem_euclid(count)
            } as usize;
            if let Some(&i) = list
                .iter()
                .find(|&&i| self.region_of(self.frame.targets[i].rect) == want)
            {
                self.focus_target(i);
                return;
            }
        }
    }

    /// Focuses target `i` from the keyboard, scrolling it into view. A field takes the typing at
    /// once, with its text selected, and one that is left keeps what was typed.
    fn focus_target(&mut self, i: usize) {
        let t = &self.frame.targets[i];
        let (key, rect, scroll) = (t.key, t.rect, t.scroll);
        let field = match &t.action {
            Action::Field(id) if matches!(t.behavior, Behavior::Field) => Some(id.clone()),
            _ => None,
        };
        if field.is_none() || field != self.field.as_ref().map(|f| f.id.clone()) {
            self.blur_field_soft();
        }
        if let Some(id) = field {
            self.focus_field(id);
            if let Some(f) = &self.field {
                f.field.select_all();
            }
        }
        self.glide = None;
        self.input.focus = Some(key);
        self.input.focus_visible = true;
        if let Some(view) = scroll
            && let Some(area) = self.frame.scrolls.iter().find(|a| a.key == view).copied()
        {
            let offset = self.nav.scroll(view);
            let pad = self.px(16.0);
            let ring = self.px(5.0);
            if rect.top < area.viewport.top + ring {
                self.scroll_to(view, offset - (area.viewport.top - rect.top) - pad, area);
            } else if rect.bottom > area.viewport.bottom - ring {
                self.scroll_to(view, offset + (rect.bottom - area.viewport.bottom) + pad, area);
            }
        }
        self.dirty = true;
    }

    fn activate(&mut self, space: bool) {
        let focused = self.input.focus.and_then(|k| self.target(k));
        // Enter presses a welcome page's main button while nothing else has the focus.
        let main = || self.frame.targets.iter().find(|t| t.action == Action::FirstRunNext);
        let Some(t) = focused.or_else(|| if space || crate::panel::first_run::asks(self) { None } else { main() }) else {
            return;
        };
        if space && matches!(t.behavior, Behavior::Slider { .. }) {
            return;
        }
        let action = t.action.clone();
        match action {
            Action::Field(id) => self.focus_field(id),
            // A switch among the palette's results flips in place; Enter still goes there.
            Action::PaletteRun(i) if space && crate::search::toggle(self, i) => {}
            action => self.run(action),
        }
    }

    /// Arrows: within a group (segments, tiles, rows) move to the neighbour, and pick it when
    /// the group is a choice; on a slider, step it.
    fn arrows(&mut self, vk: u16, shift: bool) {
        let Some(t) = self.input.focus.and_then(|k| self.target(k)) else {
            return;
        };
        if let Behavior::Slider { .. } = t.behavior {
            let up = matches!(vk, 0x26 | 0x27);
            self.slider_step(if up { 1.0 } else { -1.0 } * if shift { 10.0 } else { 1.0 });
            return;
        }
        let Some(group) = t.group else { return };
        let delta = if matches!(vk, 0x25 | 0x26) { -1 } else { 1 };
        let members: Vec<usize> = self
            .frame
            .targets
            .iter()
            .enumerate()
            .filter(|(_, m)| m.group == Some(group))
            .map(|(i, _)| i)
            .collect();
        let Some(at) = members.iter().position(|&i| self.frame.targets[i].key == t.key) else {
            return;
        };
        let next = members[(at as i32 + delta).clamp(0, members.len() as i32 - 1) as usize];
        self.focus_target(next);
        let choice = matches!(
            self.frame.targets[next].action,
            Action::Set(..) | Action::SetStyle(_) | Action::WindowsLook(_) | Action::Preset(_)
        );
        if choice {
            let action = self.frame.targets[next].action.clone();
            self.run(action);
        }
    }

    fn slider_step(&mut self, steps: f64) {
        let Some(t) = self.input.focus.and_then(|k| self.target(k)) else {
            return;
        };
        if let (
            Behavior::Slider {
                min,
                max,
                step,
                value,
                ..
            },
            Action::Slider(edit),
        ) = (&t.behavior, &t.action)
        {
            let v = round_step((value + step * steps).clamp(*min, *max), *step, *min);
            let edit = edit.clone();
            self.set(&edit, number(v));
        }
    }

    fn on_slider(&self) -> bool {
        self.input.focus.and_then(|k| self.target(k)).is_some_and(|t| matches!(t.behavior, Behavior::Slider { .. }))
    }

    fn slider_key(&mut self, to: f64) {
        if let Some(t) = self.input.focus.and_then(|k| self.target(k))
            && let (Behavior::Slider { min, max, .. }, Action::Slider(edit)) = (&t.behavior, &t.action)
        {
            let v = to.clamp(*min, *max);
            let edit = edit.clone();
            self.set(&edit, number(v));
        }
    }

    /// Alt+arrows: move the focused row of a sortable list.
    fn reorder(&mut self, delta: i32) {
        let Some(action) = self.input.focus.and_then(|k| self.target(k)).map(|t| t.action.clone()) else {
            return;
        };
        match action {
            Action::SelectModule(Some(slot)) => self.run(Action::MoveModule(slot, delta)),
            _ => {}
        }
    }

    // --- Text fields --------------------------------------------------------------------------

    /// Focuses a text field, creating its RichEdit (the one live field).
    pub fn focus_field(&mut self, id: FieldId) {
        if self.field.as_ref().is_some_and(|f| f.id == id) {
            return;
        }
        self.blur_field();
        let Some(hwnd) = self.window else {
            self.input.focus = Some(field_key(&id));
            return;
        };
        let initial = self.field_initial(&id);
        let size = self.theme.ty.style(glaze_ui::controls::Font::Body, self.scale).size
            * if self.panel.is_some() { 13.0 / 14.0 } else { 1.0 };
        let color = self.theme.palette.ink1;
        match glaze_ui::TextField::new(hwnd, Rect::new(-1000.0, -1000.0, 10.0, 10.0), several_lines(&id), size, color) {
            Ok(field) => {
                let _ = field.set_text(&initial);
                // Code has its own use for Tab.
                if !matches!(id, FieldId::ShaderCode) {
                    field.leave_on_tab();
                }
                field.focus();
                self.field = Some(Field { id: id.clone(), field });
                self.input.focus = Some(field_key(&id));
                self.dirty = true;
            }
            Err(e) => log::warn!("text field: {e:#}"),
        }
    }

    fn field_initial(&self, id: &FieldId) -> String {
        if matches!(id, FieldId::ShaderCode) { return crate::builder::code(self); }
        if let Some(value) = crate::panel::field_initial(self, id) { return value; }
        if let FieldId::Text(DocId::Studio, path) = id
            && let Some(rest) = path.strip_prefix("/plugins/setting/")
            && let Some((plugin, key)) = rest.split_once('/') {
            let key = key.replace("~1", "/").replace("~0", "~");
            let schema = self.plugins.installed.iter().find(|m| m.id == plugin).and_then(|m| m.settings.iter().find(|s| s["key"].as_str() == Some(&key)));
            let value = self.plugins.preferences.settings.get(plugin).and_then(|v| v.get(&key)).or_else(|| schema.map(|s| &s["default"]));
            return value.map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_default();
        }
        match id {
            FieldId::Text(doc, path) => self
                .get(*doc, path)
                .map(|v| match v {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    other => other.to_string(),
                })
                .unwrap_or_default(),
            FieldId::Hex(path) => self
                .get(DocId::Config, path)
                .and_then(Value::as_str)
                .filter(|s| s.starts_with('#'))
                .unwrap_or("")
                .to_owned(),
            other => self.text(other).to_owned(),
        }
    }

    /// Ends editing: setting fields commit what was typed.
    pub fn blur_field(&mut self) {
        if let Some(f) = self.field.take() {
            let text = f.field.text().unwrap_or_default();
            f.field.blur();
            self.commit_field(&f.id, text, false);
            self.dirty = true;
        }
    }

    /// Ends editing only for fields that live in the page (a click elsewhere).
    fn blur_field_soft(&mut self) {
        if self
            .field
            .as_ref()
            .is_some_and(|f| !matches!(f.id, FieldId::Palette))
        {
            self.blur_field();
        }
    }

    fn text_changed(&mut self) {
        let Some(f) = &self.field else { return };
        let text = f.field.text().unwrap_or_default();
        let id = f.id.clone();
        if self.texts.get(&id) != Some(&text) {
            if self.panel.is_some() && matches!(id, FieldId::Palette) {
                self.panel.as_mut().unwrap().page = crate::panel::Page::Search;
            } else if matches!(id, FieldId::Palette) {
                self.overlay = Some(Overlay::Palette { selected: 0 });
            }
            if matches!(id, FieldId::PlaceSearch) {
                self.search_places(&text);
            }
            self.texts.insert(id.clone(), text.clone());
            if matches!(id, FieldId::ShaderCode) { crate::builder::code_changed(self, text); }
        }
        self.dirty = true;
    }

    fn text_submit(&mut self) {
        let Some(f) = &self.field else { return };
        let text = f.field.text().unwrap_or_default();
        let id = f.id.clone();
        match id {
            FieldId::Palette => {
                if let Some(Overlay::Palette { selected }) = self.overlay {
                    self.run(Action::PaletteRun(selected));
                }
            }
            FieldId::AddUrl => self.run(Action::AddCommit(true)),
            FieldId::Describe(target) => {
                self.blur_field();
                self.run(Action::Panel(crate::panel::Command::Describe(crate::describe::Command::Ask(target))));
            }
            FieldId::WidgetSearch => {
                self.blur_field();
                crate::panel::editors::widgets::add_found(self);
            }
            _ => {
                self.commit_field(&id, text, true);
                self.blur_field();
            }
        }
    }

    fn commit_field(&mut self, id: &FieldId, text: String, _submitted: bool) {
        if matches!(id, FieldId::ShaderCode) { crate::builder::code_changed(self, text); return; }
        match id {
            FieldId::Text(doc, path) => {
                let current = self.field_initial(id);
                if text != current {
                    let value = if text.trim().is_empty() {
                        None
                    } else {
                        let text = if several_lines(id) { &text } else { text.trim() };
                        Some(Value::String(text.to_owned()))
                    };
                    let label = Setting::get_by_path(*doc, path).map_or("Text", |s| s.label);
                    self.set(&Edit::new(*doc, path.clone(), label), value.unwrap_or(Value::Null));
                }
            }
            FieldId::Hex(path) => {
                // "#ff8800" or "ff8800".
                let hex = format!("#{}", text.trim().trim_start_matches('#'));
                if let Some(color) = glaze_config::Color::parse(&hex) {
                    self.apply("Color", vec![Op {
                        doc: DocId::Config,
                        path: path.to_string(),
                        value: Some(json!(color.hex())),
                    }]);
                }
            }
            other => {
                self.texts.insert(other.clone(), text);
            }
        }
    }

    fn search_places(&mut self, query: &str) {
        self.places_query += 1;
        let (Some(inbox), id, query) = (self.inbox.clone(), self.places_query, query.trim().to_owned()) else {
            return;
        };
        if query.len() < 2 {
            self.places.clear();
            return;
        }
        let thread = self.thread;
        std::thread::spawn(move || {
            use glaze_plugin_weather::service::Source;
            let found = glaze_plugin_weather::client::OpenMeteo::new()
                .search(&query)
                .map_err(|e| format!("{e:?}"))
                .and_then(|list| serde_json::to_value(list).map_err(|e| e.to_string()))
                .map(|v| v.as_array().cloned().unwrap_or_default());
            let _ = inbox.send(Msg::Places(id, found));
            crate::wake(thread);
        });
    }

    // --- Edits --------------------------------------------------------------------------------

    /// Sets a value as one undoable step (a click, a key).
    pub fn set(&mut self, edit: &Edit, value: Value) {
        if crate::panel::intercept_set(self, edit, &value) { return; }
        let value = (!value.is_null()).then_some(value);
        if edit.doc == DocId::Studio && crate::editing::intercept(self, &edit.path, value.clone()) {
            self.dirty = true;
            return;
        }
        self.apply(&edit.label, vec![Op {
            doc: edit.doc,
            path: edit.path.to_string(),
            value,
        }]);
    }

    /// Sets a value during a drag (written once, at the end).
    fn set_live(&mut self, edit: &Edit, value: Value) {
        if self.panel.is_some() && let Some((edit, value)) = crate::panel::slider_edit(edit, &value) {
            self.set_live(&edit, value);
            return;
        }
        if edit.doc == DocId::Studio {
            // A wallpaper's own file: written when the drag ends.
            self.pending_value = Some((edit.clone(), value));
            self.dirty = true;
            return;
        }
        let mut ops = vec![Op {
            doc: edit.doc,
            path: edit.path.to_string(),
            value: Some(value),
        }];
        if edit.doc == DocId::Config && edit.path.starts_with("/look") {
            ops.extend(crate::look::projection_after(&self.docs, &ops));
        }
        match self.docs.live(&ops) {
            Ok(()) => {
                self.dirty = true;
                // Draw every move locally. Bound desktop reloads and coalesce input
                // while retaining the final pointer position for the release commit.
                if !self.fixture {
                    // A draft's preview is one small file away; the desktop reloads more than that.
                    let wait = if matches!(edit.doc, DocId::Theme(_)) { 40 } else { 125 };
                    self.slider_preview_due.get_or_insert_with(|| Instant::now() + Duration::from_millis(wait));
                }
            }
            Err(e) => self.alert(format!("{e:#}")),
        }
    }

    /// Applies edits as one step, keeping the shell's look files in step with the user's
    /// look (`look.rs`).
    pub fn apply(&mut self, label: &str, mut ops: Vec<Op>) {
        // Legacy theme controls use a folder-qualified pseudo pointer. Resolve it before
        // editing, so picks, resets and typed values share the same document transaction.
        let mut resolved = Vec::new();
        for op in ops {
            if op.doc == DocId::Studio && let Some(rest) = op.path.strip_prefix("/theme:") {
                if self.fixture { return; }
                let (folder, pointer) = rest.split_once('/').unwrap_or((rest, ""));
                let folder = std::path::PathBuf::from(folder.replace("~1", "/").replace("~0", "~"));
                match self.docs.theme_ops(&self.library, &folder, &format!("/{pointer}"), op.value) {
                    Ok(theme_ops) => resolved.extend(theme_ops),
                    Err(error) => {
                        crate::panel::theme_failed(self, &folder, &format!("{error:#}"));
                        return;
                    }
                }
            } else { resolved.push(op); }
        }
        ops = resolved;
        if ops
            .iter()
            .any(|op| op.doc == DocId::Config && op.path.starts_with("/look"))
        {
            let projected = crate::look::projection_after(&self.docs, &ops);
            ops.extend(projected);
        }
        let docs: Vec<DocId> = ops.iter().map(|o| o.doc).collect();
        let checkpoint = self.docs.undo_count();
        match self.docs.edit(label, &ops) {
            Ok(()) => {
                self.after_edit(&docs);
                crate::panel::record_edit(self, label, &ops, checkpoint);
            }
            Err(e) => {
                crate::panel::save_failed(self, docs.first().copied(), &format!("{e:#}"));
                if self.panel.is_none() { self.alert(format!("{e:#}")); }
            }
        }
        self.dirty = true;
    }

    /// Return the result to the window thread, which owns all UI state.
    pub(crate) fn work<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static,
        done: impl FnOnce(&mut App, T) + Send + 'static) {
        let Some(inbox) = self.inbox.clone() else { return };
        let thread = self.thread;
        std::thread::spawn(move || {
            let result = job();
            let _ = inbox.send(Msg::Finished(Box::new(move |app| done(app, result))));
            crate::wake(thread);
        });
    }

    /// Asks core whether Glaze starts with Windows. Setup, Tasks and Settings can switch it as
    /// well, and Studio's own switch, used in the meantime, knows better than this answer.
    pub fn read_autostart(&self) {
        let known = self.system.autostart.clone();
        self.work(|| crate::system::autostart("status"), move |app, state| match state {
            Ok(state) if app.system.autostart == known && !app.system.setting_autostart => {
                app.system.autostart = Some(state);
                app.dirty = true;
            }
            Ok(_) => {}
            Err(e) => log::warn!("Cannot tell whether Glaze starts with Windows: {e:#}"),
        });
    }

    /// Whether the look and the wallpapers are still being read for the first time.
    pub fn opening(&self) -> bool {
        !self.library_ready || !self.resolver.answered
    }

    pub fn rescan(&mut self) {
        self.scan(&[]);
    }

    fn scan(&mut self, changed: &[std::path::PathBuf]) {
        if self.scanning {
            self.scan_again = true;
            return;
        }
        let name = theme_name(&self.docs);
        if self.inbox.is_none() {
            // The command-line agent needs its answer before it returns.
            self.library = Library::scan(name.as_deref());
            crate::editing::workshop::offer(self);
            self.library_ready = true;
            return;
        }
        self.scanning = true;
        let workshop = self.workshop.items.clone();
        let previous = (!changed.is_empty()).then(|| self.library.clone());
        let dirs = changed.to_vec();
        self.work(move || {
            let mut library = previous.unwrap_or_default();
            if dirs.is_empty() || !dirs.iter().all(|dir| library.refresh_user(dir)) {
                library = Library::scan(name.as_deref());
                library.offer(&workshop);
            }
            (name, library)
        }, Self::scanned);
    }

    fn scanned(&mut self, (name, mut library): (Option<String>, Library)) {
        self.scanning = false;
        let active = theme_name(&self.docs);
        if std::mem::take(&mut self.scan_again)
            || (name != active && !library.set_active(active.as_deref())) {
            self.rescan();
            return;
        }
        let selected = self.nav.wallpaper.and_then(|i| self.library.items.get(i)).map(|w| w.dir.clone());
        self.library = library;
        self.library_ready = true;
        self.nav.wallpaper = selected.and_then(|dir| self.library.by_dir(&dir));
        self.dirty = true;
        if let Some(added) = self.after_scan.take() {
            crate::editing::wallpapers::added(self, added);
        }
    }

    pub(crate) fn refresh_themes(&mut self, dirs: &[std::path::PathBuf]) {
        for dir in dirs {
            if let Some(index) = self.library.by_dir(dir) {
                let canonical = &self.library.items[index].canonical;
                if let Some(id) = self.docs.ids().find(|id| matches!(id, DocId::Theme(_))
                    && self.docs.doc(*id).path.as_deref().and_then(std::path::Path::parent) == Some(canonical)) {
                    self.docs.follow(id);
                }
            }
        }
        let name = theme_name(&self.docs).unwrap_or_else(|| glaze_theme::DEFAULT_THEME.into());
        if dirs.iter().any(|dir| dir.file_name() == std::path::Path::new(&name).file_name()
            || self.library.active().is_some_and(|i| self.library.items[i].dir == *dir)) {
            self.resolve_theme(true, true);
        }
        self.scan(dirs);
    }

    /// What follows an edit: Studio's own look, the wallpapers' active state.
    fn after_edit(&mut self, docs: &[DocId]) {
        if self.inbox.is_none() && !self.fixture && docs.iter().any(|id| matches!(id, DocId::Theme(_))) {
            self.rescan();
        }
        if docs.contains(&DocId::Plugins) { crate::panel::sync_connections(self); }
        if docs.iter().any(|id| matches!(id, DocId::Studio | DocId::Config | DocId::Bars)) {
            self.resolve_theme(false, false);
        }
        if docs.contains(&DocId::Config) {
            let name = theme_name(&self.docs);
            if !self.library.set_active(name.as_deref()) && !self.fixture && !self.scanning {
                self.rescan();
            }
        }
    }

    /// An existing wallpaper manifest is an ordinary undoable document, with its owner's
    /// parser and ownership check; the on-disk format remains exactly the same.
    pub fn edit_theme(&mut self, label: &str, dir: &std::path::Path, pointer: &str, value: Option<Value>) {
        if self.fixture { return; }
        match self.docs.theme_ops(&self.library, dir, pointer, value) {
            Ok(ops) => {
                self.apply(label, ops);
                if let crate::docs::Saved::Failed(error) = &self.docs.saved && self.docs.failed_doc().is_some() {
                    crate::panel::theme_failed(self, dir, &error.clone());
                } else {
                    crate::panel::theme_saved(self, dir);
                }
            }
            Err(error) => {
                crate::panel::theme_failed(self, dir, &format!("{error:#}"));
                if self.panel.is_none() { self.alert(format!("{error:#}")); }
            }
        }
    }

    /// Reads the theme again: its settings, the wallpaper's colours or Windows changed.
    pub fn retheme(&mut self) {
        self.resolve_theme(false, true);
    }

    fn resolve_theme(&mut self, reload: bool, force: bool) {
        if let Some(inbox) = self.inbox.clone() {
            self.resolver.request(&self.docs, &self.theme, inbox, self.thread, reload, force);
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, action: Option<(String, Action)>) {
        self.toast = Some(Toast {
            text: text.into(),
            action,
            until: Instant::now() + Duration::from_secs(6),
        });
        self.dirty = true;
    }

    /// Says what didn't work.
    #[track_caller]
    pub fn alert(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.fixture {
            glaze_desktop::health::shown(&text);
        }
        self.toast = Some(Toast {
            text,
            action: None,
            until: Instant::now() + Duration::from_secs(8),
        });
        self.dirty = true;
    }

    /// After an undoable edit: a toast offering Undo.
    pub fn toast_undo(&mut self, text: impl Into<String>) {
        self.toast(text, Some(("Undo".into(), Action::Undo)));
    }

    // --- Navigation ---------------------------------------------------------------------------

    pub fn go(&mut self, page: Page) {
        self.blur_field_soft();
        if self.nav.page() != page {
            self.nav.page = Some(page);
            self.input.focus = None;
            self.remember_place();
        }
        self.dirty = true;
    }

    /// Opens a setting's place, its More, scrolls to it and flashes it (the palette's Enter).
    pub fn reveal(&mut self, s: &'static Setting) {
        match s.place {
            Place::Page(page) => self.go(page),
            Place::Themes => self.go(Page::Look),
            Place::Look { windows } => {
                self.go(Page::Look);
                self.nav.look_windows = windows;
            }
            Place::Bars(bar) => {
                self.go(Page::Bars);
                self.nav.bar = bar;
                self.nav.module = None;
                self.nav.panel = None;
            }
            Place::BarsPanel(panel) => {
                self.go(Page::Bars);
                self.nav.bar = None;
                self.nav.panel = Some(panel);
            }
            Place::Settings(section) => {
                self.go(Page::Settings);
                self.nav.section = Some(section);
            }
        }
        if let Some(group) = s.more {
            self.nav.more.insert(more_key(s.place, group));
        }
        self.flash = Some((s.id, Instant::now()));
        self.pending_reveal = Some(s.id);
        self.dirty = true;
    }

    /// After a frame, scroll a revealed setting into view (its row's place is known now).
    pub fn settle_reveal(&mut self) {
        let Some(mut id) = self.pending_reveal.take() else { return };
        if !self.frame.anchors.contains_key(id)
            && let Some(first) = Setting::waits_for(id)
        {
            id = first;
            self.flash = Some((id, Instant::now()));
            self.dirty = true;
        }
        if let Some(&(view, y)) = self.frame.anchors.get(id)
            && let Some(area) = self.frame.scrolls.iter().find(|a| a.key == view).copied()
        {
            let offset = self.nav.scroll(view);
            let target = offset + (y - area.viewport.top) - area.viewport.height() / 3.0;
            self.scroll_to(view, target, area);
        }
    }

    fn remember_place(&mut self) {
        if self.fixture || self.panel.is_some() {
            return;
        }
        let page = self.nav.page().key();
        if self.get(DocId::Studio, "/page").and_then(Value::as_str) != Some(page) {
            self.apply("Page", vec![Op {
                doc: DocId::Studio,
                path: "/page".into(),
                value: Some(json!(page)),
            }]);
        }
    }

    /// When the loop must wake next (a toast or flash ending), if any.
    pub fn deadline(&self) -> Option<Instant> {
        let flash = self.flash.map(|(_, at)| at + FLASH);
        let toast = self.toast.as_ref().map(|t| t.until);
        let saved = match self.docs.saved {
            Saved::Done(at) => Some(at + Duration::from_secs(2)),
            _ => None,
        };
        let status = self.system.next_poll(self.watching_status());
        let minute = self.panel.as_ref().and_then(|s| s.next_minute.get());
        let reclaim = self.panel.as_ref().and_then(|s| s.reclaim_at.get());
        [flash, toast, saved, status, minute, reclaim, self.slider_preview_due, self.files_due, self.online.deadline(), crate::view::animation_deadline(self), crate::builder::deadline(self)].into_iter().flatten().min()
    }

    /// Live numbers only while someone can see them: Studio in front, on a page showing them.
    pub fn watching_status(&self) -> bool {
        !self.fixture
            && !self.peeking
            && self.window.is_some_and(|w| {
                // SAFETY: a read-only query.
                (unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }) == w
            })
            && (self.nav.page() == Page::Home
                || matches!(crate::panel::current_page(self), crate::panel::Page::Performance | crate::panel::Page::Troubleshoot)
                || self.nav.page() == Page::Integrations && self.nav.plugins)
    }

    /// Timers: expire the toast and flash, refresh live status.
    pub fn tick(&mut self) {
        self.glide();
        crate::builder::tick(self);
        crate::view::tick(self);
        let now = Instant::now();
        crate::editing::wallpapers::follow_files(self, now);
        crate::editing::online::tick(self, now);
        if let Some(state) = &self.panel
            && state.next_minute.get().is_some_and(|due| due <= now)
        {
            state.next_minute.set(None);
            self.dirty = true;
        }
        if self.panel.as_ref().is_some_and(|s| s.reclaim_at.get().is_some_and(|due| due <= now)) {
            crate::panel::idle(self);
        }
        if self.slider_preview_due.is_some_and(|due| due <= now) {
            self.slider_preview_due = None;
            if matches!(self.drag, Some(Drag::Slider { .. }))
                && let Err(error) = self.docs.preview_drag()
            {
                self.alert(format!("{error:#}"));
            }
        }
        if self.toast.as_ref().is_some_and(|t| t.until <= now) {
            self.toast = None;
            self.dirty = true;
        }
        if self.flash.is_some_and(|(_, at)| at + FLASH <= now) {
            self.flash = None;
            self.dirty = true;
        }
        if let Saved::Done(at) = self.docs.saved
            && at + Duration::from_secs(2) <= now
        {
            self.docs.saved = Saved::Idle;
            self.dirty = true;
        }
        if self.watching_status() && self.system.poll_due(now) {
            self.system.refresh();
            if self.nav.page() == Page::Integrations && self.nav.plugins { crate::editing::plugins::refresh(self); }
            self.dirty = true;
        }
    }

    /// A message from a worker or the watcher.
    pub fn message(&mut self, msg: Msg) {
        match msg {
            Msg::Document(done) => {
                let saved = match &*done {
                    crate::docs::Done::Saved(id, _, _) => Some(*id),
                    _ => None,
                };
                match self.docs.completed(*done) {
                    Ok(Some(id)) => self.after_edit(&[id]),
                    Ok(None) => {}
                    Err(error) => {
                        crate::panel::save_failed(self, saved, &format!("{error:#}"));
                        self.alert(format!("{error:#}"));
                    }
                }
                if let Some(id) = saved && !self.docs.unsaved(id) && let Some(panel) = &self.panel {
                    panel.save_errors.borrow_mut().remove(&id);
                }
                self.dirty = true;
            }
            Msg::Finished(done) => {
                done(self);
                self.dirty = true;
            }
            Msg::Resolved(revision, theme) => {
                self.resolver.answered = true;
                if revision == self.resolver.revision && self.theme != *theme {
                    self.theme = *theme;
                    self.dirty = true;
                }
            }
            Msg::HistoryFailed(revision) => {
                if let Some(panel) = &self.panel {
                    panel.history.borrow_mut().save_failed(revision);
                    self.dirty = true;
                }
            }
            Msg::DesktopRestored(result) => {
                let summary = match &result {
                    Ok(result) => result.summary().to_owned(),
                    Err(_) => "Couldn't restore the Windows desktop. See Recovery in Troubleshoot.".into(),
                };
                self.system.restore = crate::system::Restore::Finished(result);
                if !self.fixture { self.system.refresh(); }
                self.toast(summary, None);
            }
            Msg::PluginPrepared(result) => {
                self.plugins.busy = None;
                match result {
                    Ok(package) => { self.plugins.pending = Some(package); self.overlay = Some(Overlay::PluginConsent); }
                    Err(error) => self.alert(error),
                }
                self.dirty = true;
            }
            Msg::T3Machines(result) => crate::editing::plugins::machines_done(self, result),
            Msg::Assistant(provider, found) => crate::panel::assistant::checked(self, provider, found),
            Msg::Agents(done) => crate::panel::agents::done(self, done),
            Msg::Described(id, answer) => crate::describe::answered(self, id, answer),
            Msg::PluginInstalled(result) => {
                self.plugins.busy = None;
                match result {
                    Ok(id) => crate::editing::plugins::send(self,
                        glaze_widgets::plugin_manager::Request::Enable(id.clone()),
                        crate::editing::plugins::Feedback::Installed(id)),
                    Err(error) => self.alert(error),
                }
                self.dirty = true;
            }
            Msg::Files(changes) => {
                let mut themes = Vec::new();
                for change in changes {
                    match change {
                        crate::watch::Change::Doc(id) => {
                            self.docs.follow(id);
                        }
                        crate::watch::Change::Theme(dir) => themes.push(dir),
                    }
                }
                if !themes.is_empty() {
                    self.refresh_themes(&themes);
                    self.dirty = true;
                }
            }
            Msg::Image(loaded) => {
                self.images.borrow_mut().arrived(loaded);
                self.dirty = true;
            }
            Msg::Places(id, found) => {
                if id == self.places_query {
                    self.places = found.unwrap_or_default();
                    self.dirty = true;
                }
            }
            Msg::Workshop(done) => crate::editing::workshop::done(self, done),
            Msg::Look => self.retheme(),
            Msg::PeekEnded => {
                crate::peek::end(self);
            }
        }
    }

    // --- Actions ------------------------------------------------------------------------------

    pub fn run(&mut self, action: Action) {
        crate::panel::before_action(self, &action);
        self.dirty = true;
        match action {
            Action::None => {}
            Action::Minimize | Action::Maximize | Action::Close => {
                // Handled by the window (caption buttons go through WM_NCHITTEST); from the
                // keyboard or assistive technology they come here.
                self.window_command(action);
            }
            Action::Nav(page) => self.go(page),
            Action::Section(section) => {
                self.go(Page::Settings);
                self.nav.section = Some(section);
                self.input.focus = None;
                if section == Section::Performance && !self.fixture {
                    self.system.gpus();
                }
            }
            Action::Panel(command) => crate::panel::run(self, command),
            Action::Back if self.panel.is_some() => crate::panel::run(self, crate::panel::Command::Back),
            Action::Back => crate::editing::back(self),
            Action::Palette => {
                self.texts.remove(&FieldId::Palette);
                self.overlay = Some(Overlay::Palette { selected: 0 });
                self.focus_field(FieldId::Palette);
            }
            Action::Undo => match self.docs.undo() {
                Ok(Some(label)) => {
                    self.after_edit(&self.docs.ids().collect::<Vec<_>>());
                    crate::panel::record_drag(self, &format!("Undo {label}"));
                    self.toast(format!("Undid {}", label.to_lowercase()), Some(("Redo".into(), Action::Redo)));
                }
                Ok(None) => {}
                Err(e) => self.alert(format!("{e:#}")),
            },
            Action::Redo => match self.docs.redo() {
                Ok(Some(label)) => {
                    self.after_edit(&self.docs.ids().collect::<Vec<_>>());
                    crate::panel::record_drag(self, &format!("Redo {label}"));
                    self.toast(format!("Redid {}", label.to_lowercase()), Some(("Undo".into(), Action::Undo)));
                }
                Ok(None) => {}
                Err(e) => self.alert(format!("{e:#}")),
            },
            Action::Peek => crate::peek::start(self),
            Action::Pause => {
                let paused = self.get(DocId::Config, "/paused").and_then(Value::as_bool).unwrap_or(false);
                self.set(&Edit::new(DocId::Config, "/paused", if paused { "Resume" } else { "Pause" }), json!(!paused));
            }
            Action::StartGlaze => crate::system::run(self, "Starting Glaze".into(), crate::system::start),
            Action::StopGlaze => crate::system::run(self, "Glaze is stopped. Windows is back as it was.".into(), crate::system::stop),
            Action::Restart(part) => crate::system::run(self, format!("Restarting the {part}"), move || crate::system::restart(part)),
            Action::RestoreDesktop => {
                if matches!(self.system.restore, crate::system::Restore::Running) { return; }
                let Some(inbox) = self.inbox.clone() else {
                    return self.alert("Restore is unavailable until Studio has finished opening.");
                };
                self.system.restore = crate::system::Restore::Running;
                self.toast("Restoring Windows desktop…", None);
                let thread = self.thread;
                std::thread::spawn(move || {
                    let result = crate::system::restore_desktop().map_err(|error| format!("{error:#}"));
                    let _ = inbox.send(Msg::DesktopRestored(result));
                    crate::wake(thread);
                });
            }
            Action::CopyDiagnostics => {
                let text = crate::system::diagnostics(self);
                crate::system::copy_text(&text);
                self.toast("Copied diagnostics", None);
            }
            Action::OpenLogs => crate::system::open_logs(),
            Action::More(key) => {
                if !self.nav.more.remove(&key) {
                    self.nav.more.insert(key);
                }
            }
            Action::Set(edit, value) => self.set(&edit, value),
            Action::Toggle(edit, on) => self.set(&edit, json!(!on)),
            Action::Slider(_) => {}
            Action::Unset(edit) if edit.path.starts_with(crate::editing::workshop::PATH) => self.set(&edit, Value::Null),
            Action::Unset(edit) => self.apply(&edit.label, vec![Op {
                doc: edit.doc,
                path: edit.path.to_string(),
                value: None,
            }]),
            Action::Choose(choices) => self.choose(choices),
            Action::Menu(items) => {
                if let Some(rect) = self.input.focus.and_then(|k| self.target(k)).map(|t| t.rect) {
                    self.menu = Some((rect, items));
                }
            }
            Action::Field(id) => self.focus_field(id),
            Action::Dismiss => {
                self.plugins.dialog = None;
                if matches!(self.overlay, Some(Overlay::PluginConsent)) { self.plugins.pending = None; }
                if matches!(self.overlay, Some(Overlay::FirstRun { .. })) {
                    self.run(Action::FirstRunSkip);
                    return;
                }
                if matches!(self.overlay, Some(Overlay::Palette { .. })) {
                    self.blur_field();
                }
                self.overlay = None;
                self.input.focus = None;
            }
            Action::PaletteRun(i) => crate::search::run(self, i),
            Action::Open(target) if target == "glaze-custom:new" => crate::editing::widgets::new_custom(self),
            Action::Open(target) if target == "glaze-settings:windows-apps" => crate::system::open_windows_apps(),
            Action::Open(target) => crate::system::open(&target),
            Action::Reveal(path) => crate::system::reveal(&path),
            other => crate::editing::run(self, other),
        }
        crate::panel::after_action(self);
    }

    fn window_command(&mut self, action: Action) {
        use windows::Win32::UI::WindowsAndMessaging::{
            IsZoomed, PostMessageW, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, WM_SYSCOMMAND,
        };
        let Some(hwnd) = self.window else { return };
        // SAFETY: standard commands to our own window.
        unsafe {
            let command = match action {
                Action::Minimize => SC_MINIMIZE,
                Action::Maximize if IsZoomed(hwnd).as_bool() => SC_RESTORE,
                Action::Maximize => SC_MAXIMIZE,
                _ => {
                    self.quit = true;
                    return;
                }
            };
            let _ = PostMessageW(
                Some(hwnd),
                WM_SYSCOMMAND,
                windows::Win32::Foundation::WPARAM(command as usize),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }

    /// A select's menu: asks the window for the kit's menu under the control (`picking`).
    fn choose(&mut self, choices: Choices) {
        let Some(rect) = self.input.focus.and_then(|k| self.target(k)).map(|t| t.rect) else {
            return;
        };
        self.picking = Some((rect, choices));
    }

    /// The select's menu chose option `i` of `choices`.
    pub fn chose(&mut self, choices: &Choices, i: usize) {
        if let Some((value, _)) = choices.options.get(i) {
            self.set(&choices.edit, value.clone());
        }
    }
}

impl Frame {
    /// The index of the first overlay target (overlays are built last).
    pub fn overlay_start(&self) -> usize {
        self.overlay_from
    }
}

/// The fields where Enter starts a new line.
fn several_lines(id: &FieldId) -> bool {
    matches!(id, FieldId::ShaderCode)
        || matches!(id, FieldId::Text(DocId::Config, path) if path.as_ref() == "/dictation/words")
        || crate::panel::editors::snippets::is_text(id)
}

/// The key a text field's frame uses (focus survives the field coming and going).
pub fn field_key(id: &FieldId) -> Key {
    key(("field", format!("{id:?}")))
}

/// The key of a More disclosure: its place and name.
pub fn more_key(place: Place, group: &str) -> Key {
    key(("more", format!("{place:?}"), group))
}

/// A slider's value as JSON: whole numbers as integers, since some fields only take those
/// (a preview delay in ms); fractional fields read integers too.
pub fn number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 1e15 { json!(v as i64) } else { json!(v) }
}

fn round_step(v: f64, step: f64, min: f64) -> f64 {
    if step <= 0.0 {
        return v;
    }
    let r = ((v - min) / step).round() * step + min;
    // Keep two decimals' worth of noise out of the file.
    (r * 1000.0).round() / 1000.0
}

/// The config's wallpaper (theme) name.
pub fn theme_name(docs: &Docs) -> Option<String> {
    docs.get(DocId::Config, "/theme")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// What Studio opens with instead of its own pages: the first run, or what an update brought.
fn first_screen(docs: &Docs) -> Option<u8> {
    use crate::panel::{first_run, whats_new};
    if first_run_due(docs) {
        return Some(first_run::WELCOME);
    }
    whats_new::due(docs).then_some(whats_new::OPENING)
}

fn first_run_due(docs: &Docs) -> bool {
    docs.get(DocId::Studio, "/onboarding_revision")
        .and_then(Value::as_u64)
        .unwrap_or(0) < glaze_config::ONBOARDING_REVISION
}

#[test]
fn scan_keeps_the_selection_made_while_it_was_loading() {
    let ui = glaze_ui::Ui::new().unwrap();
    let mut app = crate::goldens::app(true, &ui);
    let mut incoming = app.library.clone();
    incoming.items.reverse();
    app.scanning = true;
    app.nav.wallpaper = Some(1);
    let selected = app.library.items[1].dir.clone();
    app.scanned((theme_name(&app.docs), incoming));
    assert_eq!(app.library.items[app.nav.wallpaper.unwrap()].dir, selected);
}

#[test]
fn late_theme_does_not_replace_the_newer_look() {
    let ui = glaze_ui::Ui::new().unwrap();
    let mut app = crate::goldens::app(true, &ui);
    let original = app.theme.clone();
    app.resolver.revision = 2;
    app.message(Msg::Resolved(1, Box::new(Theme::fixed(false, &ui.text))));
    assert_eq!(app.theme, original);
}

#[test]
fn onboarding_runs_once_for_new_and_legacy_installs() {
    for studio in ["{}", r#"{"first_run_done":true}"#] {
        let mut docs = Docs::fixture(["{}", r#"{"preset":"macos"}"#, "{}", studio]);
        assert_eq!(first_screen(&docs), Some(crate::panel::first_run::WELCOME));
        docs.edit("Setup", &[Op {
            doc: DocId::Studio, path: "/onboarding_revision".into(),
            value: Some(Value::from(glaze_config::ONBOARDING_REVISION)),
        }]).unwrap();
        // Set up before the update: only its news is left to show.
        assert_eq!(first_screen(&docs), Some(crate::panel::whats_new::OPENING));
        docs.edit("What's new", &[Op {
            doc: DocId::Studio, path: "/whats_new_revision".into(),
            value: Some(Value::from(crate::panel::whats_new::REVISION)),
        }]).unwrap();
        assert_eq!(first_screen(&docs), None);
    }
}

impl Setting {
    /// The table entry editing `path` of `doc`, if one does.
    pub fn get_by_path(doc: DocId, path: &str) -> Option<&'static Setting> {
        crate::settings::SETTINGS
            .iter()
            .find(|s| s.doc == doc && s.path == path)
    }
}

