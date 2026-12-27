//! Native top bar and dock. Windows services live in `glaze-bars`; UI and motion live here.
mod bar;
mod blend;
mod code;
mod dropping;
pub mod jump_menu;
pub(crate) mod icons;
pub(crate) mod look;
mod lift;
mod live;
mod maximized;
#[cfg(test)]
mod module_tests;
pub(crate) mod modules;
pub(crate) mod motion;
pub mod plugin_modules;
pub mod plugin_style;
mod preview;
pub(crate) mod readings;
pub(crate) mod services;
mod explorer;
mod sprites;
mod styling;
mod studio_labels;
mod switcher;
#[cfg(test)]
mod tests;
pub(crate) mod tray_icons;
mod tray_menu;
pub(crate) mod view;

use crate::{flyouts, glass};
use anyhow::Result;
use bar::Bar;
use glaze_bars::flyouts::winkey::Sound;
use glaze_bars::{
    self as providers, BarsConfig, Module, ModuleRef, TaskbarMode,
    actions::{BarKind, bar_modules, Button as TrayButton, Direction, MediaAction, PowerAction},
    config::{self, Action, AppClick, AppMiddle, AppWheel, BuiltinAction, Clicks, Extra, Filled, FolderClick, Pinned, Trigger},
    events::{self, Broadcast},
    style::Family,
    system,
    flyouts::winkey::{Switch, WinKey},
    taskbar::{JournalLease, Wanted},
    trash::{self, TrashWatch},
    tray_data::Click,
};
use glaze_config::Config;
use glaze_desktop::{Monitor, fullscreen_app_monitor, monitor_infos, startup};
use glaze_theme::{Appearance, LoadedTheme};
use glaze_ui::{
    Button, Entry, Event, Image, Menu, Outcome, Point, Rect, Screen, SurfaceId, Ticker, Ui, screen_at,
};
pub use modules::NAMED as BUTTON_ICONS;
pub(crate) use modules::{left as time_left, tone};
pub(crate) use readings::{Timer, ring};
pub use services::OpenWindow;
use live::Live;
use glaze_bars::flyouts::notifications::Notification;
use glaze_bars::flyouts::toast;
use services::Services;
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};
use view::Target;

/// Fullscreen apps keep a dock edge available; lock, display-off and games suppress it.
fn hidden_for_fullscreen(kind: BarKind, asleep: bool, fullscreen: bool, game: bool) -> bool {
    asleep || (fullscreen && (kind != BarKind::Dock || game))
}

/// Whether `TaskbarCreated` came from an actual Explorer restart or taskbar rebuild rather than
/// a delayed self-broadcast or another application while Explorer's primary taskbar stayed intact.
fn explorer_restarted(previous: Option<(isize, u32)>, current: Option<(isize, u32)>) -> bool {
    match (previous, current) {
        (Some(old), Some(now)) => old != now,
        _ => true,
    }
}

/// Where the window switcher opens: the monitor of the window in front, else the pointer's.
fn switcher_screen(front: Option<isize>) -> Screen {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};
    let (mut rect, mut at) = (RECT::default(), POINT::default());
    // SAFETY: read-only queries into locals; a stale handle just fails.
    unsafe {
        match front {
            Some(front) if GetWindowRect(system::hwnd(front), &mut rect).is_ok() => {
                at = POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 };
            }
            _ => _ = GetCursorPos(&mut at),
        }
    }
    screen_at(at.x, at.y)
}

/// Whether the display topology (count, device names, bounds, DPI, or primary role) changed.
pub(crate) fn monitors_changed(old: &[Monitor], current: &[Monitor]) -> bool {
    old.len() != current.len()
        || current.iter().any(|m| {
            !old.iter().any(|prev| {
                prev.device == m.device
                    && prev.rect == m.rect
                    && prev.dpi == m.dpi
                    && prev.primary == m.primary
            })
        })
}

/// Resolves the desired Explorer taskbar state from the durable bars set.
fn wanted_taskbar_for(
    config: &BarsConfig,
    any_durable: bool,
    has_durable_dock: bool,
) -> Wanted {
    Wanted {
        mode: if !any_durable {
            TaskbarMode::Keep
        } else if has_durable_dock
            && config
                .raw()
                .get("taskbar")
                .and_then(|v| v.get("mode"))
                .is_none()
        {
            TaskbarMode::Hide
        } else {
            config.taskbar_mode()
        },
        alignment: config.taskbar.alignment,
    }
}

/// Whether `at` (in bar-local coordinates) lies on any visible surface shape or interactive hit.
fn bar_contains_point(bar: &Bar, at: Point) -> bool {
    bar.frame.shapes.iter().any(|(r, _)| r.contains(at)) || bar.frame.hit_at(at).is_some()
}
use windows::Win32::{
    Foundation::HANDLE,
    UI::{
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
        WindowsAndMessaging::{IsIconic, MSG},
    },
};

#[derive(Clone)]
enum Command {
    Jump(providers::jump_list::Launch),
    Close(isize),
    CloseAll(Vec<isize>),
    /// A small live picture of a window on top.
    Live(isize),
    /// Whether the windows of a program arrange themselves with the others.
    Arrange { exe: String, on: bool },
    EndTask(system::EndTask),
    Launch(String),
    Pin(Pinned),
    Unpin(String),
    UnpinTray(providers::tray_data::TrayItem),
    EmptyTrash,
    /// Shows one of the dock's extras, or takes it away.
    ToggleExtra(Extra),
    Timer(TimerDo),
    ShowDesktop,
    /// Studio at one of its settings.
    Setting(&'static str),
}

/// What the timer's menu and the home panel's buttons do; the numbers are minutes.
#[derive(Clone, Copy)]
pub enum TimerDo {
    Start(u64),
    Add(u64),
    Pause,
    Stop,
}

impl TimerDo {
    fn entries(timer: Option<&readings::Timer>) -> Vec<Entry<Command>> {
        let entry = |name: &str, what| Entry::action(name, Command::Timer(what));
        let mut entries = Vec::new();
        if let Some(timer) = timer {
            if !timer.over() {
                entries.push(entry(if timer.paused() { "Go on" } else { "Pause" }, Self::Pause));
                entries.push(entry("5 more minutes", Self::Add(5)));
            }
            entries.push(entry("Stop", Self::Stop));
            entries.push(Entry::Separator);
        }
        for (minutes, name) in [
            (1, "1 minute"),
            (5, "5 minutes"),
            (10, "10 minutes"),
            (15, "15 minutes"),
            (25, "25 minutes"),
            (45, "45 minutes"),
            (60, "1 hour"),
        ] {
            entries.push(entry(name, Self::Start(minutes)));
        }
        entries
    }
}
struct JumpPending {
    rx: std::sync::mpsc::Receiver<JumpUpdate>,
    basic: Vec<Entry<Command>>,
}
struct JumpUpdate {
    sections: Vec<providers::jump_list::Section>,
    app_icon: Option<std::sync::Arc<providers::jump_list::Icon>>,
    complete: bool,
}

fn jump_icon(icon: &providers::jump_list::Icon) -> glaze_ui::MenuIcon {
    glaze_ui::MenuIcon::Image(std::sync::Arc::new(glaze_ui::Image {
        width: icon.width, height: icon.height, pixels: icon.pixels.clone(),
    }))
}

fn jump_entries(sections: Vec<providers::jump_list::Section>) -> Vec<Entry<Command>> {
    jump_menu::rows(sections,Command::Jump)
}
struct Press {
    bar: usize,
    at: Point,
    target: Target,
    dragging: bool,
}

type PinEdit = Box<dyn FnOnce(&mut Vec<Pinned>)>;

/// Explorer can take the bars' space back without telling: look now and then.
const RECOVERY: Duration = Duration::from_secs(30);

pub struct Bars {
    studio_active: bool,
    studio_config: Option<BarsConfig>,
    studio_look: Option<glaze_config::Look>,
    studio_theme: Option<Option<LoadedTheme>>,
    studio_image_root: Option<(Option<String>, std::path::PathBuf)>,
    studio_stamp: (Option<u64>, u64, Option<u64>),
    studio_dock_pending: bool,
    studio_dock_applied: Instant,
    studio_frame: Duration,
    bars: Vec<Bar>,
    monitors: Vec<Monitor>,
    services: Services,
    config: BarsConfig,
    owner: Option<explorer::Owner>,
    repair: bool,
    reload_theme: bool,
    broadcast: Option<Broadcast>,
    _control: Option<glaze_desktop::ControlWindow>,
    trash: Option<TrashWatch>,
    trash_read: Option<services::Latest<bool>>,
    system_pins: Vec<Pinned>,
    pins_ready: bool,
    pending_pins: Vec<PinEdit>,
    pin_read: services::Latest<Vec<Pinned>>,
    ticker: Ticker,
    images: view::Images,
    menu: Option<Menu<Command>>,
    menu_anchor: Option<(SurfaceId,Option<u32>)>,
    jump_pending: Option<JumpPending>,
    tray_menu: Option<tray_menu::Host>,
    press: Option<Press>,
    watches: Vec<glaze_fswatch::Watch>,
    theme_watch: Option<glaze_fswatch::Watch>,
    appearance: Appearance,
    theme_glass: Option<glaze_theme::Liquid>,
    system: providers::accent::System,
    published: BTreeMap<String, Vec<glass::Plate>>,
    config_due: Option<Instant>,
    display_due: Option<Instant>,
    reservation_due: Option<Instant>,
    recovery_due: Option<Instant>,
    maximized_due: Option<Instant>,
    /// Started with the first bar that blends into full windows.
    blend: Option<blend::Reader>,
    explorer_due: Option<Instant>,
    /// Last observed Explorer `Shell_TrayWnd` `(hwnd, pid)` to filter self-inflicted broadcasts.
    explorer: Option<(isize, u32)>,
    /// It started or ended since [`take_explorer_change`](Self::take_explorer_change).
    explorer_changed: bool,
    /// The displays or what windows may cover of them did since [`take_display_change`](Self::take_display_change).
    displays_changed: bool,
    rehide_due: Option<Instant>,
    asleep: bool,
    display_off: bool,
    locked: bool,
    fullscreen: Option<String>,
    /// Windows seen in front in full screen that still are, in front or not.
    full_windows: Vec<isize>,
    /// The displays where the frontmost window that fills them is one of those.
    full_displays: Vec<String>,
    last_wheel: Option<Instant>,
    /// The part of a notch that a touchpad has turned so far.
    turned: i32,
    /// A click that waits to see whether a second one makes it a double click.
    single_due: Option<Single>,
    /// The second click of a double click is still held down.
    doubled: bool,
    preview: Option<preview::Preview>,
    preview_due: Option<(Instant, usize, String)>,
    preview_close: Option<Instant>,
    drag: Option<dropping::Dragged>,
    /// The windows that take drops now.
    drop_windows: Vec<isize>,
    /// Whether the shelf has something on it, or something for it is on its way: it is on a bar
    /// then, also where nobody put it.
    shelf_out: bool,
    switcher: Option<switcher::Switcher>,
    tooltip: Option<glaze_ui::Surface>,
    tooltip_due: Option<(Instant, usize, u32)>,
    /// When the shown tooltip started fading in.
    tooltip_fade: Option<Instant>,
    warm_due: Option<(Instant, usize, u32)>,
    game_active: bool,
}

struct Single {
    at: Instant,
    bar: usize,
    target: Option<Target>,
    point: (i32, i32),
}

/// Keeps startup failures reversible before `Bars` owns the journal.
pub struct Startup {
    config: Option<BarsConfig>,
}
impl Drop for Startup {
    fn drop(&mut self) {
        if self.config.is_some() {
            let (done, stopped) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                if let Ok(_lease) = JournalLease::acquire() {
                    let _ = providers::replay();
                }
                let _ = done.send(());
            });
            let _ = stopped.recv_timeout(Duration::from_millis(500));
        }
    }
}
pub fn prepare() -> Result<Startup> {
    let config = or_defaults(load_config(&[]), &[])?;
    startup::ready("shell", "config_ms");
    let startup = Startup {
        config: Some(config),
    };
    Ok(startup)
}

/// Live bars and Studio projections use the same precedence, glass and monitor sampling.
struct BarAppearance<'a> {
    base: &'a Appearance,
    glass: Option<glaze_theme::Liquid>,
    desktop: &'a glaze_config::Look,
    system: &'a providers::accent::System,
    text: &'a glaze_ui::Text,
    battery: bool,
    /// Whether Glaze's wallpaper runs, which draws the bars' glass where Windows can't.
    wallpaper: bool,
}

impl BarAppearance<'_> {
    fn tokens(&self, kind: BarKind, config: &BarsConfig, monitor: &Monitor, preview: Option<&look::Tokens>) -> look::Tokens {
        self.tokens_as(kind, config, monitor, preview, None, None)
    }

    /// The bar's look while a window fills its display, where the user gave it one of its own.
    /// `window`: the color that window has beside the bar, once read.
    fn filled(&self, kind: BarKind, config: &BarsConfig, monitor: &Monitor, window: Option<glaze_ui::Rgba>) -> Option<look::Tokens> {
        let filled = match kind {
            BarKind::Top => config.top.maximized,
            BarKind::Dock => config.dock.maximized,
        };
        filled.map(|filled| self.tokens_as(kind, config, monitor, None, Some(filled), window))
    }

    fn tokens_as(
        &self,
        kind: BarKind,
        config: &BarsConfig,
        monitor: &Monitor,
        preview: Option<&look::Tokens>,
        filled: Option<Filled>,
        window: Option<glaze_ui::Rgba>,
    ) -> look::Tokens {
        let (surface, bar_key, mut look, animation, band) = match kind {
            BarKind::Top => ("top-bar", "top", config.top.look.clone(), &config.top.animation, config.top.band()),
            BarKind::Dock => ("dock", "dock", config.dock.look.clone(), &config.dock.animation, config.dock.band()),
        };
        let performance = config.performance.active(self.battery);
        let mut appearance = config.appearance.over(self.base);
        look::appearance_layer(config, bar_key, &mut look, &appearance);
        look::glass_layer(config, bar_key, &mut look, self.glass);
        crate::look::settings::bar(self.desktop, glass::Family::Bars, config, bar_key,
            &mut look, &mut appearance, self.system, self.text);
        let colors = plugin_style::patch_look(surface, bar_key, config.raw(), &mut look, &mut appearance);
        // The top bar paints the window's color over its whole band; a dock over its own plate.
        let blends = filled == Some(Filled::Blend);
        let spread = blends && kind == BarKind::Top;
        if let Some(filled) = filled {
            look.transparent = Some(filled == Filled::Transparent || spread);
            if filled != Filled::Transparent {
                look.background = None;
            }
        }
        let mut tokens = look::Tokens::resolve_settings(&look, &appearance, self.system, self.desktop, self.text);
        if blends || filled == Some(Filled::Solid) {
            let surface = tokens.fill.unwrap_or(tokens.theme.color.surface);
            let fill = window.filter(|_| blends).unwrap_or(surface.with_alpha(1.0));
            tokens.fill = Some(fill);
            tokens.blend = spread.then_some(fill);
            tokens.text_shadow &= !spread;
        }
        let glassless = !self.wallpaper && !glaze_ui::glass::synchronous();
        if performance || blends || glassless || filled == Some(Filled::Solid) {
            tokens.material = None;
            tokens.theme.glass = None;
        }
        tokens.native_frost = tokens.material.is_some() && glaze_ui::glass::synchronous();
        tokens.backdrop = preview.and_then(|t| t.backdrop);
        let thickness = (band as f32 * monitor.dpi as f32 / 96.0 * tokens.scale).round() as i32;
        let rect = providers::appbar::settle(monitor.rect, bar::edge(kind, config), thickness);
        let auto_ink = matches!(self.desktop.text.tone, None | Some(glaze_config::look::Tone::Auto))
            && !look::explicit_look(config, bar_key, "/scheme")
            && config.appearance.text.is_none();
        let rect = Rect::new(rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32);
        if let Some(fill) = tokens.blend {
            tokens.backdrop = Some((rect, tokens.theme.dark(), fill));
        }
        if !tokens.bare || auto_ink || spread {
            tokens.adapt_ink(&look, Some(rect));
        }
        tokens.explicit_radius |= look::explicit_look(config, bar_key, "/radius");
        plugin_style::colors(&colors, config.raw(), &mut tokens.theme.color);
        tokens.cache_config(&look, config);
        if self.desktop.shape.edge == Some(false) {
            tokens.styles.rim = None;
        }
        if preview.is_none() {
            let mut popup_look = look.clone();
            look::popup_font(config, bar_key, &mut popup_look);
            let mut popup_appearance = appearance.clone();
            crate::look::settings::bar(self.desktop, glass::Family::Menus, config, bar_key, &mut popup_look, &mut popup_appearance, self.system, self.text);
            let knobs = crate::glass::knobs(self.desktop, crate::glass::Family::Menus);
            let mut popup_look = crate::flyouts::look::Look::resolve_settings(
                &popup_look,
                &popup_appearance,
                self.system,
                &knobs,
                self.desktop,
                self.text,
            );
            popup_look.drop_missing_glass(self.desktop, performance);
            let mut popup = popup_look.menu_tokens();
            look::glass_fade(
                &mut popup.glass_style,
                motion::resolve(
                    animation,
                    kind == BarKind::Dock,
                    motion::Leaf::Open,
                    self.system.animations,
                    performance,
                ),
                motion::presentation(animation, kind == BarKind::Dock, motion::Leaf::Open),
            );
            tokens.popup = Some(popup);
        }
        let dock = kind == BarKind::Dock;
        look::glass_fade(
            &mut tokens.glass_style,
            motion::resolve(animation, dock, motion::Leaf::Show, self.system.animations, performance),
            motion::presentation(animation, dock, motion::Leaf::Show),
        );
        tokens
    }
}

impl Bars {
    /// Present the bars before starting Explorer services, hooks or provider workers.
    pub fn new(ui: &mut Ui, mut startup: Startup) -> Result<Self> {
        let mut config = startup.config.as_ref().unwrap().clone();
        let services = Services::new()?;
        startup::ready("shell", "services_ms");
        let pin_read = services::Latest::new(services.waker.clone(), || services::default_pins);
        pin_read.refresh();
        // Normally a few milliseconds: the dock then starts whole.
        let system_pins = pin_read.finish(Duration::from_millis(150));
        if let Some(pins) = &system_pins {
            config = or_defaults(load_config(pins), pins)?;
        }
        let mut bars = Self {
            images: view::Images::live(services.waker.clone()),
            pin_read,
            pins_ready: system_pins.is_some(),
            system_pins: system_pins.unwrap_or_default(),
            pending_pins: Vec::new(),
            trash_read: None,
            studio_active: false,
            studio_config: None,
            studio_look: None,
            studio_theme: None,
            studio_image_root: None,
            studio_stamp: (None, 0, None),
            studio_dock_pending: false,
            studio_dock_applied: Instant::now(),
            studio_frame: glaze_ui::display_frame(),
            bars: vec![],
            monitors: vec![],
            services,
            config,
            owner: None,
            repair: false,
            reload_theme: false,
            broadcast: None,
            _control: None,
            trash: None,
            ticker: Ticker::new()?,
            menu: None,
            menu_anchor: None,
            jump_pending: None,
            tray_menu: None,
            press: None,
            watches: vec![],
            theme_watch: None,
            appearance: Appearance::default(),
            theme_glass: None,
            system: providers::accent::read(),
            published: BTreeMap::new(),
            config_due: None,
            display_due: None,
            reservation_due: None,
            recovery_due: Some(Instant::now() + RECOVERY),
            maximized_due: None,
            blend: None,
            explorer_due: None,
            explorer: providers::taskbar::explorer_identity(),
            explorer_changed: false,
            displays_changed: false,
            rehide_due: None,
            asleep: false,
            display_off: false,
            locked: false,
            fullscreen: None,
            full_windows: Vec::new(),
            full_displays: Vec::new(),
            last_wheel: None,
            turned: 0,
            single_due: None,
            doubled: false,
            preview: None,
            preview_due: None,
            preview_close: None,
            drag: None,
            drop_windows: Vec::new(),
            shelf_out: false,
            switcher: None,
            tooltip: None,
            tooltip_due: None,
            tooltip_fade: None,
            warm_due: None,
            game_active: false,
        };
        bars.read_theme();
        startup::ready("shell", "theme_ms");
        bars.reconcile(ui)?;
        startup::ready("shell", "surfaces_ms");
        bars.paint(ui, Instant::now())?;
        startup::ready("shell", "bars_painted_ms");
        // Pool popup HWNDs after first paint so neither bar startup nor a cold click pays for them.
        bars.tray_menu = tray_menu::Host::new()
            .inspect_err(|e| log::warn!("tray menu: {e:#}"))
            .ok();
        bars.menu = Menu::new("Dock commands").ok();
        bars.tooltip = glaze_ui::Surface::new_deferred_accessibility(
            glaze_ui::Kind::Popup { activate: false },
            "Module description",
            glaze_ui::Role::Tooltip,
        )
        .ok();
        if let Some(tip) = &bars.tooltip {
            tip.set_click_through(true);
        }
        bars.owner = Some(explorer::Owner::start(bars.services.waker.clone())?);
        startup.config = None;
        bars.broadcast = Some(Broadcast::new()?);
        bars.services.start();
        bars._control =
            glaze_desktop::ControlWindow::new(windows::core::w!("glaze.bars.control"))
                .inspect_err(|e| log::warn!("bar power/session notifications: {e:#}"))
                .ok();
        for bar in &mut bars.bars {
            bar.reserve();
        }
        bars.sync_explorer();
        bars.services.refresh_apps();
        bars.subscribe();
        bars.update_items();
        bars.watch();
        Ok(bars)
    }

    pub fn handles(&self) -> Vec<HANDLE> {
        std::iter::once(self.ticker.handle())
            .chain(self.services.handles())
            .collect()
    }

    /// Resolved configuration shared with the shell's panels.
    pub fn config(&self) -> &BarsConfig {
        &self.config
    }

    /// A popup outside the currently rendered bar that contains this screen point.
    pub fn menu_attachment_at(&self,point:(i32,i32))->Option<glaze_ui::menu::Attachment> {
        self.bars.iter().find_map(|bar|bar.menu_attachment(point).map(|(a,_)|a))
    }
    /// Resolve launcher shortcut pins on the existing STA icon worker, just like dock pins.
    pub fn describe_pin(&mut self, path: &str) -> Option<providers::icons::Described> {
        self.services
            .icons
            .get(&providers::icons::Source::Path(path.to_owned()))
            .cloned()
    }
    /// The windows of the taskbar, the one used last first within its app.
    pub fn open_windows(&mut self) -> Vec<OpenWindow> {
        self.services.open_windows()
    }
    /// What the weather module last read; none while no bar shows it.
    pub fn weather(&self) -> Option<&readings::Weather> {
        self.services.model.more.weather.as_ref()
    }
    /// The AI subscriptions as the limits module last read them; none while no bar shows it.
    pub fn limits(&self) -> &[glaze_config::limits::Account] {
        &self.services.model.more.limits
    }
    /// A limit that just got short, once: whose, and what of it.
    pub fn take_short(&mut self) -> Option<(String, String)> {
        self.services.model.more.short.take()
    }
    pub fn can_open_flyouts(&self) -> bool {
        !self.asleep && self.bars.iter().any(Bar::shows_content)
    }
    /// Whether Explorer (or `glaze-logon` in its place) started anew since the last call.
    pub fn take_explorer_change(&mut self) -> bool {
        std::mem::take(&mut self.explorer_changed)
    }

    pub fn take_display_change(&mut self) -> bool {
        std::mem::take(&mut self.displays_changed)
    }
    /// Win and a number: the dock's app at `place`. Its window comes to the front, then the next
    /// of its windows, and one alone goes away again.
    pub fn dock_app(&mut self, place: usize) {
        let Some(index) = self.bars.iter().position(|b| b.kind == BarKind::Dock) else { return };
        let Some(app) = self.bars[index].items.get(place).cloned() else { return };
        match (app.windows.as_slice(), app.windows.iter().find(|w| w.active)) {
            ([], _) => self.open_item(index, &app),
            ([first, ..], None) => _ = system::activate(system::hwnd(first.hwnd)),
            ([only], Some(_)) => system::minimize(system::hwnd(only.hwnd)),
            _ => {
                if let Some(next) = cycle_window_hwnd(&app.windows, true) {
                    system::activate(system::hwnd(next));
                }
            }
        }
        self.services.refresh_apps();
        self.update_items();
    }

    /// A click on a dock item without a window: a folder shows what is newest in it, all else opens.
    fn open_item(&mut self, index: usize, item: &providers::apps::Item) {
        let bar = &mut self.bars[index];
        if bar.config.dock.folders != FolderClick::Open
            && let Some(folder) = dropping::folder(item)
        {
            let origin = bar.origin();
            let at = bar.frame.targets.iter().position(|t| matches!(t, Target::Dock(i) if i.key == item.key));
            let hit = at.and_then(|at| bar.frame.list.hits.iter().find(|hit| hit.id as usize == at + 1));
            let anchor = hit.map_or_else(Rect::default, |hit| hit.rect.offset(origin.0 as f32, origin.1 as f32));
            flyouts::open(flyouts::folder::kind(folder), anchor, &bar.monitor);
            return;
        }
        bar.animate_item(item.key.clone(), true, Instant::now());
        system::open(item.path.clone());
    }

    /// What a click on a folder in the dock shows, chosen in its panel.
    pub fn set_folders(&mut self, folders: FolderClick) {
        if let Err(e) = config::path().and_then(|path| config::set_field(&path, "dock", "folders", folders)) {
            log::warn!("changing how the dock shows folders: {e:#}");
        }
        self.config_changed();
    }

    /// The upper edge of the dock at the bottom of `monitor`, on the screen.
    pub fn dock_top(&self, monitor: &Monitor) -> Option<i32> {
        self.bars
            .iter()
            .filter(|b| b.kind == BarKind::Dock && b.monitor.device == monitor.device)
            .filter_map(Bar::upper_edge)
            .min()
            .filter(|top| *top > monitor.rect.y + monitor.rect.height / 2)
    }
    /// Whether a live pill on `monitor` is there to say what changed.
    pub fn has_live(&self, monitor: &Monitor) -> bool {
        self.bars.iter().any(|b| {
            b.monitor.device == monitor.device
                && b.shows_content()
                && bar_modules(b.kind, &b.config).any(|m| *m == ModuleRef::Builtin(Module::Live))
        })
    }
    /// A volume key was pressed: the live pill shows where it stands.
    pub fn hear(&mut self) {
        self.services.hear();
        self.dirty();
    }
    /// Whether a live pill is on any screen.
    pub fn live(&self) -> bool {
        self.bars.iter().any(|b| self.has_live(&b.monitor))
    }
    /// Whether the live pill says this one. `alone`: nobody else shows it.
    pub fn says(&self, note: &Notification, alone: bool) -> bool {
        use glaze_bars::config::Messages;
        let live = ModuleRef::Builtin(Module::Live);
        let set = self.bars.iter().find_map(|b| b.config.modules.get(&live)?.messages);
        match set.unwrap_or(if alone { Messages::All } else { Messages::Codes }) {
            Messages::All => true,
            Messages::Codes => code::find(&note.title, &note.body).is_some(),
            Messages::Off => false,
        }
    }
    /// A new notification, for the live pill.
    pub fn tell(&mut self, note: Notification, icon: Option<Arc<Image>>) {
        let code = code::find(&note.title, &note.body);
        let until = Instant::now() + if code.is_some() { live::CODED } else { live::SAID };
        self.services.model.more.message = Some(readings::Message { note, icon, code, copied: false, until });
        self.dirty();
    }
    pub fn timer(&self) -> Option<&Timer> {
        self.services.model.more.timer.as_ref()
    }
    /// Starts the bar's timer, where one can be seen and none runs. Whether it did.
    pub fn start_timer(&mut self, name: &str, length: Duration) -> bool {
        let shows = |b: &Bar| {
            b.shows_content() && bar_modules(b.kind, &b.config).any(|m| matches!(m, ModuleRef::Builtin(Module::Live | Module::Timer)))
        };
        let more = &mut self.services.model.more;
        if more.timer.as_ref().is_some_and(|t| !t.over()) || !self.bars.iter().any(shows) {
            return false;
        }
        let now = Instant::now();
        more.timer = Some(readings::Timer::start(name, length, now));
        self.services.sources.count(now, more);
        self.dirty();
        true
    }
    /// The Clock app's timers changed: the next one shows unless the bar has its own.
    pub fn follow_clock(&mut self) {
        let more = &mut self.services.model.more;
        let shown = more.timer.as_ref().map(|t| t.item);
        if shown == Some(None) {
            return;
        }
        let file = glaze_config::dir().ok().and_then(|dir| std::fs::read_to_string(dir.join("clock.json")).ok());
        let now = Instant::now();
        let ms = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as i64;
        more.timer = file.and_then(|file| readings::Timer::of_clock(&file, shown.flatten(), now, ms));
        if shown.is_some() || more.timer.is_some() {
            self.services.sources.count(now, more);
            self.dirty();
        }
    }
    pub fn external_foreground(&self) -> isize {
        self.services.model.foreground.unwrap_or(0)
    }
    pub fn timeout(&self) -> u32 {
        self.next_deadline().map_or(u32::MAX, |(at, _)| {
            services::wait_ms(at.saturating_duration_since(Instant::now()))
        })
    }
    /// Time (and CPU cycles, while counted) spent in each part of [`tick`](Self::tick) since the
    /// last call (diagnostics).
    pub fn take_tick_costs() -> Vec<(&'static str, Duration, u64)> {
        TICK_COSTS.with_borrow_mut(std::mem::take)
    }
    /// Cumulative stats samples, displayed changes, sampler microseconds and all bar repaints.
    pub fn stats_counts(&self) -> (u64, u64, u64, u64) {
        let (samples, changed, micros) = self.services.stats_costs;
        (samples, changed, micros, bar::total_repaints())
    }
    /// Whether `hwnd` is one of the bars' own windows (a bar, an island or the edge strip). The
    /// shell loop uses it to tell pointer moves over the bars and dock from everything else.
    pub fn owns_hwnd(&self, hwnd: windows::Win32::Foundation::HWND) -> bool {
        self.bars.iter().any(|b| b.owns_hwnd(hwnd))
    }
    /// Whether a bar is on its way in or out. Work that can wait does, so that it moves evenly.
    pub fn sliding(&self) -> bool {
        self.bars.iter().any(Bar::sliding)
    }
    /// Which deadline [`timeout`](Self::timeout) waits for, for the shell loop's wake counts.
    pub fn timeout_source(&self) -> &'static str {
        self.next_deadline().map_or("bars", |(_, source)| source)
    }
    fn next_deadline(&self) -> Option<(Instant, &'static str)> {
        [
            (self.config_due, "bars.config"),
            (self.display_due, "bars.display"),
            (self.reservation_due, "bars.reservation"),
            (self.recovery_due, "bars.recovery"),
            (self.maximized_due, "bars.maximized_settle"),
            (self.blend.as_ref().and_then(|b| b.due), "bars.blend"),
            (self.explorer_due, "bars.explorer"),
            (self.rehide_due, "bars.rehide"),
            (self.services.deadline(), "bars.services"),
            (self.preview_due.as_ref().map(|p| p.0), "bars.preview"),
            (self.preview_close, "bars.preview_close"),
            (self.drag.as_ref().and_then(dropping::Dragged::due), "bars.drag"),
            (self.switcher.as_ref().and_then(switcher::Switcher::due), "bars.switcher"),
            (self.tooltip_due.map(|t| t.0), "bars.tooltip"),
            (self.warm_due.map(|t| t.0), "bars.warm"),
            (self.single_due.as_ref().map(|c| c.at), "bars.single_click"),
            (self.bars.iter().filter_map(Bar::hide_deadline).min(), "bars.hide"),
            (self.bars.iter().filter_map(Bar::maximized_deadline).min(), "bars.maximized"),
        ]
        .into_iter()
        .filter_map(|(at, name)| Some((at?, name)))
        .min_by_key(|d| d.0)
    }
    pub fn config_changed(&mut self) {
        self.reload_theme = true;
        self.config_due = Some(Instant::now() + Duration::from_millis(100));
    }

    /// Thread messages from the services' hidden broadcast/reservation windows.
    pub fn message(&mut self, msg: &MSG) -> bool {
        if !msg.hwnd.is_invalid() {
            return false;
        }
        let now = Instant::now();
        match msg.message {
            providers::wake::WM_WAKE => {}
            events::APPBAR => {
                if msg.wParam.0 as u32 == windows::Win32::UI::Shell::ABN_POSCHANGED {
                    self.display_due
                        .get_or_insert(now + Duration::from_millis(50));
                }
            }
            events::DISPLAY => {
                self.display_due
                    .get_or_insert(now + Duration::from_millis(150));
            }
            events::EXPLORER => {
                if !providers::tray_host::own_broadcast() {
                    self.explorer_due = Some(now + Duration::from_secs(1));
                }
            }
            events::SETTINGS => {
                // Every setting any app changes is announced like this (a tweak tool or
                // Settings can send dozens a second); the shell follows only these values.
                let system = providers::accent::read();
                if system != self.system {
                    self.system = system;
                    self.config_changed();
                    crate::inbox::post(crate::inbox::WM_CONFIG, 0);
                }
            }
            events::TIME => self.services.clock_due = Some(now),
            events::POWER => {
                self.services.model.battery = system::battery();
                self.recovery_due = Some(now);
                self.display_due.get_or_insert(now + Duration::from_millis(150));
                self.dirty();
            }
            events::TRASH => {
                if let Some(source) = &self.trash_read { source.refresh(); }
            }
            events::SHELL => {
                if msg.wParam.0 == 0x8006 {
                    self.services.attention.insert(msg.lParam.0);
                    self.update_items();
                    for b in &mut self.bars {
                        let keys: Vec<_> = b
                            .items
                            .iter()
                            .filter(|i| i.windows.iter().any(|w| w.hwnd == msg.lParam.0))
                            .map(|i| i.key.clone())
                            .collect();
                        for key in keys {
                            b.animate_item(key, false, now);
                        }
                    }
                }
                if msg.wParam.0 == 8 {
                    self.services.refresh_apps();
                    self.dirty();
                }
            }
            _ => return false,
        }
        true
    }

    pub fn fact(&mut self, wparam: usize, lparam: isize) {
        use glaze_desktop::hold::Fact;
        match Fact::from_wparam(wparam) {
            Some(Fact::DisplayOff) => self.display_off = lparam != 0,
            Some(Fact::SessionLocked) => self.locked = lparam != 0,
            Some(Fact::OnBattery) if self.config.performance == config::Performance::Auto => {
                self.config_changed();
                crate::inbox::post(crate::inbox::WM_CONFIG, 0);
            }
            _ => {}
        }
        let asleep = self.display_off || self.locked;
        if self.asleep && !asleep {
            self.recovery_due = Some(Instant::now());
            self.display_due = Some(Instant::now() + Duration::from_millis(150));
        } else if asleep {
            self.recovery_due = None;
        }
        self.asleep = asleep;
    }

    /// All drawing is gated by data changes or active animation. The ticker cancels at rest.
    /// Keeps the bars that blend into full windows in those windows' colors.
    fn tick_blend(&mut self, ui: &Ui, windows_changed: bool, now: Instant) {
        if !self.bars.iter().any(Bar::blends) {
            self.blend = None;
            return;
        }
        let started = self.blend.is_none();
        let waker = &self.services.waker;
        let reader = self.blend.get_or_insert_with(|| blend::Reader::new(waker.clone()));
        if started || windows_changed {
            reader.changed(now);
        }
        if services::take_due(&mut reader.due, now) {
            reader.read(self.bars.iter().filter_map(Bar::blend_line).collect());
        }
        let changed = reader.take(now);
        if changed.is_empty() {
            return;
        }
        let shared = Config::load().unwrap_or_default();
        let desktop = shared.look;
        let context = BarAppearance {
            base: &self.appearance,
            glass: self.theme_glass,
            desktop: &desktop,
            system: &self.system,
            text: &ui.text,
            battery: glaze_desktop::on_battery(),
            wallpaper: shared.wallpaper_enabled,
        };
        for bar in self.bars.iter_mut().filter(|b| b.blends() && changed.contains(&b.monitor.device)) {
            let window = reader.color(&bar.monitor.device);
            if let Some(look) = context.filled(bar.kind, &bar.config, &bar.monitor, window) {
                bar.recolor_filled_look(look);
            }
        }
    }
    pub fn tick(&mut self, ui: &mut Ui) {
        let mut at = tick_start();
        if let Some(update) = self
            .jump_pending
            .as_ref()
            .and_then(|p| p.rx.try_recv().ok())
        {
            let mut basic = self.jump_pending.as_ref().unwrap().basic.clone();
            if let Some(icon) = update.app_icon.as_deref() { basic[0] = basic[0].clone().with_icon(jump_icon(icon)); }
            if self.menu.as_ref().is_some_and(Menu::is_open) {
                let mut entries = jump_entries(update.sections);
                if !entries.is_empty() {
                    entries.push(Entry::Separator);
                }
                entries.extend(basic);
                if let Some(menu) = &mut self.menu { let _ = menu.update_entries(ui, entries); }
            }
            if update.complete { self.jump_pending = None; }
        }
        if let Some(menu) = &mut self.tray_menu {
            menu.process(ui,|point|self.bars.iter().find_map(|bar|bar.menu_attachment(point).map(|(a,_)|a)));
        }
        at = tick_spent("tray_menu", at);
        let now = Instant::now();
        if self.single_due.as_ref().is_some_and(|c| c.at <= now)
            && let Some(click) = self.single_due.take()
        {
            self.act(ui, click.bar, click.target, Trigger::Left, click.point);
        }
        self.hover_tick(ui, now);
        self.drag_tick(ui, now);
        at = tick_spent("hover", at);
        let changes = self.services.tick(now);
        self.services.read_cover(ui);
        let loaded = self.images.collect();
        if loaded { self.dirty(); }
        if let Some(full) = self.trash_read.as_ref().and_then(services::Latest::take)
            && full != self.services.model.trash_full {
            self.services.model.trash_full = full;
            self.dirty();
        }
        let pins_changed = if let Some(pins) = self.pin_read.take() {
            self.pins_ready = true;
            let changed = pins != self.system_pins;
            self.system_pins = pins;
            self.save_pins();
            changed
        } else {
            false
        };
        let recovery = services::take_due(&mut self.recovery_due, now);
        if recovery {
            self.recovery_due = (!self.asleep).then_some(now + RECOVERY);
            if !self.asleep {
                let monitors = monitor_infos();
                if monitors_changed(&self.monitors, &monitors) {
                    // Wait for `display_due` to reconcile before repairing app-bar reservations
                    // so bars are never re-reserved against stale monitor rectangles.
                    self.display_due.get_or_insert(now);
                } else {
                    for b in &mut self.bars {
                        if let Some(m) = monitors.iter().find(|m| m.device == b.monitor.device) {
                            b.monitor.work = m.work;
                            self.repair |= b.recover(m.work, now);
                        }
                    }
                }
            }
        }
        let max_config = self.config_due.is_some_and(|at| at <= now);
        // Laying the displays out again asks Explorer for the bars' space anew: not while one slides.
        if self.display_due.is_some_and(|at| at <= now) && self.sliding() {
            self.display_due = Some(now + Duration::from_millis(50));
        }
        let max_display = self.display_due.is_some_and(|at| at <= now);
        at = tick_spent("services", at);
        if changes.theme {
            crate::inbox::post(crate::inbox::WM_CONFIG, 0);
        }
        if changes.config {
            // Coalesce a burst without starving edits during a continuous drag.
            self.config_due.get_or_insert(now + Duration::from_millis(80));
        }
        // A plugin patched or reset a bar's style: restyle in place like a settings change.
        if plugin_style::take_changed() {
            self.config_due.get_or_insert(now);
        }
        // A plugin module drew a new view: repaint (the damage diff keeps it to that item).
        if plugin_modules::take_changed() {
            self.dirty();
        }
        let config_due = services::take_due(&mut self.config_due, now);
        if config_due { self.pin_read.refresh(); }
        if config_due || pins_changed {
            match load_config(&self.system_pins) {
                Ok(config) => {
                    let bars_changed = config.raw() != self.config.raw() || config.dock.pinned != self.config.dock.pinned;
                    let reload = std::mem::take(&mut self.reload_theme) || self.config.icons != config.icons;
                    self.config = config;
                    if reload { self.read_theme(); }
                    if bars_changed { crate::inbox::post(crate::inbox::WM_BARS, 0); }
                    if let Err(e) = self.reconcile(ui) {
                        log::error!("bars: {e:#}");
                    }
                    self.subscribe();
                }
                Err(e) => {
                    log::warn!("bars.json: {e:#}; keeping the last valid config");
                    crate::reports::config_rejected(glaze_telemetry::ConfigFile::Bars);
                }
            }
        }
        if self.wants_shelf() != self.shelf_out {
            self.shelf_out = !self.shelf_out;
            if let Err(e) = self.reconcile(ui) {
                log::error!("bars: {e:#}");
            }
            self.subscribe();
        }
        if services::take_due(&mut self.explorer_due, now) {
            let current = providers::taskbar::explorer_identity();
            if explorer_restarted(self.explorer, current) {
                // TaskbarCreated: Explorer (re)started with new taskbar windows and no app bars.
                self.explorer = current;
                self.explorer_changed = true;
                log::info!(
                    "Explorer restarted: re-registering app bars, the tray and the taskbar mode"
                );
                if let Some(owner) = &mut self.owner { owner.explorer += 1; }
                self.services.tray_host.explorer_restarted();
                self.display_due = Some(now);
            } else {
                log::debug!("ignoring TaskbarCreated while Explorer's taskbar is unchanged");
            }
        }
        if services::take_due(&mut self.display_due, now) {
            let monitors = monitor_infos();
            if monitors_changed(&self.monitors, &monitors) {
                if let Err(e) = self.reconcile(ui) {
                    log::error!("display layout: {e:#}");
                }
                self.subscribe();
            } else {
                for b in &mut self.bars {
                    if let Some(m) = monitors.iter().find(|m| m.device == b.monitor.device) {
                        b.monitor = m.clone();
                    }
                }
            }
            self.repair = true;
            self.displays_changed = true;
        }
        self.repair |= services::take_due(&mut self.reservation_due, now);
        at = tick_spent("due", at);
        if changes.apps {
            self.update_items();
        }
        if !changes.topics.is_empty() {
            for bar in &mut self.bars {
                if !bar.topics().is_disjoint(&changes.topics) {
                    bar.dirty = true;
                }
            }
        }
        at = tick_spent("items", at);
        if changes.apps || changes.moved || changes.windows || (recovery && !self.asleep) {
            // DWM samples windows itself. Query every app's bounds only when the fallback
            // engine actually needs to choose between a desktop plate and an overlay.
            if self.bars.iter().any(Bar::tracks_coverage) && !glaze_ui::glass::synchronous() {
                let windows: Vec<_> = self
                    .services
                    .apps
                    .groups
                    .iter()
                    .flat_map(|g| &g.windows)
                    .filter(|w| !w.minimized)
                    .filter_map(|w| {
                        let mut rect = windows::Win32::Foundation::RECT::default();
                        // SAFETY: enumerated application window; a stale handle fails harmlessly.
                        unsafe {
                            use windows::Win32::Graphics::Dwm::{
                                DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
                            };
                            if DwmGetWindowAttribute(
                                system::hwnd(w.hwnd),
                                DWMWA_EXTENDED_FRAME_BOUNDS,
                                (&raw mut rect).cast(),
                                size_of_val(&rect) as u32,
                            )
                            .is_err()
                            {
                                windows::Win32::UI::WindowsAndMessaging::GetWindowRect(
                                    system::hwnd(w.hwnd),
                                    &mut rect,
                                )
                                .ok()?;
                            }
                        }
                        Some(Rect::new(
                            rect.left as f32,
                            rect.top as f32,
                            (rect.right - rect.left) as f32,
                            (rect.bottom - rect.top) as f32,
                        ))
                    })
                    .collect();
                for b in &mut self.bars {
                    b.windows(&windows);
                }
            }
            let fullscreen = fullscreen_app_monitor()
                .and_then(|rect| monitor_infos().into_iter().find(|m| m.rect == rect))
                .map(|m| m.device);
            if fullscreen.is_some() {
                // SAFETY: no preconditions.
                let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize;
                if !self.full_windows.contains(&front) {
                    self.full_windows.push(front);
                }
            }
            if fullscreen != self.fullscreen {
                self.fullscreen = fullscreen;
                self.subscribe();
            }
        }
        let want_hide = self.wanted_taskbar().mode == TaskbarMode::Hide;
        if changes.taskbar && want_hide {
            self.repair = true;
            self.rehide_due.get_or_insert(now + Duration::from_millis(150));
        } else if (max_display || recovery) && want_hide {
            self.rehide_due.get_or_insert(now + Duration::from_millis(150));
        }
        self.repair |= services::take_due(&mut self.rehide_due, now) && want_hide;
        let maximized_event = changes.windows
            || changes.moved
            || max_config
            || max_display
            || (recovery && !self.asleep);
        let maximized_settled = services::take_due(&mut self.maximized_due, now);
        if maximized_event {
            // One follow-up snapshot also covers focus/maximize arriving before the shared
            // source has attached its location hook to the newly foreground process.
            self.maximized_due
                .get_or_insert(now + Duration::from_millis(150));
        }
        if (maximized_event || maximized_settled) && maximized::dragging() {
            for b in &mut self.bars {
                b.maximized.hold();
                b.filled.hold();
            }
            self.maximized_due = Some(now + Duration::from_millis(150));
        } else if maximized_event || maximized_settled {
            let windows = maximized::Filled::read(&mut self.full_windows);
            self.full_displays.clear();
            for monitor in &self.monitors {
                // Exclusive full screen need not look like it covers anything.
                if windows.on(monitor.rect) == Some(maximized::Fill::FullScreen)
                    || self.fullscreen.as_ref() == Some(&monitor.device)
                {
                    self.full_displays.push(monitor.device.clone());
                }
            }
            for b in &mut self.bars {
                let filled = windows.on(b.monitor.rect).is_some();
                let full = b.kind == BarKind::Dock && self.full_displays.contains(&b.monitor.device);
                b.maximized.observe((b.hide_when_maximized() && filled) || full, now);
                b.filled.observe(b.follows_filled() && filled, now);
            }
        }
        self.tick_blend(ui, maximized_event, now);
        for b in &mut self.bars {
            if let Err(e) = b.tick_maximized(now) {
                log::warn!("maximized auto-hide: {e:#}");
            }
            if maximized_event {
                b.recover_edge();
            }
        }
        self.sync_explorer();
        at = tick_spent("windows", at);
        let mut visibility_changed = false;
        for b in &mut self.bars {
            let hidden = hidden_for_fullscreen(
                b.kind,
                self.asleep,
                self.full_displays.contains(&b.monitor.device),
                self.game_active,
            );
            if b.hidden != hidden {
                b.hidden = hidden;
                b.dirty = true;
                visibility_changed = true;
            }
        }
        if visibility_changed {
            self.subscribe();
        }
        if services::take_due(&mut self.preview_close, now) {
            self.preview = None;
        }
        if let Some(mut open) = self.switcher.take() {
            let mut goes_on = true;
            if loaded || changes.apps {
                goes_on = open.keep(ui, &self.services.open_windows()) == switcher::Outcome::Open;
                let icons = self.switcher_icons(ui, open.windows(), open.icon_px());
                open.set_icons(ui, icons);
            }
            if let Err(e) = open.tick(ui, now) {
                log::warn!("window switcher: {e:#}");
                goes_on = false;
            }
            self.switcher = Some(open);
            if !goes_on {
                self.leave_switcher();
            }
        }
        for bar in &mut self.bars {
            bar.studio_session(self.studio_active);
        }
        if let Err(e) = self.paint(ui, now) {
            log::error!("painting bars: {e:#}");
            crate::reports::surface_failed(glaze_telemetry::Surface::Bar, &e);
        }
        self.follow_drops();
        at = tick_spent("paint", at);
        // Check the latest painted hit after any layout or zoom change.
        if self.preview_due.as_ref().is_some_and(|p| p.0 <= now) {
            let (_, index, key) = self.preview_due.take().unwrap();
            self.show_preview(ui, index, &key);
        }
        // A dock menu stays where it opened. Reanchoring it to a moving
        // magnified icon makes the entire menu slide under the pointer.
        if let Some(menu) = self.menu.as_mut().filter(|menu| menu.is_open())
            && let Some((source, hit)) = self.menu_anchor
            && let Some((attachment, _)) = self.bars.iter()
                .find(|b| b.kind != BarKind::Dock && b.surface.id() == source)
                .and_then(|b| b.menu_attachment_for(hit, None))
        {
            let _ = menu.reanchor(ui, attachment);
        }
        tick_spent("preview", at);
    }

    /// A key of the window switcher, which the first of them opens.
    pub fn switch(&mut self, ui: &mut Ui, key: Switch) {
        let shut = match &mut self.switcher {
            Some(open) => open.key(ui, key) == switcher::Outcome::Closed,
            None if matches!(key, Switch::Next | Switch::Back | Switch::Same | Switch::SameBack | Switch::Stay) => {
                self.switcher = self.open_switcher(ui, key);
                self.switcher.is_none()
            }
            None => false,
        };
        if shut {
            self.leave_switcher();
        }
    }

    fn leave_switcher(&mut self) {
        self.switcher = None;
        WinKey::reset();
    }

    fn open_switcher(&mut self, ui: &mut Ui, key: Switch) -> Option<switcher::Switcher> {
        self.preview = None;
        self.preview_due = None;
        let windows = self.services.windows_by_use();
        let front = self.services.model.foreground;
        let bar = self.bars.iter().find(|b| b.kind == BarKind::Dock).or(self.bars.first())?;
        let tokens = bar.tokens.clone();
        let screen = switcher_screen(front);
        let scale = screen.dpi as f32 / 96.0 * tokens.scale;
        let mut open = switcher::Switcher::new(windows, front, key, tokens, scale, screen.work)?;
        let icons = self.switcher_icons(ui, open.windows(), open.icon_px());
        open.set_icons(ui, icons);
        Some(open)
    }

    /// The icons of the switcher's windows, as far as they are known and loaded yet.
    fn switcher_icons(&mut self, ui: &Ui, windows: &[OpenWindow], px: u32) -> Vec<Option<Arc<Image>>> {
        let known = self.services.open_windows();
        windows
            .iter()
            .map(|window| {
                let icon = known.iter().find(|w| w.hwnd == window.hwnd)?.icon.as_deref()?;
                self.images.app_sized(ui, icon, config::AppIcons::Color, glaze_ui::Rgba::TRANSPARENT, px)
            })
            .collect()
    }

    /// A delayed preview belongs to the app still under the pointer.
    fn show_preview(&mut self, ui: &mut Ui, index: usize, key: &str) {
        if self.press.is_some() || self.menu.as_ref().is_some_and(Menu::is_open) {
            return;
        }
        let Some(b) = self
            .bars
            .get(index)
            .filter(|b| !b.hidden && (b.config.dock.preview.enabled || b.config.dock.app_click == AppClick::Previews))
        else {
            return;
        };
        let Some(hit) = b.pointer.and_then(|at| b.frame.hit_at(at)) else {
            return;
        };
        let Some(Target::Dock(app)) = b.frame.targets.get(hit.id as usize - 1) else {
            return;
        };
        if app.key != key || app.windows.is_empty() {
            return;
        }
        let app = app.clone();
        self.preview_close = None;
        self.tooltip_due = None;
        if let Some(tip) = &mut self.tooltip {
            tip.hide();
            tip.release();
        }
        let origin = b.origin();
        let anchor = hit.rect.offset(origin.0 as f32, origin.1 as f32);
        let (tokens, scale, vertical) = (b.tokens.clone(), b.scale(), !b.horizontal());
        let ink = tokens.theme.color.label;
        let icon = view::app_icon(
            ui,
            &mut self.images,
            &app,
            ink,
            (16.0 * scale).round() as u32,
            config::AppIcons::Color,
        );
        let shown = if let Some(preview) = &mut self.preview {
            preview.switch(ui, app, anchor, icon)
        } else {
            preview::Preview::open(ui, app, anchor, &tokens, scale, vertical, icon)
                .map(|p| self.preview = Some(p))
        };
        if let Err(e) = shown {
            log::warn!("dock previews: {e:#}");
            self.preview = None;
        }
    }

    /// Delayed hover work has no recurring timer and never runs on pointer-down.
    fn hover_tick(&mut self, ui: &mut Ui, now: Instant) {
        if self.press.is_some() || self.menu.as_ref().is_some_and(Menu::is_open) {
            self.tooltip_due = None;
            self.warm_due = None;
            return;
        }
        if self.warm_due.is_some_and(|t| t.0 <= now) {
            let (_, index, hit) = self.warm_due.take().unwrap();
            if let Some(b) = self
                .bars
                .get(index)
                .filter(|b| b.hover == Some(hit) && !b.hidden && b.tokens.material.is_some())
            {
                let origin = b.origin();
                if self.tooltip.is_none() {
                    self.tooltip = glaze_ui::Surface::new_deferred_accessibility(
                        glaze_ui::Kind::Popup { activate: false },
                        "Module description",
                        glaze_ui::Role::Tooltip,
                    )
                    .ok();
                    if let Some(tip) = &self.tooltip {
                        tip.set_click_through(true);
                    }
                }
                if let Some(tip) = &self.tooltip {
                    crate::overlay_client::warm(
                        tip.hwnd(),
                        glaze_ui::glass::Shape {
                            x: origin.0,
                            y: origin.1,
                            width: 1,
                            height: 1,
                        },
                    );
                }
            }
        }
        if self.tooltip_due.is_some_and(|t| t.0 <= now) {
            let (_, index, hit) = self.tooltip_due.take().unwrap();
            if let Some(b) = self
                .bars
                .get(index)
                .filter(|b| b.hover == Some(hit) && !b.hidden && self.preview.is_none())
                && let Some(item) = b.frame.list.hits.iter().find(|h| h.id == hit)
            {
                let label: String = item.label.chars().take(160).collect();
                let origin = b.origin();
                let anchor = item.rect.offset(origin.0 as f32, origin.1 as f32);
                let work = b.monitor.work;
                let bounds = Rect::new(
                    work.x as f32,
                    work.y as f32,
                    work.width as f32,
                    work.height as f32,
                );
                // The kit's tooltip, placed in screen px (below the item, or above it when
                // there is no room), then cut out with its shadow as the popup.
                let input = glaze_ui::Interaction::default();
                let mut f =
                    glaze_ui::Frame::new(&mut ui.text, &b.tokens.theme, b.scale(), &input);
                let body = f.tooltip(anchor, &label, bounds);
                let list = f.list;
                let reach = list
                    .ops
                    .iter()
                    .map(glaze_ui::Op::bounds)
                    .fold(body, Rect::union);
                let (x, y) = (reach.left.floor(), reach.top.floor());
                let size = (
                    (reach.right.ceil() - x) as u32,
                    (reach.bottom.ceil() - y) as u32,
                );
                let list = list.translated(-x, -y);
                if self.tooltip.is_none() {
                    self.tooltip = glaze_ui::Surface::new_deferred_accessibility(
                        glaze_ui::Kind::Popup { activate: false },
                        "Module description",
                        glaze_ui::Role::Tooltip,
                    )
                    .ok();
                }
                if let Some(tip) = &mut self.tooltip {
                    tip.set_click_through(true);
                    // Fades in (see `paint`), as the Dock's names do.
                    let _ = tip.set_alpha(0);
                    if tip.present(ui, (x as i32, y as i32), size, list).is_ok() {
                        tip.show();
                        self.tooltip_fade = Some(now);
                    }
                }
            }
        }
    }

    fn paint(&mut self, ui: &mut Ui, now: Instant) -> Result<()> {
        if self.studio_dock_pending && now.saturating_duration_since(self.studio_dock_applied) >= self.studio_frame {
            if self.studio_config.is_none() {
                self.bars.retain(|bar| !bar.studio_only);
            }
            let effective = self.studio_config.as_ref().unwrap_or(&self.config);
            let appearance = self.studio_theme.as_ref().map(|theme| look::theme_appearance(theme.as_ref()))
                .unwrap_or_else(|| self.appearance.clone());
            let theme_glass = self.studio_theme.as_ref().map(|theme| theme.as_ref()
                .and_then(|t| t.theme.bars.as_ref()).and_then(|s| s.glass)).unwrap_or(self.theme_glass);
            let shared = Config::load().unwrap_or_default();
            let desktop = self.studio_look.clone().unwrap_or(shared.look);
            let context = BarAppearance {
                base: &appearance,
                glass: theme_glass,
                desktop: &desktop,
                system: &self.system,
                text: &ui.text,
                battery: glaze_desktop::on_battery(),
                wallpaper: shared.wallpaper_enabled,
            };
            let transient = self.studio_config.is_some();
            for monitor in &self.monitors {
                let config = self.on_monitor(effective, monitor)?;
                for kind in [BarKind::Top, BarKind::Dock] {
                    let existing = self.bars.iter_mut()
                        .find(|b| b.kind == kind && b.monitor.device == monitor.device);
                    if existing.is_none() && (!transient || !bar::included(kind, &config, monitor)) {
                        continue;
                    }
                    let mut tokens = context.tokens(kind, &config, monitor, existing.as_ref().map(|bar| &bar.tokens));
                    let bar = if let Some(bar) = existing {
                        bar
                    } else {
                        let mut bar = Bar::new(kind, config.clone(), monitor.clone(), tokens.clone(), self.system.animations)?;
                        bar.studio_only = true;
                        bar.studio_session(self.studio_active);
                        bar.hidden = hidden_for_fullscreen(kind, self.asleep,
                            self.full_displays.contains(&monitor.device), self.game_active);
                        self.bars.push(bar);
                        self.bars.last_mut().expect("just added")
                    };
                    if kind == BarKind::Dock && (bar.items.is_empty()
                        || bar.config.dock.pinned != config.dock.pinned
                        || bar.config.dock.split != config.dock.split
                        || bar.config.dock.running != config.dock.running)
                    {
                        bar.update_items(self.services.dock_items(&config, providers::apps::monitor_handle(monitor.rect)));
                    }
                    if !bar.studio_only {
                        tokens.popup = bar.tokens.popup.take();
                    }
                    bar.studio_appearance(config.clone(), tokens, transient);
                    let window = self.blend.as_ref().and_then(|b| b.color(&monitor.device));
                    bar.set_filled_look(if transient { None } else { context.filled(kind, &config, monitor, window) });
                }
            }
            // No reservation or config file changes during preview; only shell-owned pixels.
            self.studio_dock_pending = false;
            self.studio_dock_applied = now;
        }
        let menu = self.menu.as_ref().is_some_and(Menu::is_open) || self.preview.is_some();
        let before: std::collections::HashSet<_> = self
            .bars
            .iter()
            .filter(|b| b.shows_content())
            .map(|b| b.surface.id())
            .collect();
        let mut moving = self.studio_dock_pending;
        for b in &mut self.bars {
            if b.lists_windows() {
                // Each bar has its own display's apps.
                let running = b.items.iter().filter(|i| !i.windows.is_empty()).cloned();
                self.services.model.more.running = running.collect();
            }
            moving |= b.paint(
                ui,
                &self.services.model,
                &mut self.images,
                now,
                menu || self.press.is_some() || self.studio_config.is_some(),
            )?;
            // After its last frame in, the space it takes is the next tick's work.
            moving |= b.space_due();
        }
        if let Some(at) = self.tooltip_fade
            && let Some(tip) = &mut self.tooltip
        {
            let t = (now.saturating_duration_since(at).as_secs_f32() / 0.12).min(1.0);
            let _ = tip.set_alpha((t * (2.0 - t) * 255.0).round() as u8);
            if t >= 1.0 {
                self.tooltip_fade = None;
            } else {
                moving = true;
            }
        }
        self.ticker.schedule(moving);
        let after: std::collections::HashSet<_> = self
            .bars
            .iter()
            .filter(|b| b.shows_content())
            .map(|b| b.surface.id())
            .collect();
        if before != after {
            self.subscribe();
        }
        for monitor in &self.monitors {
            let next = self.plates(monitor);
            if self.published.get(&monitor.device) != Some(&next) {
                glass::publish(glass::Source::Bars, monitor, &next);
                self.published.insert(monitor.device.clone(), next);
            }
        }
        Ok(())
    }

    /// The tray icons, pinned or not (the tray overflow flyout lists the unpinned ones).
    pub fn tray(&self) -> &[providers::tray_data::TrayItem] {
        &self.services.model.tray
    }

    /// Toggles whether `item` is kept on the bar (`tray.pinned` in `bars.json`) and returns its
    /// new pinned state. Applies immediately to live bars and persists atomically.
    pub fn toggle_tray_pin(&mut self, item: &providers::tray_data::TrayItem) -> bool {
        let pinned = providers::tray_data::toggle_pin(&mut self.config.tray.pinned, item);
        for bar in &mut self.bars {
            bar.config.tray.pinned = self.config.tray.pinned.clone();
            bar.dirty = true;
        }
        let pins = self.config.tray.pinned.clone();
        let edited = config::path().and_then(|p| {
            config::edit(&p, |root| {
                if pins.is_empty() {
                    if let Some(tray) = root.get_mut("tray").and_then(|v| v.as_object_mut()) {
                        tray.remove("pinned");
                        if tray.is_empty() {
                            root.remove("tray");
                        }
                    }
                } else {
                    root.entry("tray")
                        .or_insert_with(|| serde_json::json!({}))
                        .as_object_mut()
                        .unwrap()
                        .insert("pinned".into(), serde_json::to_value(&pins).unwrap());
                }
            })
        });
        if let Err(e) = edited {
            log::warn!("saving tray pins: {e:#}");
        }
        self.config_changed();
        pinned
    }

    /// Clicks tray icon `id` from outside a bar (the overflow flyout) as a bar click would;
    /// `anchor` is the icon's screen rectangle.
    pub fn click_tray(&self, id: &str, button: Button, point: (i32, i32), anchor: Rect) {
        if self.services.tray_host.active() {
            let click = match button {
                Button::Right => Click::Right,
                Button::Middle => Click::Middle,
                Button::Left => Click::Left,
            };
            let rect = [anchor.left, anchor.top, anchor.width(), anchor.height()].map(|v| v as i32);
            self.services
                .tray_host
                .click(id.into(), click, point, Some(rect));
        } else {
            let button = match button {
                Button::Right => TrayButton::Right,
                Button::Middle => TrayButton::Middle,
                Button::Left => TrayButton::Left,
            };
            self.services.tray.click(id.into(), button);
        }
    }
    pub fn double_click_tray(&self, id: &str, point: (i32, i32)) {
        if self.services.tray_host.active() {
            self.services
                .tray_host
                .click(id.to_owned(), Click::Double, point, None);
        } else {
            self.services.tray.click(id.to_owned(), TrayButton::Double);
        }
    }

    /// Current bar plates for the shell compositor. N4 can combine this with widget plates
    /// before calling the single monitor-replacement publisher.
    pub fn plates(&self, monitor: &Monitor) -> Vec<glass::Plate> {
        self.bars
            .iter()
            .filter(|b| b.monitor.device == monitor.device)
            .flat_map(Bar::plates)
            .collect()
    }

    pub fn studio_session(&mut self, active: bool) {
        self.studio_active = active;
        for bar in &mut self.bars { bar.studio_session(active); }
    }

    pub fn studio_preview(
        &mut self,
        preview: &mut crate::studio_pick::preview::Preview,
        module: Option<&crate::studio_pick::module_drag::Preview>,
    ) {
        use crate::studio_pick::wire::{self, Document};
        if !preview.has(Document::Config) && self.studio_look.is_none()
            && !preview.has(Document::Bars) && module.is_none()
            && self.studio_stamp.0.is_none() && self.studio_stamp.2.is_none() {
            return;
        }
        let desktop_raw = preview.has(Document::Config).then(|| glaze_config::path().ok()).flatten()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let desktop = desktop_raw.as_ref().and_then(|raw| {
            preview.effective(Document::Config, wire::revision(raw))
                .and_then(|(_, ops)| wire::patched(raw, ops))
                .and_then(|raw| Config::parse(&raw.to_string()).ok()).map(|c| c.look)
        });
        if self.studio_look != desktop {
            self.studio_look = desktop;
            self.studio_dock_pending = true;
        }
        if !preview.has(Document::Bars)
            && module.is_none()
            && self.studio_stamp.0.is_none()
            && self.studio_stamp.2.is_none()
        {
            return;
        }
        let raw = serde_json::Value::Object(self.config.raw().clone());
        let revision = wire::revision(&raw);
        let value = preview.effective(Document::Bars, revision);
        let module = module.filter(|p| p.current(revision));
        let stamp = (
            value.map(|v| v.0),
            revision,
            module.map(|p| wire::revision(&p.ops)),
        );
        if self.studio_stamp == stamp { return; }
        self.studio_stamp = stamp;
        self.studio_config = module
            .map(|p| p.ops.as_slice())
            .or_else(|| value.map(|(_, ops)| ops))
            .and_then(|ops| Self::studio_preview_config(&self.config, ops, &self.system_pins));
        self.studio_theme = preview.snapshot_theme().map(|theme| theme.cloned());
        if let Some(theme) = &self.studio_theme {
            self.studio_image_root.get_or_insert_with(|| (self.images.pack_name.clone(), self.images.theme.clone()));
            let config = self.studio_config.as_ref().unwrap_or(&self.config);
            let pack = config.icons.as_deref().or_else(|| self.studio_look.as_ref()?.text.icon_pack.as_deref());
            self.images.preview(pack, theme.as_ref().map(|t| t.dir.clone()).unwrap_or_default());
        } else if let Some((pack, dir)) = self.studio_image_root.take() {
            self.images.preview(pack.as_deref(), dir);
        }
        self.studio_dock_pending = true;
    }

    /// Exercise parsing, projection and painting before the first slider sample arrives.
    pub fn warm_studio_preview(&mut self) {
        let _ = Self::studio_preview_config(&self.config, &[], &self.system_pins);
        self.studio_dock_pending = true;
    }

    /// Resolve the same layers and per-display overrides as the eventual durable save.
    fn studio_preview_config(config: &BarsConfig, ops: &[crate::studio_pick::wire::PreviewOp], pins: &[Pinned]) -> Option<BarsConfig> {
        let raw = crate::studio_pick::wire::patched(&serde_json::Value::Object(config.raw().clone()), ops)?;
        let mut projected = BarsConfig::parse(&serde_json::to_string(&raw).ok()?).ok()?;
        projected.resolve(|| pins.to_vec());
        Some(projected)
    }

    pub fn studio_targets(&self) -> Vec<crate::studio_pick::Target> {
        use crate::studio_pick::{Target as PickTarget, wire::{Kind, Selection}};
        let mut result = Vec::new();
        for bar in self.bars.iter().filter(|b| b.shows_content()) {
            let key = if bar.kind == BarKind::Top { "top" } else { "dock" };
            let origin = bar.origin();
            let make = |kind, id, label, rect, radius, body_selects| PickTarget {
                selection: Selection { kind, id, display: bar.monitor.device.clone() },
                label, rect, radius, topmost: true, surface: bar.surface.id(), body_selects, resize: None,
            };
            for (rect, radius) in &bar.frame.shapes {
                result.push(make(Kind::Bar, key.into(), if key == "top" { "Top bar" } else { "Dock" }.into(),
                    rect.offset(origin.0 as f32, origin.1 as f32), *radius, true));
            }
            for hit in &bar.frame.list.hits {
                let Some(target) = bar.frame.targets.get(hit.id as usize - 1) else { continue };
                let module = match target {
                    Target::Module(module) => Some(module.clone()),
                    Target::Workspace(_) => Some(ModuleRef::Builtin(Module::Workspaces)),
                    Target::Tray(_) => Some(ModuleRef::Builtin(Module::Tray)),
                    _ => None,
                };
                let Some(module) = module else { continue };
                let lists: Vec<(&str, &[ModuleRef])> = if bar.kind == BarKind::Top {
                    vec![("left", &bar.config.top.left), ("center", &bar.config.top.center), ("right", &bar.config.top.right)]
                } else { vec![("left", &bar.config.dock.left), ("right", &bar.config.dock.right)] };
                let occurrence = bar.frame.targets[..(hit.id as usize - 1)].iter()
                    .filter(|t| matches!(t, Target::Module(m) if *m == module)).count();
                let Some((list, index)) = lists.into_iter().flat_map(|(list, modules)| {
                    modules.iter().enumerate().filter(|(_, m)| **m == module).map(move |(i, _)| (list, i))
                }).nth(occurrence) else { continue };
                let label = studio_labels::label(&module, &bar.config, bar.tokens.family == Family::Fluent);
                result.push(make(Kind::Module, format!("{key}/{list}/{index}"), label,
                    hit.rect.offset(origin.0 as f32, origin.1 as f32), 4.0 * bar.scale(), false));
            }
        }
        result
    }

    /// Frozen hit regions keep insertion targets stable while the module itself previews.
    pub fn studio_zones(&self) -> Vec<crate::studio_pick::module_drag::Zone> {
        use crate::studio_pick::{
            module_drag::{Slot, Zone},
            wire::Kind,
        };
        let targets = self.studio_targets();
        let mut result = Vec::new();
        for bar in self.bars.iter().filter(|b| b.shows_content()) {
            let key = if bar.kind == BarKind::Top {
                "top"
            } else {
                "dock"
            };
            let horizontal = bar.horizontal();
            let origin = bar.origin();
            let size = bar.frame.size;
            let full = glaze_ui::Rect::new(
                origin.0 as f32,
                origin.1 as f32,
                size.0 as f32,
                size.1 as f32,
            );
            let names: &[&str] = if key == "top" {
                &["left", "center", "right"]
            } else {
                &["left", "right"]
            };
            for (i, name) in names.iter().enumerate() {
                let rect = if horizontal {
                    glaze_ui::Rect::new(
                        full.left + full.width() * i as f32 / names.len() as f32,
                        full.top,
                        full.width() / names.len() as f32,
                        full.height(),
                    )
                } else {
                    glaze_ui::Rect::new(
                        full.left,
                        full.top + full.height() * i as f32 / names.len() as f32,
                        full.width(),
                        full.height() / names.len() as f32,
                    )
                };
                let mut items: Vec<_> = targets
                    .iter()
                    .filter(|t| {
                        t.selection.kind == Kind::Module
                            && t.selection.display == bar.monitor.device
                    })
                    .filter_map(|t| {
                        let slot = Slot::parse(&t.selection.id)?;
                        (slot.bar == key && slot.zone == *name).then_some((slot.index, t.rect))
                    })
                    .collect();
                items.sort_by_key(|(index, _)| *index);
                items.dedup_by_key(|(index, _)| *index);
                let len = if key == "top" {
                    match *name {
                        "left" => bar.config.top.left.len(),
                        "center" => bar.config.top.center.len(),
                        _ => bar.config.top.right.len(),
                    }
                } else {
                    [&bar.config.dock.left, &bar.config.dock.right][i].len()
                };
                result.push(Zone {
                    display: bar.monitor.device.clone(),
                    bar: key.into(),
                    zone: (*name).into(),
                    rect,
                    horizontal,
                    items,
                    len,
                });
            }
        }
        result
    }

    /// Screen hit geometry also covers separate island HWNDs.
    pub fn studio_hit(&self, surface: SurfaceId, point: Point) -> Option<crate::studio_pick::Target> {
        let bar = self.bars.iter().find(|bar| bar.owns(surface))?;
        let targets = self.studio_targets();
        let mut target = targets.into_iter().rev().find(|t| t.surface == bar.surface.id() && t.rect.contains(point))?;
        let origin = bar.origin();
        if target.selection.kind == crate::studio_pick::wire::Kind::Bar
            && bar.frame.target(Point::new(point.x - origin.0 as f32, point.y - origin.1 as f32)).is_some() {
            target.body_selects = false;
        }
        target.surface = surface;
        Some(target)
    }

    pub fn event(&mut self, ui: &mut Ui, id: SurfaceId, event: &Event) {
        if let Some(menu) = &mut self.tray_menu
            && menu.event(ui, id, event)
        {
            return;
        }
        if let Some(open) = self.switcher.as_mut().filter(|open| open.owns(id)) {
            if open.event(ui, event) == switcher::Outcome::Closed {
                self.leave_switcher();
            }
            return;
        }
        if matches!(event, Event::Press(..)) && self.switcher.is_some() {
            self.leave_switcher();
        }
        if let Some(preview) = &self.preview
            && preview.owns(id)
        {
            match event {
                Event::Wheel(_, delta) => {
                    if let Some(preview) = &mut self.preview {
                        preview.scroll(ui, *delta);
                    }
                }
                Event::Move(p) => {
                    self.preview_close = None;
                    // Back on the dock, letting go leaves the window where it is.
                    let on_dock = self.bars.iter().any(|b| {
                        let (x, y) = b.origin();
                        b.kind == BarKind::Dock
                            && bar_contains_point(b, Point::new((p.screen.0 - x) as f32, (p.screen.1 - y) as f32))
                    });
                    if let Some(preview) = &mut self.preview {
                        if let Err(e) = preview.drag(ui, *p, on_dock) {
                            log::warn!("dragging a preview: {e:#}");
                        }
                        if !preview.carries() {
                            preview.hover(ui, Some(p.at));
                        }
                    }
                }
                Event::Leave if !preview.carries() => {
                    if let Some(preview) = &mut self.preview {
                        preview.hover(ui, None);
                    }
                    self.preview_close = Some(Instant::now() + Duration::from_millis(280))
                }
                Event::Press(p, Button::Left) => {
                    // SAFETY: capture belongs to this UI thread; it ends with the button or the popup.
                    unsafe { SetCapture(preview.surface.hwnd()) };
                    if let Some(preview) = &mut self.preview {
                        preview.press(p.at);
                    }
                }
                Event::Press(..) | Event::Cancelled | Event::CaptureLost if preview.carries() => self.preview = None,
                Event::Release(p, Button::Left) => {
                    let hit = preview.hit(p.at);
                    let mut preview = self.preview.take();
                    // SAFETY: as above.
                    let _ = unsafe { ReleaseCapture() };
                    if preview.as_mut().is_some_and(preview::Preview::put_down) {
                        return;
                    }
                    drop(preview);
                    if let Some((hwnd, close)) = hit {
                        if close {
                            system::close(system::hwnd(hwnd));
                        } else {
                            system::activate(system::hwnd(hwnd));
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if let Some(menu) = &mut self.menu
            && menu.owns(id)
        {
            if let Some(Outcome::Chosen(command)) = menu.handle(ui, id, event) {
                self.command(command);
            }
            return;
        }
        let now = Instant::now();
        for b in &mut self.bars {
            if b.edge_surface.as_ref().is_some_and(|s| s.id() == id)
                && matches!(event, Event::Move(_) | Event::Press(..))
            {
                b.reveal(now);
                return;
            }
        }
        let Some(index) = self.bars.iter().position(|b| b.owns(id)) else {
            return;
        };
        let map = |mut p: glaze_ui::Pointer| {
            p.at = self.bars[index].input_point(id, p.at);
            p
        };
        let event = match *event {
            Event::Move(p) => Event::Move(map(p)),
            Event::Press(p, b) => Event::Press(map(p), b),
            Event::Release(p, b) => Event::Release(map(p), b),
            Event::DoubleClick(p, b) => {
                let p = map(p);
                let target = self.bars[index].frame.target(p.at).map(|(_, t)| t);
                if b == Button::Left
                    && clicks(&self.bars[index], target.as_ref()).is_some_and(|c| c.double.is_some())
                {
                    self.single_due = None;
                    self.doubled = true;
                    self.act(ui, index, target, Trigger::Double, p.screen);
                    return;
                }
                let tray_icon = matches!(target, Some(Target::Tray(tray)) if tray != providers::tray::OVERFLOW);
                double_click(p, b, tray_icon)
            }
            Event::Wheel(p, d) => Event::Wheel(map(p), d),
            e => e,
        };
        let event = &event;
        if matches!(event, Event::Press(..) | Event::DoubleClick(..)) {
            self.preview_due = None;
            self.preview = None;
            self.jump_pending = None;
            if let Some(menu) = &mut self.menu {
                menu.close();
            }
        }
        if matches!(
            event,
            Event::Leave | Event::Press(..) | Event::Key(_) | Event::Deactivated
        ) {
            self.tooltip_due = None;
            self.warm_due = None;
            if let Some(tip) = &mut self.tooltip {
                tip.hide();
                tip.release();
            }
        }
        match event {
            Event::Key(key) => {
                use windows::Win32::UI::Input::KeyboardAndMouse::*;
                let b = &mut self.bars[index];
                // SAFETY: read-only keyboard modifier query on the input thread.
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                if [VK_TAB.0, VK_LEFT.0, VK_RIGHT.0, VK_UP.0, VK_DOWN.0].contains(key) {
                    let back = *key == VK_LEFT.0
                        || *key == VK_UP.0
                        || (*key == VK_TAB.0 && shift);
                    b.focus = glaze_ui::focus::step(
                        &b.frame.list.hits,
                        b.focus,
                        if back { -1 } else { 1 },
                    );
                    b.dirty = true;
                    b.focus_surface();
                } else if *key == VK_HOME.0 || *key == VK_END.0 {
                    b.focus = if *key == VK_HOME.0 {
                        b.frame.list.hits.first().map(|h| h.id)
                    } else {
                        b.frame.list.hits.last().map(|h| h.id)
                    };
                    b.dirty = true;
                    b.focus_surface();
                } else if [VK_RETURN.0, VK_SPACE.0, VK_APPS.0].contains(key)
                    || (*key == VK_F10.0 && shift)
                {
                    let input = if *key == VK_APPS.0 || (*key == VK_F10.0 && shift) {
                        Trigger::Right
                    } else {
                        Trigger::Left
                    };
                    if let Some(target) = b
                        .focus
                        .and_then(|id| b.frame.targets.get(id as usize - 1))
                        .cloned()
                    {
                        let point = b
                            .focus
                            .and_then(|id| b.frame.list.hits.iter().find(|h| h.id == id))
                            .map_or(b.origin(), |hit| {
                                let o = b.origin();
                                (
                                    o.0 + ((hit.rect.left + hit.rect.right) / 2.0) as i32,
                                    o.1 + ((hit.rect.top + hit.rect.bottom) / 2.0) as i32,
                                )
                            });
                        self.activate(ui, index, target, input, point);
                    }
                } else if *key == VK_ESCAPE.0 {
                    b.focus = None;
                    b.dirty = true;
                }
            }
            Event::Focus(hit) => {
                let b = &mut self.bars[index];
                b.focus = Some(*hit);
                b.dirty = true;
                b.focus_surface();
            }
            Event::Deactivated => {
                // SAFETY: read-only foreground query so sibling island handoffs keep focus.
                let fg = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow()
                };
                if !self.bars[index].owns_hwnd(fg) {
                    self.bars[index].focus = None;
                    self.bars[index].dirty = true;
                }
            }
            Event::DpiChanged(_) => self.display_due = Some(now),
            Event::Leave => {
                // Only dock drags hold capture; any other press dragged off the bar ends here
                // (its release goes to another window).
                let drags = self.bars[index].kind == BarKind::Dock;
                self.doubled = false;
                if self
                    .press
                    .as_ref()
                    .is_some_and(|p| !(drags && matches!(p.target, Target::Dock(_))))
                {
                    self.press = None;
                }
                if self.press.is_none() {
                    self.bars[index].leave(now);
                    self.preview_due = None;
                    self.preview_close = Some(now + Duration::from_millis(280));
                }
            }
            Event::Move(p) => {
                let b = &mut self.bars[index];
                b.enter(p.at);
                let hit = b.frame.hit_at(p.at).map(|h| h.id);
                if hit != b.hover {
                    b.hover = hit;
                    b.dirty = true;
                    b.jiggle(false, now);
                    if let Some(tip) = &mut self.tooltip {
                        tip.hide();
                        tip.release();
                    }
                    // A running app's previews name its windows: no tooltip for it, and none
                    // while previews are open (it would cover them).
                    let previewed = self.preview.is_some()
                        || hit
                            .and_then(|h| b.frame.targets.get(h as usize - 1))
                            .is_some_and(|t| {
                                b.config.dock.preview.enabled
                                    && matches!(t, Target::Dock(app) if !app.windows.is_empty())
                            });
                    self.tooltip_due = hit
                        .filter(|_| !previewed)
                        .map(|h| (now + Duration::from_millis(450), index, h));
                    self.warm_due = hit
                        .filter(|h| {
                            b.frame
                                .targets
                                .get(*h as usize - 1)
                                .is_some_and(|target| opens_flyout(target, &b.config))
                        })
                        .map(|h| (now + Duration::from_millis(60), index, h));
                }
                b.zoom_to(Some(p.at), now);
                let delay = Duration::from_millis(b.config.dock.preview.delay as u64);
                if b.config.dock.preview.enabled
                    && self.press.is_none()
                    && b.pressed.is_none()
                    && !self.menu.as_ref().is_some_and(Menu::is_open)
                {
                    if let Some(Target::Dock(app)) =
                        hit.and_then(|id| b.frame.targets.get(id as usize - 1))
                    {
                        self.preview_close = None;
                        if app.windows.is_empty() {
                            // An app with no windows here has no previews: the previous app's,
                            // pending or open, don't show over it (they close as off the icons).
                            self.preview_due = None;
                            if self.preview.is_some() {
                                self.preview_close = Some(now + Duration::from_millis(280));
                            }
                        } else if self.preview.as_ref().is_some_and(|v| v.key == app.key) {
                            self.preview_due = None;
                        } else if self.preview_due.as_ref().is_none_or(|v| v.1 != index || v.2 != app.key) {
                            // Keep switches quick without flashing every intervening preview.
                            let delay = if self.preview.is_some() {
                                delay.min(Duration::from_millis(100))
                            } else {
                                delay
                            };
                            self.preview_due = Some((now + delay, index, app.key.clone()));
                        }
                    } else {
                        self.preview_due = None;
                        self.preview_close = Some(now + Duration::from_millis(280));
                    }
                }
                let drag_threshold = 6.0 * self.bars[index].scale();
                if let Some(press) = &mut self.press {
                    press.dragging |=
                        (press.at.x - p.at.x).hypot(press.at.y - p.at.y) > drag_threshold;
                    if press.dragging
                        && press.bar == index
                        && self.bars[index].kind == BarKind::Dock
                        && let Target::Dock(item) = &press.target
                        && !item.key.contains('#')
                    {
                        self.preview = None;
                        self.preview_due = None;
                        let b = &mut self.bars[index];
                        let (slot, unpin) =
                            pin_drop_slot(&b.frame, b.horizontal(), &item.path, p.at);
                        let next = Some(view::DockDrag {
                            key: item.key.clone(),
                            insert_before: (!unpin).then_some(slot),
                            unpin,
                        });
                        if b.dock_drag != next {
                            b.dock_drag = next;
                            b.dirty = true;
                        }
                    }
                }
            }
            // Only a tray icon's: every other double click arrives as a press.
            Event::DoubleClick(p, Button::Left) => {
                if let Some((_, Target::Tray(tray))) = self.bars[index].frame.target(p.at)
                    && tray != providers::tray::OVERFLOW
                {
                    if self.services.tray_host.active() {
                        self.services
                            .tray_host
                            .click(tray, Click::Double, p.screen, None);
                    } else {
                        self.services.tray.click(tray, TrayButton::Double);
                    }
                    self.press = None;
                }
            }
            Event::Press(p, Button::Right) => {
                let b = &mut self.bars[index];
                if let Some(hit) = b.frame.hit_at(p.at).map(|h| h.id) {
                    b.pressed = Some(hit);
                    b.hover = Some(hit);
                    b.focus = None;
                    b.dirty = true;
                }
            }
            Event::Press(p, Button::Left) => {
                if let Some((hit, target)) = self.bars[index].frame.target(p.at) {
                    // Shown pressed in this same pass. The bar never takes the foreground on
                    // a click (the app in front keeps it, as with the macOS menu bar); a
                    // flyout it opens takes it itself.
                    self.bars[index].pressed = Some(hit);
                    self.bars[index].hover = Some(hit);
                    self.bars[index].focus = None;
                    self.bars[index].dirty = true;
                    self.bars[index].jiggle(true, now);
                    if self.bars[index].kind == BarKind::Dock && matches!(target, Target::Dock(_)) {
                        // SAFETY: capture belongs to this UI thread and is released on up/loss.
                        unsafe {
                            SetCapture(self.bars[index].surface.hwnd());
                        }
                    }
                    self.press = Some(Press {
                        bar: index,
                        at: p.at,
                        target,
                        dragging: false,
                    });
                }
            }
            Event::Release(p, button) => {
                for b in &mut self.bars {
                    b.clear_press();
                }
                if *button == Button::Left && std::mem::take(&mut self.doubled) {
                    return;
                }
                let over = self.bars[index].frame.target(p.at).map(|(_, t)| t);
                let empty = over.is_none() && bar_contains_point(&self.bars[index], p.at);
                let target = if *button == Button::Left {
                    let press = self.press.take();
                    let dock = self.bars[index].kind == BarKind::Dock;
                    // SAFETY: releasing capture on the same UI thread.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if let Some(press) = press.filter(|p| p.bar == index) {
                        if press.dragging && dock && matches!(press.target, Target::Dock(_)) {
                            self.drop_item(index, press.target, p.at);
                            None
                        } else {
                            Some(press.target)
                        }
                    } else {
                        None
                    }
                } else {
                    over
                };
                if target.is_some() || empty {
                    self.click(ui, index, target, trigger(*button), p.screen);
                }
                // Dock drags hold mouse capture across Event::Leave; releasing outside the bar
                // must leave cleanly so magnification and auto-hide do not stay pinned open.
                if let Some(bar) = self.bars.get_mut(index)
                    && !bar_contains_point(bar, p.at)
                {
                    bar.leave(now);
                }
            }
            Event::CaptureLost => {
                self.press = None;
                self.bars[index].clear_press();
                if self.bars[index]
                    .pointer
                    .is_some_and(|at| !bar_contains_point(&self.bars[index], at))
                {
                    self.bars[index].leave(now);
                }
            }
            Event::Wheel(p, delta) => {
                let target = self.bars[index].frame.target(p.at).map(|(_, t)| t);
                let input = if *delta > 0 { Trigger::WheelUp } else { Trigger::WheelDown };
                let since = self.last_wheel.map_or(Duration::MAX, |last| now.duration_since(last));
                if *delta == 0 {
                } else if by_notches(&self.bars[index], target.as_ref(), input) {
                    // A touchpad sends parts of a notch.
                    if since > Duration::from_millis(400) || self.turned.signum() != i32::from(delta.signum()) {
                        self.turned = 0;
                    }
                    self.last_wheel = Some(now);
                    self.turned += i32::from(*delta);
                    let notches = self.turned / 120;
                    self.turned %= 120;
                    for _ in 0..notches.abs() {
                        self.act(ui, index, target.clone(), input, p.screen);
                    }
                } else if since >= Duration::from_millis(120) {
                    self.last_wheel = Some(now);
                    self.act(ui, index, target, input, p.screen);
                }
            }
            Event::Invoke(hit) => {
                if let Some(t) = self.bars[index]
                    .frame
                    .targets
                    .get(*hit as usize - 1)
                    .cloned()
                {
                    let b = &self.bars[index];
                    let p =
                        b.frame
                            .list
                            .hits
                            .iter()
                            .find(|h| h.id == *hit)
                            .map_or(b.origin(), |h| {
                                let o = b.origin();
                                (
                                    o.0 + ((h.rect.left + h.rect.right) / 2.0) as i32,
                                    o.1 + ((h.rect.top + h.rect.bottom) / 2.0) as i32,
                                )
                            });
                    self.activate(ui, index, t, Trigger::Left, p);
                }
            }
            _ => {}
        }
    }

    /// A click with the mouse on `target`, or on the bar between its items.
    fn click(&mut self, ui: &mut Ui, index: usize, target: Option<Target>, input: Trigger, point: (i32, i32)) {
        let waits = input == Trigger::Left
            && clicks(&self.bars[index], target.as_ref()).is_some_and(|c| c.double.is_some());
        if waits {
            // SAFETY: a plain query.
            let time = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() };
            let at = Instant::now() + Duration::from_millis(time.into());
            self.single_due = Some(Single { at, bar: index, target, point });
            return;
        }
        self.act(ui, index, target, input, point);
    }

    fn act(&mut self, ui: &mut Ui, index: usize, target: Option<Target>, input: Trigger, point: (i32, i32)) {
        if let Some(target) = target {
            return self.activate(ui, index, target, input, point);
        }
        let Some(bar) = self.bars.get(index) else { return };
        let action = clicks(bar, None)
            .and_then(|c| c.get(input))
            .filter(|a| **a != Action::Builtin(BuiltinAction::Default))
            .cloned();
        match action {
            Some(action) => {
                let monitor = bar.monitor.clone();
                self.action(action, Rect::new(point.0 as f32, point.1 as f32, 1.0, 1.0), &monitor);
            }
            None if input == Trigger::Right => self.bar_menu(ui, index, point),
            None => {}
        }
    }

    /// The bar's own menu, where nothing else answers a right click.
    fn bar_menu(&mut self, ui: &mut Ui, index: usize, point: (i32, i32)) {
        let top = self.bars[index].kind == BarKind::Top;
        let mut entries = vec![
            Entry::action("Task Manager", Command::Launch("taskmgr.exe".into())),
            Entry::action("Show desktop", Command::ShowDesktop).with_icon(glaze_ui::MenuIcon::Glyph('\u{E7F4}')),
            Entry::Separator,
        ];
        if !top {
            let bar = &self.bars[index];
            let extras = &bar.config.dock.extras;
            if let Some(path) = flyouts::folder::downloads().map(|path| path.display().to_string()) {
                let there = bar.items.iter().any(|item| item.pinned && item.path.eq_ignore_ascii_case(&path));
                let change = if there { Command::Unpin(path) } else { Command::Pin(Pinned { path, name: None }) };
                entries.push(Entry::check("Downloads", change, there));
            }
            entries.extend([
                Entry::check("Show Desktop button", Command::ToggleExtra(Extra::Desktop), extras.contains(&Extra::Desktop)),
                Entry::check("Recycle Bin", Command::ToggleExtra(Extra::Trash), extras.contains(&Extra::Trash)),
                Entry::Separator,
            ]);
        }
        entries.extend([
            Entry::action("Choose what it shows", Command::Setting(if top { "top_modules" } else { "dock_modules" })),
            Entry::action("Change its design", Command::Setting(if top { "top_design" } else { "dock_design" }))
                .with_icon(glaze_ui::MenuIcon::Glyph('\u{E713}')),
        ]);
        let tokens = self.bars[index].tokens.menu(&ui.text);
        self.open_menu(ui, entries, point, &tokens);
    }

    /// The bar's newer modules' own clicks; `false` leaves it to the rest.
    fn module_click(&mut self, ui: &mut Ui, index: usize, module: Module, input: Trigger, point: (i32, i32)) -> bool {
        let model = &mut self.services.model.more;
        let sources = &mut self.services.sources;
        let step = match input {
            Trigger::WheelUp => 1,
            Trigger::WheelDown => -1,
            _ => 0,
        };
        match (module, input) {
            (Module::Cpu | Module::Memory | Module::Gpu | Module::Uptime, Trigger::Left) => {
                system::open("taskmgr.exe".into());
            }
            (Module::Disk, Trigger::Left) => {
                let drive = self.bars[index]
                    .config
                    .modules
                    .get(&ModuleRef::Builtin(Module::Disk))
                    .and_then(|o| o.drive)
                    .unwrap_or_else(readings::system_drive);
                flyouts::open_storage(drive);
            }
            (Module::Timer, Trigger::Left) if model.timer.is_some() => {
                let over = model.timer.as_ref().is_some_and(|t| t.over());
                self.time(if over { TimerDo::Stop } else { TimerDo::Pause });
            }
            (Module::Timer, Trigger::Left | Trigger::Right) => {
                let entries = TimerDo::entries(model.timer.as_ref());
                let tokens = self.bars[index].tokens.menu(&ui.text);
                self.open_menu(ui, entries, point, &tokens);
            }
            // Not the Clock app's: each step would start it.
            (Module::Timer, Trigger::WheelUp) if model.timer.as_ref().is_some_and(|t| t.item.is_none()) => self.time(TimerDo::Add(1)),
            (Module::Microphone, Trigger::Left | Trigger::Middle) => sources.change_microphone(None, true),
            (Module::Microphone, _) if step != 0 => sources.change_microphone(Some(0.04 * step as f32), false),
            (Module::Brightness, _) if step != 0 => sources.brighten(5 * step, model),
            (Module::Bluetooth, Trigger::Middle) => sources.toggle_bluetooth(model),
            (Module::Dnd, Trigger::Left) => sources.toggle_dnd(model),
            (Module::Awake, Trigger::Left) => model.awake = crate::awake::toggle(),
            (Module::Theme, Trigger::Left) => self.switch_theme(),
            (Module::Privacy, Trigger::Left) => {
                let camera = model.in_use.iter().any(|u| u.camera);
                system::open(if camera { "ms-settings:privacy-webcam" } else { "ms-settings:privacy-microphone" }.into());
            }
            (Module::Visualizer, Trigger::Left) => self.services.media.control(MediaAction::Toggle),
            (Module::Visualizer, _) if step != 0 => {
                self.services.media.control(if step > 0 { MediaAction::Previous } else { MediaAction::Next });
            }
            (Module::Trash, Trigger::Left) => system::open("shell:RecycleBinFolder".into()),
            (Module::Trash, Trigger::Right) => self.trash_menu(ui, index, point, false),
            (Module::Desktop, Trigger::Left) => system::show_desktop(),
            (Module::Fold, Trigger::Left) => self.bars[index].toggle_fold(),
            _ => return false,
        }
        self.dirty();
        true
    }

    /// The live pill answers for what it shows: a song and a timer pause at their picture, a plan's
    /// button opens its page, and the rest of the pill (`place`, on its screen) opens the home
    /// panel. The volume's own click opens the mixer. The wheel always changes the volume.
    fn live_click(
        &mut self,
        ui: &mut Ui,
        index: usize,
        input: Trigger,
        point: (i32, i32),
        (place, monitor): (Rect, &Monitor),
    ) -> bool {
        let shown = Live::now(&self.services.model);
        let on_picture = (point.0 as f32) < place.left + place.height();
        match (shown, input) {
            (Some(Live::Timer { over, .. }), Trigger::Left) if over || on_picture => {
                return self.module_click(ui, index, Module::Timer, input, point);
            }
            (Some(Live::Timer { .. }), Trigger::Right) => {
                return self.module_click(ui, index, Module::Timer, input, point);
            }
            (Some(Live::Song { .. }), Trigger::Left) if on_picture => self.services.media.control(MediaAction::Toggle),
            (Some(Live::Event { way: Some(_), .. }), Trigger::Left)
                if point.0 as f32 >= place.right - (live::WAY + 12.0) * self.bars[index].scale() =>
            {
                if let Some((event, _)) = &self.services.model.more.near {
                    crate::agenda::go(Some(event.id), &event.date, &event.link);
                }
            }
            (Some(Live::Song { .. } | Live::Timer { .. } | Live::Event { .. }), Trigger::Left) => {
                flyouts::open(flyouts::Kind::Home, place, monitor);
            }
            (Some(Live::Song { .. }), Trigger::Middle) => self.services.media.control(MediaAction::Next),
            (Some(Live::Message { code: Some(code), .. }), Trigger::Left) => {
                if let Some(message) = &mut self.services.model.more.message
                    && crate::flyouts::copy_secret(&code)
                {
                    message.copied = true;
                    message.until = Instant::now() + live::COPIED;
                }
            }
            (Some(Live::Message { .. }), Trigger::Left | Trigger::Right | Trigger::Middle) => {
                let message = self.services.model.more.message.take();
                let more = |note: &Notification| note.offer.as_ref().is_some_and(|offer| !offer.buttons.is_empty());
                if let Some(message) = message.filter(|m| input == Trigger::Left || input == Trigger::Right && more(&m.note)) {
                    if input == Trigger::Right {
                        flyouts::answer(message.note);
                    } else if let Some((kind, _)) = flyouts::toasts::own(message.note.id) {
                        flyouts::open(kind, place, monitor);
                    } else if let Some(aumid) = message.note.aumid {
                        toast::press(aumid, message.note.id, message.note.offer, None, String::new());
                    }
                }
            }
            _ => return false,
        }
        self.dirty();
        true
    }

    pub fn time(&mut self, what: TimerDo) {
        let now = Instant::now();
        let more = &mut self.services.model.more;
        let minutes = |m: u64| Duration::from_secs(60 * m);
        // One of the Clock app's changes there; here it shows at once.
        let item = more.timer.as_ref().and_then(|timer| timer.item);
        if let Some(id) = item.map(|id| id.to_string()) {
            let change = match what {
                TimerDo::Start(_) => None,
                TimerDo::Stop => Some("stop".to_owned()),
                TimerDo::Pause => Some("toggle".to_owned()),
                TimerDo::Add(m) => Some(m.to_string()),
            };
            if let Some(change) = change {
                system::open_app(glaze_config::programs::Program::Clock, &["--timer", &id, &change]);
            }
        }
        match (what, &mut more.timer) {
            (TimerDo::Start(m), timer) => *timer = Some(readings::Timer::start("", minutes(m), now)),
            (TimerDo::Stop, timer) => *timer = None,
            (TimerDo::Add(m), Some(timer)) => timer.add(minutes(m), now),
            (TimerDo::Pause, Some(timer)) => timer.pause(now),
            _ => {}
        }
        self.services.sources.count(now, more);
        self.dirty();
        // The bar's own ended: one of the Clock app's may run.
        if item.is_none() && matches!(what, TimerDo::Stop) {
            self.follow_clock();
        }
    }

    /// Light to dark and back, for Glaze and the apps.
    fn switch_theme(&mut self) {
        let more = &mut self.services.model.more;
        crate::flyouts::set_dark(!more.dark);
        more.dark = !more.dark;
        self.dirty();
    }

    /// The Recycle Bin's menu; as one of the dock's extras (`extra`) it can be taken away too.
    fn trash_menu(&mut self, ui: &mut Ui, index: usize, point: (i32, i32), extra: bool) {
        let mut entries = vec![
            Entry::action("Open Recycle Bin", Command::Launch("shell:RecycleBinFolder".into())),
            Entry::action("Empty Recycle Bin", Command::EmptyTrash),
        ];
        if extra {
            entries.extend([
                Entry::Separator,
                Entry::action("Remove from the dock", Command::ToggleExtra(Extra::Trash)),
            ]);
        }
        let tokens = self.bars[index].tokens.menu(&ui.text);
        self.open_menu(ui, entries, point, &tokens);
    }

    fn activate(
        &mut self,
        ui: &mut Ui,
        index: usize,
        target: Target,
        input: Trigger,
        point: (i32, i32),
    ) {
        let Some(b) = self.bars.get(index) else { return };
        let anchor = b
            .frame
            .hit_at(Point::new(
                (point.0 - b.origin().0) as f32,
                (point.1 - b.origin().1) as f32,
            ))
            .map_or(Rect::new(point.0 as f32, point.1 as f32, 1.0, 1.0), |h| {
                h.rect.offset(b.origin().0 as f32, b.origin().1 as f32)
            });
        let monitor = b.monitor.clone();
        if let Some(action) = module_of(&target)
            .and_then(|m| b.config.modules.get(&m))
            .and_then(|o| o.click.get(input))
            .filter(|a| **a != Action::Builtin(BuiltinAction::Default))
            .cloned()
        {
            self.action(action, anchor, &monitor);
            return;
        }
        match target {
            Target::Module(module) => {
                let action = b
                    .config
                    .modules
                    .get(&module)
                    .and_then(|o| o.click.get(input))
                    .cloned();
                if let Some(action) =
                    action.filter(|a| *a != Action::Builtin(BuiltinAction::Default))
                {
                    self.action(action, anchor, &monitor);
                    return;
                }
                let module = match module {
                    ModuleRef::Builtin(module) => module,
                    ModuleRef::Custom(id) => {
                        match plugin_modules::panel_of(&id).filter(|_| input == Trigger::Left) {
                            Some(panel) => flyouts::open(
                                flyouts::Kind::Plugin(plugin_modules::panel_number(&panel)),
                                anchor,
                                &monitor,
                            ),
                            None => {
                                plugin_modules::click(&id);
                            }
                        }
                        return;
                    }
                    ModuleRef::Break => return,
                };
                let grouped = b.tokens.family == Family::Fluent;
                if module == Module::Live && self.live_click(ui, index, input, point, (anchor, &monitor)) {
                    return;
                }
                if self.module_click(ui, index, module, input, point) {
                    return;
                }
                if input == Trigger::Right {
                    return self.bar_menu(ui, index, point);
                }
                if input == Trigger::Left
                    && crate::integrations::module_click(
                        &ModuleRef::Builtin(module),
                        anchor,
                        &monitor,
                    )
                {
                    return;
                }
                let flyout = match (module, input) {
                    (Module::Start, Trigger::Left) => Some(flyouts::Kind::Launcher),
                    (Module::Clock, Trigger::Left) => Some(flyouts::Kind::Calendar),
                    (Module::Clock, Trigger::Middle) | (Module::Notifications, Trigger::Left) => {
                        Some(flyouts::Kind::Notifications)
                    }
                    (Module::Quick, Trigger::Left) => Some(flyouts::Kind::Quick),
                    (Module::Network | Module::NetworkSpeed, Trigger::Left) => Some(if grouped {
                        flyouts::Kind::Quick
                    } else {
                        flyouts::Kind::Wifi
                    }),
                    (Module::Brightness, Trigger::Left) => Some(flyouts::Kind::Quick),
                    (Module::Weather, Trigger::Left) => Some(flyouts::Kind::Weather),
                    (Module::Limits, Trigger::Left) => Some(flyouts::Kind::Limits),
                    (Module::Shelf, Trigger::Left) => Some(flyouts::Kind::Shelf),
                    (Module::Volume | Module::Live, Trigger::Left) => Some(if grouped {
                        flyouts::Kind::Quick
                    } else {
                        flyouts::Kind::Mixer
                    }),
                    (Module::Battery, Trigger::Left) => Some(if grouped {
                        flyouts::Kind::Quick
                    } else {
                        flyouts::Kind::Energy
                    }),
                    (Module::Bluetooth, Trigger::Left) => Some(flyouts::Kind::Bluetooth),
                    (Module::Power, Trigger::Left) => Some(flyouts::Kind::Power),
                    (Module::Language, Trigger::Left) => Some(flyouts::Kind::Language),
                    _ => None,
                };
                if let Some(kind) = flyout {
                    flyouts::open(kind, anchor, &monitor);
                    return;
                }
                match (module, input) {
                    (Module::Search, Trigger::Left) => system::search(),
                    (Module::Stats, Trigger::Left) => system::open("taskmgr.exe".into()),
                    (Module::Network | Module::NetworkSpeed, Trigger::Middle) => {
                        system::open("ms-settings:network".into())
                    }
                    (Module::Media, Trigger::Left) => {
                        self.services.media.control(MediaAction::Toggle)
                    }
                    (Module::Media, Trigger::Middle) => {
                        self.services.media.control(MediaAction::Next)
                    }
                    (Module::Media, Trigger::WheelUp) => {
                        self.services.media.control(MediaAction::Previous)
                    }
                    (Module::Media, Trigger::WheelDown) => {
                        self.services.media.control(MediaAction::Next)
                    }
                    (Module::Volume, Trigger::Middle) => self.volume(None, true),
                    (Module::Volume | Module::Live, Trigger::WheelUp) => self.volume(Some(0.04), false),
                    (Module::Volume | Module::Live, Trigger::WheelDown) => self.volume(Some(-0.04), false),
                    _ => {}
                }
            }
            Target::Workspace(i) if input == Trigger::Left => {
                let current = self.services.model.workspaces.current;
                for _ in 0..current.abs_diff(i) {
                    system::switch_desktop(if i > current {
                        Direction::Right
                    } else {
                        Direction::Left
                    });
                }
            }
            Target::Workspace(_) if input == Trigger::WheelUp => {
                system::switch_desktop(Direction::Left);
            }
            Target::Workspace(_) if input == Trigger::WheelDown => {
                system::switch_desktop(Direction::Right);
            }
            Target::Tray(id) => {
                if !matches!(input, Trigger::Left | Trigger::Middle | Trigger::Right) {
                    return;
                }
                if id == providers::tray::OVERFLOW {
                    if input == Trigger::Left {
                        flyouts::open(flyouts::Kind::TrayOverflow, anchor, &monitor);
                    }
                } else if input == Trigger::Right && shift_held() {
                    if let Some(item) = self
                        .services
                        .model
                        .tray
                        .iter()
                        .find(|t| t.id == id)
                        .cloned()
                    {
                        self.open_menu(
                            ui,
                            vec![
                                Entry::action("Move to hidden icons", Command::UnpinTray(item))
                                    .with_icon(glaze_ui::MenuIcon::Glyph('\u{E718}')),
                            ],
                            point,
                            &self.bars[index].tokens.menu(&ui.text),
                        );
                    }
                } else if self.services.tray_host.active() {
                    self.services.tray_host.click(
                        id,
                        match input {
                            Trigger::Right => Click::Right,
                            Trigger::Middle => Click::Middle,
                            _ => Click::Left,
                        },
                        point,
                        Some([
                            anchor.left as i32,
                            anchor.top as i32,
                            anchor.width() as i32,
                            anchor.height() as i32,
                        ]),
                    );
                } else {
                    self.services.tray.click(
                        id,
                        match input {
                            Trigger::Right => TrayButton::Right,
                            Trigger::Middle => TrayButton::Middle,
                            _ => TrayButton::Left,
                        },
                    );
                }
            }
            Target::Dock(item) => {
                let opens = self.bars[index].config.dock.app_middle == AppMiddle::New;
                if input == Trigger::Middle && opens {
                    self.bars[index].animate_item(item.key.clone(), true, Instant::now());
                }
                self.preview = None;
                self.preview_due = None;
                let (click, middle, wheel) = {
                    let dock = &self.bars[index].config.dock;
                    (dock.app_click, dock.app_middle, dock.app_wheel)
                };
                match input {
                    Trigger::Left => {
                        if let Some(w) = item.windows.first() {
                            // SAFETY: read-only query on an enumerated window (a stale handle fails).
                            let front = w.active && !unsafe { IsIconic(system::hwnd(w.hwnd)) }.as_bool();
                            match click {
                                AppClick::Previews if item.windows.len() > 1 => {
                                    return self.show_preview(ui, index, &item.key);
                                }
                                _ if !front => {
                                    system::activate(system::hwnd(w.hwnd));
                                }
                                AppClick::Keep => {}
                                AppClick::Cycle if item.windows.len() > 1 => {
                                    if let Some(next) = cycle_window_hwnd(&item.windows, true) {
                                        system::activate(system::hwnd(next));
                                    }
                                }
                                _ => {
                                    system::minimize(system::hwnd(w.hwnd));
                                    if let Some(next) = providers::apps::front_window(Some(w.hwnd)) {
                                        system::activate(system::hwnd(next));
                                    }
                                }
                            }
                        } else {
                            self.open_item(index, &item);
                        }
                        self.services.refresh_apps();
                        self.update_items();
                    }
                    Trigger::Middle => match middle {
                        AppMiddle::New => system::open(item.path),
                        AppMiddle::Close => {
                            let front = item.windows.iter().find(|w| w.active).or(item.windows.first());
                            if let Some(w) = front {
                                system::close(system::hwnd(w.hwnd));
                            }
                        }
                        AppMiddle::None => {}
                    },
                    Trigger::Double => {}
                    Trigger::WheelUp | Trigger::WheelDown if wheel == AppWheel::Volume => {
                        let who = flyouts::Who { exe: item.exe, aumid: item.aumid, name: item.name };
                        flyouts::program_sound(Some(who), if input == Trigger::WheelUp { Sound::Louder } else { Sound::Quieter });
                    }
                    Trigger::WheelUp | Trigger::WheelDown if wheel == AppWheel::None => {}
                    Trigger::WheelUp | Trigger::WheelDown => {
                        if let Some(hwnd) =
                            cycle_window_hwnd(&item.windows, input == Trigger::WheelDown)
                        {
                            system::activate(system::hwnd(hwnd));
                            self.services.refresh_apps();
                            self.update_items();
                        }
                    }
                    Trigger::Right => {
                        let mut entries: Vec<_> = Vec::new();
                        entries.push(Entry::action(
                            &item.name,
                            Command::Launch(item.path.clone()),
                        ));
                        entries.push(if item.pinned {
                            Entry::action("Unpin", Command::Unpin(item.path.clone())).with_icon(glaze_ui::MenuIcon::Glyph('\u{E718}'))
                        } else {
                            Entry::action(
                                "Pin",
                                Command::Pin(Pinned {
                                    path: item.path.clone(),
                                    name: Some(item.name.clone()),
                                }),
                            ).with_icon(glaze_ui::MenuIcon::Glyph('\u{E718}'))
                        });
                        let arranged = item.windows.first().and_then(|w| crate::tiling::is_arranged(system::hwnd(w.hwnd)));
                        if let Some((exe, on)) = arranged {
                            entries.push(Entry::check("Arrange its windows", Command::Arrange { exe, on: !on }, on));
                        }
                        if item.windows.len() == 1 {
                            entries.push(Entry::action("Keep it live on top", Command::Live(item.windows[0].hwnd))
                                .with_icon(glaze_ui::MenuIcon::Glyph('\u{E7B3}')));
                            entries.push(Entry::action(
                                "Close window",
                                Command::Close(item.windows[0].hwnd),
                            ).with_icon(glaze_ui::MenuIcon::Glyph('\u{E711}')));
                        }
                        if item.windows.len() > 1 {
                            entries.push(Entry::action(
                                "Close all windows",
                                Command::CloseAll(item.windows.iter().map(|w| w.hwnd).collect()),
                            ).with_icon(glaze_ui::MenuIcon::Glyph('\u{E711}')));
                        }
                        if let Some(task) = system::EndTask::for_windows(&item.windows) {
                            entries.push(Entry::action("End task", Command::EndTask(task))
                                .with_icon(glaze_ui::MenuIcon::Glyph('\u{E71A}')));
                        }
                        let tokens = self.bars[index].tokens.menu(&ui.text);
                        let (tx, rx) = std::sync::mpsc::channel();
                        let app = item.clone();
                        let icon_size = (16.0 * monitor.dpi as f32 / 96.0 * tokens.scale).round() as u32;
                        // SAFETY: read only thread id, used solely to wake our message queue.
                        let thread =
                            unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
                        let pending = if std::thread::Builder::new()
                            .name("jump-list".into())
                            .spawn(move || {
                                let mut sections = providers::jump_list::load(&app);
                                let send = |update| {
                                    if tx.send(update).is_err() { return false; }
                                    // SAFETY: wake our own UI thread, without any input injection.
                                    let _ = unsafe {
                                        windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW(
                                            thread,
                                            providers::wake::WM_WAKE,
                                            Default::default(),
                                            Default::default(),
                                        )
                                    };
                                    true
                                };
                                if !send(JumpUpdate { sections: sections.clone(), app_icon: None, complete: false }) { return; }
                                let app_icon = providers::jump_list::load_icons(&mut sections, &app.path, icon_size);
                                send(JumpUpdate { sections, app_icon, complete: true });
                            })
                            .is_ok()
                        {
                            Some(JumpPending {
                                rx,
                                basic: entries.clone(),
                            })
                        } else {
                            None
                        };
                        self.open_menu(ui, entries, point, &tokens);
                        self.jump_pending = pending;
                    }
                }
            }
            Target::Extra(Extra::Desktop) if input == Trigger::Left => system::show_desktop(),
            Target::Extra(Extra::Trash) if input == Trigger::Left => {
                system::open("shell:RecycleBinFolder".into())
            }
            Target::Extra(Extra::Trash) if input == Trigger::Right => self.trash_menu(ui, index, point, true),
            Target::Extra(Extra::Desktop) if input == Trigger::Right => self.bar_menu(ui, index, point),
            _ => {}
        }
    }

    fn action(&mut self, action: Action, anchor: Rect, monitor: &Monitor) {
        match action {
            Action::Exec { exec, args } => providers::custom::exec(&exec, &args),
            Action::Open { open } => system::open(open),
            Action::Run { run } => {
                if !flyouts::run(&run, anchor, monitor) {
                    log::warn!("bars.json: the launcher has no command {run:?}");
                }
            }
            Action::Builtin(action) => {
                use BuiltinAction::*;
                let kind = builtin_flyout(action);
                if let Some(kind) = kind {
                    flyouts::open(kind, anchor, monitor);
                    return;
                }
                match action {
                    NativeStart => system::start_menu(),
                    NativeNotifications => {
                        system::action_center(providers::actions::Panel::Notifications)
                    }
                    NativeQuickSettings => system::action_center(providers::actions::Panel::Quick),
                    Search => system::search(),
                    TaskManager => system::open("taskmgr.exe".into()),
                    Settings => system::open("ms-settings:".into()),
                    ShowDesktop => system::show_desktop(),
                    MediaToggle => self.services.media.control(MediaAction::Toggle),
                    MediaNext => self.services.media.control(MediaAction::Next),
                    MediaPrevious => self.services.media.control(MediaAction::Previous),
                    VolumeUp => self.volume(Some(0.04), false),
                    VolumeDown => self.volume(Some(-0.04), false),
                    VolumeMute => self.volume(Option::None, true),
                    AppVolumeUp => flyouts::program_sound(Option::None, Sound::Louder),
                    AppVolumeDown => flyouts::program_sound(Option::None, Sound::Quieter),
                    AppVolumeMute => flyouts::program_sound(Option::None, Sound::Mute),
                    WorkspaceNext => system::switch_desktop(Direction::Right),
                    WorkspacePrevious => system::switch_desktop(Direction::Left),
                    Lock => system::power(PowerAction::Lock),
                    Explorer => system::open("explorer.exe".into()),
                    TransparencyBoard => {
                        if let Ok(exe) = std::env::current_exe() {
                            let capture = exe.with_file_name("glaze-capture.exe");
                            if capture.is_file() {
                                let mut cmd = std::process::Command::new(capture);
                                cmd.args(["--board", "--toggle"]);
                                glaze_desktop::start(cmd);
                            }
                        }
                    }
                    MicrophoneMute => {
                        self.services.sources.change_microphone(Option::None, true);
                        self.dirty();
                    }
                    BrightnessUp | BrightnessDown => {
                        let by = if action == BrightnessUp { 5 } else { -5 };
                        self.services.sources.brighten(by, &mut self.services.model.more);
                        self.dirty();
                    }
                    ThemeToggle => self.switch_theme(),
                    _ => {}
                }
            }
        }
    }

    fn volume(&mut self, delta: Option<f32>, toggle_mute: bool) {
        if let Some(audio) = &self.services.audio {
            audio.change(delta, toggle_mute);
        }
    }
    /// Opens the dock's menu at `point`, drawn with the bar's theme (`tokens`).
    fn open_menu(
        &mut self,
        ui: &mut Ui,
        entries: Vec<Entry<Command>>,
        point: (i32, i32),
        tokens: &glaze_ui::Tokens,
    ) {
        self.jump_pending = None;
        let attached=self.bars.iter().find_map(|b|b.menu_attachment(point).map(|(a,hit)|(b.surface.id(),hit,a)));
        self.menu_anchor=attached.map(|(id,hit,_)|(id,hit));
        let jump=entries.iter().any(|e|matches!(e.plain(),Entry::Action{command:Command::Pin(_)|Command::Unpin(_),..}));
        if self.menu.is_none() {
            self.menu = Menu::new("Dock commands").ok();
        }
        if let Some(menu) = &mut self.menu {
            let dock = self.bars.iter().find(|b| {
                b.kind == BarKind::Dock
                    && b.monitor.rect.x <= point.0
                    && point.0 < b.monitor.rect.x + b.monitor.rect.width
                    && b.monitor.rect.y <= point.1
                    && point.1 < b.monitor.rect.y + b.monitor.rect.height
            });
            let config = dock.map_or(&self.config, |b| &b.config);
            let animation = &config.dock.animation;
            let timing = motion::resolve(
                animation,
                true,
                motion::Leaf::Open,
                self.system.animations,
                config.performance.active(glaze_desktop::on_battery()),
            );
            let mut popup = dock
                .and_then(|b| b.tokens.popup.clone())
                .unwrap_or_else(|| tokens.clone());
            if jump { jump_menu::style(&mut popup); }
            let performance = config.performance.active(glaze_desktop::on_battery());
            menu.set_interaction_timings(
                motion::resolve(
                    animation,
                    true,
                    motion::Leaf::Hover,
                    self.system.animations,
                    performance,
                ),
                motion::resolve(
                    animation,
                    true,
                    motion::Leaf::Press,
                    self.system.animations,
                    performance,
                ),
            );
            menu.set_presentation(
                popup,
                glaze_ui::menu::MenuMotion {
                    timing,
                    style: motion::reveal(motion::presentation(
                        animation,
                        true,
                        motion::Leaf::Open,
                    )),
                },
            );
            menu.set_width(jump.then_some(280.0));
            if let Some((_,_,attachment))=attached {
                let _=menu.open_attached(ui,entries,attachment,screen_at(point.0,point.1),tokens);
            } else {
                let _ = menu.open(ui, entries, point, screen_at(point.0, point.1), tokens);
            }
        }
    }
    fn command(&mut self, command: Command) {
        match command {
            Command::EndTask(task) => task.run(),
            Command::Close(w) => system::close(system::hwnd(w)),
            Command::Live(w) => _ = system::open_app(glaze_config::programs::Program::Capture, &["--live", &w.to_string()]),
            Command::Arrange { exe, on } => {
                let changed = glaze_config::Config::load().and_then(|mut config| {
                    config.tiling.float.retain(|e| *e != exe);
                    if !on {
                        config.tiling.float.push(exe);
                    }
                    config.save()
                });
                if let Err(e) = changed {
                    log::warn!("which windows arrange themselves: {e:#}");
                }
            }
            Command::CloseAll(windows) => {
                for w in windows {
                    system::close(system::hwnd(w));
                }
            }
            Command::Launch(path) => system::open(path),
            Command::Jump(launch) => launch.open(),
            Command::EmptyTrash => trash::empty(),
            Command::ToggleExtra(extra) => {
                let extras = extra.toggled(&self.config.dock.extras);
                if let Err(e) = config::path().and_then(|path| config::set_field(&path, "dock", "extras", extras)) {
                    log::warn!("changing the dock's extras: {e:#}");
                }
                self.config_changed();
            }
            Command::Timer(what) => self.time(what),
            Command::ShowDesktop => system::show_desktop(),
            Command::Setting(id) => crate::apps::open_studio_setting(id),
            Command::Pin(pin) => self.edit_pins(move |pins| {
                if !pins.iter().any(|p| p.path.eq_ignore_ascii_case(&pin.path)) {
                    pins.push(pin);
                }
            }),
            Command::Unpin(path) => {
                self.edit_pins(move |pins| pins.retain(|p| !p.path.eq_ignore_ascii_case(&path)))
            }
            Command::UnpinTray(item) => {
                if providers::tray_data::is_pinned(&item, &self.config.tray.pinned) {
                    self.toggle_tray_pin(&item);
                }
            }
        }
    }
    fn edit_pins(&mut self, change: impl FnOnce(&mut Vec<Pinned>) + 'static) {
        self.pending_pins.push(Box::new(change));
        if self.pins_ready || self.config.raw().get("dock").and_then(|d| d.get("pinned")).is_some() {
            self.save_pins();
        }
    }

    // An edit before the first scan must not replace Windows' pins with just the new pin.
    fn save_pins(&mut self) {
        if self.pending_pins.is_empty() { return; }
        let edits = std::mem::take(&mut self.pending_pins);
        let edited = config::path().and_then(|path| {
            config::edit(&path, |root| {
                let mut pins = root.get("dock").and_then(|d| d.get("pinned"))
                    .and_then(|p| serde_json::from_value(p.clone()).ok())
                    .unwrap_or_else(|| self.system_pins.clone());
                for edit in edits { edit(&mut pins); }
                config::set(root, "dock", "pinned", serde_json::to_value(pins).unwrap());
            })
        });
        if let Err(e) = edited {
            log::warn!("saving dock pins: {e:#}");
        }
        self.config_changed();
    }
    fn drop_item(&mut self, index: usize, target: Target, at: Point) {
        let Target::Dock(item) = target else {
            return;
        };
        if item.key.contains('#') {
            return;
        }
        let b = &self.bars[index];
        let (before, far) = pin_drop_slot(&b.frame, b.horizontal(), &item.path, at);
        self.edit_pins(move |pins| {
            pins.retain(|p| !p.path.eq_ignore_ascii_case(&item.path));
            if !far {
                pins.insert(
                    before.min(pins.len()),
                    Pinned {
                        path: item.path,
                        name: Some(item.name),
                    },
                );
            }
        });
    }

    /// What the bars on `monitor` are to be.
    fn on_monitor(&self, config: &BarsConfig, monitor: &Monitor) -> Result<BarsConfig> {
        let mut config = config.for_monitor(&monitor.device, monitor.primary)?;
        config.resolve(|| self.system_pins.clone());
        // Plugin height also participates in the work-area reservation.
        if let Some(h) = plugin_style::number("top-bar", "top", config.raw(), "height") {
            config.top.height = f64::from(h.clamp(16.0, 96.0));
        }
        if self.shelf_out {
            config.lend(Module::Shelf);
        }
        Ok(config)
    }

    /// The top bar has the shelf ready as soon as something is dragged over it; a dock, whose
    /// icons would move away from the pointer, only once something is on it.
    fn wants_shelf(&self) -> bool {
        let over_top = self.drag.as_ref().is_some_and(|drag| drag.bar().and_then(|i| self.bars.get(i)).is_some_and(|b| b.kind == BarKind::Top));
        over_top || crate::shelf::with(|shelf| !shelf.items.is_empty())
    }

    /// Keep compatible windows and resize their reservations in place. Dropping a reservation
    /// before resizing would make Explorer expand maximized apps and then shrink them again.
    fn reconcile(&mut self, ui: &mut Ui) -> Result<()> {
        self.bars.retain(|bar| !bar.studio_only);
        plugin_modules::place(&self.config);
        self.press = None;
        self.single_due = None;
        self.preview = None;
        self.preview_due = None;
        self.preview_close = None;
        let mut old = std::mem::take(&mut self.bars);
        if let Some(menu) = &mut self.menu {
            menu.close();
        }
        let monitors = monitor_infos();
        startup::ready("shell", "monitors_ms");
        for old in &self.monitors {
            if !monitors.iter().any(|m| m.device == old.device) {
                glass::publish(glass::Source::Bars, old, &[]);
                self.published.remove(&old.device);
            }
        }
        self.monitors = monitors.clone();
        let mut wanted = Vec::new();
        let shared = Config::load().unwrap_or_default();
        let desktop = shared.look;
        let context = BarAppearance {
            base: &self.appearance,
            glass: self.theme_glass,
            desktop: &desktop,
            system: &self.system,
            text: &ui.text,
            battery: glaze_desktop::on_battery(),
            wallpaper: shared.wallpaper_enabled,
        };
        for monitor in monitors {
            let config = self.on_monitor(&self.config, &monitor)?;
            for kind in [BarKind::Top, BarKind::Dock] {
                if bar::included(kind, &config, &monitor) {
                    let tokens = context.tokens(kind, &config, &monitor, None);
                    let window = self.blend.as_ref().and_then(|b| b.color(&monitor.device));
                    let filled = context.filled(kind, &config, &monitor, window);
                    let animate = self.system.animations;
                    wanted.push((kind, config.clone(), monitor.clone(), tokens, animate, filled));
                }
            }
        }
        // Keep each bar whose geometry stays; drop the others before any new one reserves.
        let kept: Vec<Option<Bar>> = wanted
            .iter()
            .map(|(kind, config, monitor, tokens, ..)| {
                let geometry = Bar::geometry(*kind, config, monitor);
                old.iter()
                    .position(|b| {
                        Bar::geometry(b.kind, b.durable_config(), &b.monitor) == geometry
                            && b.tokens.scale == tokens.scale
                    })
                    .map(|i| old.swap_remove(i))
            })
            .collect();
        let rebuilt = !old.is_empty() || kept.iter().any(Option::is_none);
        drop(old);
        for ((kind, config, monitor, tokens, animate, filled), kept) in wanted.into_iter().zip(kept) {
            let mut bar = match kept {
                Some(mut bar) => {
                    let resize = bar.band_changed(&config);
                    bar.monitor = monitor;
                    bar.restyle(config, tokens, animate);
                    if self.owner.is_some() && (rebuilt || resize) {
                        bar.reserve();
                    }
                    bar
                }
                None => {
                    let mut bar = Bar::new(kind, config, monitor, tokens, animate)?;
                    bar.hidden = hidden_for_fullscreen(kind, self.asleep,
                        self.full_displays.contains(&bar.monitor.device), self.game_active);
                    bar.items = self.services.bar_items(&bar);
                    if self.owner.is_some() {
                        bar.reserve();
                    }
                    bar
                }
            };
            bar.set_filled_look(filled);
            // Present immediately: creating the remaining windows is not part of this
            // surface's first-frame dependency chain.
            bar.paint(
                ui,
                &self.services.model,
                &mut self.images,
                Instant::now(),
                false,
            )?;
            self.bars.push(bar);
        }
        if self.owner.is_some() {
            if rebuilt {
                self.services.refresh_apps();
            }
            self.repair |= rebuilt;
        }
        self.update_items();
        // Reconciliation always reserves durable geometry, then previews only owned pixels.
        self.studio_dock_pending |= self.studio_config.is_some();
        Ok(())
    }
    fn sync_explorer(&mut self) {
        let wanted = self.wanted_taskbar();
        let Some(owner) = &mut self.owner else { return };
        if owner.wanted != Some(wanted) {
            providers::hooks::watch_taskbar(wanted.mode == TaskbarMode::Hide);
        }
        owner.sync(wanted, self.bars.iter().filter_map(|b| b.reservation), std::mem::take(&mut self.repair));
        if let Some(result) = owner.take() {
            self.reservation_due = result.retry;
            for (bar, grant) in self.bars.iter_mut().filter(|b| b.reservation.is_some()).zip(result.grants) {
                if let Some(band) = grant { bar.grant(band); }
            }
        }
    }
    fn update_items(&mut self) {
        for b in &mut self.bars {
            if b.kind == BarKind::Dock || b.lists_windows() {
                let items = self.services.bar_items(b);
                b.update_items(items);
            }
        }
    }
    fn dirty(&mut self) {
        for b in &mut self.bars {
            b.dirty = true;
        }
    }
    pub fn integration_changed(&mut self) {
        self.subscribe();
        self.dirty();
    }
    /// Freeze background providers on every screen during core's conservative game hint.
    pub fn set_game_activity(&mut self, active: bool) {
        if self.game_active == active { return; }
        self.game_active = active;
        // The shared source sleeps through games, including the exit's foreground event.
        // Re-arm the subscription's snapshot bits so visibility reconciles on both edges.
        self.services.start();
        self.subscribe();
    }
    fn subscribe(&mut self) {
        let topics = self
            .bars
            .iter()
            .filter(|b| b.shows_content())
            .flat_map(Bar::topics)
            .filter(|_| !self.game_active)
            .filter(|t| self.fullscreen.is_none() || !t.periodic())
            .collect();
        let configs: Vec<_> = self
            .bars
            .iter()
            .filter(|b| b.shows_content())
            .map(|b| &b.config)
            .collect();
        // Tick every second only when an on-screen clock actually renders seconds.
        let seconds = self.bars.iter().any(|b| {
            b.shows_content()
                && b.topics().contains(&providers::actions::Topic::Clock)
                && providers::clock::shows_seconds(if b.kind == BarKind::Top {
                    &b.config.top.clock
                } else {
                    &b.config.dock.clock
                })
        });
        // Also in games: giving the tray back and taking it again makes every program add its
        // icons anew, twice for each full-screen window.
        let tray = self
            .bars
            .iter()
            .any(|b| b.topics().contains(&providers::actions::Topic::Tray))
            && (self.config.tray.host || self.config.taskbar_mode() == TaskbarMode::Hide);
        self.services.subscribe(topics, &configs, seconds, tray);
        crate::integrations::bar_subscriptions(
            self.bars
                .iter()
                .filter(|b| b.shows_content())
                .filter(|_| !self.game_active)
                .flat_map(|b| bar_modules(b.kind, &b.config)),
            self.bars
                .iter()
                .any(|b| !self.game_active && b.shows_content() && b.kind == BarKind::Dock),
        );
        let trash = self
            .bars
            .iter()
            .any(|b| b.shows_content() && b.topics().contains(&providers::actions::Topic::Trash));
        if trash != self.trash.is_some() {
            self.trash = trash
                .then(|| {
                    self.broadcast
                        .as_ref()
                        .and_then(|b| TrashWatch::new(b.hwnd()))
                })
                .flatten();
            self.trash_read = trash.then(|| {
                let source = services::Latest::new(self.services.waker.clone(), || trash::full);
                source.refresh();
                source
            });
        }
    }
    fn wanted_taskbar(&self) -> Wanted {
        let any_durable = self.bars.iter().any(|b| !b.studio_only);
        let has_dock = self
            .bars
            .iter()
            .any(|b| !b.studio_only && b.kind == BarKind::Dock);
        wanted_taskbar_for(&self.config, any_durable, has_dock)
    }
    fn read_theme(&mut self) {
        let config = Config::load().unwrap_or_default();
        let desktop = config.look;
        let loaded = glaze_theme::locate(Some(&config.theme))
            .and_then(LoadedTheme::load)
            .ok();
        self.images.configure(
            self.config.icons.as_deref().or(desktop.text.icon_pack.as_deref()),
            loaded
                .as_ref()
                .map_or_else(Default::default, |t| t.dir.clone()),
        );
        if self.studio_image_root.is_some() {
            self.studio_image_root = Some((self.images.pack_name.clone(), self.images.theme.clone()));
        }
        self.services.model.more.dark = crate::look::settings::scheme(&desktop, glass::Family::Bars)
            .map_or(self.system.scheme == providers::accent::Scheme::Dark, |s| s == glaze_config::look::Scheme::Dark);
        self.appearance = look::theme_appearance(loaded.as_ref());
        self.theme_glass = loaded
            .as_ref()
            .and_then(|t| t.theme.bars.as_ref())
            .and_then(|s| s.glass);
        self.theme_watch = None;
        if let Some(t) = &loaded
            && let Ok(text) = std::fs::read_to_string(t.dir.join("theme.json"))
            && let Ok(value) = serde_json::from_str(&text)
        {
            look::warn_dropped(&value);
        }
        if let Some(theme) = &loaded {
            self.theme_watch = glaze_fswatch::Watch::files(&theme.dir, &["theme.json"], || {
                crate::inbox::post(crate::inbox::WM_CONFIG, 0);
            })
            .ok();
        }
    }
    fn watch(&mut self) {
        let Ok(dir) = glaze_config::dir() else {
            return;
        };
        let waker = self.services.waker.clone();
        if let Ok(watcher) = glaze_fswatch::Watch::files(&dir, &["bars.json"], move || {
            waker.send(providers::wake::Msg::Config);
        })
        {
            self.watches.push(watcher);
        }
    }
}

impl Drop for Bars {
    fn drop(&mut self) {
        providers::hooks::watch_taskbar(false);
        self.services.tray_host.set_active(false);
        for monitor in monitor_infos() {
            glass::publish(glass::Source::Bars, &monitor, &[]);
        }
        self.bars.clear();
        self.owner = None;
        if !self.pending_pins.is_empty() {
            if let Some(pins) = self.pin_read.finish(Duration::from_millis(250)) {
                self.system_pins = pins;
                self.save_pins();
            } else {
                log::error!("could not save the dock edit: Windows pins still unavailable");
            }
        }
    }
}

/// Whether Shift was held when the current input message was generated.
pub(crate) fn shift_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
    // SAFETY: read-only query of the thread's message-queue keyboard state.
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

fn trigger(button: Button) -> Trigger {
    match button {
        Button::Left => Trigger::Left,
        Button::Middle => Trigger::Middle,
        Button::Right => Trigger::Right,
    }
}
fn load_config(pins: &[Pinned]) -> Result<BarsConfig> {
    let mut config = config::path().and_then(|p| BarsConfig::load(&p))?;
    if let Ok(value) = serde_json::to_value(&config) {
        look::warn_dropped(&value);
    }
    config.resolve(|| pins.to_vec());
    glaze_bars::clock::follow_bar(&config);
    Ok(config)
}

/// What the bars start with. A mistake in the file, or an option only a newer Glaze knows, must not
/// leave anyone without a desktop: they start as they come then, and the file stays as it is.
fn or_defaults(read: Result<BarsConfig>, pins: &[Pinned]) -> Result<BarsConfig> {
    read.or_else(|e| {
        log::error!("bars.json: {e:#}; starting with the defaults");
        crate::reports::config_rejected(glaze_telemetry::ConfigFile::Bars);
        let mut config = BarsConfig::parse("{}")?;
        config.resolve(|| pins.to_vec());
        Ok(config)
    })
}

/// A double click as the bars take it. Windows reports a quick second press as a double click,
/// with no press before it: a left one is a press like any other, so every click on a module
/// toggles its flyout, except on a tray icon (`tray_icon`), which takes the double click itself.
pub(crate) fn double_click(p: glaze_ui::Pointer, button: Button, tray_icon: bool) -> Event {
    if button == Button::Left && !tray_icon {
        Event::Press(p, button)
    } else {
        Event::DoubleClick(p, button)
    }
}

/// The module whose options `target` follows.
fn module_of(target: &Target) -> Option<ModuleRef> {
    match target {
        Target::Module(module) => Some(module.clone()),
        Target::Tray(_) => Some(ModuleRef::Builtin(Module::Tray)),
        Target::Workspace(_) => Some(ModuleRef::Builtin(Module::Workspaces)),
        _ => None,
    }
}

/// The user's own clicks for `target`, or for the bar between its items.
fn clicks<'a>(bar: &'a Bar, target: Option<&Target>) -> Option<&'a Clicks> {
    match target {
        Some(target) => bar.config.modules.get(&module_of(target)?).map(|o| &o.click),
        None if bar.kind == BarKind::Top => Some(&bar.config.top.click),
        None => Some(&bar.config.dock.click),
    }
}

/// Only flyout modules speculate a capture, never ordinary app/volume-wheel clicks.
fn opens_flyout(target: &Target, config: &BarsConfig) -> bool {
    if let Some(action) = module_of(target)
        .and_then(|m| config.modules.get(&m))
        .and_then(|m| m.click.left.as_ref())
    {
        match action {
            Action::Builtin(BuiltinAction::Default) => {}
            Action::Builtin(action) => return builtin_flyout(*action).is_some(),
            _ => return false,
        }
    }
    matches!(
        target,
        Target::Module(ModuleRef::Builtin(
            Module::Start
                | Module::Clock
                | Module::Quick
                | Module::Network
                | Module::NetworkSpeed
                | Module::Volume
                | Module::Brightness
                | Module::Power
                | Module::Language
                | Module::Notifications
        ))
    ) || matches!(target, Target::Tray(id) if id == providers::tray::OVERFLOW)
}

/// Computes the target pinned-list insertion index and whether the pointer has left the dock
/// far enough to unpin, shared between live drag feedback and drop commit.
pub(super) fn pin_drop_slot(
    frame: &view::Frame,
    horizontal: bool,
    dragged_path: &str,
    at: Point,
) -> (usize, bool) {
    let far = at.x < -64.0
        || at.y < -64.0
        || at.x > frame.size.0 as f32 + 64.0
        || at.y > frame.size.1 as f32 + 64.0;
    let coordinate = if horizontal { at.x } else { at.y };
    let before = frame
        .list
        .hits
        .iter()
        .filter(|h| {
            matches!(
                frame.targets.get(h.id as usize - 1),
                Some(Target::Dock(app))
                    if app.pinned && !app.path.eq_ignore_ascii_case(dragged_path)
            )
        })
        .filter(|h| {
            coordinate
                > if horizontal {
                    (h.rect.left + h.rect.right) / 2.0
                } else {
                    (h.rect.top + h.rect.bottom) / 2.0
                }
        })
        .count();
    (before, far)
}

/// Picks the next or previous window handle in a grouped dock app when scrolling on its icon.
pub(super) fn cycle_window_hwnd(
    windows: &[providers::apps::ItemWindow],
    forward: bool,
) -> Option<isize> {
    if windows.len() < 2 {
        return None;
    }
    let current = windows.iter().position(|w| w.active).unwrap_or(0);
    let next = if forward {
        (current + 1) % windows.len()
    } else {
        (current + windows.len() - 1) % windows.len()
    };
    Some(windows[next].hwnd)
}

/// Whether the wheel makes something a little more or less here, so that each notch counts.
/// Elsewhere it goes from one thing to the next, one turn at a time.
fn by_notches(bar: &Bar, target: Option<&Target>, input: Trigger) -> bool {
    use BuiltinAction::*;
    let chosen = clicks(bar, target).and_then(|c| c.get(input)).filter(|a| **a != Action::Builtin(Default));
    match (chosen, target) {
        (Some(Action::Builtin(action)), _) => {
            matches!(action, VolumeUp | VolumeDown | AppVolumeUp | AppVolumeDown | BrightnessUp | BrightnessDown)
        }
        (Some(_), _) => false,
        (_, Some(Target::Module(ModuleRef::Builtin(module)))) => {
            matches!(module, Module::Volume | Module::Live | Module::Microphone | Module::Brightness | Module::Timer)
        }
        (_, Some(Target::Dock(_))) => bar.config.dock.app_wheel == AppWheel::Volume,
        _ => false,
    }
}

fn builtin_flyout(action: BuiltinAction) -> Option<flyouts::Kind> {
    use BuiltinAction::*;
    match action {
        Start => Some(flyouts::Kind::Launcher),
        Notifications => Some(flyouts::Kind::Notifications),
        QuickSettings => Some(flyouts::Kind::Quick),
        Calendar => Some(flyouts::Kind::Calendar),
        Home => Some(flyouts::Kind::Home),
        Network => Some(flyouts::Kind::Wifi),
        Mixer => Some(flyouts::Kind::Mixer),
        _ => Option::None,
    }
}

thread_local! {
    /// Wall time and (while the wake report counts them) CPU cycles per part of `tick`.
    static TICK_COSTS: std::cell::RefCell<Vec<(&'static str, Duration, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The thread's cycles at the end of the last part.
    static TICK_MARK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
/// Starts timing a `tick`; returns now.
fn tick_start() -> Instant {
    if crate::cycles::counting() {
        TICK_MARK.set(crate::cycles::thread());
    }
    Instant::now()
}
/// Adds the time since `start` (and the cycles since the last part) to `part`; returns now.
fn tick_spent(part: &'static str, start: Instant) -> Instant {
    let now = Instant::now();
    let cycles = if crate::cycles::counting() {
        let cycles = crate::cycles::thread();
        cycles.saturating_sub(TICK_MARK.replace(cycles))
    } else {
        0
    };
    TICK_COSTS.with_borrow_mut(|costs| match costs.iter_mut().find(|c| c.0 == part) {
        Some(c) => {
            c.1 += now - start;
            c.2 += cycles;
        }
        None => costs.push((part, now - start, cycles)),
    });
    now
}
