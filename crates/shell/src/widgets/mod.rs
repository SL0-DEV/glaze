//! Native desktop widgets and edit mode. One cropped DesktopChild surface per visible instance,
//! one deadline queue, and sleeping service workers. No WebView, polling loop or ambient motion.
mod control;
mod coverage;
mod data;
mod edit;
pub mod health;
mod markdown;
mod menu;
mod metrics;
pub(crate) mod model;
mod plugin_faces;
mod plugin_options;
pub(crate) mod plugin_events;
mod plugin_notifications;
mod shared;
mod switches;
mod discord_migration;
#[cfg(test)]
mod tests;
pub(crate) mod time;
pub(crate) mod views;
mod writing;
pub(crate) use views as view;

use crate::glass::{self, Material, Plate};
use glaze_ui::theme::Knobs;
use crate::inbox;
use crate::jiggle::Jiggle;
use crate::integrations::media::WidgetMedia as Media;
use anyhow::Result;
use base64::Engine;
use coverage::WindowEvents;
#[cfg(test)]
use model::Timer;
use model::{Model, Task, Widget};
use glaze_bars::config::{self as bars_config, BarsConfig, WebSearch};
use glaze_bars::flyouts::controls;
use glaze_config::Config;
use glaze_desktop::hold::{Fact, Holds, Reason};
use glaze_desktop::{DesktopEvents, DesktopHost, Monitor, covered_monitors, monitor_infos};
use glaze_theme::{Color, Paint, TextTone};
use glaze_ui::{
    Button, Colors, Event, FileWatch, HitId, Kind, Rect, Rgba, Role, Surface, SurfaceId, TextField,
    TextStyle, Ticker, Tokens, Ui,
};
use glaze_widgets::{
    appicon::Icons,
    audio::{Audio, Wasapi},
    bridge::{MediaAction, Out, Target},
    display::{DisplayWatcher, WM_DISPLAY},
    files,
    layout::{self, Grid, Layout, RectF},
    look,
    plugins::Plugins,
    registry::{self, Registry},
    stats::{Delivery, Stats},
    storage::{self, Storage},
    wake::{Msg, Waker},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use time::Stamp;
use windows::Win32::Foundation::HWND;

use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::{MSG, WM_APP, WM_TIMECHANGE};


pub const WM_EDIT: u32 = WM_APP + 100;
pub const WM_OVERLAY: u32 = WM_APP + 101;
pub const WM_LAYOUT: u32 = WM_APP + 102;
pub const WM_DATA: u32 = WM_APP + 103;
/// Explicit read-only performance checkpoint; never scheduled by the host.
pub const WM_DIAGNOSTICS: u32 = WM_APP + 104;
const WM_BOUNDS: u32 = WM_APP + 105;
const WM_ADD_AT: u32 = WM_APP + 106;

/// Queue a gallery at the desktop menu's original screen point, after the
/// menu has closed. Keep signed coordinates for displays above or to the left.
pub fn request_add_at((x, y): (i32, i32)) {
    inbox::post(WM_ADD_AT, ((i64::from(x) << 32) | i64::from(y as u32)) as isize);
}

struct Entry {
    stats_listening: bool,
    surface: Surface,
    topmost: bool,
    model: Model,
    monitor: usize,
    rect: Rect,
    tokens: Tokens,
    dpi_scale: f32,
    presents: u64,
    /// The surface holds this widget's content at its current size. A hold (pause, battery,
    /// fullscreen) freezes content but never leaves a visible widget unpainted under its glass.
    painted: bool,
    presence: Presence,
    /// Booby mode: the whole face wobbles for a moment.
    jiggle: Option<Jiggle>,
    under_pointer: bool,
}

impl Entry {
    /// The pill over every window, while nothing plays: it has nothing to say there.
    fn silent(&self) -> bool {
        self.topmost
            && self.model.kind == Widget::Media
            && self.model.data["title"].as_str().is_none_or(str::is_empty)
    }
    /// Picks the widget up: from here it draws its own plate ([`model::Lift`]). Returns whether
    /// it has to be painted for that.
    fn lift(&mut self) -> bool {
        if let Some(lift) = &mut self.model.lift {
            return lift.landed.take().is_some();
        }
        // Without glass, or in front of the apps, its plate already moves with it.
        let Some(material) = self.tokens.glass.filter(|_| !self.topmost && !self.model.local_plate) else {
            return false;
        };
        let under = glass::tone::backdrop(Some(self.rect), self.tokens.colors.text.r > 0.5);
        let side = self.rect.width().min(self.rect.height()) / self.dpi_scale;
        self.model.lift = Some(model::Lift { color: glass::tone::face(&material, under, side), landed: None });
        true
    }
}

/// How long a display may be gone before its widgets move to the main one. A monitor that wakes,
/// or a game that switches resolution, drops it for a moment, and every widget on it would jump
/// across and back.
const DISPLAY_GRACE: Duration = Duration::from_secs(1);
/// How often a visible Quick toggles looks for switches changed outside Glaze.
const SWITCHES: Duration = Duration::from_secs(60);
/// Seconds until a widget asks the web again after this many failures in a row.
fn retry_after(failures: u32) -> f64 {
    [5.0, 10.0, 20.0, 40.0].get(failures.saturating_sub(1) as usize).copied().unwrap_or(60.0)
}
/// A repair of the widgets' place among the windows waits this long, and twice as long each time
/// another was needed within [`ORDER_FIGHT`].
const ORDER_WAIT: Duration = Duration::from_millis(50);
const ORDER_WAIT_MAX: Duration = Duration::from_secs(5);
const ORDER_FIGHT: Duration = Duration::from_secs(10);

/// What a broadcast about the displays means for the widgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayChange {
    /// Nothing, or a display that left and has [`DISPLAY_GRACE`] to come back.
    None,
    /// Only the room that bars leave to windows, as with every showing of the dock.
    Room,
    /// Displays joined, left, moved or scale differently.
    Displays,
}

/// Compares the `known` monitors with the `current` ones. `gone` is when the wait for a display
/// that left ends.
fn display_change(known: &[Monitor], current: &[Monitor], gone: &mut Option<Instant>, now: Instant) -> DisplayChange {
    let left = known.iter().any(|old| !current.iter().any(|m| m.device == old.device));
    if left && now < *gone.get_or_insert(now + DISPLAY_GRACE) {
        return DisplayChange::None;
    }
    *gone = None;
    match crate::bars::monitors_changed(known, current) {
        true => DisplayChange::Displays,
        false if known != current => DisplayChange::Room,
        false => DisplayChange::None,
    }
}

/// Whether a widget is on screen. A suspended one is only out of sight for now (its display is
/// covered, or the session locked or the displays off): its window is hidden, but it keeps its
/// glass plate. The engine draws no covered screen, so the plate costs nothing there; withdrawn,
/// the engine dematerialized it and, on uncovering, materialized it again over 0.4 s under
/// content that was already back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Presence {
    Shown,
    Suspended,
    Off,
}

impl Presence {
    /// `wanted`: the layout puts the widget on screen. `out_of_sight`: its display is covered,
    /// locked or off.
    fn of(wanted: bool, out_of_sight: bool) -> Self {
        match (wanted, out_of_sight) {
            (false, _) => Self::Off,
            (true, true) => Self::Suspended,
            (true, false) => Self::Shown,
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct WorkCosts {
    clock_us: u64,
    coverage_us: u64,
    stats_us: u64,
    stats_samples: u64,
    stats_deliveries: u64,
    stats_presents: u64,
    paint_us: u64,
    polls: u64,
    orders: u64,
    order_us: u64,
    plate_us: u64,
    drag_us: u64,
    poll_us: u64,
    edit_rebuilds: u64,
}
struct Drag {
    id: String,
    start: (i32, i32),
    pointer: (i32, i32),
    original: Rect,
    pending: Rect,
    resize: bool,
    edges: [bool; 4],
    monitor: usize,
    dpi_scale: f32,
    cell: [u32; 2],
    size: [u32; 2],
    target: Option<(usize, [u32; 2], [u32; 2])>,
    ghost_state: Option<(usize, [u32; 2], [u32; 2], bool)>,
}
struct Settle {
    from: Rect,
    to: Rect,
    start: Instant,
}
struct EditSurface {
    surface: Surface,
    monitor: usize,
    /// Hover and press over the pill's buttons (unused on grids).
    hot: glaze_ui::Interaction,
}
/// The widget picker popover: where it adds (a monitor, and the cell that was right-clicked),
/// its search field and its list.
struct Picker {
    surface: Surface,
    monitor: usize,
    at: Option<[u32; 2]>,
    hot: glaze_ui::Interaction,
    scroll: glaze_ui::Scroll,
    /// The wheel's glide needs another frame.
    gliding: bool,
    reveal_selection: bool,
    field: Option<TextField>,
    query: String,
    /// Index into the filtered choices: the previewed widget.
    selected: usize,
    notice: Option<String>,
    choices: Vec<edit::Choice>,
}

/// Read-only diagnostics used by the locked live harness.
#[allow(dead_code, reason = "live harness diagnostics")]
#[derive(Debug)]
pub struct Probe {
    pub instance: String,
    pub hwnd: HWND,
    pub rect: Rect,
    pub visible: bool,
    pub dpi: u32,
    pub ordered: bool,
    pub editing_text: bool,
}

/// Owned by the shell's UI thread. Call `poll` after dispatch, route queued UI events with
/// `on_event`, and include `timeout_ms` in the message wait. All methods are non-reentrant.
pub struct Widgets {
    desktop_look: glaze_config::Look,
    look_chrome_dirty: bool,
    layout: Layout,
    layout_error: Option<String>,
    theme_path: Option<PathBuf>,
    theme_watcher: Option<FileWatch>,
    accent: Color,
    path: PathBuf,
    registry: Registry,
    storage: Storage,
    entries: BTreeMap<String, Entry>,
    host: Option<DesktopHost>,
    desktop_events: DesktopEvents,
    monitors: Vec<Monitor>,
    /// The display names the saved layout was last checked against ([`Self::follow_display_names`]).
    names_checked: Vec<String>,
    covered: Vec<bool>,
    windows: WindowEvents,
    _control: control::Control,
    _display: DisplayWatcher,
    _watcher: Option<FileWatch>,
    _bars_watcher: Option<FileWatch>,
    bars: BarsConfig,
    editing: bool,
    studio_active: bool,
    studio_faces: Option<(Instant, u64)>,
    studio_lift: BTreeSet<String>,
    studio_layout: Option<Layout>,
    studio_skin: Option<look::Skin>,
    studio_bars: Option<BarsConfig>,
    studio_raw: Value,
    studio_config_raw: Value,
    studio_stamp: (Option<u64>, Option<u64>, u64, u64),
    studio_applied: Instant,
    studio_pending: bool,
    studio_resize: Option<crate::studio_pick::resize::Preview>,
    drag: Option<Drag>,
    settling: BTreeMap<String, Settle>,
    ghost: Option<EditSurface>,
    edit_geometry_dirty: bool,
    grids: Vec<EditSurface>,
    /// The edit pill (+ and Done).
    palette: Option<EditSurface>,
    picker: Option<Picker>,
    rx: mpsc::Receiver<Msg>,
    media: Media,
    audio: Audio<Wasapi>,
    stats: Stats,
    icons: Icons,
    plugins: Plugins,
    plugin_notifications: plugin_notifications::Notifications,
    plugin_events: plugin_events::Events,
    plugin_menu: Option<glaze_ui::menu::Menu<(String, String, String)>>,
    /// Any widget's right-click menu (`menu`): sizes, quick options and actions.
    widget_menu: Option<glaze_ui::menu::Menu<(String, menu::Command)>>,
    /// Edit mode's selected widget: it shows its controls and takes the keyboard.
    selected: Option<String>,
    /// This edit session's undo and redo layouts (most recent last).
    history: Vec<Layout>,
    redo: Vec<Layout>,
    /// Instances this session removed (or un-added). Their data stays until the session ends,
    /// so undo can bring them back whole; their ids are not reused meanwhile.
    doomed: BTreeSet<String>,
    /// The pill's status line: the last action's outcome or what was refused.
    edit_status: Option<(String, edit::Tone)>,
    /// Instances widgets.json lists under an invalid id (skipped, not drawn).
    skipped: Vec<String>,
    /// The pill needs drawing again (its status or undo state changed).
    pill_dirty: bool,
    worker: data::Worker,
    holds: Holds,
    held: bool,
    game_active: bool,
    hidden: bool,
    reconcile_needed: bool,
    order_due: Option<Instant>,
    /// How long the next repair waits, and when the last one was.
    order_wait: Duration,
    order_last: Option<Instant>,
    /// One last desktop-band repair after a foreground change, once Explorer's asynchronous
    /// Show Desktop reorder has settled.
    order_final: Option<Instant>,
    /// A display left: when its widgets stop waiting for it.
    display_gone: Option<Instant>,
    health: health::Counters,
    startup_release: Option<Instant>,
    foreground: HWND,
    plates: BTreeMap<String, Vec<Plate>>,
    skin: look::Skin,
    /// The user's material controls for widgets (`config.json` › `look`, [`plate_material`]).
    knobs: Knobs,
    wallpaper_enabled: bool,
    presents: u64,
    clock_presents: u64,
    costs: WorkCosts,
    ticker: Ticker,
    motion_frame: bool,
}
impl Widgets {
    pub fn new(ui: &mut Ui, window: HWND, initial_facts: &[(usize, isize)]) -> Result<Self> {
        let host = DesktopHost::find()?;
        let desktop_events = DesktopEvents::new(host)?;
        let _control = control::Control::new()?;
        let _display = DisplayWatcher::new()?;
        let registry = registry::builtins();
        let path = files::layout()?;
        let missing = !path.exists();
        // A broken file never gets a starter layout or migration written over it.
        // Version-1 layouts move onto the fine grid once (same rectangles, finer cells); the
        // version-1 file is kept as widgets.json.v1 before the first version-2 write.
        let (mut layout, upgraded, layout_error) = match Layout::load_upgrading(&path) {
            Ok((layout, upgraded)) => (layout, upgraded, None),
            Err(error) => {
                if let Ok(bytes) = std::fs::read(&path) {
                    let _ = files::backup(&path, &bytes);
                }
                (
                    Layout::default(),
                    false,
                    Some(format!(
                        "Invalid widgets.json: {error:#}. Correct the file before editing."
                    )),
                )
            }
        };
        if layout_error.is_none() && (layout.migrate(|id| registry.replacement(id)) | moved_faces(&mut layout, &path) | upgraded) {
            layout.save(&path)?;
        }
        let monitors = monitor_infos();
        let bars = bars_config::path()
            .and_then(|p| BarsConfig::load(&p))
            .unwrap_or_default();
        if missing && let Some(primary) = monitors.iter().find(|m| m.primary) {
            let grid = grid_for_bars(&layout, primary, &bars);
            // Leave the icon columns and wallpaper center open. Never reseed a saved layout.
            let starter = Layout::starter(&primary.device, grid.cols, grid.rows, Layout::WELCOME);
            starter.save(&path)?;
            layout = starter;
        }
        let _watcher = FileWatch::new(&path, || inbox::post(WM_LAYOUT, 0))
            .inspect_err(|e| log::warn!("widget layout watcher: {e:#}"))
            .ok();
        let _bars_watcher = bars_config::path()
            .ok()
            .and_then(|p| FileWatch::new(&p, || inbox::post(WM_BOUNDS, 0)).ok());
        let (tx, rx) = mpsc::channel();
        let wake = Waker::for_window(tx, window, WM_DATA);
        let config = Config::load().unwrap_or_default();
        apply_style(&config);
        let mut holds = Holds::default();
        holds.apply(&config);
        holds.set(Fact::OnBattery, glaze_desktop::on_battery());
        let skin = load_skin(&config);
        let skipped = layout::invalid_instances(&std::fs::read_to_string(&path).unwrap_or_default());
        let mut widgets = Self {
            studio_active: false,
            studio_faces: None,
            studio_lift: BTreeSet::new(),
            studio_layout: None,
            studio_skin: None,
            studio_bars: None,
            studio_raw: studio_raw(&path),
            studio_config_raw: glaze_config::path().ok().map_or_else(|| serde_json::json!({}), |p| studio_raw(&p)),
            studio_stamp: (None, None, 0, 0),
            studio_applied: Instant::now(),
            studio_pending: false,
            studio_resize: None,
            desktop_look: config.look.clone(),
            look_chrome_dirty: false,
            layout,
            layout_error,
            theme_path: None,
            theme_watcher: None,
            accent: palette_accent(&config),
            path,
            registry,
            storage: Storage::new(files::user("widget-data")?),
            entries: BTreeMap::new(),
            host: Some(host),
            desktop_events,
            monitors,
            names_checked: Vec::new(),
            covered: Vec::new(),
            windows: WindowEvents::install(),
            _control,
            _display,
            _watcher,
            _bars_watcher,
            bars,
            editing: false,
            drag: None,
            settling: BTreeMap::new(),
            ghost: None,
            edit_geometry_dirty: true,
            grids: Vec::new(),
            palette: None,
            picker: None,
            rx,
            media: Media::new(wake.clone()),
            audio: Audio::new(Wasapi::new(wake.clone())),
            stats: Stats::default(),
            icons: Icons::new(wake.clone(), glaze_bars::icons::app_icon),
            plugins: Plugins::new(wake),
            plugin_notifications: Default::default(),
            plugin_events: Default::default(),
            plugin_menu: None,
            widget_menu: None,
            selected: None,
            history: Vec::new(),
            redo: Vec::new(),
            doomed: BTreeSet::new(),
            edit_status: None,
            skipped,
            pill_dirty: false,
            worker: data::Worker::new(window),
            holds,
            held: false,
            game_active: false,
            hidden: false,
            reconcile_needed: true,
            order_due: None,
            order_wait: ORDER_WAIT,
            order_last: None,
            order_final: None,
            display_gone: None,
            health: health::Counters::default(),
            startup_release: Some(Instant::now() + Duration::from_secs(30)),
            foreground: HWND::default(),
            plates: BTreeMap::new(),
            skin,
            knobs: glass::knobs(&config.look, glass::Family::Widgets),
            wallpaper_enabled: config.wallpaper_enabled,
            presents: 0,
            clock_presents: 0,
            costs: WorkCosts::default(),
            ticker: Ticker::new()?,
            motion_frame: false,
        };
        widgets.follow_config();
        for &(wparam, lparam) in initial_facts {
            widgets.fact(wparam, lparam);
        }
        widgets.poll(ui);
        Ok(widgets)
    }

    /// Only handles the legacy display watcher's thread notification and clock changes; all
    /// other widget notifications use the shell inbox so COM modal waits preserve them.
    pub fn raw_message(&mut self, msg: &MSG) {
        self.plugin_events.message(msg);
        if msg.message == WM_DISPLAY && msg.hwnd.is_invalid() {
            // The same display numbers may now refer to different monitor paths.
            self.names_checked.clear();
            self.stats.refresh_devices();
            // Icon spacing changes only the grid.
            self.edit_geometry_dirty = true;
            self.reconcile_needed = true;
            self.follow_monitors(monitor_infos(), Instant::now());
        } else if msg.message == WM_TIMECHANGE {
            for entry in self.entries.values_mut() {
                entry.model.dirty = true;
                entry.model.next = Some(Instant::now());
            }
        }
    }
    pub fn handle(&mut self, ui: &mut Ui, msg: inbox::Msg) {
        match msg.message {
            WM_DIAGNOSTICS => {
                log::info!(
                    "widget checkpoint presents={:?} costs={:?}",
                    self.counters(),
                    self.costs
                );
                for (id, entry) in &self.entries {
                    log::info!(
                        "widget checkpoint id={id} rect={:?} visible={} presents={}",
                        entry.rect,
                        entry.model.visible,
                        entry.presents
                    );
                }
            }
            WM_ADD_AT => {
                if self.studio_active {
                    // Studio currently owns the widget layout and inspector.
                    return crate::apps::open_studio();
                }
                self.set_editing(ui, true);
                let point = ((msg.lparam as i64 >> 32) as i32, msg.lparam as i32);
                if self.editing && let Some(monitor) = self.monitors.iter()
                    .position(|m| m.rect.contains_point(point.0, point.1))
                {
                    self.open_picker(ui, monitor, self.cell_at(monitor, point), Some(point));
                }
            }
            WM_EDIT => {
                if self.studio_active { return; }
                let on = mode(msg.lparam, self.editing);
                self.set_editing(ui, on);
            }
            WM_OVERLAY => {
                let mut next = self.layout.clone();
                next.overlay = mode(msg.lparam, next.overlay);
                self.commit_layout(next);
                self.reconcile_needed = true;
            }
            WM_LAYOUT => match Layout::load_upgrading(&self.path) {
                // An older Glaze (an old Studio's Start over) wrote an older layout version
                // over the one this shell already upgraded. That file is kept beside it
                // (widgets.json.v1...) and the shell's layout goes back: never adopt a downgrade.
                Ok((_, true)) if self.layout_error.is_none() => {
                    log::warn!(
                        "widgets.json: an older Glaze wrote an older layout version over version {}; kept it beside and restored the current layout",
                        layout::VERSION
                    );
                    if let Err(e) = self.layout.save(&self.path) {
                        log::error!("widget layout restore: {e:#}");
                    }
                }
                Ok((mut layout, upgraded)) => {
                    self.registry = registry::builtins();
                    self.layout_error = None;
                    self.skipped = layout::invalid_instances(&std::fs::read_to_string(&self.path).unwrap_or_default());
                    self.pill_dirty = true;
                    if (layout.migrate(|id| self.registry.replacement(id)) | moved_faces(&mut layout, &self.path) | upgraded)
                        && let Err(e) = layout.save(&self.path)
                    {
                        log::warn!("widget migration: {e:#}");
                    }
                    self.studio_raw = studio_raw(&self.path);
                    if layout != self.layout {
                        self.cancel_drag();
                        self.settling.clear();
                        self.finish_fields();
                        self.layout = layout;
                        if self.selected.as_deref().is_some_and(|id| self.layout.get(id).is_none()) {
                            self.select(None);
                        }
                        self.reconcile_needed = true;
                        // Undo would revert the other writer's change too.
                        self.history.clear();
                        self.redo.clear();
                    }
                }
                Err(e) => {
                    let message = format!(
                        "widgets.json: {e:#}. Fix the file to resume arranging; edits are not saved."
                    );
                    if let Ok(bytes) = std::fs::read(&self.path) {
                        let _ = files::backup(&self.path, &bytes);
                    }
                    self.layout_error = Some(message);
                    self.reconcile_needed = true;
                    self.pill_dirty = true;
                }
            },
            WM_BOUNDS => {
                if let Ok(bars) = bars_config::path().and_then(|p| BarsConfig::load(&p)) {
                    let changed = self.monitors.iter().any(|m| usable_for(m, &self.bars) != usable_for(m, &bars));
                    self.bars = bars;
                    if !changed { return; }
                    self.cancel_drag();
                    self.settling.clear();
                    self.monitors = monitor_infos();
                    self.refresh_covered();
                    self.plates.clear();
                    self.edit_geometry_dirty = true;
                    self.reconcile_needed = true;
                }
            }
            inbox::WM_CONFIG | inbox::WM_PALETTE => {
                self.follow_config();
                self.reopen_plugin_faces();
            }
            _ => {}
        }
    }
    pub fn fact(&mut self, wparam: usize, lparam: isize) {
        if let Some(fact) = Fact::from_wparam(wparam) {
            self.holds.set(fact, lparam != 0);
            self.reconcile_needed = true;
        }
    }
    fn follow_config(&mut self) {
        if let Ok(config) = Config::load() {
            self.studio_stamp.0 = None;
            if let Ok(path) = glaze_config::path() { self.studio_config_raw = studio_raw(&path); }
            if self.wallpaper_enabled != config.wallpaper_enabled || self.desktop_look != config.look {
                self.wallpaper_enabled = config.wallpaper_enabled;
                self.look_chrome_dirty = true;
                self.desktop_look = config.look.clone();
                for entry in self.entries.values_mut() {
                    entry.model.dirty = true;
                    entry.painted = false;
                }
            }
            self.holds.apply(&config);
            if apply_style(&config) {
                for entry in self.entries.values_mut() {
                    entry.model.dirty = true;
                }
                self.publish_plates(true);
            }
            // A material change is the plates' alone: the same windows and content, and the
            // engine fades each plate to its new material.
            let knobs = glass::knobs(&config.look, glass::Family::Widgets);
            if knobs != self.knobs {
                self.knobs = knobs;
                self.publish_plates(false);
            }
            self.skin = load_skin(&config);
            self.accent = palette_accent(&config);
            let path = glaze_theme::locate(Some(&config.theme))
                .ok()
                .map(|d| d.join("theme.json"));
            if path != self.theme_path {
                self.theme_watcher = path
                    .as_ref()
                    .and_then(|p| FileWatch::new(p, || inbox::post(inbox::WM_CONFIG, 0)).ok());
                self.theme_path = path;
            }
            self.reconcile_needed = true;
        }
    }
    #[allow(
        dead_code,
        reason = "live harness uses window geometry and z-order without mutating the host"
    )]
    pub fn live_windows(&self) -> Vec<Probe> {
        self.entries
            .values()
            .map(|e| Probe {
                instance: e.model.placed.instance.clone(),
                hwnd: e.surface.hwnd(),
                rect: e.rect,
                visible: e.surface.is_visible(),
                dpi: (e.dpi_scale * 96.0).round() as u32,
                ordered: e.surface.desktop_order_valid(),
                editing_text: e.model.field.is_some(),
            })
            .collect()
    }

    /// Transient Studio policy. No layout or widget storage is changed by selection.
    pub fn studio_revision(&self) -> u64 { crate::studio_pick::wire::revision(&self.studio_raw) }

    pub fn studio_preview(&mut self, ui: &mut Ui, preview: &mut crate::studio_pick::preview::Preview, resize: Option<&crate::studio_pick::resize::Preview>, warm: bool) {
        use crate::studio_pick::wire::{self, Document};
        if !preview.has(Document::Config) && !preview.has(Document::Widgets)
            && self.studio_stamp.0.is_none() && self.studio_stamp.1.is_none()
            && resize.is_none() && self.studio_resize.is_none() && !warm { return; }
        let config_revision = wire::revision(&self.studio_config_raw);
        let widget_revision = wire::revision(&self.studio_raw);
        let config = preview.effective(Document::Config, config_revision)
            .map(|(seq, ops)| (seq, ops.to_vec()));
        let widgets = preview.effective(Document::Widgets, widget_revision);
        let stamp = (config.as_ref().map(|v| v.0), widgets.map(|v| v.0), config_revision, widget_revision);
        if self.studio_stamp == stamp && self.studio_resize.as_ref() == resize && !warm { return; }
        if !warm && self.studio_applied.elapsed() < glaze_ui::display_frame() {
            self.studio_pending = true;
            self.ticker.schedule(true);
            return;
        }
        self.studio_pending = false;
        self.studio_applied = Instant::now();
        self.studio_stamp = stamp;
        self.studio_resize = resize.cloned();
        let config = config.and_then(|(_, ops)| wire::patched(&self.studio_config_raw, &ops))
            .unwrap_or_else(|| self.studio_config_raw.clone());
        if let Ok(config) = Config::parse(&config.to_string()) {
            self.desktop_look = config.look.clone();
            self.knobs = glass::knobs(&config.look, glass::Family::Widgets);
            if apply_style(&config) {
                for entry in self.entries.values_mut() {
                    entry.model.dirty = true;
                    entry.painted = false;
                }
            }
        }
        self.studio_layout = widgets.and_then(|(_, ops)| wire::patched(&self.studio_raw, ops))
            .and_then(|raw| Layout::parse(&raw.to_string()).ok());
        self.studio_skin = preview.snapshot_theme().map(|theme| {
            let skin = theme.and_then(|theme| theme.theme.widgets.as_ref());
            look::Skin {
                appearance: skin.and_then(|skin| skin.appearance.clone()).unwrap_or_default(),
                css: None,
                glass: skin.and_then(|skin| skin.glass).unwrap_or_default(),
            }
        });
        self.studio_bars = preview.snapshot_raw(Document::Bars)
            .and_then(|raw| BarsConfig::parse(&raw.to_string()).ok());
        if let Some(resize) = resize {
            let layout = self.studio_layout.get_or_insert_with(|| self.layout.clone());
            resize.apply(layout);
        }
        self.reconcile_needed = true;
        self.poll(ui);
    }

    /// Transient Studio policy. No layout or widget storage is changed by selection.
    pub fn studio_session(&mut self, ui: &mut Ui, active: bool, lifted: BTreeSet<String>) {
        if self.studio_active == active && self.studio_lift == lifted { return; }
        if active && self.editing { self.set_editing(ui, false); }
        self.studio_active = active;
        self.studio_lift = lifted;
        for entry in self.entries.values_mut() {
            entry.surface.set_no_activate(active);
            entry.surface.set_text_field(if active { None } else { entry.model.field.clone() });
            entry.model.dirty |= entry.silent();
        }
        self.reconcile_needed = true;
        self.poll(ui);
    }

    pub fn studio_targets(&self) -> Vec<crate::studio_pick::Target> {
        self.entries.values().filter(|e| e.model.visible).filter_map(|e| {
            let id = &e.model.placed.instance;
            let label = self.registry.get(&e.model.placed.widget)
                .map_or(e.model.placed.widget.as_str(), |w| w.manifest.name.as_str());
            let screen = self.monitors.get(e.monitor)?;
            let effective = self.studio_layout.as_ref().unwrap_or(&self.layout);
            let bars = self.studio_bars.as_ref().unwrap_or(&self.bars);
            let resize = self.registry.get(&e.model.placed.widget).map(|w| crate::studio_pick::resize::Spec {
                resizable: w.manifest.resizable,
                grid: grid_for_bars(effective, screen, bars),
                cell: e.model.placed.cell, size: e.model.placed.size,
                saved_cell: self.layout.get(id).map_or(e.model.placed.cell, |i| i.cell),
                saved_size: self.layout.get(id).map_or(e.model.placed.size, |i| i.size),
                limits: w.manifest.size.clone(), origin: (screen.rect.x, screen.rect.y), scale: screen.dpi as f32 / 96.0,
            });
            Some(crate::studio_pick::Target {
                selection: crate::studio_pick::wire::Selection {
                    kind: crate::studio_pick::wire::Kind::Widget,
                    id: id.clone(), display: screen.device.clone(),
                },
                label: label.into(), rect: e.rect,
                radius: view::plate_radius(&e.model, e.rect, e.dpi_scale * e.tokens.scale),
                topmost: e.topmost,
                surface: e.surface.id(), body_selects: true,
                resize,
            })
        }).collect()
    }

    /// The selected face can move from its empty area; its own buttons and fields keep input.
    pub fn studio_move_surface(&self, surface: SurfaceId, point: glaze_ui::Point) -> Option<&Surface> {
        let entry = self.entries.values().find(|e| e.surface.id() == surface)?;
        entry.surface.shown().hit_at(point)
            .is_none_or(|hit| hit.id == view::BODY)
            .then_some(&entry.surface)
    }
    #[allow(dead_code, reason = "live fixture diagnostics")]
    pub fn costs(&self) -> WorkCosts {
        self.costs
    }
    pub fn counters(&self) -> (u64, u64) {
        (self.presents, self.clock_presents)
    }

    pub fn timer_handle(&self) -> windows::Win32::Foundation::HANDLE {
        self.ticker.handle()
    }
    pub fn frame_ready(&mut self) {
        self.motion_frame = true;
    }
    pub fn timeout_ms(&self) -> u32 {
        self.entries
            .values()
            .map(|e| e.model.deadline(self.held))
            .chain([
                // One sample can take 30 ms: it waits while a widget is carried.
                self.stats.deadline().filter(|_| self.drag.is_none()),
                self.plugins.deadline(),
                self.order_due,
                self.order_final,
                self.startup_release,
                self.display_gone,
            ])
            .flatten()
            .min()
            .map_or(u32::MAX, |d| {
                time::wait_ms(d.saturating_duration_since(Instant::now()))
            })
    }
    /// Keep stats subscriptions only for visible, uncovered consumers and their displayed fields.
    fn subscribe_stats(&mut self, now: Instant) {
        let regions: Vec<_> = self.entries.values()
            .filter(|e| matches!(e.model.kind, Widget::System | Widget::QuickToggles))
            .map(|e| glaze_desktop::Rect {
                x: e.rect.left.floor() as i32,
                y: e.rect.top.floor() as i32,
                width: e.rect.width().ceil() as i32,
                height: e.rect.height().ceil() as i32,
            })
            .collect();
        if regions.is_empty() {
            return;
        }
        let covered = if self.editing
            || std::env::var_os("GLAZE_WIDGETS_IGNORE_COVERED").is_some_and(|v| v == "1")
        {
            vec![false; regions.len()]
        } else {
            glaze_desktop::WindowEvents::covered_regions(&regions)
        };
        for (entry, covered) in self.entries.values_mut()
            .filter(|e| matches!(e.model.kind, Widget::System | Widget::QuickToggles))
            .zip(covered)
        {
            let m = &entry.model;
            let quick = m.kind == Widget::QuickToggles;
            let needed = if quick {
                m.flag("wifi", true) || m.flag("battery", true)
            } else {
                ["cpu", "ram", "gpu", "net", "battery"].iter().any(|key| m.flag(key, true))
                    || m.flag("disk", false)
            };
            let active = needed && m.visible && !self.held && (entry.topmost || !covered);
            if !active {
                self.stats.forget(&m.placed.instance);
            } else if !entry.stats_listening {
                self.stats.subscribe_fields(
                    &m.placed.instance,
                    "system",
                    if quick { Duration::from_secs(5) } else { m.stats_interval() },
                    now,
                    glaze_widgets::stats::SampleFields {
                        gpu: !quick && m.flag("gpu", true),
                        disks: !quick && m.flag("disk", false),
                        net: !quick && m.flag("net", true),
                        battery: m.flag("battery", true),
                        network: m.flag(if quick { "wifi" } else { "net" }, true),
                    },
                );
            }
            entry.stats_listening = active;
        }
    }

    pub fn set_game_activity(&mut self, active: bool) {
        self.game_active = active;
        if !active {
            self.windows = WindowEvents::install();
            self.reconcile_needed = true;
        }
        self.plugins.set_game_activity(active);
    }

    pub fn poll(&mut self, ui: &mut Ui) {
        self.costs.polls += 1;
        let instant = Instant::now();
        let now = Stamp::now();
        if self.startup_release.is_some_and(|at| at <= instant) {
            self.startup_release = None;
            release_heap();
        }
        if self.display_gone.is_some_and(|at| at <= instant) {
            self.follow_monitors(monitor_infos(), instant);
        }
        self.costs.clock_us += instant.elapsed().as_micros() as u64;
        let measured = Instant::now();
        let mut plates_changed = false;
        // A foreground transition can precede Explorer's asynchronous Show Desktop reorder.
        // One final repair after its animation settles avoids restacking for unrelated events.
        // SAFETY: a read-only snapshot; HWND is used only for identity comparison.
        let foreground = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if foreground != self.foreground {
            self.foreground = foreground;
            self.order_final = Some(instant + Duration::from_millis(250));
        }
        if self.desktop_events.take_lost() {
            if !self.entries.is_empty() {
                self.health.record(health::Cause::Recreations, instant, self.monitors.len());
            }
            self.cancel_drag();
            self.settling.clear();
            self.finish_fields();
            self.entries.clear();
            self.grids.clear();
            self.palette = None;
            self.picker = None;
            self.ghost = None;
            self.host = None;
            self.desktop_events.set_host(None);
            self.reconcile_needed = true;
        }
        if self.desktop_events.take_ready() {
            match DesktopHost::find_once() {
                Ok(host) => {
                    self.host = Some(host);
                    self.desktop_events.set_host(Some(host));
                    self.names_checked.clear();
                    self.monitors = monitor_infos();
                    self.refresh_covered();
                    self.plates.clear();
                    self.edit_geometry_dirty = true;
                    self.reconcile_needed = true;
                }
                Err(e) => log::warn!("widget desktop: {e:#}"),
            }
        }
        let windows_changed = self.windows.take_changed();
        if windows_changed {
            // Explorer can move its anchor without sending our windows a position message.
            // One band probe catches that; ordinary app/child churn needs no group repair.
            if self
                .entries
                .values()
                .find(|entry| {
                    entry.model.visible
                        && self
                            .registry
                            .get(&entry.model.placed.widget)
                            .is_some_and(|widget| {
                                widget.manifest.preset != glaze_widgets::manifest::Preset::Overlay
                            })
                })
                .is_some_and(|entry| !entry.surface.desktop_order_valid())
            {
                self.order_due.get_or_insert(instant + self.order_wait);
            }
            let covered =
                if std::env::var_os("GLAZE_WIDGETS_IGNORE_COVERED").is_some_and(|v| v == "1") {
                    vec![false; self.monitors.len()]
                } else {
                    covered_monitors(&self.monitors.iter().map(|m| m.rect).collect::<Vec<_>>())
                };
            if covered != self.covered {
                self.covered = covered;
                self.reconcile_needed = true;
            }
        }
        self.costs.coverage_us += measured.elapsed().as_micros() as u64;
        let reasons = self.holds.reasons();
        let hidden = reasons.contains(Reason::Locked) || reasons.contains(Reason::DisplayOff);
        let held = self.game_active || !reasons.is_empty();
        if held != self.held || hidden != self.hidden {
            if held && self.editing {
                self.cancel_drag();
                self.editing = false;
                self.grids.clear();
                self.palette = None;
                self.end_edit_session();
            }
            self.held = held;
            self.hidden = hidden;
            self.reconcile_needed = true;
            self.finish_fields();
            self.worker.hold(held);
            self.media.set_held(held);
            self.audio.set_held(held);
            self.stats.set_held(held, instant);
            // Game quiescence has its own helper frame and must not trigger a delayed
            // suspend/unload when the game ends. Preserve independent user/session holds.
            self.plugins.set_held(!reasons.is_empty());
            let paused = held.then(|| pause_reason(reasons, self.game_active));
            for entry in self.entries.values_mut() {
                // Services may not have subscribed when the shell started paused. Resume
                // through the visibility path without discarding cached widget content.
                if !held {
                    entry.model.visible = false;
                }
                if !held && entry.model.notice.as_deref() == Some(HELD_NOTICE) {
                    entry.model.notice = None;
                }
                // Held widgets paint once more, so one still waiting for data says why.
                if entry.model.paused != paused {
                    entry.model.paused = paused;
                    entry.painted = false;
                }
                entry.model.next = None;
                entry.model.fetch_at = None;
                entry.model.dirty = true;
                entry.model.photo.fade = None;
                entry.model.photo.previous = None;
            }
        }
        let stats_visibility_changed = windows_changed || self.reconcile_needed;
        if self.reconcile_needed {
            plates_changed = true;
            if let Err(e) = self.reconcile(ui, now, instant) {
                log::error!("native widgets: {e:#}");
                crate::reports::surface_failed(glaze_telemetry::Surface::Widget, &e);
            }
            self.reconcile_needed = false;
        }
        if stats_visibility_changed {
            self.subscribe_stats(instant);
        }
        if std::mem::take(&mut self.look_chrome_dirty) {
            self.repaint_palette(ui);
            self.repaint_picker(ui, None);
        } else if std::mem::take(&mut self.pill_dirty) {
            self.repaint_palette(ui);
        }
        // A band found broken is repaired now; the final pass after a foreground change still
        // follows, so a pending one never postpones a repair the user would see as a blink.
        let due = |at: Option<Instant>| at.is_some_and(|at| at <= instant);
        if due(self.order_due) || due(self.order_final) {
            let measured = Instant::now();
            self.costs.orders += 1;
            self.order_due = None;
            if due(self.order_final) {
                self.order_final = None;
            }
            // One correction per pass, however many widgets the reorder displaced.
            if self
                .entries
                .values()
                .any(|e| e.model.visible && !e.topmost && !e.surface.desktop_order_valid())
            {
                self.health.record(health::Cause::ZOrder, instant, self.monitors.len());
                // Another program that puts its own windows on the desktop may answer each repair
                // with one of its own: then ours come less and less often.
                let again = self.order_last.is_some_and(|at| instant - at < ORDER_FIGHT);
                self.order_wait = if again { (self.order_wait * 2).min(ORDER_WAIT_MAX) } else { ORDER_WAIT };
                self.order_last = Some(instant);
            }
            // Moving a paired glass window can displace an earlier member of the band.
            // A second pass converges the group; an already ordered surface is a no-op.
            for grid in &self.grids {
                grid.surface.show();
            }
            for _ in 0..2 {
                for entry in self.entries.values().filter(|e| e.model.visible && (self.studio_active || !e.silent())) {
                    entry.surface.show();
                }
            }
            if self.editing && self.picker.is_none() {
                self.restore_edit_order();
            } else if let Some(picker) = &self.picker {
                // Raising each window individually splits the gallery from its
                // paired frost. Let the kit repair the pair as one band member.
                picker.surface.show();
            }
            self.costs.order_us += measured.elapsed().as_micros() as u64;
        }
        while let Ok(msg) = self.rx.try_recv() {
            self.service_message(ui, msg, now, instant);
        }
        while let Some(answer) = self.worker.next() {
            self.answer(answer, now, instant);
        }
        let measured = Instant::now();
        let deliveries = if self.drag.is_some() { Vec::new() } else { self.stats.tick(instant) };
        self.costs.stats_samples = self.stats.samples();
        self.costs.stats_deliveries += deliveries.len() as u64;
        self.costs.stats_us += measured.elapsed().as_micros() as u64;
        for delivery in deliveries {
            if let Delivery::Event {
                instance, stats, ..
            } = delivery
                && let Some(entry) = self.entries.get_mut(&instance)
            {
                let quick = entry.model.kind == Widget::QuickToggles;
                let before = (!quick).then(|| metrics::visible(&entry.model));
                let uptime_changed = entry.model.str("variant", "rings") == "bars"
                    && entry.model.stats.as_ref().is_none_or(|old| {
                        (old.uptime / 60.0) as u64 != (stats.uptime / 60.0) as u64
                    });
                let shown_network = |network: &Option<glaze_widgets::stats::Network>| {
                    network.as_ref().map(|n| {
                        (n.kind, n.name.clone(), (n.signal.unwrap_or(0) / 26).min(3))
                    })
                };
                let mut quick_changed = quick && entry.model.stats.as_ref().is_none_or(|old| {
                    (entry.model.flag("battery", true) && old.battery != stats.battery)
                        || (entry.model.flag("wifi", true)
                            && shown_network(&old.network) != shown_network(&stats.network))
                });
                // Switched in Control Center meanwhile.
                if quick && entry.model.switching.is_none()
                    && let Some(shown) = &mut entry.model.switches
                    && let Some(seen) = controls::seen().filter(|seen| *seen != shown.controls)
                {
                    shown.controls = seen;
                    quick_changed = true;
                }
                entry.model.stats = Some(stats);
                let after = (!quick).then(|| metrics::visible(&entry.model));
                let spark = entry.model.str("variant", "rings") == "spark";
                let mut history_changed = false;
                if spark {
                    for metric in after.iter().flatten() {
                        let history = entry.model.history.entry(metric.id.clone()).or_default();
                        let sample = if metric.id == "net" {
                            entry
                                .model
                                .stats
                                .as_ref()
                                .and_then(|s| s.net)
                                .map_or(0.0, |n| n.down)
                        } else {
                            metric.percent
                        };
                        history_changed |= history.len() < 60
                            || history.iter().any(|old| *old != sample);
                        history.push_back(sample);
                        if history.len() > 60 {
                            history.pop_front();
                        }
                    }
                }
                entry.model.dirty |= if quick {
                    quick_changed
                } else {
                    history_changed || before != after || uptime_changed
                };
            }
        }
        let plugin_out = self.plugins.tick(instant);
        for out in plugin_out {
            self.deliver(ui, out, now);
        }
        // Style patches the runtime reported reach the bars and menus (docs/plugins.md, "Styling").
        crate::bars::plugin_style::publish(self.plugins.style_patches());
        // Plugin bar modules: open what the bars placed, hand their views over, route clicks.
        let modules = crate::bars::plugin_modules::sync(|instance| self.plugins.face_view(instance).cloned());
        for (instance, plugin, bar) in modules.open {
            if let Err(e) = self.plugins.open_face(&instance, &plugin, &bar, glaze_plugin_sdk::SizeClass::Small, plugin_faces::options(Default::default()), instant) {
                log::warn!("bar module {instance}: {e:?}");
            }
        }
        for instance in modules.close {
            self.plugins.close_face(&instance);
        }
        for (instance, action) in modules.clicks {
            self.plugins.face_action(&instance, &action, None);
        }
        // Plugin panels on screen as flyouts: the same, as `panel:<plugin>--<panel>` instances.
        let (panels, _) = crate::bars::plugin_modules::sync_panels(|instance| self.plugins.face_view(instance).cloned());
        for (instance, plugin, panel) in panels.open {
            if let Err(e) = self.plugins.open_face(&instance, &plugin, &panel, glaze_plugin_sdk::SizeClass::Large, plugin_faces::options(Default::default()), instant) {
                log::warn!("plugin panel {instance}: {e:?}");
            }
        }
        for instance in panels.close {
            self.plugins.close_face(&instance);
        }
        for (instance, action) in panels.clicks {
            self.plugins.face_action(&instance, &action, None);
        }
        self.plugin_events.sync(&mut self.plugins, instant);
        self.sync_plugin_faces();
        self.plugin_notifications.sync(&self.plugins, |instance| {
            !self.held && self.entries.get(instance).is_none_or(|entry| entry.model.visible)
        });
        let ids: Vec<_> = self.entries.keys().cloned().collect();
        for id in ids {
            let (save, fetch, photo, timer) = if let Some(entry) = self.entries.get_mut(&id) {
                let (rect, scale) = (entry.rect, entry.dpi_scale * entry.tokens.scale);
                let m = &mut entry.model;
                crate::integrations::widgets::sync(m, m.visible && !self.held, rect, scale);
                shared::follow(m, &mut self.storage);
                if m.option_feedback.is_some_and(|(_, until)| until <= instant) {
                    m.option_feedback = None;
                    m.dirty = true;
                }
                let save = m.save_at.is_some_and(|at| at <= instant);
                if save {
                    m.save_at = None;
                }
                if m.visible
                    && !self.held
                    && (m.next.is_some_and(|at| at <= instant)
                        || (self.motion_frame
                            && (m.photo.fade.is_some()
                                || m.glide.is_some()
                                || m.face_moves(instant)
                                || m.action_at.is_some()
                                || m.flip_at.is_some()
                                || m.lift.is_some_and(|lift| lift.landed.is_some())
                                || entry.jiggle.is_some())))
                {
                    m.glide_on(instant);
                    if m.kind == Widget::Clock {
                        let changed = m.last_clock.is_some_and(|old| {
                            let prefs = time::clock_preferences(m);
                            old.clock(&prefs, m.flag("showSeconds", false))
                                != now.clock(&prefs, m.flag("showSeconds", false))
                        });
                        if changed && m.str("variant", "desk") == "flip" {
                            m.previous_clock = m.last_clock;
                            m.flip_at = Some(instant);
                        }
                        m.last_clock = Some(now);
                    }
                    if m.flip_at.is_some_and(|at| {
                        instant.saturating_duration_since(at) >= Duration::from_millis(280)
                    }) {
                        m.flip_at = None;
                    }
                    if m.action_at.is_some_and(|at| {
                        instant.saturating_duration_since(at) >= Duration::from_millis(650)
                    }) {
                        m.action_at = None;
                    }
                    if m.lift.is_some_and(|lift| lift.opacity(instant) == 0.0) {
                        m.lift = None;
                    }
                    m.next = None;
                    m.dirty = true;
                    if m.kind == Widget::Photo
                        && m.photo.fade.is_some_and(|start| {
                            instant.saturating_duration_since(start) >= Duration::from_millis(350)
                        })
                    {
                        m.photo.fade = None;
                        m.photo.previous = None;
                    }
                }
                let fetch = m.visible
                    && !self.held
                    && !m.fetching
                    && m.fetch_at.is_some_and(|at| at <= instant);
                let photo = m.visible
                    && !self.held
                    && !m.fetching
                    && m.kind == Widget::Photo
                    && m.photo.change.is_some_and(|at| at <= instant);
                let timer = m.visible
                    && !self.held
                    && m.kind == Widget::Timer
                    && m.timer.ends_at.is_some_and(|end| end <= now.ms);
                (save, fetch, photo, timer)
            } else {
                continue;
            };
            if save && let Err(e) = self.entries[&id].model.persist(&mut self.storage) {
                log::error!("saving {id}: {e:#}");
                self.entries.get_mut(&id).unwrap().model.save_at =
                    Some(instant + Duration::from_secs(2));
            }
            if timer {
                self.finish_timer(&id, now);
            }
            if fetch {
                self.fetch(&id);
            }
            if photo {
                self.load_photo(&id, true);
            }
            if let Some(entry) = self.entries.get_mut(&id)
                && entry.model.visible
                && entry.model.dirty
                && (!self.held || !entry.painted)
            {
                // Arranging widgets shows it all the same.
                if entry.silent() && !self.studio_active {
                    if entry.surface.is_visible() {
                        self.health.visibility(&id, false, instant, self.monitors.len());
                        entry.surface.hide();
                    }
                    // Its glass goes with it.
                    plates_changed = true;
                    entry.model.dirty = false;
                    entry.painted = true;
                    continue;
                }
                let measured = Instant::now();
                if !entry.surface.is_visible() {
                    self.health.visibility(&id, true, instant, self.monitors.len());
                    plates_changed |= entry.topmost;
                }
                match paint(entry, ui, now, instant, self.editing, self.host) {
                    Err(e) => {
                        log::error!("drawing {id}: {e:#}");
                        crate::reports::surface_failed(glaze_telemetry::Surface::Widget, &e);
                    }
                    Ok(drawn) => {
                        if drawn {
                            self.presents += 1;
                            if matches!(entry.model.kind, Widget::System | Widget::QuickToggles) {
                                self.costs.stats_presents += 1;
                            }
                            if entry.model.kind == Widget::Clock {
                                self.clock_presents += 1;
                            }
                        }
                        entry.model.dirty = false;
                        entry.painted = true;
                    }
                }
                self.costs.paint_us += measured.elapsed().as_micros() as u64;
                entry.model.schedule(now, instant);
            }
        }
        // A newly shown widget was just raised above its grid. Keep the
        // toolbar reachable even when both edges of the display are full.
        if plates_changed && self.picker.is_none() && let Some(palette) = &self.palette {
            let _ = palette.surface.raise_in_desktop_band();
        }
        if self.motion_frame
            && let Some(picker) = self.picker.as_mut().filter(|p| p.gliding)
        {
            picker.gliding = picker.scroll.tick(instant).0;
            self.repaint_picker(ui, None);
        }
        if self.motion_frame && self.drag.is_some() {
            let measured = Instant::now();
            self.drag_frame(ui, now, instant);
            self.costs.drag_us += measured.elapsed().as_micros() as u64;
        }
        let moving = self.motion_frame && (self.drag.is_some() || !self.settling.is_empty());
        if self.motion_frame && !self.settling.is_empty() {
            self.settle_frame(ui, now, instant);
        }
        let landed = self.land(instant);
        if plates_changed || moving || landed {
            let measured = Instant::now();
            self.publish_plates(moving);
            self.costs.plate_us += measured.elapsed().as_micros() as u64;
        }
        self.motion_frame = false;
        self.ticker.schedule(
            !self.held
                && (self.studio_pending
                    || self.picker.as_ref().is_some_and(|p| p.gliding)
                    || !self.settling.is_empty()
                    || self.entries.values().any(|e| {
                        e.model.visible
                            && (e.model.photo.fade.is_some()
                                || e.model.glide.is_some()
                                || e.model.face_moves(instant)
                                || e.model.action_at.is_some()
                                || e.model.flip_at.is_some()
                                || e.model.lift.is_some_and(|lift| lift.landed.is_some())
                                || e.jiggle.is_some())
                    })),
        );
        self.costs.poll_us += instant.elapsed().as_micros() as u64;
    }

    /// Windows repeats its broadcasts for one change (display, work area, settings). Only a
    /// different monitor set ends a drag, a text field and the plates.
    fn follow_monitors(&mut self, monitors: Vec<Monitor>, now: Instant) {
        match display_change(&self.monitors, &monitors, &mut self.display_gone, now) {
            DisplayChange::None => {}
            DisplayChange::Room => {
                self.monitors = monitors;
                self.edit_geometry_dirty = true;
                self.reconcile_needed = true;
            }
            DisplayChange::Displays => {
                self.cancel_drag();
                self.settling.clear();
                self.finish_fields();
                self.adopt_monitors(monitors);
            }
        }
    }

    /// Takes a different monitor set: coverage, plates and edit geometry follow it.
    fn adopt_monitors(&mut self, monitors: Vec<Monitor>) {
        let away = |on: &[Monitor], i: &layout::Instance| !on.iter().any(|m| m.device == i.monitor);
        let count = |from: &[Monitor], to: &[Monitor]| {
            self.layout.instances.iter().filter(|i| !away(from, i) && away(to, i)).count() as u32
        };
        glaze_telemetry::displays_changed(count(&self.monitors, &monitors), count(&monitors, &self.monitors));
        self.monitors = monitors;
        self.refresh_covered();
        self.plates.clear();
        self.edit_geometry_dirty = true;
        self.reconcile_needed = true;
        self.health.record(health::Cause::DisplayRebuilds, Instant::now(), self.monitors.len());
    }

    /// The last flicker episode the counters saw ([`health`]), once.
    pub fn health(&mut self) -> Option<health::Health> {
        self.health.take()
    }

    fn refresh_covered(&mut self) {
        self.covered =
            if std::env::var_os("GLAZE_WIDGETS_IGNORE_COVERED").is_some_and(|v| v == "1") {
                vec![false; self.monitors.len()]
            } else {
                covered_monitors(&self.monitors.iter().map(|m| m.rect).collect::<Vec<_>>())
            };
    }

    /// Computes each monitor's widget grid once per layout pass (reading Windows' icon spacing
    /// once rather than per monitor and per widget).
    fn grids_for(&self, layout: &Layout, bars: &BarsConfig) -> Vec<Grid> {
        let icon = layout::icon_cell();
        self.monitors
            .iter()
            .map(|monitor| Grid::new(&layout.grid, icon, usable_for(monitor, bars)))
            .collect()
    }

    fn reconcile(&mut self, ui: &mut Ui, now: Stamp, instant: Instant) -> Result<()> {
        let Some(host) = self.host else {
            return Ok(());
        };
        let devices: Vec<_> = self.monitors.iter().map(|m| m.device.clone()).collect();
        let primary = self.monitors.iter().position(|m| m.primary).unwrap_or(0);
        if self.studio_layout.is_none()
            && self.names_checked != devices
            && self.follow_display_names(&devices)
        {
            self.names_checked = devices.clone();
        }
        let effective = self.studio_layout.clone().unwrap_or_else(|| self.layout.clone());
        let grids = self.grids_for(&effective, self.studio_bars.as_ref().unwrap_or(&self.bars));
        // Constrain per display and place offline-display widgets on primary without mutating
        // the saved layout, so custom placement and monitor assignments return intact.
        let shown = edit::shown_instances(&effective.instances, &self.monitors, &grids, &self.registry);
        let installed: BTreeSet<_> = shown.iter().map(|i| i.instance.clone()).collect();
        let removed: Vec<_> = self
            .entries
            .keys()
            .filter(|id| !installed.contains(*id))
            .cloned()
            .collect();
        // SAFETY: read-only focus/foreground queries on the owning UI thread.
        let (focused, foreground) = unsafe {
            (
                windows::Win32::UI::Input::KeyboardAndMouse::GetFocus(),
                windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow(),
            )
        };
        let mut focus_lost = false;
        for id in removed {
            if self
                .entries
                .get(&id)
                .is_some_and(|e| e.surface.hwnd() == focused || e.surface.hwnd() == foreground)
            {
                focus_lost = true;
            }
            self.forget(&id);
            self.entries.remove(&id);
        }
        let system = glaze_bars::accent::read();
        for instance in &shown {
            let Some(manifest) = self.registry.get(&instance.widget).map(|i| &i.manifest) else {
                continue;
            };
            let Some(device) = layout::show_on(&instance.monitor, &devices, primary) else {
                continue;
            };
            let monitor = devices.iter().position(|d| d == device).unwrap();
            let screen = &self.monitors[monitor];
            let grid = grids[monitor];
            let base = effective
                .appearance
                .over(&look::base(self.studio_skin.as_ref().unwrap_or(&self.skin)));
            let bare = instance.appearance.surface.or(base.surface) == Some(glaze_theme::Surface::None);
            let mut global = crate::look::settings::appearance(&self.desktop_look, glass::Family::Widgets, &base, bare, &system);
            if let Some(font) = global.font.as_mut() {
                *font = crate::look::settings::font(font, |f| ui.text.has_family(f));
            }
            let appearance = look::resolve(
                &instance.appearance,
                &glaze_theme::Appearance::default(),
                &global,
                self.accent,
            );
            let placed = layout::place(instance, manifest, &grid, &appearance);
            let rect = screen_rect(&grid, placed.cell, placed.size, screen);
            let overlay = manifest.preset == glaze_widgets::manifest::Preset::Overlay;
            let lifted = self.studio_active && self.studio_lift.contains(&instance.instance);
            let topmost = (overlay && !self.editing) || lifted;
            let wanted = manifest
                .fit_size(instance.size.map(f64::from), [grid.cols, grid.rows])
                .is_some()
                && (self.editing || effective.overlay || !overlay);
            let covered = !(self.editing || lifted || overlay)
                && self.covered.get(monitor).copied().unwrap_or(false);
            let presence = Presence::of(wanted, self.hidden || covered);
            let visible = presence == Presence::Shown;
            let fresh = !self.entries.contains_key(&instance.instance);
            if fresh {
                match Model::new(placed.clone(), &mut self.storage, now) {
                    Ok(mut model) => {
                        plugin_faces::open_plugin_face(&mut self.plugins, &mut model);
                        let surface =
                            widget_surface(topmost, host.icons_parent(), &instance.instance)?;
                        let tokens = tokens(&placed.appearance);
                        self.entries.insert(
                            instance.instance.clone(),
                            Entry {
                                stats_listening: false,
                                surface,
                                topmost,
                                model,
                                monitor,
                                rect,
                                tokens,
                                dpi_scale: screen.dpi as f32 / 96.0,
                                presents: 0,
                                painted: false,
                                presence,
                                jiggle: None,
                                under_pointer: false,
                            },
                        );
                    }
                    Err(e) => {
                        log::error!("{} storage: {e:#}; left untouched", instance.instance);
                        continue;
                    }
                }
            }
            let entry = self.entries.get_mut(&instance.instance).unwrap();
            if entry.topmost != topmost {
                self.health.record(health::Cause::Recreations, instant, self.monitors.len());
                let surface = widget_surface(topmost, host.icons_parent(), &instance.instance)?;
                finish_field(entry, &mut self.storage);
                entry.surface = surface;
                entry.topmost = topmost;
                entry.model.dirty = true;
                entry.painted = false;
            }
            entry.surface.set_no_activate(self.studio_active);
            let was_visible = entry.model.visible;
            // Desktop child windows have no compositor backdrop of their own.
            // With no Glaze background, supply a readable fill in the widget.
            let local_plate = !self.wallpaper_enabled && !entry.topmost;
            if entry.model.local_plate != local_plate {
                // Its glass now comes from another place: the engine's plate or its own fill.
                if !fresh {
                    self.health.record(health::Cause::GlassFlips, instant, self.monitors.len());
                }
                entry.model.local_plate = local_plate;
                entry.model.dirty = true;
            }
            let mut next_tokens = if local_plate {
                tokens(&placed.appearance)
            } else {
                surface_tokens(
                    &placed,
                    self.studio_skin.as_ref().unwrap_or(&self.skin),
                    &self.knobs,
                    screen.dpi as f32 / 96.0,
                    rect,
                )
            };
            next_tokens.icon_set = crate::look::settings::icons(&self.desktop_look, &ui.text);
            let corner_override = instance
                .appearance
                .radius
                .or(self.desktop_look.shape.corners)
                .or(effective.appearance.radius)
                .or(self.studio_skin.as_ref().unwrap_or(&self.skin).appearance.radius);
            let edge_override = instance
                .appearance
                .border
                .or(self.desktop_look.shape.edge)
                .or(effective.appearance.border);
            // Cell/size changes do not invalidate content, decoded art, or service subscriptions.
            let changed = entry.model.placed.widget != placed.widget
                || entry.model.placed.settings != placed.settings;
            let dragging = self
                .drag
                .as_ref()
                .is_some_and(|d| d.id == instance.instance);
            let settling = self.settling.contains_key(&instance.instance);
            let restyled = entry.model.placed.appearance != placed.appearance
                || entry.tokens.colors.text != next_tokens.colors.text
                || entry.tokens.colors.text_dim != next_tokens.colors.text_dim
                || entry.tokens.icon_set != next_tokens.icon_set
                || entry.model.corner_override != corner_override
                || entry.model.edge_override != edge_override
                || (!dragging
                    && (entry.rect.width().round() != rect.width().round()
                        || entry.rect.height().round() != rect.height().round()
                        || entry.dpi_scale != screen.dpi as f32 / 96.0));
            entry.model.dirty |= restyled;
            entry.painted &= !restyled;
            if changed {
                // A session that was not begun is as long as the settings say from now on.
                if entry.model.kind == Widget::Timer && entry.model.timer.untouched() {
                    entry.model.timer = entry.model.timer.enter(&placed.settings, &entry.model.timer.mode);
                }
                entry.stats_listening = false;
                entry.model.generation += 1;
                entry.model.fetching = false;
                entry.model.switching = None;
                entry.model.scroll = 0.0;
                entry.model.icons.clear();
                entry.model.fetch_at = None;
                entry.model.photo = model::Photo::default();
                entry.model.dirty = true;
            }
            entry.tokens = next_tokens;
            entry.model.corner_override = corner_override;
            entry.model.edge_override = edge_override;
            entry.model.placed = placed;
            if !dragging {
                if !settling {
                    entry.rect = rect;
                }
                entry.monitor = monitor;
                entry.dpi_scale = screen.dpi as f32 / 96.0;
            }
            entry.model.visible = visible;
            entry.presence = presence;
            let selected = self.editing && self.selected.as_deref() == Some(instance.instance.as_str());
            if entry.model.edit_selected != selected {
                entry.model.edit_selected = selected;
                entry.model.dirty = true;
            }
            let paused = self.held.then(|| pause_reason(self.holds.reasons(), self.game_active));
            if entry.model.paused != paused {
                entry.model.paused = paused;
                entry.model.dirty = true;
                entry.painted = false;
            }
            if !visible {
                if was_visible {
                    entry.model.generation += 1;
                    entry.model.fetching = false;
                    entry.model.switching = None;
                    finish_field(entry, &mut self.storage);
                    if entry.surface.is_visible() {
                        self.health.visibility(&instance.instance, false, instant, self.monitors.len());
                    }
                    entry.surface.hide();
                    entry.surface.release();
                    entry.painted = false;
                    entry.surface.discard_events();
                    entry.model.artwork = None;
                    entry.model.artwork_backdrop = None;
                    entry.model.artwork_tint = None;
                    entry.model.icons.clear();
                    entry.model.photo = model::Photo::default();
                }
                entry.model.next = None;
                entry.model.fetch_at = None;
                self.stats.forget(&instance.instance);
                entry.stats_listening = false;
                self.media.forget(&instance.instance);
                self.audio.forget(&instance.instance);
            } else if !self.held && (!was_visible || changed) {
                entry.model.dirty = true;
                entry.model.schedule(now, instant);
                if matches!(
                    entry.model.kind,
                    Widget::Weather | Widget::Crypto | Widget::Rss | Widget::QuickToggles
                ) {
                    entry.model.fetch_at = Some(instant);
                }
                if entry.model.kind == Widget::Media {
                    self.media.subscribe(&instance.instance, "media");
                    self.media.current(Target {
                        instance: instance.instance.clone(),
                        id: json!("media"),
                    });
                    if entry.model.str("variant", "card") == "viz" {
                        self.audio.subscribe(&instance.instance, "spectrum", 64);
                    } else {
                        self.audio.forget(&instance.instance);
                        entry.model.spectrum.clear();
                    }
                }
                if entry.model.kind == Widget::Photo {
                    entry.model.photo.change = Some(instant);
                }
            }
            if self.held {
                entry.model.next = None;
                entry.model.fetch_at = None;
            }
            // Skip duplicate Win32 moves: only move if the pixel origin changed and paint() won't
            // already present at the new origin in this same poll turn.
            if !settling && !dragging && visible && entry.surface.is_visible() {
                let will_paint = entry.model.dirty && (!self.held || !entry.painted);
                let origin = (rect.left.round() as i32, rect.top.round() as i32);
                if !will_paint && entry.surface.origin() != origin {
                    entry.surface.move_to(origin)?;
                }
            }
        }
        self.audio.set_visible(
            self.entries
                .iter()
                .filter(|(_, e)| e.model.visible && !self.held)
                .map(|(id, _)| id.clone())
                .collect(),
        );
        let ids: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, e)| {
                e.model.visible && e.model.kind == Widget::Launcher && e.model.icons.is_empty()
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.load_icons(ui, &id, now);
        }
        self.refresh_activity();
        if self.editing {
            self.make_edit_surfaces(ui)?;
            if focus_lost && self.picker.is_none() {
                if let Some(entry) = self.selected.as_ref().and_then(|id| self.entries.get(id)) {
                    entry.surface.take_focus();
                } else if let Some(palette) = &self.palette {
                    palette.surface.take_focus();
                }
            }
        } else {
            self.picker = None;
        }
        Ok(())
    }
    fn forget(&mut self, id: &str) {
        self.stats.forget(id);
        self.media.forget(id);
        self.audio.forget(id);
        self.plugins.forget(id);
        self.plugins.close_face(id);
    }
    fn service_message(&mut self, ui: &mut Ui, msg: Msg, now: Stamp, instant: Instant) {
        match msg {
            Msg::Media { token, result } => {
                let out = self.media.on_result(token, result);
                for item in out {
                    self.deliver(ui, item, now);
                }
            }
            Msg::Audio { generation, frame } => {
                let out = self.audio.on_frame(generation, &frame);
                for item in out {
                    self.deliver(ui, item, now);
                }
            }
            Msg::Answered(target, result) => self.deliver(ui, Out::Reply(target, result), now),
            Msg::Plugin {
                id,
                generation,
                line,
            } => {
                let out = self.plugins.on_line(&id, generation, line, instant);
                for item in out {
                    self.deliver(ui, item, now);
                }
                self.sync_plugin_faces();
            }
            Msg::Picked(_) => {}
        }
    }
    fn deliver(&mut self, ui: &mut Ui, out: Out, now: Stamp) {
        let (instance, tag, result) = match out {
            Out::Reply(target, result) => (
                target.instance,
                target.id.as_str().unwrap_or("data").to_owned(),
                result,
            ),
            Out::Event { instance, data, .. } => (
                instance,
                data["sub"].as_str().unwrap_or("data").to_owned(),
                Ok(data["value"].clone()),
            ),
        };
        let Some(entry) = self.entries.get_mut(&instance).filter(|e| e.model.visible) else {
            return;
        };
        let Ok(mut data) = result else {
            return;
        };
        let m = &mut entry.model;
        if let Some(index) = tag
            .strip_prefix("icon-")
            .and_then(|n| n.parse::<usize>().ok())
        {
            if let Some(image) = decode_url(ui, &data, (96, 96)) {
                m.icons.insert(index, image);
            }
        } else if tag == "spectrum" {
            m.spectrum = data
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .map(|v| v as f32)
                .collect();
        } else {
            if m.kind == Widget::Media {
                update_artwork(m, ui, &data, entry.rect, entry.dpi_scale);
                if let Some(object) = data.as_object_mut() {
                    object.insert("_at".into(), json!(now.ms));
                }
            }
            m.data = data;
        }
        m.dirty = true;
    }
    fn answer(&mut self, answer: data::Answer, now: Stamp, instant: Instant) {
        match answer {
            data::Answer::Activated {
                instance,
                generation,
                hit,
                result,
            } => {
                if let Some(entry) = self
                    .entries
                    .get_mut(&instance)
                    .filter(|e| e.model.generation == generation)
                {
                    entry.model.action_hit = Some(hit);
                    entry.model.notice = result.err();
                    entry.model.dirty = true;
                }
            }
            data::Answer::Switches { instance, generation, ask, switches, error } => {
                let Some(m) = self.entries.get_mut(&instance).map(|e| &mut e.model)
                    .filter(|m| m.generation == generation && m.switch_ask == ask)
                else {
                    return;
                };
                m.dirty |= m.switches.as_ref() != Some(&switches) || m.switching.is_some() || error.is_some();
                m.switches = Some(switches);
                m.switching = None;
                m.fetching = false;
                if error.is_some() {
                    m.notice = error;
                }
                // Changes made elsewhere, seldom looked for: the pointer's coming asks at once.
                m.fetch_at = (m.visible && !self.held).then(|| Instant::now() + SWITCHES);
            }
            data::Answer::Data {
                instance,
                generation,
                result,
            } => {
                let Some(entry) = self
                    .entries
                    .get_mut(&instance)
                    .filter(|e| e.model.generation == generation)
                else {
                    return;
                };
                let m = &mut entry.model;
                m.fetching = false;
                if !m.visible {
                    return;
                }
                let delay = if result.is_ok() {
                    m.error = None;
                    m.failures = 0;
                    match m.kind {
                        Widget::Weather => 600.0,
                        Widget::Rss => m.num("refreshMinutes", 20.0).clamp(15.0, 120.0) * 60.0,
                        _ => m.num("refreshMinutes", 5.0).clamp(2.0, 30.0) * 60.0,
                    }
                } else {
                    m.failures += 1;
                    retry_after(m.failures)
                };
                match result {
                    Ok(value) => {
                        if matches!(m.kind, Widget::Weather | Widget::Crypto | Widget::Rss)
                            && let Err(e) =
                                self.storage.set(&instance, "cache", Some(value.clone()))
                        {
                            log::warn!("widget cache: {e:#}");
                        }
                        m.data = value;
                    }
                    // Signing in is quicker than the network: only a lasting outage is worth a word.
                    Err(error) => {
                        let early = m.failures < 3 && error == glaze_plugin_weather::http::OFFLINE;
                        m.error = (!early).then_some(error);
                    }
                }
                m.fetch_at = (!self.held).then_some(instant + Duration::from_secs_f64(delay));
                m.dirty = true;
            }
            data::Answer::Photo {
                instance,
                generation,
                result,
            } => {
                let Some(entry) = self
                    .entries
                    .get_mut(&instance)
                    .filter(|e| e.model.generation == generation)
                else {
                    return;
                };
                let m = &mut entry.model;
                m.fetching = false;
                if !m.visible {
                    return;
                }
                match result {
                    Ok(image) => {
                        let image = photo_bitmap(m, entry.rect, entry.dpi_scale, image);
                        m.photo.previous = m.photo.current.take();
                        m.photo.current = Some(Arc::new(image));
                        m.photo.fade = m.photo.previous.is_some().then_some(instant);
                        m.error = None;
                    }
                    Err(e) => m.error = Some(e),
                }
                m.photo.change = (m.photo_paths().len() > 1 || m.error.is_some()).then_some(
                    instant
                        + Duration::from_secs_f64(if m.error.is_some() {
                            5.0
                        } else {
                            m.num("interval", 15.0).clamp(5.0, 120.0)
                        }),
                );
                m.dirty = true;
                m.schedule(now, instant);
            }
        }
    }
    /// Switches a Quick toggles tile, or only reads them all.
    fn switch(&mut self, id: &str, change: Option<(glaze_ui::HitId, switches::Change)>) {
        let Some(entry) = self.entries.get_mut(id) else { return };
        let m = &mut entry.model;
        m.fetch_at = None;
        if m.switching.is_some() {
            return;
        }
        m.fetching = true;
        m.switch_ask = m.switch_ask.wrapping_add(1);
        let change = change.map(|(hit, change)| {
            m.switching = Some(hit);
            m.dirty = true;
            change
        });
        self.worker.switch(id, m.generation, m.switch_ask, change);
    }
    fn fetch(&mut self, id: &str) {
        if let Some(entry) = self.entries.get_mut(id) {
            let m = &mut entry.model;
            if m.kind == Widget::QuickToggles {
                if self.covered.get(entry.monitor) == Some(&true) {
                    m.fetch_at = Some(Instant::now() + SWITCHES);
                } else {
                    self.switch(id, None);
                }
                return;
            }
            m.fetching = true;
            m.fetch_at = None;
            self.worker.send(data::Work::Fetch {
                instance: id.into(),
                generation: m.generation,
                kind: m.kind,
                settings: m.placed.settings.clone(),
            });
        }
    }
    fn load_photo(&mut self, id: &str, advance: bool) {
        let Some(entry) = self.entries.get_mut(id) else {
            return;
        };
        let m = &mut entry.model;
        let paths = m.photo_paths();
        m.photo.change = None;
        if paths.is_empty() {
            m.next = None;
            return;
        }
        if advance {
            let step = if m.flag("shuffle", false) && paths.len() > 2 {
                1 + (time::epoch_ms().unsigned_abs() as usize % (paths.len() - 1))
            } else {
                1
            };
            m.photo.index = (m.photo.index + step) % paths.len();
        }
        m.photo.index %= paths.len();
        let value = &paths[m.photo.index];
        let path = if let Some(url) = glaze_widgets::pick::parse_data_url(value) {
            if url.instance != id {
                m.error = Some("Photo belongs to another instance".into());
                m.photo.change = Some(Instant::now() + Duration::from_secs(5));
                m.schedule(Stamp::now(), Instant::now());
                m.dirty = true;
                return;
            }
            files::user("widget-data")
                .unwrap_or_default()
                .join(id)
                .join("files")
                .join(url.name)
        } else {
            PathBuf::from(value)
        };
        m.fetching = true;
        // A second click can advance the slideshow before the previous decode returns.
        m.generation += 1;
        self.worker.send(data::Work::Photo {
            instance: id.into(),
            generation: m.generation,
            max: (
                (entry.rect.width() * 1.5).min(1200.0) as u32,
                (entry.rect.height() * 1.5).min(1200.0) as u32,
            ),
            path,
        });
    }
    fn load_icons(&mut self, ui: &mut Ui, id: &str, now: Stamp) {
        let targets: Vec<_> = self.entries[id]
            .model
            .list("shortcuts")
            .iter()
            .enumerate()
            .filter_map(|(i, app)| Some((i, app["target"].as_str()?.to_owned())))
            .collect();
        for (i, target) in targets {
            // The app a click opens, where that is one of ours.
            let path = glaze_config::programs::Program::in_place_of(&target)
                .and_then(|(app, _)| app.path())
                .map_or(target, |path| path.to_string_lossy().into_owned());
            let target = Target {
                instance: id.into(),
                id: json!(format!("icon-{i}")),
            };
            if let Some(reply) = self.icons.get(target.clone(), &path, 64) {
                self.deliver(ui, Out::Reply(target, reply), now);
            }
        }
    }
    fn finish_timer(&mut self, id: &str, now: Stamp) {
        let m = &mut self.entries.get_mut(id).unwrap().model;
        let at = m.timer.ends_at.take().unwrap_or(now.ms);
        m.timer.remaining = 0;
        m.timer.finished_at = Some(at);
        let activity = m.timer.mode == "focus";
        if activity {
            m.timer.sessions += 1;
        }
        if m.flag("autoAdvance", false) && m.timer.mode != "custom" && now.ms - at < 2500 {
            let mode = m.timer.next_mode(&m.placed.settings);
            m.timer = m.timer.enter(&m.placed.settings, mode);
            m.timer.ends_at = Some(now.ms + m.timer.total);
        }
        m.dirty = true;
        if let Err(e) = m.persist(&mut self.storage) {
            log::warn!("timer storage: {e:#}");
        }
        if activity {
            self.record_activity("timer", &Stamp::at(at).date.key(), 1);
        }
    }
    fn record_activity(&mut self, source: &str, day: &str, delta: i32) {
        let ns = storage::shared("activity");
        let mut write = || -> Result<()> {
            let value = self.storage.get(&ns, source)?;
            let mut counts = value.as_object().cloned().unwrap_or_default();
            let next = (counts.get(day).and_then(Value::as_i64).unwrap_or(0) + i64::from(delta))
                .clamp(0, 9999);
            if next == 0 {
                counts.remove(day);
            } else {
                counts.insert(day.into(), json!(next));
            }
            self.storage.set(&ns, source, Some(Value::Object(counts)))
        };
        if let Err(e) = write() {
            log::warn!("activity: {e:#}");
        }
        self.refresh_activity();
    }
    fn refresh_activity(&mut self) {
        let ns = storage::shared("activity");
        let todo = self.storage.get(&ns, "todo").unwrap_or(Value::Null);
        let timer = self.storage.get(&ns, "timer").unwrap_or(Value::Null);
        for entry in self
            .entries
            .values_mut()
            .filter(|e| e.model.kind == Widget::Heatmap)
        {
            let m = &mut entry.model;
            let source = m.str("source", "all");
            let mut counts = BTreeMap::new();
            for (name, data) in [("todo", &todo), ("timer", &timer)] {
                if source != "all" && source != name {
                    continue;
                }
                for (day, value) in data.as_object().into_iter().flatten() {
                    if glaze_ui::calendar::Date::parse(day).is_some()
                        && let Some(n) = value.as_u64()
                    {
                        let count = counts.entry(day.clone()).or_insert(0u32);
                        *count = (*count + n.min(9999) as u32).min(19998);
                    }
                }
            }
            if m.counts != counts {
                m.counts = counts;
                m.dirty = true;
            }
        }
    }

    pub fn on_event(&mut self, ui: &mut Ui, surface: SurfaceId, event: &Event) {
        if let Some(menu) = &mut self.widget_menu
            && menu.owns(surface)
        {
            match menu.handle(ui, surface, event) {
                Some(glaze_ui::menu::Outcome::Chosen((id, command))) => {
                    // The other rows change the widget the text is in.
                    if !matches!(command, menu::Command::Edit(_)) {
                        self.finish_fields();
                    }
                    self.widget_command(ui, &id, command);
                }
                // Escape goes back to the text the menu was opened over; a click elsewhere ends it.
                Some(glaze_ui::menu::Outcome::Closed) if matches!(event, Event::Deactivated) => self.finish_fields(),
                Some(glaze_ui::menu::Outcome::Closed) => {
                    if let Some(field) = self.entries.values().find_map(|e| e.model.field.as_ref()) {
                        field.focus();
                    }
                }
                None => {}
            }
            return;
        }
        if let Some(menu) = &mut self.plugin_menu
            && menu.owns(surface)
        {
            if let Some(glaze_ui::menu::Outcome::Chosen((instance, action, value))) = menu.handle(ui, surface, event) {
                self.plugins.face_action(&instance, &action, Some(value));
            }
            return;
        }
        if matches!(event, Event::DpiChanged(_)) {
            // All shell surfaces feed this queue. A window first placed on another DPI
            // (including the picker itself) doesn't change the desktop's geometry.
            let monitors = monitor_infos();
            if monitors == self.monitors {
                return;
            }
            self.adopt_monitors(monitors);
            if self.drag.as_ref().is_none_or(|drag| drag.resize) {
                self.cancel_drag();
                self.settling.clear();
                self.finish_fields();
                self.reconcile_needed = true;
            } else {
                self.reconcile_needed = true;
                self.motion_frame = true;
            }
            return;
        }
        if matches!(event, Event::Cancelled | Event::CaptureLost)
            && self.drag.as_ref().and_then(|d| self.entries.get(&d.id))
                .is_some_and(|entry| entry.surface.id() == surface)
        {
            self.cancel_drag();
            return;
        }
        if matches!(event, Event::VisibilityChanged | Event::Activated) {
            if let Some(entry) = self.entries.values().find(|e| e.surface.id() == surface)
                && entry.model.visible
                && (matches!(event, Event::Activated)
                    || !entry.surface.is_visible()
                    || !entry.surface.desktop_order_valid())
            {
                // Explorer restores windows in a batch. Repair the whole desktop band once
                // after that batch, without a periodic z-order check or a content redraw.
                self.order_due
                    .get_or_insert(Instant::now() + Duration::from_millis(50));
            }
            return;
        }
        if self.picker.as_ref().is_some_and(|p| p.surface.id() == surface) {
            self.picker_event(ui, event);
            return;
        }
        if let Some(palette) = &self.palette
            && palette.surface.id() == surface
        {
            if let Event::Key(key) = event {
                self.edit_keys(ui, *key);
                return;
            }
            let palette = self.palette.as_mut().unwrap();
            let response = palette.hot.handle(palette.surface.shown(), event);
            if response != glaze_ui::interact::Response::Unchanged {
                self.repaint_palette(ui);
            }
            match response {
                glaze_ui::interact::Response::Activate(edit::PILL_ADD) => {
                    if self.picker.take().is_none() {
                        let monitor = self.palette.as_ref().map_or(0, |p| p.monitor);
                        self.open_picker(ui, monitor, None, self.pill_anchor());
                    }
                }
                glaze_ui::interact::Response::Activate(edit::PILL_DONE) => {
                    self.set_editing(ui, false)
                }
                glaze_ui::interact::Response::Activate(edit::PILL_UNDO) => self.undo(false),
                glaze_ui::interact::Response::Activate(edit::PILL_REDO) => self.undo(true),
                _ => {}
            }
            return;
        }
        if let Some(grid) = self.grids.iter().find(|s| s.surface.id() == surface) {
            // Explorer can reorder the desktop while input is queued. Resolve the
            // actual screen point before treating a grid click as empty space.
            if matches!(event, Event::Press(..) | Event::Release(..))
                && let Some((target, routed)) = self.entries.values().find_map(|entry| {
                    if !entry.model.visible || !entry.surface.is_visible() { return None; }
                    let (x, y) = entry.surface.origin();
                    let rect = Rect::new(x as f32, y as f32, entry.rect.width().round(), entry.rect.height().round());
                    edit::route_grid_click(*event, rect).map(|e| (entry.surface.id(), e))
                })
            {
                self.restore_edit_order();
                self.on_event(ui, target, &routed);
                return;
            }
            match event {
                Event::Key(key) => {
                    self.edit_keys(ui, *key);
                }
                // Right-click on empty desktop: add a widget at that cell.
                Event::Release(p, Button::Right) => {
                    let monitor = grid.monitor;
                    let at = self.cell_at(monitor, p.screen);
                    self.open_picker(ui, monitor, at, Some(p.screen));
                }
                // A click on empty desktop drops the selection.
                Event::Press(_, Button::Left) => {
                    self.picker = None;
                    self.select(None);
                }
                _ => {}
            }
            return;
        }
        let Some(id) = self
            .entries
            .iter()
            .find(|(_, e)| e.surface.id() == surface)
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        if self.editing {
            match event {
                Event::Key(27) if self.drag.is_some() => self.cancel_drag(),
                Event::Key(key) => {
                    if self.selected.is_none() {
                        self.select(Some(id));
                    }
                    self.edit_keys(ui, *key);
                }
                Event::Release(p, Button::Right) if self.drag.is_none() => {
                    self.select(Some(id.clone()));
                    self.open_widget_menu(ui, &id, p.screen);
                }
                Event::Press(p, Button::Left) => {
                    self.picker = None;
                    self.edit_status = None;
                    self.select(Some(id.clone()));
                    if self.layout_error.is_some() {
                        self.pill_dirty = true;
                        return;
                    }
                    let entry = &self.entries[&id];
                    let hit = entry.surface.shown().hit_at(p.at).map(|h| h.id);
                    if matches!(hit, Some(view::REMOVE | view::MORE)) {
                        let m = &mut self.entries.get_mut(&id).unwrap().model;
                        m.pressed = hit;
                        m.dirty = true;
                        return;
                    }
                    // SAFETY: capture is paired with release/cancel/drop on our own surface.
                    unsafe {
                        entry.surface.take_focus();
                        SetCapture(entry.surface.hwnd());
                        let _ = SetFocus(Some(entry.surface.hwnd()));
                    }
                    self.begin_drag(&id, hit, p.screen);
                }
                Event::Move(p) => {
                    if self.drag.as_ref().is_some_and(|drag| drag.id == id) {
                        self.update_drag_pointer(p.screen);
                        self.motion_frame = true;
                    } else if self.selected.as_ref() == Some(&id) {
                        let entry = self.entries.get_mut(&id).unwrap();
                        let hover = entry.surface.shown().hit_at(p.at).map(|h| h.id)
                            .filter(|&hit| matches!(hit, view::REMOVE | view::MORE));
                        entry.model.dirty |= entry.model.hover != hover;
                        entry.model.hover = hover;
                    }
                }
                Event::Leave | Event::Cancelled | Event::CaptureLost | Event::Deactivated => {
                    let m = &mut self.entries.get_mut(&id).unwrap().model;
                    m.dirty |= m.hover.take().is_some() | m.pressed.take().is_some();
                }
                Event::Release(p, Button::Left) => {
                    if self.drag.as_ref().is_some_and(|drag| drag.id == id) {
                        // The release may arrive before the next timer tick.
                        self.update_drag_pointer(p.screen);
                        self.drag_frame(ui, Stamp::now(), Instant::now());
                        self.drop_drag(ui);
                    } else {
                        let entry = self.entries.get_mut(&id).unwrap();
                        let hit = entry.surface.shown().hit_at(p.at).map(|h| h.id);
                        entry.model.dirty |= entry.model.pressed.is_some();
                        if let Some(hit) = left_button(&mut entry.model.pressed, event, hit, false) {
                            self.edit_action(ui, &id, hit);
                        }
                    }
                }
                Event::Invoke(hit) => self.edit_action(ui, &id, *hit),
                _ => {}
            }
            return;
        }
        if let Event::Key(key) = event
            && self.widget_key(ui, &id, *key)
        {
            return;
        }
        if self.scrollbars(&id, event) {
            return;
        }
        match event {
            Event::Focus(hit) => {
                let m = &mut self.entries.get_mut(&id).unwrap().model;
                m.focus = Some(*hit);
                m.dirty = true;
            }
            // A plugin face's `scroll` panes move locally; the plugin never sees the wheel.
            Event::Wheel(p, delta) if self.entries[&id].model.kind == Widget::Plugin => {
                self.plugin_wheel(&id, p.at, *delta)
            }
            Event::Wheel(_, delta) => self.entries.get_mut(&id).unwrap().model.wheel(*delta, Instant::now()),
            Event::Release(p, Button::Right) => self.open_widget_menu(ui, &id, p.screen),
            Event::Press(p, Button::Left) => {
                let entry = self.entries.get_mut(&id).unwrap();
                if !self.studio_active { entry.surface.take_focus(); }
                let over = entry.surface.shown().hit_at(p.at).map(|h| h.id);
                left_button(&mut entry.model.pressed, event, over, false);
                entry.model.press_at = Some(p.at);
                // A text field's own caret and selection would stay still over a moving face.
                if entry.model.field.is_none() {
                    entry.jiggle = Jiggle::poke(Instant::now());
                }
                // A click focuses nothing (rings are for the keyboard); a field keeps its own.
                entry.model.focus = entry.model.pressed.filter(|&h| h == view::FIELD);
                entry.model.notice = None;
                entry.model.dirty = true;
            }
            Event::Move(p) => {
                let entry = self.entries.get_mut(&id).unwrap();
                let hit = entry.surface.shown().hit_at(p.at);
                let hover = hit.map(|h| h.id);
                let came = !std::mem::replace(&mut entry.under_pointer, true);
                if came && entry.model.kind == Widget::QuickToggles {
                    entry.model.fetch_at = Some(Instant::now());
                }
                if came
                    && entry.model.field.is_none()
                    && let Some(jiggle) = Jiggle::brush(Instant::now())
                {
                    entry.jiggle.get_or_insert(jiggle);
                    entry.model.dirty = true;
                }
                if hover != entry.model.hover {
                    entry.model.hover = hover;
                    entry.model.dirty = true;
                }
            }
            Event::Leave => {
                let entry = self.entries.get_mut(&id).unwrap();
                entry.under_pointer = false;
                let m = &mut entry.model;
                m.dirty |= m.hover.take().is_some() | m.pressed.take().is_some();
            }
            Event::TextChanged => {
                let m = &mut self.entries.get_mut(&id).unwrap().model;
                m.dirty = true;
                if let Some(writing) = &m.writing {
                    writing.dress();
                }
                if m.kind == Widget::Notes
                    && let Some(field) = &m.field
                    && let Ok(text) = field.text()
                    && text != m.note
                {
                    m.note = text;
                    m.save_at = Some(Instant::now() + Duration::from_millis(400));
                }
            }
            Event::TextSubmit => self.submit_field(&id),
            Event::Deactivated | Event::Key(27) => {
                if let Some(entry) = self.entries.get_mut(&id) {
                    // The menu over a text takes the focus for as long as it is open.
                    if matches!(event, Event::Deactivated) && self.widget_menu.as_ref().is_some_and(|menu| menu.is_open()) {
                        return;
                    }
                    // Activation messages can already be queued when a click opens the field.
                    // Only commit a focusout that still describes the current foreground.
                    if matches!(event, Event::Deactivated)
                        // SAFETY: read-only foreground query against our live surface.
                        && unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }
                            == entry.surface.hwnd()
                    {
                        return;
                    }
                    finish_field(entry, &mut self.storage);
                    entry.model.dirty = true;
                }
            }
            Event::DoubleClick(..) => {
                let m = &mut self.entries.get_mut(&id).unwrap().model;
                left_button(&mut m.pressed, event, None, m.kind == Widget::Plugin);
            }
            Event::Release(p, Button::Left) => {
                let entry = self.entries.get_mut(&id).unwrap();
                let over = entry.surface.shown().hit_at(p.at).map(|h| h.id);
                let armed = entry.model.pressed;
                entry.model.dirty |= armed.is_some();
                match left_button(&mut entry.model.pressed, event, over, false) {
                    Some(hit) => self.action(ui, &id, hit),
                    None if over.is_some() => log::info!("widget {id}: release over {over:?} without its press (armed {armed:?}): no action"),
                    None => {}
                }
            }
            Event::Invoke(hit) => {
                self.entries.get_mut(&id).unwrap().model.press_at = None;
                self.action(ui, &id, *hit)
            }
            _ => {}
        }
    }
    fn scroll(&mut self, id: &str, delta: f32) {
        let m = &mut self.entries.get_mut(id).unwrap().model;
        let next = (m.scroll + delta).clamp(0.0, m.scroll_max.get());
        m.glide = None;
        if m.scroll != next {
            m.scroll = next;
            m.dirty = true;
            m.hover = None;
        }
    }
    fn widget_key(&mut self, ui: &mut Ui, id: &str, key: u16) -> bool {
        let entry = &self.entries[id];
        if key == 27 && entry.model.day_open && entry.model.event_draft.is_none() {
            let m = &mut self.entries.get_mut(id).unwrap().model;
            (m.day_open, m.dirty) = (false, true);
            return true;
        }
        if key == 27 && (entry.model.field.is_some() || entry.model.event_draft.is_some()) {
            let entry = self.entries.get_mut(id).unwrap();
            if entry.model.kind == Widget::Launcher
                && let Some(field) = &entry.model.field
                && field.text().is_ok_and(|text| !text.is_empty())
            {
                let _ = field.set_text("");
                entry.model.notice = None;
                entry.model.dirty = true;
                return true;
            }
            // Escape takes back what was typed, except in a note, where it only stops writing.
            if matches!(entry.model.kind, Widget::Todo | Widget::Calendar | Widget::Timer) {
                drop_field(entry);
                entry.model.task_edit = None;
                entry.model.event_draft = None;
                entry.model.notice = None;
            } else {
                finish_field(entry, &mut self.storage);
            }
            return true;
        }
        if entry.model.field_keyboard && key != 9 {
            return false;
        }
        match key {
            // Through the parts of an event, and round again.
            9 if entry.model.event_draft.is_some() => {
                let parts = [view::EVENT_TITLE, view::EVENT_DATE, view::EVENT_TIME];
                let at = entry.model.event_draft.as_ref().map_or(0, |d| d.part as usize);
                self.event_action(id, parts[(at + if shift_down() { 2 } else { 1 }) % 3]);
            }
            9 => {
                if entry.model.kind == Widget::Todo && entry.model.field_keyboard {
                    self.submit_field(id);
                    let entry = self.entries.get_mut(id).unwrap();
                    finish_field(entry, &mut self.storage);
                }
                let entry = self.entries.get_mut(id).unwrap();
                if let Some(field) = &entry.model.field {
                    field.blur();
                    entry.surface.set_text_field(None);
                    entry.model.field_keyboard = false;
                }
                let hits: Vec<_> = entry
                    .surface
                    .shown()
                    .hits
                    .iter()
                    .filter(|h| h.role != Role::Pane)
                    .cloned()
                    .collect();
                entry.model.focus = glaze_ui::focus::step(
                    &hits,
                    entry.model.focus,
                    if shift_down() { -1 } else { 1 },
                );
                if entry.model.focus == Some(view::FIELD)
                    && let Some(field) = &entry.model.field
                {
                    entry.surface.set_text_field(Some(field.clone()));
                    field.focus();
                    entry.model.field_keyboard = true;
                }
                entry.model.dirty = true;
            }
            13 | 32 => {
                let hit = entry.model.focus.or_else(|| {
                    entry
                        .surface
                        .shown()
                        .hits
                        .iter()
                        .find(|h| h.role != Role::Pane)
                        .map(|h| h.id)
                });
                if let Some(hit) = hit {
                    self.action(ui, id, hit);
                }
            }
            113 | 46 if entry.model.kind == Widget::Todo => {
                let index = entry.model.focus.and_then(|hit| {
                    if (view::EDIT_TASK..view::EDIT_TASK + 300).contains(&hit) {
                        Some(hit - view::EDIT_TASK)
                    } else if (view::ITEM..view::ITEM + 300).contains(&hit) {
                        Some(hit - view::ITEM)
                    } else {
                        None
                    }
                });
                if let Some(index) = index {
                    self.action(
                        ui,
                        id,
                        if key == 113 {
                            view::EDIT_TASK
                        } else {
                            view::DELETE_TASK
                        } + index,
                    );
                }
            }
            33 | 34 => {
                let page = entry.model.scroll_page.get() * 0.9;
                self.scroll(id, if key == 33 { -page } else { page });
            }
            36 => self.scroll(id, -f32::MAX),
            35 => self.scroll(id, f32::MAX),
            38 | 40 => self.scroll(id, if key == 38 { -32.0 } else { 32.0 }),
            _ => return false,
        }
        true
    }
    fn action(&mut self, ui: &mut Ui, id: &str, hit: HitId) {
        let now = Stamp::now();
        let entry = self.entries.get_mut(id).unwrap();
        // A length being typed counts for whatever the timer does next.
        if entry.model.kind == Widget::Timer && hit != view::FIELD {
            finish_field(entry, &mut self.storage);
        }
        let m = &mut entry.model;
        m.dirty = true;
        if m.kind == Widget::Plugin {
            self.plugin_action(ui, id, hit);
            return;
        }
        if crate::integrations::widgets::action(m, hit) {
            return;
        }
        match m.kind {
            Widget::Media => {
                let action = match hit {
                    view::PRIMARY => MediaAction::Toggle,
                    view::PREVIOUS => MediaAction::Previous,
                    view::NEXT => MediaAction::Next,
                    _ => return,
                };
                self.media.control(
                    Target {
                        instance: id.into(),
                        id: json!("media"),
                    },
                    action,
                );
            }
            Widget::QuickToggles => {
                let Some((key, _, page)) = view::toggle_at(hit) else { return };
                if let Some((switch, on)) = view::toggles::switch(m, key) {
                    self.switch(id, Some((hit, switches::Change::new(switch, !on))));
                } else if let Some(kind) = view::toggles::flyout(key) {
                    let Some(entry) = self.entries.get(id) else { return };
                    let Some(tile) = entry.surface.shown().hits.iter().find(|h| h.id == hit) else { return };
                    let Some(monitor) = self.monitors.get(entry.monitor) else { return };
                    let (x, y) = entry.surface.origin();
                    crate::flyouts::open(kind, tile.rect.offset(x as f32, y as f32), monitor);
                } else {
                    m.action_hit = Some(hit);
                    m.action_at = Some(Instant::now());
                    self.worker.send(data::Work::Activate {
                        instance: id.into(),
                        generation: m.generation,
                        hit,
                        target: page.into(),
                    });
                }
            }
            Widget::Launcher => {
                if hit == view::PRIMARY {
                    crate::apps::open_studio_widget(id);
                } else if hit == view::FIELD {
                    self.open_field(ui, id, hit, None);
                } else if let Some(target) = hit
                    .checked_sub(view::ITEM)
                    .and_then(|i| m.list("shortcuts").get(i as usize))
                    .and_then(|v| v["target"].as_str())
                {
                    let target = target.to_owned();
                    m.action_hit = Some(hit);
                    m.action_at = Some(Instant::now());
                    self.worker.send(data::Work::Activate {
                        instance: id.into(),
                        generation: m.generation,
                        hit,
                        target,
                    });
                }
            }
            Widget::Calendar => {
                if m.event_draft.is_some() {
                    self.event_action(id, hit);
                    return;
                }
                if hit == view::PRIMARY {
                    self.edit_event(id, None);
                } else if hit == view::DAY_CLOSE {
                    m.day_open = false;
                } else if hit >= view::EDIT_TASK {
                    let index = (hit - view::EDIT_TASK) as usize;
                    if index < m.events.len() {
                        self.edit_event(id, Some(index));
                    }
                } else if hit >= view::DELETE_TASK {
                    let index = (hit - view::DELETE_TASK) as usize;
                    if index < m.events.len() {
                        m.notice = shared::put(m, Some(index), None).err();
                        shared::follow(m, &mut self.storage);
                    }
                } else if hit == view::TODAY {
                    m.selected = now.date;
                    m.month = now.date;
                    m.scroll = 0.0;
                } else if hit == time::PREVIOUS_WEEK || hit == time::NEXT_WEEK {
                    m.selected = m.selected.add_days(if hit == time::PREVIOUS_WEEK { -7 } else { 7 });
                    m.month = m.selected;
                } else if hit == view::PREVIOUS || hit == view::NEXT {
                    let delta = if hit == view::PREVIOUS { -1 } else { 1 };
                    m.month = time::month_start(&glaze_bars::clock::preferences(), m.month, delta);
                    m.selected = m.month;
                } else if (time::WEEK_DAY..time::WEEK_DAY + 7).contains(&hit) {
                    let first = m.selected.add_days(-i64::from(
                        (m.selected.weekday() + 7 - calendar_start(m)) % 7,
                    ));
                    m.selected = first.add_days(i64::from(hit - time::WEEK_DAY));
                    m.month = m.selected;
                } else if hit > view::ITEM && hit <= view::ITEM + 31 {
                    let first = time::month_start(&glaze_bars::clock::preferences(), m.month, 0);
                    m.selected = first.add_days(i64::from(hit - view::ITEM - 1));
                    // Where the events of a day have no room under the month, they get the widget.
                    let key = m.selected.key();
                    m.day_open = !m.day_listed.get()
                        && crate::integrations::calendar::events(m).any(|(_, e)| e["date"].as_str() == Some(key.as_str()));
                }
            }
            Widget::Timer => {
                match hit {
                    view::PRIMARY => {
                        if let Some(end) = m.timer.ends_at.take() {
                            m.timer.remaining = (end - now.ms).max(0);
                        } else {
                            if m.timer.remaining == 0 {
                                m.timer = if m.timer.mode == "custom" {
                                    m.timer.again(&m.placed.settings)
                                } else {
                                    m.timer.enter(&m.placed.settings, m.timer.next_mode(&m.placed.settings))
                                };
                            }
                            m.timer.ends_at = Some(now.ms + m.timer.remaining);
                            m.timer.finished_at = None;
                        }
                    }
                    view::RESET => m.timer = m.timer.again(&m.placed.settings),
                    view::FIELD => return self.open_field(ui, id, hit, None),
                    view::NEXT => {
                        let mode = m.timer.next_mode(&m.placed.settings);
                        m.timer = m.timer.enter(&m.placed.settings, mode);
                    }
                    hit if (view::MODE..view::MODE + 4).contains(&hit) => {
                        let mode =
                            ["focus", "short", "long", "custom"][(hit - view::MODE) as usize];
                        m.timer = m.timer.enter(&m.placed.settings, mode);
                    }
                    _ => {}
                }
                if let Err(e) = m.persist(&mut self.storage) {
                    log::warn!("timer: {e:#}");
                }
                m.schedule(now, Instant::now());
            }
            Widget::Photo if hit == view::PRIMARY && m.photo.current.is_none() => crate::apps::open_studio_widget(id),
            Widget::Photo if hit == view::PRIMARY => self.load_photo(id, true),
            Widget::Countdown if hit == view::PRIMARY => crate::apps::open_studio_widget(id),
            Widget::Notes => {
                if hit == view::FIELD {
                    self.open_field(ui, id, hit, None);
                } else if let Some(index) = hit.checked_sub(view::NOTE_TASK).map(|n| n as usize) {
                    let mut lines: Vec<_> = m.note.lines().map(str::to_owned).collect();
                    if let Some(line) = lines.get_mut(index)
                        && let Some(at) = markdown::task_box(line)
                    {
                        let checked = line.as_bytes()[at] != b' ';
                        line.replace_range(at..at + 1, if checked { " " } else { "x" });
                    }
                    let newline = m.note.ends_with('\n');
                    m.note = lines.join("\n");
                    if newline {
                        m.note.push('\n');
                    }
                    m.save_at = Some(Instant::now());
                }
            }
            Widget::Todo => {
                if hit == view::FIELD || hit == view::ADD_TASK {
                    // Beside the words of the open field, a click changes nothing.
                    if hit == view::ADD_TASK || m.field.is_none() {
                        self.open_field(ui, id, hit, None);
                    }
                } else if hit >= view::EDIT_TASK {
                    let index = (hit - view::EDIT_TASK) as usize;
                    if index < m.tasks.len() {
                        self.open_field(ui, id, hit, Some(index));
                    }
                } else if hit >= view::DELETE_TASK {
                    let i = (hit - view::DELETE_TASK) as usize;
                    if i < m.tasks.len() {
                        m.tasks.remove(i);
                        m.remove_counted(i);
                        m.task_edit = m.task_edit.map(|at| if at > i { at - 1 } else { at });
                        m.save_at = Some(Instant::now());
                    }
                } else if let Some(index) = hit
                    .checked_sub(view::ITEM)
                    .map(|i| i as usize)
                    .filter(|&i| i < m.tasks.len())
                {
                    let task = &mut m.tasks[index];
                    task.done = !task.done;
                    let done = task.done;
                    let day = if done {
                        let day = now.date.key();
                        m.counted.insert(index, day.clone());
                        Some(day)
                    } else {
                        m.counted.remove(&index)
                    };
                    m.save_at = Some(Instant::now());
                    if let Some(day) = day {
                        self.record_activity("todo", &day, if done { 1 } else { -1 });
                    }
                }
            }
            Widget::Rss => {
                if let Some(url) = hit
                    .checked_sub(view::ITEM)
                    .and_then(|i| m.data["items"].get(i as usize))
                    .and_then(|v| v["link"].as_str())
                    .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                {
                    self.worker.send(data::Work::Launch(url.into()));
                }
            }
            Widget::Crypto => {
                if let Some(coin) = hit
                    .checked_sub(view::ITEM)
                    .and_then(|i| m.data["coins"].get(i as usize))
                    .and_then(|v| v["id"].as_str())
                {
                    self.worker.send(data::Work::Launch(format!(
                        "https://www.coingecko.com/en/coins/{}",
                        glaze_plugin_weather::http::encode(coin)
                    )));
                }
            }
            Widget::Weather if hit == view::RETRY => {
                m.fetch_at = Some(Instant::now());
                m.error = None;
            }
            Widget::Weather if hit == view::PRIVACY => self
                .worker
                .send(data::Work::Launch("ms-settings:privacy-location".into())),
            Widget::Weather if hit == view::PRIMARY => {
                let location = m.data["current"]["location"]["name"]
                    .as_str()
                    .unwrap_or("weather");
                self.worker.send(data::Work::Launch(format!(
                    "https://www.msn.com/en-us/weather/forecast/in-{}",
                    glaze_plugin_weather::http::encode(location)
                )));
            }
            Widget::Quote if hit == view::PRIMARY => {
                m.quote_offset = m.quote_offset.wrapping_add(1)
            }
            _ => {}
        }
        let _ = ui;
    }
    /// Opens the text of `hit` to type in: a note, a task (`index`) or a new one, a timer's length,
    /// or a search. The caret goes where the click was.
    fn open_field(&mut self, ui: &mut Ui, id: &str, hit: HitId, index: Option<usize>) {
        // The panel owns text input during desktop picking; ordinary widget buttons still run.
        if self.studio_active { return; }
        let entry = self.entries.get_mut(id).unwrap();
        let clicked = entry.model.press_at.take()
            .and_then(|at| model::place(&entry.model.places.borrow(), hit, at, &mut ui.text));
        // Ending the edit before this one can take its task away or put a new one on top.
        let before = (entry.model.task_edit, entry.model.tasks.len());
        self.finish_fields();
        let entry = self.entries.get_mut(id).unwrap();
        let editing = entry.model.kind == Widget::Todo && index.is_some();
        let index = index.and_then(|at| task_after(at, before, &entry.model));
        if editing && index.is_none() {
            return;
        }
        let Some(field) = new_field(entry, editing || entry.model.kind == Widget::Notes) else { return };
        if editing {
            field.wrap_line();
        }
        let scale = entry.dpi_scale * entry.tokens.scale;
        let m = &mut entry.model;
        m.task_edit = index;
        let opened = match m.kind {
            Widget::Notes => {
                let caret = clicked.unwrap_or(m.note.len());
                let down = m.scroll.min(m.scroll_max.get()) * scale;
                writing::Writing::begin(&field, &m.note, caret, down).map(|writing| m.writing = Some(writing))
            }
            Widget::Todo if let Some(index) = index => {
                let text = m.tasks[index].text.as_str();
                field.set_text(text).map(|()| writing::put_caret(&field, clicked.unwrap_or(text.len())))
            }
            // A new length is typed over the old one.
            Widget::Timer => field.set_text(&view::timer_text(&m.timer, time::epoch_ms())).map(|()| field.select_all()),
            _ => field.set_text(""),
        };
        match opened {
            Ok(()) => show_field(entry, field),
            Err(e) => log::error!("text field: {e:#}"),
        }
    }
    /// Starts writing an event on the chosen day, or an existing one again.
    fn edit_event(&mut self, id: &str, index: Option<usize>) {
        if self.studio_active { return; }
        self.finish_fields();
        let entry = self.entries.get_mut(id).unwrap();
        let m = &mut entry.model;
        m.task_edit = index;
        m.event_draft = Some(model::EventDraft::new(index.and_then(|i| m.events.get(i)), m.selected));
        self.event_action(id, view::EVENT_TITLE);
    }
    fn submit_field(&mut self, id: &str) {
        let entry = self.entries.get_mut(id).unwrap();
        let m = &mut entry.model;
        let Some(field) = m.field.clone() else {
            return;
        };
        let Ok(text) = field.text() else {
            return;
        };
        if m.kind == Widget::Plugin {
            self.submit_plugin_field(id, text);
            return;
        }
        if m.kind == Widget::Calendar {
            self.event_action(id, view::PRIMARY);
            return;
        }
        if m.kind == Widget::Timer {
            let Some(length) = time::parse_length(&text) else {
                m.notice = Some("Try 25, 1:30 or 90s".into());
                m.dirty = true;
                return;
            };
            m.timer = m.timer.set(length);
            m.notice = None;
            m.schedule(Stamp::now(), Instant::now());
            if let Err(e) = m.persist(&mut self.storage) {
                log::warn!("timer: {e:#}");
            }
            drop_field(entry);
            // Whole minutes are also what Custom starts at from now on.
            if length % 60_000 == 0 {
                self.set_option(id, "customMinutes".into(), json!(length / 60_000));
            }
            return;
        }
        if m.kind == Widget::Todo {
            let edited = m.task_edit.is_some();
            write_task(m, &text);
            m.save_at = Some(Instant::now());
            m.dirty = true;
            // After a new task comes the next one; an edited one is done.
            if edited {
                return drop_field(entry);
            }
            let _ = field.set_text("");
        } else if m.kind == Widget::Launcher {
            if let Some(url) = search_url(&text, &m.placed.settings) {
                self.worker.send(data::Work::Launch(url));
                let _ = field.set_text("");
                m.notice = None;
            } else if !text.trim().is_empty() {
                m.notice = Some("Set a valid HTTP(S) search URL containing {q} in Studio.".into());
            }
            m.dirty = true;
        }
    }
    fn event_action(&mut self, id: &str, hit: HitId) {
        let today = Stamp::now().date;
        let entry = self.entries.get_mut(id).unwrap();
        let m = &mut entry.model;
        m.dirty = true;
        if hit == view::CANCEL {
            m.event_draft = None;
            m.task_edit = None;
            m.notice = None;
            return drop_field(entry);
        }
        if hit == view::EVENT_DELETE {
            m.event_draft = None;
            m.notice = match m.task_edit.take().filter(|i| *i < m.events.len()) {
                Some(index) => shared::put(m, Some(index), None).err(),
                None => None,
            };
            shared::follow(m, &mut self.storage);
            return drop_field(entry);
        }
        let Some(draft) = &mut m.event_draft else {
            return;
        };
        // What was typed counts, whatever was pressed after it.
        if let Some(Ok(text)) = m.field.as_ref().map(|field| field.text())
            && let Err(error) = draft.capture(&text, today)
        {
            m.notice = Some(error);
            return;
        }
        m.notice = None;
        match hit {
            view::PRIMARY => match draft.event() {
                Ok(event) => {
                    let date = draft.date;
                    if let Err(error) = shared::put(m, m.task_edit, Some(&event)) {
                        m.notice = Some(error);
                        return;
                    }
                    (m.selected, m.month) = (date, date);
                    (m.task_edit, m.event_draft) = (None, None);
                    shared::follow(m, &mut self.storage);
                    return drop_field(entry);
                }
                Err(error) => {
                    m.notice = Some(error);
                    draft.part = model::EventPart::Title;
                }
            },
            view::EVENT_DAY_BACK | view::EVENT_DAY_ON => {
                draft.date = draft.date.add_days(if hit == view::EVENT_DAY_ON { 1 } else { -1 });
            }
            view::EVENT_EARLIER | view::EVENT_LATER => draft.step_time(hit == view::EVENT_LATER),
            view::EVENT_TITLE => draft.part = model::EventPart::Title,
            view::EVENT_DATE => draft.part = model::EventPart::Date,
            view::EVENT_TIME => draft.part = model::EventPart::Time,
            hit if (view::EVENT_COLOR..view::EVENT_COLOR + 6).contains(&hit) => {
                draft.color = (hit - view::EVENT_COLOR) as usize;
            }
            _ => return,
        }
        // The part goes on in the same field, or in a new one once the focus was elsewhere.
        let (part, text) = (draft.part, draft.shown(draft.part));
        let Some(field) = entry.model.field.clone().or_else(|| new_field(entry, false)) else { return };
        let _ = field.set_text(&text);
        match part {
            model::EventPart::Title => writing::put_caret(&field, text.len()),
            _ => field.select_all(),
        }
        show_field(entry, field);
    }
    fn finish_fields(&mut self) {
        for entry in self.entries.values_mut() {
            finish_field(entry, &mut self.storage);
        }
    }

    fn set_editing(&mut self, ui: &mut Ui, on: bool) {
        if on && (self.held || !self.holds.reasons().is_empty()) {
            // Held widgets do not redraw, so arranging waits; say so on each visible one.
            for entry in self.entries.values_mut().filter(|e| e.model.visible) {
                entry.model.notice = Some(HELD_NOTICE.into());
                entry.model.dirty = true;
                entry.painted = false;
            }
            return;
        }
        if on == self.editing {
            return;
        }
        self.finish_fields();
        self.cancel_drag();
        self.editing = on;
        self.grids.clear();
        self.palette = None;
        self.picker = None;
        if let Some(menu) = &mut self.widget_menu {
            menu.close();
        }
        if !on {
            self.end_edit_session();
        }
        self.history.clear();
        self.redo.clear();
        self.edit_status = None;
        for entry in self.entries.values_mut() {
            entry.model.dirty = true;
            entry.model.pressed = None;
            entry.model.hover = None;
            entry.model.option_feedback = None;
            if entry.model.notice.as_deref() == Some(HELD_NOTICE) {
                entry.model.notice = None;
            }
        }
        self.reconcile_needed = true;
        self.poll(ui);
    }
    /// Ends an edit session: the selection goes, and instances it removed for good lose their
    /// data now that undo can no longer bring them back.
    fn end_edit_session(&mut self) {
        self.selected = None;
        self.history.clear();
        self.redo.clear();
        let gone: Vec<_> = std::mem::take(&mut self.doomed)
            .into_iter()
            .filter(|id| self.layout.get(id).is_none())
            .collect();
        if let Ok(root) = files::user("widget-data") {
            for id in gone {
                glaze_widgets::pick::remove_instance(&root, &id);
                let _ = self.storage.remove(&id);
            }
        }
    }
    /// Selects widget `id` (None: nothing). Only the selected widget shows its controls.
    fn select(&mut self, id: Option<String>) {
        if self.selected == id {
            return;
        }
        for (key, entry) in &mut self.entries {
            let on = self.editing && id.as_deref() == Some(key.as_str());
            if entry.model.edit_selected != on {
                entry.model.edit_selected = on;
                entry.model.dirty = true;
            }
        }
        self.selected = id;
        self.pill_dirty = true;
    }
    /// Edit mode's keyboard, wherever focus sits (the pill, a widget or a grid): Tab selects the
    /// next widget, arrows move it, Shift+arrows resize it, Delete removes it, Ctrl+D duplicates,
    /// Ctrl+Z / Ctrl+Y undo and redo, Enter or the menu key opens its menu (with nothing
    /// selected, Enter adds a widget), and Escape deselects, then leaves edit mode.
    fn edit_keys(&mut self, ui: &mut Ui, key: u16) {
        let ctrl = ctrl_down();
        let selected = self.selected.clone().filter(|id| self.entries.contains_key(id));
        self.edit_status = None;
        self.pill_dirty = true;
        match (key, selected) {
            (27, Some(_)) => self.select(None),
            (27, None) => self.set_editing(ui, false),
            (9, current) => {
                let next = edit::step_selection(&self.tab_order(), current.as_deref(), if shift_down() { -1 } else { 1 });
                self.select(next);
            }
            (90, _) if ctrl => self.undo(shift_down()),
            (89, _) if ctrl => self.undo(true),
            (68, Some(id)) if ctrl => self.duplicate(ui, &id),
            (37..=40, Some(id)) => self.edit_key(&id, key),
            (46 | 8, Some(id)) => self.remove_widget(ui, &id),
            (13 | 93 | 121, Some(id)) if key != 121 || shift_down() => {
                let entry = &self.entries[&id];
                let (x, y) = entry.surface.origin();
                let at = (x + entry.rect.width().round() as i32, y);
                self.open_widget_menu(ui, &id, at);
            }
            (13, None) => {
                let monitor = self.palette.as_ref().map_or(0, |p| p.monitor);
                self.open_picker(ui, monitor, None, self.pill_anchor());
            }
            _ => {}
        }
    }
    /// Widgets in Tab order: by display, then reading order.
    fn tab_order(&self) -> Vec<String> {
        let mut order: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, e)| e.model.visible)
            .map(|(id, e)| ((e.monitor, e.model.placed.cell[1], e.model.placed.cell[0]), id.clone()))
            .collect();
        order.sort();
        order.into_iter().map(|(_, id)| id).collect()
    }
    /// Where the picker opens from the pill: under it.
    fn pill_anchor(&self) -> Option<(i32, i32)> {
        self.palette.as_ref().map(|p| {
            let (x, y) = p.surface.origin();
            let shown = p.surface.shown();
            let w = shown.hits.iter().map(|h| h.rect.right).fold(0.0, f32::max);
            let h = shown.ops.iter().find_map(|op| match op { glaze_ui::Op::Fill { rect, .. } => Some(rect.bottom), _ => None }).unwrap_or(0.0);
            (x + (w / 2.0).round() as i32, y + h.round() as i32)
        })
    }
    /// Commits `next` as one undoable edit. False when it could not be saved.
    fn commit_edit(&mut self, next: Layout) -> bool {
        if !self.editing {
            return self.commit_layout(next);
        }
        let before = self.layout.clone();
        if !self.commit_layout(next) {
            return false;
        }
        if self.layout != before {
            self.history.push(before);
            if self.history.len() > 100 {
                self.history.remove(0);
            }
            self.redo.clear();
            self.pill_dirty = true;
        }
        true
    }
    /// Steps back through this session's edits (`redo`: forward again), animating what moved.
    fn undo(&mut self, redo: bool) {
        let Some(target) = (if redo { self.redo.pop() } else { self.history.pop() }) else { return };
        let current = self.layout.clone();
        if !self.commit_layout(target.clone()) {
            // Not saved: keep the step, so nothing is lost.
            if redo { self.redo.push(target) } else { self.history.push(target) }
            return;
        }
        if redo { self.history.push(current.clone()) } else { self.redo.push(current.clone()) }
        // Instances this step takes away keep their data until the session ends.
        for instance in &current.instances {
            if self.layout.get(&instance.instance).is_none() {
                if let Some(entry) = self.entries.get_mut(&instance.instance) {
                    finish_field(entry, &mut self.storage);
                }
                self.doomed.insert(instance.instance.clone());
            }
        }
        if self.selected.as_deref().is_some_and(|id| self.layout.get(id).is_none()) {
            self.select(None);
        }
        self.settle_to_layout();
        self.edit_status = Some((if redo { "Redone" } else { "Undone" }.into(), edit::Tone::Notice));
        self.pill_dirty = true;
        self.reconcile_needed = true;
    }
    /// An unused id for a new `widget` instance that this session has not used either (a removed
    /// instance's data waits for the session's end under its id, and Studio may leave removed
    /// instance data on disk for its own undo stack).
    fn fresh_id(&self, widget: &str) -> String {
        let root = files::user("widget-data").ok();
        self.layout.new_id_avoiding(widget, |id| {
            self.doomed.contains(id)
                || self.history.iter().chain(&self.redo).any(|l| l.get(id).is_some())
                || root
                    .as_ref()
                    .is_some_and(|dir| dir.join(id).exists() || dir.join(format!("{id}.json")).exists())
        })
    }
    /// The widget's name as its menu and the pill say it.
    fn widget_name(&self, id: &str) -> String {
        self.layout
            .get(id)
            .and_then(|i| self.registry.get(&i.widget))
            .map_or_else(|| "Widget".into(), |w| w.manifest.name.clone())
    }
    /// Edit mode's surfaces: a grid on each monitor (it takes right-clicks on empty desktop,
    /// widgets stay above it) and the pill on the primary one.
    fn make_edit_surfaces(&mut self, ui: &mut Ui) -> Result<()> {
        if !self.edit_geometry_dirty
            && self.palette.is_some()
            && self.grids.len() == self.monitors.len()
        {
            self.repaint_palette(ui);
            return Ok(());
        }
        self.grids.clear();
        self.costs.edit_rebuilds += 1;
        self.palette = None;
        self.picker = None;
        self.ghost = None;
        let Some(host) = self.host else {
            return Ok(());
        };
        let grids = self.grids_for(&self.layout, &self.bars);
        for (index, monitor) in self.monitors.iter().enumerate() {
            let mut surface = Surface::new(
                Kind::DesktopChild {
                    parent: host.icons_parent(),
                },
                "Widget grid",
                Role::Pane,
            )?;
            let bounds = usable_screen(monitor, &self.bars);
            let origin = (bounds.left.round() as i32, bounds.top.round() as i32);
            // Whole device pixels from the rounded origin to the area's far edge: the grid
            // reaches the bottom and right edges exactly.
            let size = (
                (bounds.right.round() as i32 - origin.0).max(1) as u32,
                (bounds.bottom.round() as i32 - origin.1).max(1) as u32,
            );
            let scale = monitor.dpi as f32 / 96.0;
            let mut grid = grids[index];
            grid.origin[0] -= f64::from(origin.0 - monitor.rect.x) / f64::from(scale);
            grid.origin[1] -= f64::from(origin.1 - monitor.rect.y) / f64::from(scale);
            let theme = edit::chrome_look(&self.desktop_look, &ui.text);
            surface.present(ui, origin, size, edit::grid_view(&theme, &grid, size, scale))?;
            surface.show();
            surface.keep_above_desktop()?;
            self.grids.push(EditSurface {
                surface,
                monitor: index,
                hot: Default::default(),
            });
        }
        self.restore_edit_order();
        if let Some((index, monitor)) = self.monitors.iter().enumerate().find(|(_, m)| m.primary) {
            let scale = monitor.dpi as f32 / 96.0 * self.desktop_look.text.size.unwrap_or(1.0);
            let (status, tone) = self.pill_status();
            let state = edit::PillState { can_undo: !self.history.is_empty(), can_redo: !self.redo.is_empty(), status: &status, tone };
            let (list, size) =
                edit::pill(&edit::chrome_look(&self.desktop_look, &ui.text), scale, &Default::default(), &mut ui.text, self.desktop_look.shape.corners, &state);
            let widgets: Vec<_> = self
                .entries
                .values()
                .filter(|e| e.monitor == index && e.model.visible)
                .map(|e| e.rect)
                .collect();
            let bounds = usable_screen(monitor, &self.bars);
            let origin = edit::pill_origin(bounds, size, scale, &widgets);
            let mut surface = Surface::new(
                Kind::DesktopChild {
                    parent: host.icons_parent(),
                },
                "Edit widgets",
                Role::Toolbar,
            )?;
            surface.present(ui, origin, size, list)?;
            surface.show();
            surface.raise_in_desktop_band()?;
            // The keyboard comes here, so Escape leaves edit mode at once.
            surface.take_focus();
            self.palette = Some(EditSurface {
                surface,
                monitor: index,
                hot: Default::default(),
            });
        }
        self.edit_geometry_dirty = false;
        Ok(())
    }
    /// Band membership alone doesn't order two members. The full-screen grid
    /// accepts input, so every editable widget (including overlays) goes above
    /// it, with the toolbar last. Only run on a band repair.
    fn restore_edit_order(&self) {
        for entry in self.entries.values().filter(|e| e.model.visible && !e.topmost) {
            let _ = entry.surface.raise_in_desktop_band();
        }
        if let Some(palette) = &self.palette {
            palette.surface.show();
            let _ = palette.surface.raise_in_desktop_band();
        }
    }
    /// Draws the pill again with its hover and press state (only what changed reaches the
    /// screen).
    fn repaint_palette(&mut self, ui: &mut Ui) {
        let (status, tone) = self.pill_status();
        let state = edit::PillState { can_undo: !self.history.is_empty(), can_redo: !self.redo.is_empty(), status: &status, tone };
        let Some(palette) = &mut self.palette else {
            return;
        };
        let Some(monitor) = self.monitors.get(palette.monitor) else {
            return;
        };
        let scale = monitor.dpi as f32 / 96.0 * self.desktop_look.text.size.unwrap_or(1.0);
        let (list, size) = edit::pill(
            &edit::chrome_look(&self.desktop_look, &ui.text),
            scale,
            &palette.hot,
            &mut ui.text,
            self.desktop_look.shape.corners,
            &state,
        );
        // The widget that was just added or moved can occupy the old
        // position. Choose the clear edge using the final layout.
        let widgets: Vec<_> = self.entries.iter()
            .filter(|(_, e)| e.monitor == palette.monitor && e.model.visible)
            .map(|(id, e)| self.settling.get(id).map_or(e.rect, |motion| motion.to))
            .collect();
        let origin = edit::pill_origin(usable_screen(monitor, &self.bars), size, scale, &widgets);
        if let Err(e) = palette.surface.present(ui, origin, size, list) {
            log::warn!("widget pill: drawing: {e:#}");
        }
    }
    /// The pill's status line: what blocks arranging, the last outcome, else a hint for the
    /// mouse and keyboard.
    fn pill_status(&self) -> (String, edit::Tone) {
        if let Some(error) = &self.layout_error {
            return (error.clone(), edit::Tone::Problem);
        }
        if let Some((text, tone)) = &self.edit_status {
            return (text.clone(), *tone);
        }
        if let Some(bad) = self.skipped.first() {
            let more = match self.skipped.len() {
                1 => String::new(),
                n => format!(" and {} more", n - 1),
            };
            return (
                format!("widgets.json: skipped \u{201c}{bad}\u{201d}{more}. Ids use only a–z, 0–9 and -; fix the file to bring it back."),
                edit::Tone::Problem,
            );
        }
        let hint = if self.selected.is_some() {
            "Arrows move it · Shift+arrows resize · Delete removes · Enter for options"
        } else {
            "Drag to move · Right-click a widget for options · Tab selects"
        };
        (hint.into(), edit::Tone::Hint)
    }
    /// The grid cell under a screen point on `monitor`, if any.
    fn cell_at(&self, monitor: usize, point: (i32, i32)) -> Option<[u32; 2]> {
        let screen = self.monitors.get(monitor)?;
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let scale = f64::from(screen.dpi) / 96.0;
        let at = [
            f64::from(point.0 - screen.rect.x) / scale,
            f64::from(point.1 - screen.rect.y) / scale,
        ];
        let cell = [0, 1].map(|i| ((at[i] - grid.origin[i]) / (grid.cell[i] + grid.gap)).floor());
        (cell[0] >= 0.0
            && cell[1] >= 0.0
            && (cell[0] as u32) < grid.cols
            && (cell[1] as u32) < grid.rows)
            .then(|| [cell[0] as u32, cell[1] as u32])
    }
    /// Opens the picker on `monitor` near `anchor` (a screen point); a pick lands at `at` when
    /// that is free, else in the first free spot.
    fn open_picker(
        &mut self,
        ui: &mut Ui,
        monitor: usize,
        at: Option<[u32; 2]>,
        anchor: Option<(i32, i32)>,
    ) {
        self.registry = registry::builtins();
        if self.layout_error.is_some() {
            return;
        }
        let (Some(host), Some(screen)) = (self.host, self.monitors.get(monitor)) else {
            return;
        };
        let theme = edit::chrome_look(&self.desktop_look, &ui.text);
        let area = usable_screen(screen, &self.bars);
        let s = edit::picker_scale(area, screen.dpi as f32 / 96.0 * self.desktop_look.text.size.unwrap_or(1.0));
        let size = edit::picker_size(s);
        let bounds = area.inflate(-8.0 * s);
        let (x, y) = anchor.unwrap_or((
            (bounds.left + bounds.width() / 2.0) as i32,
            bounds.top as i32,
        ));
        // From the pill: centred under it. From a right-click: its corner at the pointer.
        let rect = edit::clamp_rect(
            Rect::new(
                x as f32 - if at.is_some() { 0.0 } else { size.0 as f32 / 2.0 },
                y as f32 + if at.is_some() { 0.0 } else { 8.0 * s },
                size.0 as f32,
                size.1 as f32,
            ),
            bounds,
        );
        let mut choices: Vec<_> = self
            .registry
            .widgets
            .iter()
            .map(|(id, installed)| {
                let m = &installed.manifest;
                edit::Choice {
                    id: id.clone(),
                    name: m.name.clone(),
                    category: m.category.clone().unwrap_or_else(|| "Other".into()),
                    description: m.description.clone().unwrap_or_default(),
                    size: m.size.default,
                }
            })
            .collect();
        edit::sort_choices(&mut choices);
        let surface = match Surface::new(
            Kind::DesktopChild {
                parent: host.icons_parent(),
            },
            "Add widget",
            Role::Dialog,
        ) {
            Ok(surface) => surface,
            Err(e) => return log::warn!("widget picker: {e:#}"),
        };
        let field = TextField::new(
            surface.hwnd(),
            Rect::new(0.0, 0.0, 10.0, 10.0),
            false,
            theme.font.style(glaze_ui::TextRole::Body, s).size,
            theme.color.label,
        )
        .inspect_err(|e| log::warn!("widget picker search: {e:#}"))
        .ok();
        surface.set_text_field(field.clone());
        self.picker = Some(Picker {
            surface,
            monitor,
            at,
            hot: Default::default(),
            scroll: glaze_ui::Scroll::new(&theme.motion),
            gliding: false,
            reveal_selection: false,
            field,
            query: String::new(),
            selected: 0,
            notice: None,
            choices,
        });
        self.repaint_picker(ui, Some((rect.left.round() as i32, rect.top.round() as i32)));
        if let Some(picker) = &self.picker {
            // Show opens the frost immediately below this HWND. Raise the
            // hidden client first so the frost ends up above the widgets too.
            let _ = picker.surface.raise_in_desktop_band();
            picker.surface.show();
            picker.surface.take_focus();
            if let Some(field) = &picker.field {
                field.focus();
            }
        }
    }
    /// The selected choice drawn at its default size, small enough for the preview pane.
    fn picker_preview(
        &mut self,
        ui: &mut Ui,
        widget: &str,
        s: f32,
    ) -> Option<(glaze_ui::DisplayList, f32, f32)> {
        let manifest = &self.registry.get(widget)?.manifest;
        // Nominal fine cells: 44 DIPs and an 8 DIP gap (half a 96 DIP icon cell).
        let grid = Grid {
            origin: [0.0; 2],
            cell: [44.0; 2],
            gap: 8.0,
            cols: 64,
            rows: 64,
        };
        let instance = layout::Instance {
            instance: "picker-preview".into(),
            widget: widget.into(),
            monitor: String::new(),
            cell: [0, 0],
            size: manifest.size.default,
            settings: Default::default(),
            appearance: Default::default(),
        };
        let base = self.layout.appearance.over(&look::base(&self.skin));
        let mut global = crate::look::settings::appearance(&self.desktop_look, glass::Family::Widgets, &base, base.surface == Some(glaze_theme::Surface::None), &glaze_bars::accent::read());
        if let Some(font) = global.font.as_mut() { *font = crate::look::settings::font(font, |f| ui.text.has_family(f)); }
        let appearance = look::resolve(&instance.appearance, &Default::default(), &global, self.accent);
        let placed = layout::place(&instance, manifest, &grid, &appearance);
        let span = grid.rect(placed.cell, placed.size);
        let mut model = Model::new(placed, &mut self.storage, Stamp::now()).ok()?;
        model.corner_override = self.desktop_look.shape.corners;
        model.edge_override = self.desktop_look.shape.edge;
        model.visible = true;
        let mut tokens = tokens(&model.placed.appearance);
        tokens.icon_set = crate::look::settings::icons(&self.desktop_look, &ui.text);
        // Keep the preview clear of the heading and the Add button.
        let k = (270.0 / span.width as f32)
            .min(170.0 / span.height as f32)
            .min(1.0)
            * s;
        let (w, h) = (
            (span.width as f32 * k).round(),
            (span.height as f32 * k).round(),
        );
        let content = view::view(
            &model,
            &tokens,
            view::Frame {
                size: (w as u32, h as u32),
                scale: k,
                now: Stamp::now(),
                instant: Instant::now(),
                editing: false,
            },
            &mut ui.text,
        );
        // The widget's plate stands in for its glass.
        let radius = view::plate_radius(&model, Rect::new(0.0, 0.0, w, h), k);
        let mut list = glaze_ui::DisplayList::default();
        list.ops.push(glaze_ui::Op::Fill {
            rect: Rect::new(0.0, 0.0, w, h),
            radius,
            color: edit::chrome_look(&self.desktop_look, &ui.text).color.elevated,
        });
        list.ops.extend(content.ops);
        Some((list, w, h))
    }
    fn repaint_picker(&mut self, ui: &mut Ui, origin: Option<(i32, i32)>) {
        let Some(picker) = &self.picker else { return };
        let Some(screen) = self.monitors.get(picker.monitor) else {
            return;
        };
        let s = edit::picker_scale(
            usable_screen(screen, &self.bars),
            screen.dpi as f32 / 96.0 * self.desktop_look.text.size.unwrap_or(1.0),
        );
        let selected = edit::filter(&picker.choices, &picker.query)
            .get(picker.selected)
            .map(|c| c.id.clone());
        let preview = selected.and_then(|id| self.picker_preview(ui, &id, s));
        let Some(picker) = &mut self.picker else { return };
        let mut theme = edit::chrome_look(&self.desktop_look, &ui.text);
        let size = edit::picker_size(s);
        // Desktop plates sample wallpaper, but the gallery also covers other
        // widgets. Use the popup backdrop and keep a legible fill even on its
        // first frame, or a solid surface when the style has no glass.
        let glass = theme.glass.filter(|_| picker.surface.glass_available()).map(|material| {
            let mut material = material.tuned(glaze_ui::theme::active(), &self.knobs);
            material.blur *= s;
            glaze_ui::Glass {
                body: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
                radius: (theme.radius.surface * s).round(),
                material,
            }
        });
        theme.color.surface = theme.color.surface.with_alpha(if glass.is_some() { 0.76 } else { 1.0 });
        picker.surface.set_glass(glass);
        let shown = edit::filter(&picker.choices, &picker.query);
        let list = edit::picker(
            &theme,
            s,
            &picker.hot,
            &mut ui.text,
            &shown,
            edit::PickerState {
                query: &picker.query,
                field: picker.field.as_ref(),
                selected: picker.selected,
                scroll: &mut picker.scroll,
                reveal_selection: std::mem::take(&mut picker.reveal_selection),
                now: Instant::now(),
                notice: picker.notice.as_deref(),
                preview,
            },
        );
        let origin = origin.unwrap_or_else(|| picker.surface.origin());
        if let Err(e) = picker
            .surface
            .present(ui, origin, size, list)
        {
            log::warn!("widget picker: drawing: {e:#}");
        }
    }
    fn picker_event(&mut self, ui: &mut Ui, event: &Event) {
        let Some(picker) = &mut self.picker else { return };
        let count = edit::filter(&picker.choices, &picker.query).len();
        let bar = picker.scroll.pointer(event, Instant::now());
        if bar == glaze_ui::Touch::Taken {
            picker.gliding = true;
            return self.repaint_picker(ui, None);
        }
        let mut redraw = bar == glaze_ui::Touch::Seen;
        match event {
            Event::Key(27) => {
                self.dismiss_picker();
                return;
            }
            // Up and Down move the selection; Enter adds it.
            Event::Key(key @ (38 | 40)) if count > 0 => {
                picker.selected = if *key == 38 {
                    picker.selected.saturating_sub(1)
                } else {
                    (picker.selected + 1).min(count - 1)
                };
                picker.notice = None;
                picker.hot.hover = None;
                picker.reveal_selection = true;
                return self.repaint_picker(ui, None);
            }
            Event::Key(13) | Event::TextSubmit => return self.pick(ui, None),
            Event::TextChanged => {
                if let Some(query) = picker.field.as_ref().and_then(|f| f.text().ok())
                    && query != picker.query
                {
                    picker.query = query;
                    picker.selected = 0;
                    picker.hot = Default::default();
                    picker.notice = None;
                    picker.scroll.reset();
                }
                redraw = true;
            }
            Event::Wheel(_, delta) => {
                picker.hot.hover = None;
                let s = self
                    .monitors
                    .get(picker.monitor)
                    .map_or(1.0, |m| m.dpi as f32 / 96.0);
                redraw = picker.scroll.wheel(*delta, s, Instant::now());
                picker.gliding = redraw;
            }
            Event::Deactivated => {
                // The search field lives in this window, so typing never deactivates it.
                // SAFETY: a read-only foreground query.
                let foreground =
                    unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
                if foreground != picker.surface.hwnd() {
                    self.picker = None;
                }
                return;
            }
            _ => {}
        }
        let response = picker.hot.handle(picker.surface.shown(), event);
        if matches!(event, Event::Move(_) | Event::Press(..))
            && let Some(row) = picker.hot.hover.and_then(|h| h.checked_sub(edit::PICK_ROW))
            && (row as usize) < count
            && row as usize != picker.selected
        {
            picker.selected = row as usize;
            picker.notice = None;
            redraw = true;
        }
        match response {
            glaze_ui::interact::Response::Activate(edit::PICK_CLOSE) => return self.dismiss_picker(),
            glaze_ui::interact::Response::Activate(edit::PICK_ADD) => {
                return self.pick(ui, None);
            }
            glaze_ui::interact::Response::Activate(hit) if hit >= edit::PICK_ROW => {
                return self.pick(ui, Some((hit - edit::PICK_ROW) as usize));
            }
            glaze_ui::interact::Response::Unchanged => {}
            _ => redraw = true,
        }
        if redraw {
            self.repaint_picker(ui, None);
        }
    }
    fn dismiss_picker(&mut self) {
        // Drop the focused search field before returning keyboard input.
        self.picker = None;
        if let Some(palette) = &self.palette {
            let _ = palette.surface.raise_in_desktop_band();
        }
        if let Some(entry) = self.selected.as_ref().and_then(|id| self.entries.get(id)) {
            entry.surface.take_focus();
        } else if let Some(palette) = &self.palette {
            palette.surface.take_focus();
        }
    }
    /// Adds the picker's selection (or row `index`) and closes it; a refusal stays open with
    /// its reason.
    fn pick(&mut self, ui: &mut Ui, index: Option<usize>) {
        let Some(picker) = &self.picker else { return };
        let shown = edit::filter(&picker.choices, &picker.query);
        let Some(choice) = shown.get(index.unwrap_or(picker.selected)) else {
            return;
        };
        let (id, monitor, at) = (choice.id.clone(), picker.monitor, picker.at);
        match self.add(ui, &id, monitor, at) {
            Ok(()) => self.dismiss_picker(),
            Err(reason) => {
                if let Some(picker) = &mut self.picker {
                    picker.notice = Some(reason.into());
                    picker.selected = index.unwrap_or(picker.selected);
                }
                self.repaint_picker(ui, None);
            }
        }
    }
    /// The selected widget's chips: remove, and "…" (its menu, under the chip).
    fn edit_action(&mut self, ui: &mut Ui, id: &str, hit: HitId) {
        if hit == view::REMOVE {
            self.remove_widget(ui, id);
        } else if hit == view::MORE
            && let Some(entry) = self.entries.get(id)
            && let Some(chip) = entry.surface.shown().hits.iter().find(|h| h.id == view::MORE)
        {
            let (x, y) = entry.surface.origin();
            let at = (x + chip.rect.left.round() as i32, y + chip.rect.bottom.round() as i32 + 4);
            self.open_widget_menu(ui, id, at);
        }
    }
    /// Removes widget `id`. Undoable: in edit mode its data stays until the session ends; from
    /// the menu outside edit mode, edit mode opens so the pill can offer the undo.
    fn remove_widget(&mut self, ui: &mut Ui, id: &str) {
        if !self.editing {
            self.set_editing(ui, true);
            if !self.editing {
                return;
            }
        }
        let name = self.widget_name(id);
        if let Some(entry) = self.entries.get_mut(id) {
            finish_field(entry, &mut self.storage);
        }
        let mut next = self.layout.clone();
        if next.remove(id).is_err() || !self.commit_edit(next) {
            return self.edit_feedback(id, "Couldn't remove it: the layout could not be saved");
        }
        self.settling.remove(id);
        self.doomed.insert(id.to_owned());
        if self.selected.as_deref() == Some(id) {
            self.select(None);
        }
        self.edit_status = Some((format!("Removed {name}. Ctrl+Z brings it back."), edit::Tone::Notice));
        self.pill_dirty = true;
        self.reconcile_needed = true;
    }
    /// Space on this display includes widgets temporarily shown here (from an
    /// offline monitor or constrained by the current grid). Never save those
    /// temporary positions for untouched neighbours.
    fn occupied_on(&self, monitor: usize, device: &str) -> std::borrow::Cow<'_, Layout> {
        let mut occupied = std::borrow::Cow::Borrowed(&self.layout);
        for (index, saved) in self.layout.instances.iter().enumerate() {
            if let Some(entry) = self.entries.get(&saved.instance)
                && entry.monitor == monitor
                && entry.model.visible
                && (saved.monitor != device
                    || saved.cell != entry.model.placed.cell
                    || saved.size != entry.model.placed.size)
            {
                let shown = &mut occupied.to_mut().instances[index];
                shown.monitor = device.to_owned();
                shown.cell = entry.model.placed.cell;
                shown.size = entry.model.placed.size;
            }
        }
        occupied
    }
    /// Duplicates widget `id` beside it (settings and data copied) and selects the copy.
    fn duplicate(&mut self, ui: &mut Ui, id: &str) {
        // From the menu outside edit mode: arrange first, so the copy is selected and undoable.
        if !self.editing {
            self.set_editing(ui, true);
            if !self.editing {
                return;
            }
        }
        if self.layout_error.is_some() {
            return self.pill_dirty = true;
        }
        let (Some(original), Some(entry)) = (self.layout.get(id).cloned(), self.entries.get(id)) else {
            return;
        };
        let Some(screen) = self.monitors.get(entry.monitor) else { return };
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let Some(manifest) = self.registry.get(&original.widget).map(|w| &w.manifest) else { return };
        let occupied = self.occupied_on(entry.monitor, &screen.device);
        let (total, here) = occupied.count_of(&original.widget, |i| i.monitor == screen.device);
        if !manifest.instances.allows(total, here) {
            return self.edit_feedback(id, "This widget can't be added again");
        }
        let shown = &entry.model.placed;
        let Some(cell) = edit::beside(&grid, shown.cell, shown.size, &occupied.instances, &screen.device) else {
            return self.edit_feedback(id, "No free space for a copy. Move or remove a widget first.");
        };
        let copy = self.fresh_id(&original.widget);
        let mut next = self.layout.clone();
        if next.duplicate_as(id, cell, &copy).is_err() {
            return;
        }
        if let Some(added) = next.instances.iter_mut().find(|i| i.instance == copy) {
            added.monitor.clone_from(&screen.device);
            added.size = shown.size;
        }
        let copied = files::user("widget-data").and_then(|root| {
            anyhow::ensure!(!root.join(&copy).exists(), "files for {copy} already exist");
            self.storage.duplicate(id, &copy)?;
            if let Err(error) = glaze_widgets::pick::copy_instance_checked(&root, id, &copy) {
                glaze_widgets::pick::remove_instance(&root, &copy);
                let _ = self.storage.remove(&copy);
                return Err(error);
            }
            Ok(())
        });
        if let Err(error) = copied {
            return self.edit_feedback(id, &format!("Couldn't duplicate: {error:#}"));
        }
        if self.commit_edit(next) {
            let name = self.widget_name(id);
            self.select(Some(copy));
            self.edit_status = Some((format!("Duplicated {name}"), edit::Tone::Notice));
            self.reconcile_needed = true;
        } else if let Ok(root) = files::user("widget-data") {
            glaze_widgets::pick::remove_instance(&root, &copy);
            let _ = self.storage.remove(&copy);
        }
    }
    /// Says why an edit of `id` was refused: on the pill in edit mode, else on the widget.
    fn edit_feedback(&mut self, id: &str, message: &str) {
        if self.editing {
            self.edit_status = Some((message.into(), edit::Tone::Problem));
            self.pill_dirty = true;
        } else if let Some(entry) = self.entries.get_mut(id) {
            entry.model.notice = Some(message.into());
            entry.model.dirty = true;
        }
    }
    /// Adds an instance of `id` on `monitor` at its default size: at `at` when that spot
    /// is free, else the first free spot, and selects it. Any number of instances, unless the
    /// widget limits it.
    fn add(
        &mut self,
        ui: &mut Ui,
        id: &str,
        monitor: usize,
        at: Option<[u32; 2]>,
    ) -> Result<(), &'static str> {
        if self.layout_error.is_some() {
            return Err("The layout file is invalid; fix it to add widgets");
        }
        let screen = self.monitors.get(monitor).ok_or("That display is gone")?;
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let manifest = &self.registry.get(id).ok_or("Unknown widget")?.manifest;
        let occupied = self.occupied_on(monitor, &screen.device);
        let (total, here) = occupied.count_of(id, |i| i.monitor == screen.device);
        if !manifest.instances.allows(total, here) {
            return Err("This widget can only be added once");
        }
        let size = manifest
            .fit_size(manifest.size.default.map(f64::from), [grid.cols, grid.rows])
            .ok_or("This display is too small for it")?;
        let instances = &occupied.instances;
        let device = &screen.device;
        let cell = at
            .map(|at| grid.clamp(at, size).0)
            .filter(|&cell| edit::free(&grid, cell, size, instances, device, None))
            .or_else(|| edit::vacancy(&grid, size, instances, device))
            .ok_or("No free space on this display. Move or remove a widget first.")?;
        let instance = self.fresh_id(id);
        let mut next = self.layout.clone();
        next.add_as(&instance, id, &screen.device, cell, size);
        if !self.commit_edit(next) {
            return Err("Could not save the layout");
        }
        let name = self.widget_name(&instance);
        self.select(Some(instance));
        self.edit_status = Some((format!("Added {name}. Enter for options."), edit::Tone::Notice));
        self.reconcile_needed = true;
        self.poll(ui);
        Ok(())
    }
    /// Moves or resizes widget `id` to `cell` and `size` on `monitor`, moving neighbours aside
    /// (docs/widgets.md, "Edit mode"); a refusal changes nothing and says why.
    fn place_edit(
        &mut self,
        id: &str,
        monitor: usize,
        cell: [u32; 2],
        size: [u32; 2],
        resize: bool,
    ) {
        let Some(screen) = self.monitors.get(monitor) else { return };
        let device = screen.device.clone();
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let instances = {
            let occupied = self.occupied_on(monitor, &device);
            edit::resolve_preserving(
                &grid,
                &self.layout.instances,
                &occupied.instances,
                id,
                &device,
                cell,
                size,
                resize,
            )
        };
        let Some(instances) = instances else {
            self.edit_feedback(
                id,
                if resize {
                    "Not enough room to grow there. Move a neighbour or pick a smaller size."
                } else {
                    "Not enough room there. Other widgets can't move aside."
                },
            );
            return;
        };
        let mut next = self.layout.clone();
        next.instances = instances;
        if self.commit_edit(next) {
            self.settle_to_layout();
            self.reconcile_needed = true;
            if let Some(entry) = self.entries.get_mut(id) {
                entry.model.notice = None;
            }
        }
    }
    /// Springs every widget whose rectangle differs from the displayed layout to its place.
    fn settle_to_layout(&mut self) {
        let start = Instant::now();
        let grids = self.grids_for(&self.layout, &self.bars);
        let shown = edit::shown_instances(&self.layout.instances, &self.monitors, &grids, &self.registry);
        let mut visible_ids = BTreeSet::new();
        for instance in &shown {
            visible_ids.insert(instance.instance.as_str());
            let Some(entry) = self.entries.get(&instance.instance) else {
                continue;
            };
            let Some(monitor) = self.monitors.iter().position(|m| m.device == instance.monitor) else {
                self.settling.remove(&instance.instance);
                continue;
            };
            let target = screen_rect(&grids[monitor], instance.cell, instance.size, &self.monitors[monitor]);
            if entry.rect != target {
                self.settling.insert(
                    instance.instance.clone(),
                    Settle {
                        from: entry.rect,
                        to: target,
                        start,
                    },
                );
            }
        }
        self.settling.retain(|id, _| visible_ids.contains(id.as_str()));
        self.motion_frame |= !self.settling.is_empty();
    }
    fn edit_key(&mut self, id: &str, key: u16) {
        let Some(widget) = self.layout.get(id).map(|i| i.widget.clone()) else {
            return;
        };
        let Some(entry) = self.entries.get(id) else {
            return;
        };
        let monitor = entry.monitor;
        let (mut cell, mut size) = (entry.model.placed.cell, entry.model.placed.size);
        let Some(screen) = self.monitors.get(monitor) else { return };
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let shift = shift_down();
        let axis = if key == 37 || key == 39 { 0 } else { 1 };
        let delta = if key == 37 || key == 38 { -1 } else { 1 };
        let Some(manifest) = self.registry.get(&widget).map(|w| &w.manifest) else {
            return;
        };
        if shift {
            let limits = [grid.cols.saturating_sub(cell[0]), grid.rows.saturating_sub(cell[1])];
            let Some(next) = edit::nudge_size(manifest, size, axis, delta, limits) else {
                return;
            };
            size = next;
        } else {
            let at_edge = if delta < 0 { cell[axis] == 0 } else { cell[axis] + size[axis] >= [grid.cols, grid.rows][axis] };
            if at_edge {
                // Past the grid's edge: onto the display on that side, at its near edge.
                let rects: Vec<_> = self.monitors.iter().map(|m| m.rect).collect();
                let Some(next) = edit::beyond(&rects, monitor, axis, delta) else { return };
                let target = grid_for_bars(&self.layout, &self.monitors[next], &self.bars);
                let Some(fitted) = manifest.fit_size(size.map(f64::from), [target.cols, target.rows]) else {
                    self.edit_feedback(id, "This display is too small for it");
                    return;
                };
                size = fitted;
                cell[axis] = if delta < 0 { [target.cols, target.rows][axis].saturating_sub(size[axis]) } else { 0 };
                let (cell, size) = target.clamp(cell, size);
                return self.place_edit(id, next, cell, size, false);
            }
            cell[axis] = cell[axis].saturating_add_signed(delta);
        }
        let (cell, size) = grid.clamp(cell, size);
        self.place_edit(id, monitor, cell, size, shift);
    }
    /// Starts moving widget `id`, or resizing it when `hit` is one of its handles, from the
    /// screen point `at`. Public for the live harness, which must not take focus or capture.
    pub fn begin_drag(&mut self, id: &str, hit: Option<HitId>, at: (i32, i32)) {
        let Some(entry) = self.entries.get(id) else { return };
        self.settling.remove(id);
        let edges = hit.and_then(view::resize_edges);
        self.drag = Some(Drag {
            id: id.to_owned(),
            start: at,
            pointer: at,
            original: entry.rect,
            pending: entry.rect,
            resize: edges.is_some(),
            edges: edges.unwrap_or([false; 4]),
            monitor: entry.monitor,
            dpi_scale: entry.dpi_scale,
            cell: entry.model.placed.cell,
            size: entry.model.placed.size,
            target: None,
            ghost_state: None,
        });
    }
    fn update_drag_pointer(&mut self, point: (i32, i32)) {
        let Some(drag) = &mut self.drag else { return };
        drag.pointer = point;
        let dx = (point.0 - drag.start.0) as f32;
        let dy = (point.1 - drag.start.1) as f32;
        if drag.target.is_none() && dx.abs().max(dy.abs()) < 4.0 {
            drag.pending = drag.original;
            return;
        }
        drag.pending = if drag.resize {
            let [left, top, right, bottom] = drag.edges;
            Rect {
                left: if left {
                    (drag.original.left + dx).min(drag.original.right - 1.0)
                } else {
                    drag.original.left
                },
                top: if top {
                    (drag.original.top + dy).min(drag.original.bottom - 1.0)
                } else {
                    drag.original.top
                },
                right: if right {
                    (drag.original.right + dx).max(drag.original.left + 1.0)
                } else {
                    drag.original.right
                },
                bottom: if bottom {
                    (drag.original.bottom + dy).max(drag.original.top + 1.0)
                } else {
                    drag.original.bottom
                },
            }
        } else {
            drag.original.offset(dx, dy)
        };
    }
    fn cancel_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            if let Some(entry) = self.entries.get_mut(&drag.id) {
                let monitor_changed = entry.monitor != drag.monitor || entry.dpi_scale != drag.dpi_scale;
                entry.monitor = drag.monitor;
                entry.dpi_scale = drag.dpi_scale;
                if monitor_changed {
                    entry.model.dirty = true;
                    entry.painted = false;
                    self.reconcile_needed = true;
                }
                if entry.rect != drag.original {
                    self.settling.insert(
                        drag.id,
                        Settle {
                            from: entry.rect,
                            to: drag.original,
                            start: Instant::now(),
                        },
                    );
                    self.motion_frame = true;
                }
            }
            if let Some(ghost) = &self.ghost {
                ghost.surface.hide();
            }
            // SAFETY: the edit drag acquired capture. An unrelated shell
            // control may own it when no drag was active.
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }
    fn drag_frame(&mut self, ui: &mut Ui, now: Stamp, instant: Instant) {
        let (
            id,
            start,
            pointer,
            original,
            pending,
            resize,
            edges,
            drag_monitor_orig,
            drag_cell,
            drag_size,
            had_target,
            prev_ghost,
        ) = {
            let Some(drag) = &self.drag else { return };
            (
                drag.id.clone(),
                drag.start,
                drag.pointer,
                drag.original,
                drag.pending,
                drag.resize,
                drag.edges,
                drag.monitor,
                drag.cell,
                drag.size,
                drag.target.is_some(),
                drag.ghost_state,
            )
        };
        let Some((entry_widget, entry_monitor)) = self
            .entries
            .get(&id)
            .map(|e| (e.model.placed.widget.clone(), e.monitor))
        else {
            return;
        };
        // A plain press selects. It must never commit a temporary fallback
        // position from a disconnected display as the widget's new home.
        if !had_target && pending == original {
            return;
        }
        if let Some(drag) = &mut self.drag {
            drag.target = None;
        }
        let monitor = if resize {
            drag_monitor_orig
        } else {
            edit::drag_monitor(&self.monitors, pointer, entry_monitor)
        };
        let Some(screen) = self.monitors.get(monitor) else {
            return;
        };
        let screen_device = screen.device.clone();
        let grid = grid_for_bars(&self.layout, screen, &self.bars);
        let scale = screen.dpi as f32 / 96.0;
        let bounds = usable_screen(screen, &self.bars);
        let Some(manifest) = self.registry.get(&entry_widget).map(|w| &w.manifest) else {
            return;
        };
        let target_and_live = if resize {
            let local = pending.offset(-screen.rect.x as f32, -screen.rect.y as f32);
            edit::resize_target(
                &grid,
                manifest,
                drag_cell,
                drag_size,
                RectF {
                    x: f64::from(local.left / scale),
                    y: f64::from(local.top / scale),
                    width: f64::from(local.width() / scale),
                    height: f64::from(local.height() / scale),
                },
                edges,
            )
            .map(|(cell, size)| {
                let rect = screen_rect(&grid, cell, size, screen);
                (cell, size, rect, rect)
            })
        } else {
            // Keep cell size on a DPI transition, anchored to the pointer's grab point.
            manifest
                .fit_size(drag_size.map(f64::from), [grid.cols, grid.rows])
                .map(|size| {
                    let span = grid.rect([0, 0], size);
                    let live = edit::drag_move_rect(
                        original,
                        start,
                        pointer,
                        (span.width as f32 * scale, span.height as f32 * scale),
                        bounds,
                    );
                    let local = live.offset(-screen.rect.x as f32, -screen.rect.y as f32);
                    let (cell, _) = edit::snapped(&grid, local, f64::from(scale));
                    let cell = grid.clamp(cell, size).0;
                    let target_rect = screen_rect(&grid, cell, size, screen);
                    (cell, size, target_rect, live)
                })
        };
        let Some((cell, size, target_rect, live)) = target_and_live else {
            if let Some(ghost) = &self.ghost {
                ghost.surface.hide();
            }
            if let Some(drag) = &mut self.drag {
                drag.ghost_state = None;
            }
            return;
        };
        let valid = {
            let occupied = self.occupied_on(monitor, &screen_device);
            edit::resolve_preserving(
                &grid,
                &self.layout.instances,
                &occupied.instances,
                &id,
                &screen_device,
                cell,
                size,
                resize,
            )
            .is_some()
        };
        if let Some(drag) = &mut self.drag {
            drag.target = Some((monitor, cell, size));
        }
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        // Resizing goes by whole cells and stays where it is, so it keeps its glass.
        let lifted = !resize && entry.lift();
        let redraw = lifted
            || entry.rect.width().round() != live.width().round()
            || entry.rect.height().round() != live.height().round()
            || entry.dpi_scale != scale;
        entry.rect = live;
        entry.monitor = monitor;
        entry.dpi_scale = scale;
        if redraw {
            if let Err(e) = paint(entry, ui, now, instant, true, self.host) {
                log::warn!("widget resize: {e:#}");
            }
        } else {
            let origin = (live.left.round() as i32, live.top.round() as i32);
            if entry.surface.origin() != origin
                && let Err(e) = entry.surface.move_to(origin)
            {
                log::warn!("widget drag: {e:#}");
            }
        }
        let ghost_radius = view::plate_radius(&entry.model, target_rect, scale);
        let ghost_key = (monitor, cell, size, valid);
        let need_ghost = self.ghost.is_none() || prev_ghost != Some(ghost_key);
        if self.ghost.is_none()
            && let Some(host) = self.host
        {
            match Surface::new(
                Kind::DesktopChild {
                    parent: host.icons_parent(),
                },
                "Widget target",
                Role::Pane,
            ) {
                Ok(surface) => {
                    click_through(&surface);
                    self.ghost = Some(EditSurface {
                        surface,
                        monitor,
                        hot: Default::default(),
                    });
                }
                Err(e) => log::warn!("widget target: {e:#}"),
            }
        }
        if need_ghost && let Some(ghost) = &mut self.ghost {
            ghost.monitor = monitor;
            let size = (
                target_rect.width().round() as u32,
                target_rect.height().round() as u32,
            );
            if let Err(e) = ghost.surface.present(
                ui,
                (
                    target_rect.left.round() as i32,
                    target_rect.top.round() as i32,
                ),
                size,
                edit::ghost_view(
                    &edit::chrome_look(&self.desktop_look, &ui.text),
                    size,
                    ghost_radius,
                    valid,
                ),
            ) {
                log::warn!("widget target: {e:#}");
            }
            ghost.surface.show();
            let _ = ghost.surface.raise_in_desktop_band();
            // The widget in the hand stays clear above its landing place. A size that doesn't
            // fit is said over it.
            if (!resize || valid) && let Some(entry) = self.entries.get(&id).filter(|e| !e.topmost) {
                let _ = entry.surface.raise_in_desktop_band();
            }
            if let Some(drag) = &mut self.drag {
                drag.ghost_state = Some(ghost_key);
            }
        }
    }
    fn settle_frame(&mut self, ui: &mut Ui, now: Stamp, instant: Instant) {
        let mut finished = Vec::new();
        for (id, motion) in &self.settling {
            let t = instant
                .saturating_duration_since(motion.start)
                .as_secs_f32();
            let done = t >= 0.24;
            let k = if done {
                1.0
            } else {
                glaze_ui::Spring::new(1.0, 1600.0, 80.0)
                    .at(t)
                    .clamp(0.0, 1.0)
            };
            let blend = |a: f32, b: f32| a + (b - a) * k;
            if let Some(entry) = self.entries.get_mut(id) {
                let rect = Rect {
                    left: blend(motion.from.left, motion.to.left),
                    top: blend(motion.from.top, motion.to.top),
                    right: blend(motion.from.right, motion.to.right),
                    bottom: blend(motion.from.bottom, motion.to.bottom),
                };
                let redraw = entry.lift()
                    || entry.rect.width().round() != rect.width().round()
                    || entry.rect.height().round() != rect.height().round();
                entry.rect = rect;
                if redraw {
                    let _ = paint(entry, ui, now, instant, self.editing, self.host);
                } else {
                    let origin = (rect.left.round() as i32, rect.top.round() as i32);
                    if entry.surface.origin() != origin {
                        let _ = entry.surface.move_to(origin);
                    }
                }
            }
            if done {
                finished.push(id.clone());
            }
        }
        for id in finished {
            self.settling.remove(&id);
        }
    }
    /// Widgets that were carried and came to rest get their glass back. Returns whether any did.
    fn land(&mut self, instant: Instant) -> bool {
        let mut any = false;
        for (id, entry) in &mut self.entries {
            if let Some(lift) = &mut entry.model.lift
                && lift.landed.is_none()
                && !self.settling.contains_key(id)
                && self.drag.as_ref().is_none_or(|drag| drag.id != *id)
            {
                lift.landed = Some(instant);
                any = true;
            }
        }
        any
    }
    fn drop_drag(&mut self, ui: &mut Ui) {
        let Some(drag) = self.drag.take() else { return };
        // SAFETY: paired with this gesture's capture, after taking drag so capture loss cannot cancel it.
        unsafe {
            let _ = ReleaseCapture();
        }
        if let Some(ghost) = &self.ghost {
            ghost.surface.hide();
        }
        if let Some(palette) = &self.palette {
            let _ = palette.surface.raise_in_desktop_band();
        }
        let before = self.layout.clone();
        if let Some((monitor, cell, size)) = drag.target {
            self.place_edit(&drag.id, monitor, cell, size, drag.resize);
        }
        if let Some(entry) = self.entries.get_mut(&drag.id) {
            entry.jiggle = Jiggle::poke(Instant::now());
            entry.model.dirty |= entry.jiggle.is_some();
        }
        if self.layout == before
            && let Some(entry) = self.entries.get_mut(&drag.id)
        {
            let monitor_changed = entry.monitor != drag.monitor || entry.dpi_scale != drag.dpi_scale;
            entry.monitor = drag.monitor;
            entry.dpi_scale = drag.dpi_scale;
            if monitor_changed {
                entry.model.dirty = true;
                entry.painted = false;
                self.reconcile_needed = true;
            }
            if entry.rect != drag.original {
                self.settling.insert(
                    drag.id,
                    Settle {
                        from: entry.rect,
                        to: drag.original,
                        start: Instant::now(),
                    },
                );
            }
        }
        if self.layout != before || !self.settling.is_empty() || self.reconcile_needed {
            self.motion_frame = !self.settling.is_empty();
            self.poll(ui);
        }
    }
    /// Windows renumbers displays (`\\.\DISPLAY39` becomes `\\.\DISPLAY1`) after driver
    /// resets and some reboots. `displays.json` remembers which name each monitor had;
    /// widgets saved under a name that moved follow their monitor to its new one.
    /// Returns false only when the snapshot or save was transiently incomplete and should retry.
    fn follow_display_names(&mut self, devices: &[String]) -> bool {
        let now = glaze_desktop::display_paths();
        if now.is_empty()
            || now.len() != devices.len()
            || !devices
                .iter()
                .all(|d| now.iter().any(|(name, _)| name == d))
        {
            return false;
        }
        let file = self.path.with_file_name("displays.json");
        let last = layout::load_displays(&file);
        let mut next = self.layout.clone();
        let Some(remembered) = next.follow_renamed_displays(&last, &now) else {
            log::debug!("deferring widget display remap while a saved name is occupied");
            return true;
        };
        if next != self.layout {
            log::info!("displays renamed: moving widgets with their monitors");
            // Keep the old names on a failed save, so the next check can still move them.
            if !self.commit_layout(next) {
                return false;
            }
        }
        if remembered != last
            && let Err(e) = layout::save_displays(&file, &remembered)
        {
            log::warn!("{}: {e:#}", file.display());
            return false;
        }
        true
    }

    fn commit_layout(&mut self, next: Layout) -> bool {
        if self.layout_error.is_some() {
            return false;
        }
        if next == self.layout {
            return true;
        }
        match next.save(&self.path) {
            Ok(()) => {
                // Studio can ask for the new selection before our file watcher
                // reports this save. Use the exact document Layout::save wrote.
                self.studio_raw = serde_json::to_value(&next).unwrap_or_default();
                self.layout = next;
                true
            }
            Err(error) => {
                self.layout_error = Some(format!("Could not save layout: {error:#}"));
                self.reconcile_needed = true;
                false
            }
        }
    }
    /// Publishes every monitor's plates as one snapshot, when any changed (or `force`).
    /// Suspended widgets keep theirs ([`Presence`]).
    fn publish_plates(&mut self, force: bool) {
        let mut sets = Vec::with_capacity(self.monitors.len());
        for (index, monitor) in self.monitors.iter().enumerate() {
            let plates: Vec<_> = self
                .entries
                .values()
                .filter(|e| e.monitor == index && e.presence != Presence::Off)
                .filter(|e| self.studio_active || !e.silent())
                .filter(|e| e.model.lift.is_none_or(|lift| lift.landed.is_some()))
                .filter_map(|e| {
                    let a = &e.model.placed.appearance;
                    let surface = a.get("surface").and_then(Value::as_str).unwrap_or("glass");
                    if e.model.local_plate || matches!(surface, "none" | "solid" | "tint") {
                        e.surface.set_glass(None);
                        return None;
                    }
                    let material = plate_material(
                        &e.model.placed,
                        self.studio_skin.as_ref().unwrap_or(&self.skin),
                        &self.knobs,
                        monitor.dpi as f32 / 96.0,
                    );
                    // Lifted widgets use the same popup backdrop channel as bars and flyouts.
                    // The desktop publisher keeps the HWND id, so the engine excludes doubles.
                    e.surface.set_glass(if e.topmost {
                        material.map(|material| glaze_ui::Glass {
                            body: Rect::new(0.0, 0.0, e.rect.width(), e.rect.height()),
                            radius: view::plate_radius(&e.model, e.rect, e.dpi_scale * e.tokens.scale),
                            material,
                        })
                    } else { None });
                    let material = material?;
                    Some(Plate {
                        id: e.surface.hwnd().0 as usize as u64,
                        rect: e
                            .rect
                            .offset(-monitor.rect.x as f32, -monitor.rect.y as f32),
                        radius: view::plate_radius(&e.model, e.rect, e.dpi_scale * e.tokens.scale),
                        material,
                        style: Default::default(),
                    })
                })
                .collect();
            sets.push((monitor, plates));
        }
        let changed = self.plates.len() != sets.len()
            || sets
                .iter()
                .any(|(monitor, plates)| self.plates.get(&monitor.device) != Some(plates));
        if force || changed {
            glass::publish_all(glass::Source::Widgets, &sets);
            self.plates = sets
                .into_iter()
                .map(|(monitor, plates)| (monitor.device.clone(), plates))
                .collect();
        }
    }
}
impl Drop for Widgets {
    fn drop(&mut self) {
        self.finish_fields();
        self.cancel_drag();
        self.end_edit_session();
        glass::publish_all(glass::Source::Widgets, &[]);
        log::info!(
            "native widgets stopped: presents={} clock_presents={}",
            self.counters().0,
            self.counters().1
        );
    }
}

/// Returns freed memory to Windows, once the start has settled or a panel closed. What is in use
/// stays; nothing calls this again and again.
pub(crate) fn release_heap() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    use windows::Win32::System::SystemServices::{
        HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
    };
    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: a documented process-wide LFH cache optimization, with a complete versioned
    // structure. Windows decommits only unused heap memory, without moving live allocations.
    if let Err(error) = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&info).cast()),
            size_of_val(&info),
        )
    } {
        log::debug!("heap release: {error}");
    }
}

/// What a held widget says under "Paused" (docs/widgets.md, "Paused").
fn pause_reason(reasons: glaze_desktop::hold::HoldReasons, game: bool) -> &'static str {
    if reasons.contains(Reason::User) {
        "Glaze is paused. Resume it from the tray."
    } else if reasons.contains(Reason::Battery) {
        "Resumes when your PC is plugged in"
    } else if game || reasons.contains(Reason::Game) {
        "Resumes after your game"
    } else {
        "Resumes when you leave full screen"
    }
}

fn widget_surface(topmost: bool, parent: HWND, instance: &str) -> Result<Surface> {
    Surface::new_deferred_accessibility(
        if topmost {
            Kind::Popup { activate: true }
        } else {
            Kind::DesktopChild { parent }
        },
        &format!("Glaze widget {instance}"),
        Role::Pane,
    )
}

/// A widget's left button against the hit its press armed (`pressed`, also drawn as the pressed
/// state); returns the hit a click fires. Like the kit's buttons (`interact.rs`), only a release
/// over the hit that was pressed fires it, once: a button-up with no press of ours behind it
/// fires nothing. Before this every button-up ran the action under the pointer. On plugin
/// widgets (`single`) a double-click's second press doesn't arm, so a double-click is one
/// action: approve or send must not run twice.
fn left_button(pressed: &mut Option<HitId>, event: &Event, over: Option<HitId>, single: bool) -> Option<HitId> {
    match event {
        Event::Press(_, Button::Left) => *pressed = over,
        Event::DoubleClick(_, Button::Left) if single => *pressed = None,
        Event::Release(_, Button::Left) => return pressed.take().filter(|&hit| Some(hit) == over),
        _ => {}
    }
    None
}


/// Edit guides are visual only. A monitor-sized layered window must never take a widget's drag.
fn click_through(surface: &Surface) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_TRANSPARENT,
    };
    // SAFETY: only our own layered edit surface's extended style is changed.
    unsafe {
        let style = GetWindowLongPtrW(surface.hwnd(), GWL_EXSTYLE);
        SetWindowLongPtrW(
            surface.hwnd(),
            GWL_EXSTYLE,
            style | WS_EX_TRANSPARENT.0 as isize,
        );
    }
}

/// Timeline and transport changes reuse decoded art and its blurred/tinted material. `rect`
/// and `dpi` are the widget's, so the blur backdrop comes out rounded to its plate.
fn update_artwork(model: &mut Model, ui: &Ui, data: &Value, rect: Rect, dpi: f32) {
    // Coverage releases the bitmaps but deliberately keeps the track metadata.
    // The first update back can contain the very same URI.
    if model.data.get("artwork") == data.get("artwork")
        && (model.artwork.is_some() || data.get("artwork").and_then(Value::as_str).is_none())
    {
        return;
    }
    let decoded = data
        .get("artwork")
        .and_then(|value| decode_url(ui, value, (256, 256)));
    (model.artwork_backdrop, model.artwork_tint) = decoded
        .as_ref()
        .map_or((None, None), |art| artwork_material(art));
    // The backdrop fills the whole plate: rounded like it, at a size whose corners stay smooth.
    if let Some(small) = model.artwork_backdrop.take() {
        let radius = views::plate_radius(model, rect, widget_scale(model, dpi));
        let fit = (192.0 / rect.width().max(rect.height()).max(1.0)).min(1.0);
        let (w, h) = (
            (rect.width() * fit).round().max(1.0) as u32,
            (rect.height() * fit).round().max(1.0) as u32,
        );
        let mut big = resample(&small, w, h);
        round_corners(&mut big, radius * fit);
        model.artwork_backdrop = Some(Arc::new(big));
    }
    model.artwork = decoded.map(|art| Arc::new(rounded_square(&art, 0.12)));
}

/// The widget's own scale on its monitor, as [`paint`] draws it.
fn widget_scale(m: &Model, dpi: f32) -> f32 {
    m.placed
        .appearance
        .get("scale")
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32
        * dpi
}

/// A photo as its frame draws it: filling the widget's padded body (**bleed**, covering), it is
/// cropped to the body's shape and its corners rounded concentric with the plate, so it never
/// shows square corners inside rounded glass. Mounts, prints and `contain` keep it as is.
fn photo_bitmap(m: &Model, rect: Rect, dpi: f32, image: glaze_ui::Image) -> glaze_ui::Image {
    if m.str("variant", "bleed") != "bleed" || m.str("fit", "cover") == "contain" {
        return image;
    }
    // The view's padding and inner radius (`views::Ctx::body`, `inner_radius`).
    let s = widget_scale(m, dpi);
    let pad = s * (rect.width().min(rect.height()) / s * 0.09).clamp(12.0, 20.0);
    let body = rect.inflate(-pad);
    if body.width() < 1.0 || body.height() < 1.0 {
        return image;
    }
    let radius = (views::plate_radius(m, rect, s) - pad).max(6.0 * s);
    let mut crop = crop_to(&image, body.width() / body.height());
    let r = radius * crop.width as f32 / body.width();
    round_corners(&mut crop, r);
    crop
}

/// A centred square crop of `image` with its corners cut round (radius = `radius` × side).
/// Covers are drawn rounded this way.
fn rounded_square(image: &glaze_ui::Image, radius: f32) -> glaze_ui::Image {
    let mut square = crop_to(image, 1.0);
    let r = square.width as f32 * radius;
    round_corners(&mut square, r);
    square
}

/// The centred crop of `image` with `aspect` (width / height).
fn crop_to(image: &glaze_ui::Image, aspect: f32) -> glaze_ui::Image {
    let (iw, ih) = (image.width, image.height);
    let (w, h) = if iw as f32 / ih.max(1) as f32 > aspect {
        (((ih as f32 * aspect).round() as u32).clamp(1, iw), ih)
    } else {
        (iw, ((iw as f32 / aspect).round() as u32).clamp(1, ih))
    };
    let (x0, y0) = ((iw - w) / 2, (ih - h) / 2);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let start = (((y0 + y) * iw + x0) * 4) as usize;
        pixels.extend_from_slice(&image.pixels[start..start + w as usize * 4]);
    }
    glaze_ui::Image {
        width: w,
        height: h,
        pixels,
    }
}

/// Cuts `image`'s corners round to transparent (radius `r` pixels), antialiased over one
/// pixel. A layered window's bitmap op has no clip shape, and this runs once per picture, not
/// per frame.
fn round_corners(image: &mut glaze_ui::Image, r: f32) {
    let (w, h) = (image.width, image.height);
    let r = r.min(w.min(h) as f32 / 2.0).max(0.0);
    let (ew, eh) = (w as f32, h as f32);
    for y in 0..h {
        for x in 0..w {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (r - px).max(px - (ew - r)).max(0.0);
            let dy = (r - py).max(py - (eh - r)).max(0.0);
            if dx == 0.0 || dy == 0.0 {
                continue;
            }
            // Coverage of the pixel by the corner's circle; premultiplied, so scale all four.
            let coverage = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            let at = ((y * w + x) * 4) as usize;
            for channel in &mut image.pixels[at..at + 4] {
                *channel = (*channel as f32 * coverage).round() as u8;
            }
        }
    }
}

/// `image` stretched bilinearly to cover `w` × `h` (centred, never distorted): a tiny blurred
/// backdrop made big enough to round smoothly.
fn resample(image: &glaze_ui::Image, w: u32, h: u32) -> glaze_ui::Image {
    let (iw, ih) = (image.width as f32, image.height as f32);
    let scale = (w as f32 / iw).max(h as f32 / ih);
    let (ox, oy) = ((iw - w as f32 / scale) / 2.0, (ih - h as f32 / scale) / 2.0);
    let at = |x: i32, y: i32, c: usize| {
        let x = x.clamp(0, image.width as i32 - 1) as u32;
        let y = y.clamp(0, image.height as i32 - 1) as u32;
        image.pixels[((y * image.width + x) * 4) as usize + c] as f32
    };
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let sy = oy + (y as f32 + 0.5) / scale - 0.5;
        let (y0, fy) = (sy.floor() as i32, sy - sy.floor());
        for x in 0..w {
            let sx = ox + (x as f32 + 0.5) / scale - 0.5;
            let (x0, fx) = (sx.floor() as i32, sx - sx.floor());
            for c in 0..4 {
                let top = at(x0, y0, c) * (1.0 - fx) + at(x0 + 1, y0, c) * fx;
                let bottom = at(x0, y0 + 1, c) * (1.0 - fx) + at(x0 + 1, y0 + 1, c) * fx;
                pixels.push((top * (1.0 - fy) + bottom * fy).round() as u8);
            }
        }
    }
    glaze_ui::Image {
        width: w,
        height: h,
        pixels,
    }
}

fn paint(
    entry: &mut Entry,
    ui: &mut Ui,
    now: Stamp,
    instant: Instant,
    editing: bool,
    host: Option<DesktopHost>,
) -> Result<bool> {
    let size = (
        entry.rect.width().round().max(1.0) as u32,
        entry.rect.height().round().max(1.0) as u32,
    );
    let scale = entry
        .model
        .placed
        .appearance
        .get("scale")
        .and_then(Value::as_f64)
        .unwrap_or(1.0) as f32
        * entry.dpi_scale;
    if entry.model.kind == Widget::Clock && entry.model.last_clock.is_none() {
        entry.model.last_clock = Some(now);
    }
    let mut list = view::view(
        &entry.model,
        &entry.tokens,
        view::Frame {
            size,
            scale,
            now,
            instant,
            editing,
        },
        &mut ui.text,
    );
    if let Some(jiggle) = entry.jiggle {
        jiggle.apply(&mut list, Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32), (0.05, 0.07), instant);
        entry.jiggle = (!jiggle.over(instant)).then_some(jiggle);
    }
    let drawn = entry.surface.present_sparse(
        ui,
        (entry.rect.left.round() as i32, entry.rect.top.round() as i32),
        size,
        list,
    )?;
    if !entry.surface.is_visible() {
        entry.surface.show();
        // Newly added, duplicated and restored widgets weren't in the band when
        // the edit grid was created. Simply joining it puts them under the grid.
        if editing && !entry.topmost {
            entry.surface.raise_in_desktop_band()?;
        } else if host.is_some() && !entry.topmost {
            entry.surface.keep_above_desktop()?;
        }
    }
    if drawn {
        entry.presents += 1;
        log::debug!(
            "widget present instance={} widget={}",
            entry.model.placed.instance,
            entry.model.placed.widget
        );
    }
    Ok(drawn)
}
/// A field over a widget's text, in its own letters.
fn new_field(entry: &Entry, multiline: bool) -> Option<TextField> {
    let scale = entry.dpi_scale * entry.tokens.scale;
    let style = view::theme(&entry.model, &entry.tokens).font.style(glaze_ui::TextRole::Body, scale);
    // The view gives it its place each time it draws.
    let rect = Rect::new(16.0 * scale, 16.0 * scale, entry.rect.width() - 32.0 * scale, entry.rect.height() - 32.0 * scale);
    TextField::new(entry.surface.hwnd(), rect, multiline, style.size, entry.tokens.colors.text)
        .inspect_err(|e| log::error!("RichEdit unavailable: {e:#}"))
        .ok()
}
/// Typing goes to `field` from now on.
fn show_field(entry: &mut Entry, field: TextField) {
    entry.surface.set_text_field(Some(field.clone()));
    field.focus();
    let m = &mut entry.model;
    m.field_keyboard = true;
    m.focus = Some(view::FIELD);
    m.field = Some(field);
    m.dirty = true;
}
/// Takes the open field away, with whatever is in it.
fn drop_field(entry: &mut Entry) {
    entry.model.field_keyboard = false;
    entry.model.writing = None;
    if let Some(field) = entry.model.field.take() {
        entry.surface.set_text_field(None);
        field.blur();
        entry.model.dirty = true;
    }
}
/// Writes the task being edited, or a new one. An edited one without words goes.
fn write_task(m: &mut Model, text: &str) {
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(240).collect();
    if let Some(index) = m.task_edit.take().filter(|i| *i < m.tasks.len()) {
        if clean.is_empty() {
            m.tasks.remove(index);
            m.remove_counted(index);
        } else {
            m.tasks[index].text = clean;
        }
    } else if !clean.is_empty() && m.tasks.len() < 300 {
        let task = Task { text: clean, done: false };
        if m.str("addPosition", "bottom") == "top" {
            m.tasks.insert(0, task);
            m.insert_counted(0);
            m.scroll = 0.0;
        } else {
            m.tasks.push(task);
            m.scroll = f32::MAX; // clamped by the next viewport layout to the newly added row.
        }
    }
}
/// Where the task at `at` is once the edit that was open is written: that one was the task `edited`,
/// or a new one, and there were `len`. None for a task that went with it.
fn task_after(at: usize, (edited, len): (Option<usize>, usize), m: &Model) -> Option<usize> {
    let at = match edited {
        Some(gone) if m.tasks.len() < len && at == gone => return None,
        Some(gone) if m.tasks.len() < len && at > gone => at - 1,
        None if m.tasks.len() > len && m.str("addPosition", "bottom") == "top" => at + 1,
        _ => at,
    };
    (at < m.tasks.len()).then_some(at)
}
/// The focus went elsewhere: what was typed is kept. An event stays open to go on with.
fn finish_field(entry: &mut Entry, storage: &mut Storage) {
    let scale = entry.dpi_scale * entry.tokens.scale;
    let m = &mut entry.model;
    if let Some(field) = &m.field
        && let Ok(text) = field.text()
    {
        match m.kind {
            Widget::Notes => {
                m.note = text;
                m.scroll = field.scrolled().0 / scale;
            }
            Widget::Todo => write_task(m, &text),
            Widget::Calendar => {
                if let Some(draft) = &mut m.event_draft {
                    let _ = draft.capture(&text, Stamp::now().date);
                }
            }
            Widget::Timer => {
                if let Some(length) = time::parse_length(&text).filter(|_| text != view::timer_text(&m.timer, time::epoch_ms())) {
                    m.timer = m.timer.set(length);
                }
            }
            _ => {}
        }
    }
    drop_field(entry);
    if (entry.model.save_at.take().is_some()
        || matches!(
            entry.model.kind,
            Widget::Notes | Widget::Todo | Widget::Timer
        ))
        && let Err(e) = entry.model.persist(storage)
    {
        log::error!("widget storage: {e:#}");
    }
}
fn studio_raw(path: &std::path::Path) -> Value {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

/// A glass widget's plate material in physical px, or `None` in a style without glass (the view
/// draws the body). The user's style (`theme::material`) at the widget's own default (Liquid's
/// from the wallpaper's skin), under the user's controls (`config.json` › `look.widgets`, else
/// `look`) by the kit's one rule (`GlassMaterial::tuned`), as the bars and flyouts. A widget's
/// own `blur` or `opacity` (its `appearance` in `widgets.json`) overrides the look for it alone.
fn plate_material(
    placed: &glaze_widgets::layout::Placed,
    skin: &look::Skin,
    knobs: &Knobs,
    scale: f32,
) -> Option<Material> {
    let number = |map: &serde_json::Map<String, Value>, key| {
        map.get(key).and_then(Value::as_f64).map(|v| v as f32)
    };
    let a = &placed.appearance;
    let tint = a
        .get("tint")
        .and_then(Value::as_str)
        .and_then(Color::parse)
        .unwrap_or(look::DEFAULT_TINT);
    let opacity = number(a, "opacity").unwrap_or(0.46);
    let style = glaze_ui::theme::active();
    let base = glaze_ui::theme::material(style, Rgba::rgb8(tint.0, opacity))?;
    let base = if glaze_ui::theme::lensed(style) {
        let defaults = crate::glass::liquid_material(tint);
        let liquid = &skin.glass;
        let intensity = liquid.intensity.unwrap_or(1.0);
        let skin_tint = liquid.tint.unwrap_or(defaults.tint.a);
        Material {
            clarity: 1.0 - (skin_tint * opacity / 0.46).clamp(0.0, 1.0),
            blur: number(a, "blur").unwrap_or(defaults.blur) * liquid.blur.unwrap_or(defaults.blur) / defaults.blur,
            refraction: liquid.refraction.unwrap_or(defaults.refraction) * intensity,
            highlight: liquid.highlight.unwrap_or(defaults.highlight) * intensity,
            tint: Rgba::rgb8(tint.0, skin_tint),
        }
    } else {
        base
    };
    let own = Knobs {
        clarity: number(&placed.own, "opacity").map(|o| 1.0 - o),
        blur: number(&placed.own, "blur"),
        ..Knobs::default()
    };
    let m = base.tuned(style, &own.over(*knobs));
    Some(Material {
        blur: m.blur * scale,
        ..m
    })
}

/// Makes the user's style (`look.widgets.style`, else `look.style`) the kit's active one, which
/// widgets draw in; `true` when it changed.
fn apply_style(config: &Config) -> bool {
    use glaze_config::look::Style as Look;
    let style = match config
        .look
        .widgets
        .as_ref()
        .and_then(|w| w.style)
        .or(config.look.style)
        .unwrap_or_default()
    {
        Look::Liquid => glaze_ui::Style::Liquid,
        Look::Oneui => glaze_ui::Style::OneUi,
        Look::Fluent => glaze_ui::Style::Fluent,
        Look::Solid => glaze_ui::Style::Solid,
        Look::Mono => glaze_ui::Style::Mono,
    };
    let changed = glaze_ui::theme::active() != style;
    glaze_ui::theme::set_active(style);
    changed
}
fn palette_accent(config: &Config) -> Color {
    glaze_theme::locate(Some(&config.theme))
        .ok()
        .and_then(|dir| glaze_tweaks::palette::read().filter(|p| p.is_for(&dir)))
        .map_or_else(|| look::accent(None), |p| p.palette.accent)
}
fn load_skin(config: &Config) -> look::Skin {
    let dir = glaze_theme::locate(Some(&config.theme)).ok();
    look::load_skin(dir.as_deref())
}
pub(crate) fn tokens(appearance: &serde_json::Map<String, Value>) -> Tokens {
    let layer =
        serde_json::from_value::<glaze_theme::Appearance>(Value::Object(appearance.clone()))
            .unwrap_or_default();
    let dark = layer.text != Some(TextTone::Dark);
    let accent = match layer.accent {
        Some(Paint::Color(color)) => color.0,
        _ => [220; 3],
    };
    Tokens {
        font: TextStyle::new(layer.font.as_deref().unwrap_or(view::DEFAULT_FAMILY), 14.0),
        colors: Colors { text_dim: Colors::new(dark, accent).text.with_alpha(0.78), ..Colors::new(dark, accent) },
        material: glaze_ui::Material {
            tint: Rgba::rgb8(
                layer.tint.unwrap_or(look::DEFAULT_TINT).0,
                layer.opacity.unwrap_or(0.46),
            ),
        },
        radius: layer.radius.unwrap_or(22.0),
        border: layer.border.unwrap_or(false),
        scale: layer.scale.unwrap_or(1.0),
        ..Tokens::default()
    }
}

/// Resolve ink from the same material sent to the wallpaper engine, over this widget's backdrop.
fn surface_tokens(placed: &glaze_widgets::layout::Placed, skin: &look::Skin, knobs: &Knobs, scale: f32, rect: Rect) -> Tokens {
    let mut tokens = tokens(&placed.appearance);
    if placed.appearance.get("surface").and_then(Value::as_str) == Some("none") { return tokens; }
    let under = crate::glass::tone::backdrop(Some(rect), tokens.colors.text.r > 0.5);
    let material = (placed.appearance.get("surface").and_then(Value::as_str) != Some("solid"))
        .then(|| plate_material(placed, skin, knobs, scale)).flatten();
    let surface = material.map_or_else(|| glaze_ui::theme::over(tokens.material.tint, under), |m| crate::glass::tone::face(&m, under, rect.width().min(rect.height()) / scale));
    tokens.colors.text = crate::glass::tone::ink(surface, 4.5, 0.88);
    tokens.colors.text_dim = crate::glass::tone::ink(surface, 3.0, 0.72);
    tokens.glass = material;
    tokens
}
fn usable_for(monitor: &Monitor, bars: &BarsConfig) -> RectF {
    let scale = monitor.dpi as f64 / 96.0;
    let bars = bars
        .for_monitor(&monitor.device, monitor.primary)
        .unwrap_or_else(|_| bars.clone());
    edit::usable_area(
        RectF {
            x: 0.0,
            y: 0.0,
            width: f64::from(monitor.rect.width) / scale,
            height: f64::from(monitor.rect.height) / scale,
        },
        RectF {
            x: f64::from(monitor.work.x - monitor.rect.x) / scale,
            y: f64::from(monitor.work.y - monitor.rect.y) / scale,
            width: f64::from(monitor.work.width) / scale,
            height: f64::from(monitor.work.height) / scale,
        },
        &bars,
        &monitor.device,
        monitor.primary,
    )
}
pub(crate) fn usable_screen(monitor: &Monitor, bars: &BarsConfig) -> Rect {
    let r = usable_for(monitor, bars);
    let s = monitor.dpi as f32 / 96.0;
    Rect::new(
        monitor.rect.x as f32 + r.x as f32 * s,
        monitor.rect.y as f32 + r.y as f32 * s,
        r.width as f32 * s,
        r.height as f32 * s,
    )
}
fn grid_for_bars(layout: &Layout, monitor: &Monitor, bars: &BarsConfig) -> Grid {
    Grid::new(&layout.grid, layout::icon_cell(), usable_for(monitor, bars))
}
fn screen_rect(grid: &Grid, cell: [u32; 2], size: [u32; 2], monitor: &Monitor) -> Rect {
    let r = grid.rect(cell, size);
    let scale = monitor.dpi as f32 / 96.0;
    Rect::new(
        monitor.rect.x as f32 + r.x as f32 * scale,
        monitor.rect.y as f32 + r.y as f32 * scale,
        r.width as f32 * scale,
        r.height as f32 * scale,
    )
}
fn mode(value: isize, current: bool) -> bool {
    match value {
        0 => false,
        1 => true,
        _ => !current,
    }
}
fn decode_url(ui: &Ui, value: &Value, size: (u32, u32)) -> Option<Arc<glaze_ui::Image>> {
    // Windows can name a cover by every type of its codec: "image/jpeg,image/jpe,image/jpg".
    let data = value.as_str()?.split_once(";base64,")?.1;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    ui.decode_image(&bytes, size).ok().map(Arc::new)
}
fn search_url(query: &str, settings: &serde_json::Map<String, Value>) -> Option<String> {
    let query = query.trim();
    if query.is_empty() {
        return None;
    }
    if !query.contains(char::is_whitespace) {
        if query.starts_with("https://") || query.starts_with("http://") {
            return Some(query.into());
        }
        if !query.contains(':') && query.split('/').next().is_some_and(|s| s.contains('.')) {
            return Some(format!("https://{query}"));
        }
    }
    let engine = match model::string(settings, "engine", "duckduckgo") {
        "google" => WebSearch::Google,
        "bing" => WebSearch::Bing,
        "brave" => WebSearch::Brave,
        "ecosia" => WebSearch::Ecosia,
        "startpage" => WebSearch::Startpage,
        "custom" => {
            let template = model::string(settings, "customUrl", "");
            let web = template.starts_with("https://") || template.starts_with("http://");
            let query = glaze_plugin_weather::http::encode(query);
            return (template.contains("{q}") && web).then(|| template.replace("{q}", &query));
        }
        _ => WebSearch::Duckduckgo,
    };
    crate::web::search(engine, query)
}

fn ctrl_down() -> bool {
    // SAFETY: a read-only key state query on this thread.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) < 0 }
}

/// What each widget says when edit mode is asked for while Glaze holds them.
const HELD_NOTICE: &str = "Resume Glaze to arrange widgets";

fn shift_down() -> bool {
    // SAFETY: a read-only modifier query on the owning input thread.
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) < 0 }
}
fn calendar_start(m: &Model) -> u32 {
    match m.str("weekStart", "auto").as_str() {
        "sunday" => 0,
        "monday" => 1,
        "saturday" => 6,
        _ => time::week_start(),
    }
}
/// `m:ss`, for media positions.
fn media_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// A tiny box-filtered artwork backdrop and an accent. Give colourful regions
/// more weight so black bars and neutral backgrounds don't wash out the accent.
fn artwork_material(image: &glaze_ui::Image) -> (Option<Arc<glaze_ui::Image>>, Option<Rgba>) {
    if image.width == 0 || image.height == 0 {
        return (None, None);
    }
    let (width, height) = (16u32.min(image.width), 16u32.min(image.height));
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    let mut total = [0u64; 4];
    let mut chromatic = [0u64; 4];
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0u64; 4];
            let mut count = 0;
            for py in y * image.height / height..(y + 1) * image.height / height {
                for px in x * image.width / width..(x + 1) * image.width / width {
                    let at = ((py * image.width + px) * 4) as usize;
                    for channel in 0..4 {
                        sum[channel] += u64::from(image.pixels[at + channel]);
                    }
                    count += 1;
                }
            }
            let chroma = (sum[..3].iter().max().unwrap() - sum[..3].iter().min().unwrap()) / count.max(1);
            for channel in 0..4 {
                pixels.push((sum[channel] / count.max(1)) as u8);
                total[channel] += sum[channel];
                chromatic[channel] += sum[channel] * chroma;
            }
        }
    }
    let total = if chromatic[3] > total[3] * 3 { chromatic } else { total };
    let alpha = total[3].max(1) as f32;
    let tint = Rgba::new(
        total[2] as f32 / alpha,
        total[1] as f32 / alpha,
        total[0] as f32 / alpha,
        1.0,
    );
    (
        Some(Arc::new(glaze_ui::Image {
            width,
            height,
            pixels,
        })),
        (total[3] != 0).then_some(tint),
    )
}

// The live fixture builds a host-independent grid using the standard bar geometry.
#[cfg(test)]
fn grid_for(layout: &Layout, monitor: &Monitor) -> Grid {
    let bars = BarsConfig::parse("{}").expect("default bar config");
    grid_for_bars(layout, monitor, &bars)
}

/// Moves built-in integration widgets onto their plugin faces (`glaze_widgets::faces`), keeping
/// the file as it was beside it (`widgets.json.faces`) before the first moved write.
fn moved_faces(layout: &mut Layout, path: &std::path::Path) -> bool {
    use glaze_widgets::faces;
    let moved = discord_migration::migrate(layout) | faces::migrate(layout, faces::MOVED, faces::face_installed);
    if moved && let Ok(bytes) = std::fs::read(path) {
        let _ = files::backup_tagged(path, "faces", &bytes);
    }
    moved
}

#[cfg(test)]
mod left_button_tests {
    use super::left_button;
    use glaze_ui::{Button, Event, HitId, Point, Pointer};

    /// Runs `events` over hit `row` and counts the clicks that fire.
    fn clicks(events: &[Event], single: bool) -> usize {
        let row: HitId = 800_002;
        let mut pressed = None;
        events.iter().filter(|e| left_button(&mut pressed, e, Some(row), single) == Some(row)).count()
    }

    #[test]
    fn one_click_one_action() {
        let p = Pointer { at: Point::new(10.0, 10.0), screen: (10, 10) };
        let (press, release, double) = (Event::Press(p, Button::Left), Event::Release(p, Button::Left), Event::DoubleClick(p, Button::Left));
        assert_eq!(clicks(&[press, release], true), 1);
        assert_eq!(clicks(&[release, press, release, release], true), 1, "button-ups with no press of ours");
        // What a double-click delivers: down, up, then WM_LBUTTONDBLCLK (a press and a double-click), up.
        let double_click = [press, release, press, double, release];
        assert_eq!(clicks(&double_click, true), 1, "a plugin widget's double-click is one action");
        assert_eq!(clicks(&double_click, false), 2, "built-in widgets keep two");
        let mut pressed = None;
        left_button(&mut pressed, &press, Some(1), true);
        assert_eq!(left_button(&mut pressed, &release, Some(2), true), None, "released over another hit");
    }
}

#[cfg(test)]
mod presence_tests {
    use super::Presence;

    #[test]
    fn widgets_out_of_sight_keep_their_glass_and_only_the_layout_withdraws_it() {
        // Covered by a maximized app, locked or displays off: hidden, plate kept.
        assert_eq!(Presence::of(true, true), Presence::Suspended);
        assert_eq!(Presence::of(true, false), Presence::Shown);
        // Removed, too big for its display, or an overlay turned off: no window, no plate.
        assert_eq!(Presence::of(false, false), Presence::Off);
        assert_eq!(Presence::of(false, true), Presence::Off);
    }
}
