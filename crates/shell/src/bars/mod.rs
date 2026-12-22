//! Native top bar and dock. Windows services live in `glaze-bars`; UI and motion live here.
mod bar;
pub mod jump_menu;
pub(crate) mod icons;
pub(crate) mod look;
mod maximized;
pub(crate) mod motion;
pub mod plugin_modules;
pub mod plugin_style;
mod preview;
pub(crate) mod services;
mod sprites;
mod styling;
mod studio_labels;
#[cfg(test)]
mod tests;
pub(crate) mod tray_icons;
mod tray_menu;
pub(crate) mod view;

use crate::{flyouts, glass};
use anyhow::Result;
use bar::Bar;
use glaze_bars::{
    self as providers, BarsConfig, Module, ModuleRef, TaskbarMode,
    actions::{BarKind, Button as TrayButton, Direction, MediaAction, PowerAction},
    config::{self, Action, BuiltinAction, Extra, Pinned, Trigger},
    events::{self, Broadcast},
    style::Family,
    system,
    taskbar::{JournalLease, NativeShell, Taskbar, Wanted},
    trash::{self, TrashWatch},
    tray_data::Click,
};
use glaze_config::Config;
use glaze_desktop::{Monitor, fullscreen_app_monitor, monitor_infos, startup};
use glaze_theme::{Appearance, LoadedTheme};
use glaze_ui::{
    Button, Entry, Event, Menu, Outcome, Point, Rect, SurfaceId, Ticker, Ui, screen_at,
};
use services::Services;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use view::Target;

/// Floating docks expose only explicitly configured modules, sharing the view's rule.
fn visible_modules(kind: BarKind, config: &BarsConfig) -> impl Iterator<Item = &ModuleRef> {
    let top = (kind == BarKind::Top).then(|| config.top.modules());
    let dock =
        (kind == BarKind::Dock).then(|| view::dock_module_lists(config).into_iter().flatten());
    top.into_iter().flatten().chain(dock.into_iter().flatten())
}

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

/// Whether the display topology (count, device names, bounds, DPI, or primary role) changed.
fn monitors_changed(old: &[Monitor], current: &[Monitor]) -> bool {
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
    bar.frame.shapes.iter().any(|(r, _)| r.contains(at)) || bar.frame.list.hit_at(at).is_some()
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
    EndTask(system::EndTask),
    Launch(String),
    Pin(Pinned),
    Unpin(String),
    UnpinTray(providers::tray_data::TrayItem),
    EmptyTrash,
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

pub struct Bars {
    studio_active: bool,
    studio_config: Option<BarsConfig>,
    studio_look: Option<glaze_config::Look>,
    studio_theme: Option<Option<LoadedTheme>>,
    studio_image_root: Option<std::path::PathBuf>,
    studio_stamp: (Option<u64>, u64, Option<u64>),
    studio_dock_pending: bool,
    studio_dock_applied: Instant,
    studio_frame: Duration,
    bars: Vec<Bar>,
    monitors: Vec<Monitor>,
    services: Services,
    config: BarsConfig,
    taskbar: Taskbar<NativeShell>,
    applied_taskbar: Option<Wanted>,
    reload_theme: bool,
    journal: Option<JournalLease>,
    broadcast: Option<Broadcast>,
    _control: Option<glaze_desktop::ControlWindow>,
    trash: Option<TrashWatch>,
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
    explorer_due: Option<Instant>,
    /// Last observed Explorer `Shell_TrayWnd` `(hwnd, pid)` to filter self-inflicted broadcasts.
    explorer: Option<(isize, u32)>,
    rehide_due: Option<Instant>,
    asleep: bool,
    display_off: bool,
    locked: bool,
    fullscreen: Option<String>,
    last_wheel: Option<Instant>,
    preview: Option<preview::Preview>,
    preview_due: Option<(Instant, usize, String)>,
    preview_close: Option<Instant>,
    tooltip: Option<glaze_ui::Surface>,
    tooltip_due: Option<(Instant, usize, u32)>,
    /// When the shown tooltip started fading in.
    tooltip_fade: Option<Instant>,
    warm_due: Option<(Instant, usize, u32)>,
    game_active: bool,
}

/// Keeps startup failures reversible before `Bars` owns the journal.
pub struct Startup {
    config: Option<BarsConfig>,
}
impl Drop for Startup {
    fn drop(&mut self) {
        if self.config.is_some()
            && let Ok(_lease) = JournalLease::acquire()
        {
            let _ = providers::replay();
        }
    }
}
pub fn prepare() -> Result<Startup> {
    let config = load_config()?;
    startup::ready("shell", "config_ms");
    let startup = Startup {
        config: Some(config),
    };
    Ok(startup)
}

impl Bars {
    /// Present the bars before starting Explorer services, hooks or provider workers.
    pub fn new(ui: &mut Ui, mut startup: Startup) -> Result<Self> {
        let config = startup.config.as_ref().unwrap().clone();
        let taskbar = Taskbar::native()?;
        let services = Services::new()?;
        startup::ready("shell", "services_ms");
        let mut bars = Self {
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
            taskbar,
            applied_taskbar: None,
            reload_theme: false,
            journal: None,
            broadcast: None,
            _control: None,
            trash: None,
            ticker: Ticker::new()?,
            images: Default::default(),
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
            recovery_due: Some(Instant::now() + Duration::from_secs(30)),
            maximized_due: None,
            explorer_due: None,
            explorer: providers::taskbar::explorer_identity(),
            rehide_due: None,
            asleep: false,
            display_off: false,
            locked: false,
            fullscreen: None,
            last_wheel: None,
            preview: None,
            preview_due: None,
            preview_close: None,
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
        bars.journal = Some(JournalLease::acquire()?);
        providers::replay()?;
        startup::ready("shell", "replayed_ms");
        bars.broadcast = Some(Broadcast::new()?);
        bars.services.start();
        bars._control =
            glaze_desktop::ControlWindow::new(windows::core::w!("glaze.bars.control"))
                .inspect_err(|e| log::warn!("bar power/session notifications: {e:#}"))
                .ok();
        bars.apply_taskbar();
        for bar in &mut bars.bars {
            bar.reserve();
        }
        bars.schedule_reservations();
        bars.services.refresh_apps();
        bars.subscribe();
        bars.update_items();
        bars.watch();
        startup.config = None;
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
    pub fn can_open_flyouts(&self) -> bool {
        !self.asleep && self.bars.iter().any(Bar::shows_content)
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
            (self.explorer_due, "bars.explorer"),
            (self.rehide_due, "bars.rehide"),
            (self.services.deadline(), "bars.services"),
            (self.preview_due.as_ref().map(|p| p.0), "bars.preview"),
            (self.preview_close, "bars.preview_close"),
            (self.tooltip_due.map(|t| t.0), "bars.tooltip"),
            (self.warm_due.map(|t| t.0), "bars.warm"),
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
                self.services.model.trash_full = trash::full();
                self.dirty();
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
        self.hover_tick(ui, now);
        at = tick_spent("hover", at);
        let changes = self.services.tick(now);
        let recovery = services::take_due(&mut self.recovery_due, now);
        if recovery {
            self.recovery_due = (!self.asleep).then_some(now + Duration::from_secs(30));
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
                            b.recover(m.work, now);
                        }
                    }
                    self.schedule_reservations();
                }
            }
        }
        let max_config = self.config_due.is_some_and(|at| at <= now);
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
        if services::take_due(&mut self.config_due, now) {
            match load_config() {
                Ok(config) => {
                    let bars_changed = config.raw() != self.config.raw();
                    let reload = std::mem::take(&mut self.reload_theme) || self.config.icons != config.icons;
                    self.config = config;
                    if reload { self.read_theme(); }
                    if bars_changed { crate::inbox::post(crate::inbox::WM_BARS, 0); }
                    if let Err(e) = self.reconcile(ui) {
                        log::error!("bars: {e:#}");
                    }
                    self.subscribe();
                }
                Err(e) => log::warn!("bars.json: {e:#}; keeping the last valid config"),
            }
        }
        if services::take_due(&mut self.explorer_due, now) {
            let current = providers::taskbar::explorer_identity();
            if explorer_restarted(self.explorer, current) {
                // TaskbarCreated: Explorer (re)started with new taskbar windows and no app bars.
                self.explorer = current;
                log::info!(
                    "Explorer restarted: re-registering app bars, the tray and the taskbar mode"
                );
                for b in &mut self.bars {
                    if let Some(r) = &mut b.reservation {
                        r.reregister();
                        b.reserved = false;
                    }
                }
                self.services.tray_host.explorer_restarted();
                self.apply_taskbar();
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
                    let work_changed = if let Some(m) =
                        monitors.iter().find(|m| m.device == b.monitor.device)
                    {
                        let changed = b.monitor.work != m.work;
                        b.monitor = m.clone();
                        changed
                    } else {
                        false
                    };
                    if let Some(r) = &mut b.reservation {
                        r.observe_work(b.monitor.work);
                    }
                    if work_changed
                        || !b.reserved
                        || b.reservation
                            .as_ref()
                            .is_some_and(|r| r.repair_due(b.monitor.work, now))
                    {
                        b.reserve();
                    }
                }
            }
            self.schedule_reservations();
        }
        if services::take_due(&mut self.reservation_due, now) {
            let monitors = monitor_infos();
            for bar in &mut self.bars {
                if let Some(m) = monitors.iter().find(|m| m.device == bar.monitor.device) {
                    bar.monitor.work = m.work;
                }
                if let Some(r) = &mut bar.reservation {
                    r.observe_work(bar.monitor.work);
                }
                if !bar.reserved
                    || bar
                        .reservation
                        .as_ref()
                        .is_some_and(|r| r.repair_due(bar.monitor.work, now))
                {
                    bar.reserve();
                }
            }
            self.schedule_reservations();
        }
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
            let fullscreen = fullscreen_app_monitor()
                .and_then(|rect| monitor_infos().into_iter().find(|m| m.rect == rect))
                .map(|m| m.device);
            if fullscreen != self.fullscreen {
                self.fullscreen = fullscreen;
                self.subscribe();
            }
        }
        let want_hide = self.wanted_taskbar().mode == TaskbarMode::Hide;
        if (changes.taskbar || max_display || recovery) && self.applied_taskbar.is_none() {
            self.apply_taskbar();
        }
        if changes.taskbar && want_hide {
            // Veil and hide immediately so Explorer's taskbar never flashes visible while waiting
            // on a debounce timer; keep a follow-up sweep for secondary trays created slightly later.
            if !providers::taskbar::hide_visible().1 {
                self.apply_taskbar();
                self.display_due
                    .get_or_insert(now + Duration::from_millis(100));
            }
            self.rehide_due
                .get_or_insert(now + Duration::from_millis(150));
        } else if (max_display || recovery) && want_hide {
            self.rehide_due
                .get_or_insert(now + Duration::from_millis(150));
        }
        if services::take_due(&mut self.rehide_due, now) && want_hide {
            // Explorer can reset auto-hide independently of replacing its main HWND.
            if !providers::taskbar::hide_visible().1 {
                self.apply_taskbar();
                self.display_due
                    .get_or_insert(now + Duration::from_millis(100));
            }
        }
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
        if maximized_event || maximized_settled {
            // Focus and monitor changes invalidate every monitor's independent z-order decision.
            // Fullscreen visibility is handled separately below.
            let monitors: Vec<_> = self
                .bars
                .iter()
                .filter(|b| b.hide_when_maximized())
                .map(|b| b.monitor.rect)
                .collect();
            let windows = maximized::ZOrder::read(&monitors);
            for b in &mut self.bars {
                let hide = (b.hide_when_maximized() && windows.hides(b.monitor.rect))
                    || (b.kind == BarKind::Dock
                        && self.fullscreen.as_deref() == Some(&b.monitor.device));
                b.maximized.observe(hide, now);
            }
        }
        for b in &mut self.bars {
            if let Err(e) = b.tick_maximized(now) {
                log::warn!("maximized auto-hide: {e:#}");
            }
            if maximized_event {
                b.recover_edge();
            }
        }
        at = tick_spent("windows", at);
        let mut visibility_changed = false;
        for b in &mut self.bars {
            let hidden = hidden_for_fullscreen(
                b.kind,
                self.asleep,
                self.fullscreen.as_deref() == Some(&b.monitor.device),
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
        for bar in &mut self.bars {
            bar.studio_session(self.studio_active);
        }
        if let Err(e) = self.paint(ui, now) {
            log::error!("painting bars: {e:#}");
        }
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

    /// A delayed preview belongs to the app still under the pointer.
    fn show_preview(&mut self, ui: &mut Ui, index: usize, key: &str) {
        if self.press.is_some() || self.menu.as_ref().is_some_and(Menu::is_open) {
            return;
        }
        let Some(b) = self
            .bars
            .get(index)
            .filter(|b| !b.hidden && b.config.dock.preview.enabled)
        else {
            return;
        };
        let Some(hit) = b.pointer.and_then(|at| b.frame.list.hit_at(at)) else {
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
            if self.studio_config.is_some() {
                for monitor in &self.monitors {
                    let mut config = effective.for_monitor(&monitor.device, monitor.primary)?;
                    config.resolve(services::default_pins);
                    for kind in [BarKind::Top, BarKind::Dock] {
                        let (enabled, included) = match kind {
                            BarKind::Top => (config.top.enabled, config.top.monitors.includes(&monitor.device, monitor.primary)),
                            BarKind::Dock => (config.dock.enabled, config.dock.monitors.includes(&monitor.device, monitor.primary)),
                        };
                        if !enabled || !included || self.bars.iter().any(|b| b.kind == kind && b.monitor.device == monitor.device) { continue; }
                        let mut bar = Bar::new(kind, config.clone(), monitor.clone(), look::Tokens::resolve(
                            if kind == BarKind::Top { &config.top.look } else { &config.dock.look },
                            &config.appearance.over(&appearance), &self.system), false)?;
                        bar.studio_only = true;
                        bar.studio_session(self.studio_active);
                        bar.hidden = hidden_for_fullscreen(kind, self.asleep,
                            self.fullscreen.as_deref() == Some(&monitor.device), self.game_active);
                        if kind == BarKind::Dock {
                            bar.items = self.services.dock_items(&config, providers::apps::monitor_handle(bar.monitor.rect));
                        }
                        self.bars.push(bar);
                    }
                }
            }
            for bar in &mut self.bars {
                let mut config = effective.for_monitor(&bar.monitor.device, bar.monitor.primary)?;
                config.resolve(services::default_pins);
                let key = if bar.kind == BarKind::Top { "top" } else { "dock" };
                let mut appearance = config.appearance.over(&appearance);
                let mut look = if bar.kind == BarKind::Top { config.top.look.clone() } else { config.dock.look.clone() };
                look::appearance_layer(&config, key, &mut look, &appearance);
                look::glass_layer(&config, key, &mut look, theme_glass);
                let desktop = self.studio_look.clone().unwrap_or_else(|| Config::load().unwrap_or_default().look);
                crate::look::settings::bar(&desktop, glass::Family::Bars, &config, key, &mut look, &mut appearance, &self.system, &ui.text);
                let colors = plugin_style::patch_look(if bar.kind == BarKind::Top { "top-bar" } else { "dock" }, key, effective.raw(), &mut look, &mut appearance);
                let mut tokens = look::Tokens::resolve_settings(&look, &appearance, &self.system, &desktop, &ui.text);
                let m = &bar.monitor;
                let h = if bar.kind == BarKind::Dock { 64.0 } else { 40.0 } * m.dpi as f32 / 96.0;
                tokens.adapt_ink(&look, Some(glaze_ui::Rect::new(m.rect.x as f32, m.rect.y as f32 + if bar.kind == BarKind::Dock { m.rect.height as f32 - h } else { 0.0 }, m.rect.width as f32, h)));
                plugin_style::colors(&colors, effective.raw(), &mut tokens.theme.color);
                tokens.cache_config(&look, &config);
                if config.performance.active(glaze_desktop::on_battery()) { tokens.material = None; }
                bar.studio_appearance(config, tokens, self.studio_config.is_some());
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
            moving |= b.paint(
                ui,
                &self.services.model,
                &mut self.images,
                now,
                menu || self.press.is_some() || self.studio_config.is_some(),
            )?;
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
        let desktop_raw = glaze_config::path().ok().and_then(|p| std::fs::read(p).ok())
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
            .and_then(|ops| Self::studio_preview_config(&self.config, ops));
        self.studio_theme = preview.snapshot_theme().map(|theme| theme.cloned());
        if let Some(theme) = &self.studio_theme {
            self.studio_image_root.get_or_insert_with(|| self.images.theme.clone());
            let config = self.studio_config.as_ref().unwrap_or(&self.config);
            self.images.configure(config.icons.as_deref(), theme.as_ref().map(|t| t.dir.clone()).unwrap_or_default());
        } else if let Some(dir) = self.studio_image_root.take() {
            self.images.configure(self.config.icons.as_deref(), dir);
        }
        self.studio_dock_pending = true;
    }

    /// Exercise parsing, projection and painting before the first slider sample arrives.
    pub fn warm_studio_preview(&mut self) {
        let _ = Self::studio_preview_config(&self.config, &[]);
        self.studio_dock_pending = true;
    }

    /// Resolve the same layers and per-display overrides as the eventual durable save.
    fn studio_preview_config(config: &BarsConfig, ops: &[crate::studio_pick::wire::PreviewOp]) -> Option<BarsConfig> {
        let raw = crate::studio_pick::wire::patched(&serde_json::Value::Object(config.raw().clone()), ops)?;
        let mut config = BarsConfig::parse(&serde_json::to_string(&raw).ok()?).ok()?;
        config.resolve(services::default_pins);
        Some(config)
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
            let size = bar.surface.client_size();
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
                    view::dock_module_lists(&bar.config)[i].len()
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
                    if let Some(preview) = &mut self.preview {
                        preview.hover(ui, Some(p.at));
                    }
                }
                Event::Leave => {
                    if let Some(preview) = &mut self.preview {
                        preview.hover(ui, None);
                    }
                    self.preview_close = Some(Instant::now() + Duration::from_millis(280))
                }
                Event::Release(p, Button::Left) => {
                    let hit = preview.hit(p.at);
                    self.preview = None;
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
                let tray_icon = matches!(
                    self.bars[index].frame.target(p.at),
                    Some((_, Target::Tray(tray))) if tray != providers::tray::OVERFLOW
                );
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
                if self
                    .press
                    .as_ref()
                    .is_some_and(|p| !matches!(p.target, Target::Dock(_)))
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
                b.pointer = Some(p.at);
                b.hide_at = None;
                let hit = b.frame.list.hit_at(p.at).map(|h| h.id);
                if hit != b.hover {
                    b.hover = hit;
                    b.dirty = true;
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
            Event::Press(p, Button::Right) if self.bars[index].kind == BarKind::Dock => {
                let b = &mut self.bars[index];
                if let Some(hit) = b.frame.list.hit_at(p.at) {
                    b.pressed = Some(hit.id);
                    b.hover = Some(hit.id);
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
                    if matches!(target, Target::Dock(_)) {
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
                let target = if *button == Button::Left {
                    let press = self.press.take();
                    // SAFETY: releasing capture on the same UI thread.
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if let Some(press) = press.filter(|p| p.bar == index) {
                        if press.dragging {
                            self.drop_item(index, press.target, p.at);
                            None
                        } else {
                            Some(press.target)
                        }
                    } else {
                        None
                    }
                } else {
                    self.bars[index].frame.target(p.at).map(|(_, t)| t)
                };
                if let Some(target) = target {
                    self.activate(ui, index, target, trigger(*button), p.screen);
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
                if *delta != 0
                    && self
                        .last_wheel
                        .is_none_or(|last| now.duration_since(last) >= Duration::from_millis(120))
                {
                    self.last_wheel = Some(now);
                    if let Some((_, t)) = self.bars[index].frame.target(p.at) {
                        self.activate(
                            ui,
                            index,
                            t,
                            if *delta > 0 {
                                Trigger::WheelUp
                            } else {
                                Trigger::WheelDown
                            },
                            p.screen,
                        );
                    }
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

    fn activate(
        &mut self,
        ui: &mut Ui,
        index: usize,
        target: Target,
        input: Trigger,
        point: (i32, i32),
    ) {
        let b = &self.bars[index];
        let anchor = b
            .frame
            .list
            .hits
            .iter()
            .find(|h| {
                h.rect.contains(Point::new(
                    (point.0 - b.origin().0) as f32,
                    (point.1 - b.origin().1) as f32,
                ))
            })
            .map_or(Rect::new(point.0 as f32, point.1 as f32, 1.0, 1.0), |h| {
                h.rect.offset(b.origin().0 as f32, b.origin().1 as f32)
            });
        let monitor = b.monitor.clone();
        let module = match &target {
            Target::Module(m) => Some(m.clone()),
            Target::Tray(_) => Some(ModuleRef::Builtin(Module::Tray)),
            Target::Workspace(_) => Some(ModuleRef::Builtin(Module::Workspaces)),
            _ => None,
        };
        if let Some(action) = module
            .as_ref()
            .and_then(|m| b.config.modules.get(m))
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
                    (Module::Volume, Trigger::Left) => Some(if grouped {
                        flyouts::Kind::Quick
                    } else {
                        flyouts::Kind::Mixer
                    }),
                    (Module::Battery, Trigger::Left) if grouped => Some(flyouts::Kind::Quick),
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
                    (Module::Battery, Trigger::Left) => {
                        system::open("ms-settings:batterysaver".into())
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
                    (Module::Volume, Trigger::WheelUp) => self.volume(Some(0.04), false),
                    (Module::Volume, Trigger::WheelDown) => self.volume(Some(-0.04), false),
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
                if (input == Trigger::Left && item.windows.is_empty()) || input == Trigger::Middle {
                    self.bars[index].animate_item(item.key.clone(), true, Instant::now());
                }
                self.preview = None;
                self.preview_due = None;
                match input {
                    Trigger::Left => {
                        if let Some(w) = item.windows.first() {
                            // SAFETY: read-only query on an enumerated window (a stale handle fails).
                            if w.active && !unsafe { IsIconic(system::hwnd(w.hwnd)) }.as_bool() {
                                system::minimize(system::hwnd(w.hwnd));
                                if let Some(next) = providers::apps::front_window(Some(w.hwnd)) {
                                    system::activate(system::hwnd(next));
                                }
                            } else {
                                system::activate(system::hwnd(w.hwnd));
                            }
                        } else {
                            system::open(item.path);
                        }
                        self.services.refresh_apps();
                        self.update_items();
                    }
                    Trigger::Middle => system::open(item.path),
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
                            Entry::action("Unpin from taskbar", Command::Unpin(item.path.clone())).with_icon(glaze_ui::MenuIcon::Glyph('\u{E718}'))
                        } else {
                            Entry::action(
                                "Pin to taskbar",
                                Command::Pin(Pinned {
                                    path: item.path.clone(),
                                    name: Some(item.name.clone()),
                                }),
                            ).with_icon(glaze_ui::MenuIcon::Glyph('\u{E718}'))
                        });
                        if item.windows.len() == 1 {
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
            Target::Extra(Extra::Trash) if input == Trigger::Right => self.open_menu(
                ui,
                vec![
                    Entry::action(
                        "Open Recycle Bin",
                        Command::Launch("shell:RecycleBinFolder".into()),
                    ),
                    Entry::action("Empty Recycle Bin", Command::EmptyTrash),
                ],
                point,
                &self.bars[index].tokens.menu(&ui.text),
            ),
            _ => {}
        }
    }

    fn action(&mut self, action: Action, anchor: Rect, monitor: &Monitor) {
        match action {
            Action::Exec { exec, args } => providers::custom::exec(&exec, &args),
            Action::Open { open } => system::open(open),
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
                    WorkspaceNext => system::switch_desktop(Direction::Right),
                    WorkspacePrevious => system::switch_desktop(Direction::Left),
                    Lock => system::power(PowerAction::Lock),
                    Explorer => system::open("explorer.exe".into()),
                    TransparencyBoard => toggle_transparency_board(),
                    _ => {}
                }
            }
        }
    }

    fn volume(&mut self, delta: Option<f32>, toggle_mute: bool) {
        if let Some(audio) = &self.services.audio {
            let mute = toggle_mute.then(|| audio.read().is_some_and(|v| !v.muted));
            self.services.model.volume = audio.change(None, mute, delta);
            self.dirty();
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
            Command::CloseAll(windows) => {
                for w in windows {
                    system::close(system::hwnd(w));
                }
            }
            Command::Launch(path) => system::open(path),
            Command::Jump(launch) => launch.open(),
            Command::EmptyTrash => trash::empty(),
            Command::Pin(pin) => self.edit_pins(|pins| {
                if !pins.iter().any(|p| p.path.eq_ignore_ascii_case(&pin.path)) {
                    pins.push(pin);
                }
            }),
            Command::Unpin(path) => {
                self.edit_pins(|pins| pins.retain(|p| !p.path.eq_ignore_ascii_case(&path)))
            }
            Command::UnpinTray(item) => {
                if providers::tray_data::is_pinned(&item, &self.config.tray.pinned) {
                    self.toggle_tray_pin(&item);
                }
            }
        }
    }
    fn edit_pins(&mut self, change: impl FnOnce(&mut Vec<Pinned>)) {
        let mut pins = self.config.dock.pinned.clone().unwrap_or_default();
        change(&mut pins);
        let edited = config::path().and_then(|p| {
            config::edit(&p, |root| {
                root.entry("dock")
                    .or_insert_with(|| serde_json::json!({}))
                    .as_object_mut()
                    .unwrap()
                    .insert("pinned".into(), serde_json::to_value(pins).unwrap());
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
        self.edit_pins(|pins| {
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

    /// Builds the bars the config and monitors call for. A bar whose window and reservation stay
    /// the same ([`Bar::geometry`]: monitor, edge, band, auto-hide) is kept and restyled in
    /// place, so a style, look or material change only repaints it and fades its plates: no new
    /// windows and no new work area, which would make maximized windows jump and the screen
    /// flash. Only bars whose geometry changed are dropped (first, freeing their band) and built
    /// again, and only then do the bars reserve again.
    fn reconcile(&mut self, ui: &mut Ui) -> Result<()> {
        self.bars.retain(|bar| !bar.studio_only);
        plugin_modules::place(&self.config);
        self.press = None;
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
        let desktop = Config::load().unwrap_or_default().look;
        for monitor in monitors {
            let mut config = self.config.for_monitor(&monitor.device, monitor.primary)?;
            config.resolve(services::default_pins);
            // Plugin heights are geometry: the bar rebuilds for them, unlike the other tokens.
            if let Some(h) = plugin_style::number("top-bar", "top", self.config.raw(), "height") {
                config.top.height = f64::from(h.clamp(16.0, 96.0));
            }
            let base_appearance = config.appearance.over(&self.appearance);
            for kind in [BarKind::Top, BarKind::Dock] {
                let (surface, bar_key) = match kind {
                    BarKind::Top => ("top-bar", "top"),
                    BarKind::Dock => ("dock", "dock"),
                };
                let mut appearance = base_appearance.clone();
                let (enabled, includes, look) = match kind {
                    BarKind::Top => (
                        config.top.enabled,
                        config
                            .top
                            .monitors
                            .includes(&monitor.device, monitor.primary),
                        &config.top.look,
                    ),
                    BarKind::Dock => (
                        config.dock.enabled,
                        config
                            .dock
                            .monitors
                            .includes(&monitor.device, monitor.primary),
                        &config.dock.look,
                    ),
                };
                if enabled && includes {
                    let performance = config.performance == config::Performance::On
                        || (config.performance == config::Performance::Auto
                            && glaze_desktop::on_battery());
                    let mut look = look.clone();
                    look::appearance_layer(&config, bar_key, &mut look, &appearance);
                    look::glass_layer(&config, bar_key, &mut look, self.theme_glass);
                    crate::look::settings::bar(&desktop, glass::Family::Bars, &config, bar_key, &mut look, &mut appearance, &self.system, &ui.text);
                    let colors = plugin_style::patch_look(
                        surface,
                        bar_key,
                        self.config.raw(),
                        &mut look,
                        &mut appearance,
                    );
                    let mut tokens = look::Tokens::resolve_settings(&look, &appearance, &self.system, &desktop, &ui.text);
                    let h = if kind == BarKind::Dock { 64.0 } else { 40.0 } * monitor.dpi as f32 / 96.0;
                    tokens.adapt_ink(&look, Some(glaze_ui::Rect::new(monitor.rect.x as f32, monitor.rect.y as f32 + if kind == BarKind::Dock { monitor.rect.height as f32 - h } else { 0.0 }, monitor.rect.width as f32, h)));
                    tokens.explicit_radius |= look::explicit_look(&config, bar_key, "/radius");
                    plugin_style::colors(&colors, self.config.raw(), &mut tokens.theme.color);
                    tokens.cache_config(&look, &config);
                    let animation = if kind == BarKind::Dock {
                        &config.dock.animation
                    } else {
                        &config.top.animation
                    };
                    let mut popup_look = look.clone();
                    look::popup_font(&config, bar_key, &mut popup_look);
                    let mut popup_appearance = appearance.clone();
                    crate::look::settings::bar(&desktop, glass::Family::Menus, &config, bar_key, &mut popup_look, &mut popup_appearance, &self.system, &ui.text);
                    let knobs = crate::glass::knobs(&desktop, crate::glass::Family::Menus);
                    let popup_look = crate::flyouts::look::Look::resolve_settings(
                        &popup_look,
                        &popup_appearance,
                        &self.system,
                        &knobs,
                        &desktop,
                        &ui.text,
                    );
                    let mut popup = popup_look.menu_tokens();
                    if performance {
                        popup.glass = None;
                    }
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
                    look::glass_fade(
                        &mut tokens.glass_style,
                        motion::resolve(
                            animation,
                            kind == BarKind::Dock,
                            motion::Leaf::Show,
                            self.system.animations,
                            performance,
                        ),
                        motion::presentation(animation, kind == BarKind::Dock, motion::Leaf::Show),
                    );
                    // No glass on battery saver: the theme's own surface draws instead.
                    if performance {
                        tokens.material = None;
                    }
                    let animate = self.system.animations;
                    wanted.push((kind, config.clone(), monitor.clone(), tokens, animate));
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
        // Startup defers taskbar/app-bar writes until core hands over its taskbar journal.
        // Apply/enforce Explorer taskbar hiding *before* reserving rebuilt bars so a newly added
        // monitor's `Shell_SecondaryTrayWnd` does not push our dock off the monitor edge.
        if self.journal.is_some() {
            let wanted_taskbar = wanted_taskbar_for(
                &self.config,
                !wanted.is_empty(),
                wanted.iter().any(|(kind, ..)| *kind == BarKind::Dock),
            );
            if self.applied_taskbar != Some(wanted_taskbar) {
                self.apply_taskbar_wanted(wanted_taskbar);
            } else if rebuilt
                && wanted_taskbar.mode == TaskbarMode::Hide
                && !providers::taskbar::hide_visible().1
            {
                self.apply_taskbar_wanted(wanted_taskbar);
            }
        }
        for ((kind, config, monitor, tokens, animate), kept) in wanted.into_iter().zip(kept) {
            let mut bar = match kept {
                Some(mut bar) => {
                    bar.monitor = monitor;
                    bar.restyle(config, tokens, animate);
                    if self.journal.is_some() && rebuilt {
                        bar.reserve();
                    }
                    bar
                }
                None => {
                    let mut bar = Bar::new(kind, config, monitor, tokens, animate)?;
                    bar.hidden = hidden_for_fullscreen(kind, self.asleep,
                        self.fullscreen.as_deref() == Some(&bar.monitor.device), self.game_active);
                    if kind == BarKind::Dock {
                        bar.items = self.services.dock_items(
                            &bar.config,
                            providers::apps::monitor_handle(bar.monitor.rect),
                        );
                    }
                    // A rebuild can spend time presenting several monitors. Re-establish each
                    // band before its new surface appears, so maximized apps cannot enter it.
                    if self.journal.is_some() {
                        bar.reserve();
                    }
                    bar
                }
            };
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
        if self.journal.is_some() {
            if rebuilt {
                self.services.refresh_apps();
            }
            self.schedule_reservations();
        }
        self.update_items();
        // Reconciliation always reserves durable geometry, then previews only owned pixels.
        self.studio_dock_pending |= self.studio_config.is_some();
        Ok(())
    }
    fn schedule_reservations(&mut self) {
        let unreserved = self.bars.iter().any(|bar| !bar.studio_only && !bar.reserved);
        let retry = unreserved.then(|| {
            self.reservation_due
                .unwrap_or_else(|| Instant::now() + Duration::from_secs(1))
        });
        let repair = self.bars.iter().filter_map(Bar::next_repair).min();
        self.reservation_due = match (retry, repair) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    fn update_items(&mut self) {
        for b in &mut self.bars {
            if b.kind == BarKind::Dock {
                let monitor = providers::apps::monitor_handle(b.monitor.rect);
                let items = self.services.dock_items(&b.config, monitor);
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
        let tray = self
            .bars
            .iter()
            .any(|b| !self.game_active && b.topics().contains(&providers::actions::Topic::Tray))
            && (self.config.tray.host || self.config.taskbar_mode() == TaskbarMode::Hide);
        self.services.subscribe(topics, &configs, seconds, tray);
        crate::integrations::bar_subscriptions(
            self.bars
                .iter()
                .filter(|b| b.shows_content())
                .filter(|_| !self.game_active)
                .flat_map(|b| visible_modules(b.kind, &b.config)),
            self.bars
                .iter()
                .any(|b| !self.game_active && b.shows_content() && b.kind == BarKind::Dock),
        );
        let trash = self.bars.iter().any(|b| {
            b.shows_content()
                && b.kind == BarKind::Dock
                && b.config.dock.extras.contains(&Extra::Trash)
        });
        if trash != self.trash.is_some() {
            self.trash = trash
                .then(|| {
                    self.broadcast
                        .as_ref()
                        .and_then(|b| TrashWatch::new(b.hwnd()))
                })
                .flatten();
            if trash {
                self.services.model.trash_full = providers::trash::full();
            }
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
    fn apply_taskbar(&mut self) {
        let wanted = self.wanted_taskbar();
        self.apply_taskbar_wanted(wanted);
    }
    fn apply_taskbar_wanted(&mut self, wanted: Wanted) {
        providers::hooks::watch_taskbar(wanted.mode == TaskbarMode::Hide);
        match self.taskbar.apply(wanted) {
            Ok(()) => self.applied_taskbar = Some(wanted),
            Err(e) => {
                self.applied_taskbar = None;
                log::warn!("native taskbar: {e:#}");
            }
        }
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
        // Construction can fail before the post-paint handoff from core.
        if self.journal.is_none() {
            self.journal = JournalLease::acquire().ok();
        }
        providers::hooks::watch_taskbar(false);
        self.services.tray_host.set_active(false);
        for monitor in monitor_infos() {
            glass::publish(glass::Source::Bars, &monitor, &[]);
        }
        self.bars.clear();
        if let Err(e) = self.taskbar.restore() {
            log::error!("restoring native taskbar: {e:#}");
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
fn load_config() -> Result<BarsConfig> {
    let mut config = config::path().and_then(|p| BarsConfig::load(&p))?;
    if let Ok(value) = serde_json::to_value(&config) {
        look::warn_dropped(&value);
    }
    config.resolve(services::default_pins);
    Ok(config)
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

/// Only flyout modules speculate a capture, never ordinary app/volume-wheel clicks.
fn opens_flyout(target: &Target, config: &BarsConfig) -> bool {
    let module = match target {
        Target::Module(module) => Some(module.clone()),
        Target::Tray(_) => Some(ModuleRef::Builtin(Module::Tray)),
        _ => None,
    };
    if let Some(action) = module
        .as_ref()
        .and_then(|m| config.modules.get(m))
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

fn toggle_transparency_board() {
    if let Ok(exe) = std::env::current_exe().map(|p| p.with_file_name("glaze-board.exe"))
        && exe.is_file()
        && let Err(err) = std::process::Command::new(&exe).arg("--toggle").spawn()
    {
        log::warn!("could not start Transparency Board {}: {err}", exe.display());
    }
}

fn builtin_flyout(action: BuiltinAction) -> Option<flyouts::Kind> {
    use BuiltinAction::*;
    match action {
        Start => Some(flyouts::Kind::Launcher),
        Notifications => Some(flyouts::Kind::Notifications),
        QuickSettings => Some(flyouts::Kind::Quick),
        Calendar => Some(flyouts::Kind::Calendar),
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
