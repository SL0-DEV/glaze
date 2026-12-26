//! One native bar and its reservation, with a cropped software surface and shell-owned motion.
use super::{
    look::Tokens,
    motion::{self, Value},
    services::Model,
    view::{self, Frame, Images},
};
use crate::glass::Plate;
use crate::jiggle::Jiggle;
use anyhow::Result;
use glaze_bars::{
    BarsConfig,
    actions::{BarKind, bar_topics},
    appbar::{self, Edge},
    apps::Item,
    config::{DockHide, DockPosition, DockStyle, TopPosition},
};
use glaze_desktop::{Monitor, Rect as DesktopRect};
use glaze_ui::reveal::{Reveal, Snapshot, Transform};
use glaze_ui::{Glass, Kind, Point, Rect, Role, Surface, SurfaceId, Ui};
use std::{
    cell::Cell,
    collections::HashMap,
    time::{Duration, Instant},
};

thread_local! { static REPAINTS: Cell<u64> = const { Cell::new(0) }; }

/// Logs (debug) the dock's mean rebuild and present time every 240
/// rebuilt frames (a magnification sweep's split between the view and the renderer).
fn dock_timing(build: Duration, present: Duration) {
    thread_local!(static SUM: Cell<(u32, Duration, Duration)> = const { Cell::new((0, Duration::ZERO, Duration::ZERO)) });
    SUM.with(|sum| {
        let (n, b, p) = sum.get();
        let (n, b, p) = (n + 1, b + build, p + present);
        if n == 240 {
            log::debug!(
                "dock timing: build {:?} present {:?} per frame",
                b / n,
                p / n
            );
            sum.set((0, Duration::ZERO, Duration::ZERO));
        } else {
            sum.set((n, b, p));
        }
    });
}

pub(super) fn total_repaints() -> u64 {
    REPAINTS.with(Cell::get)
}

/// How long the items of a fold stay after the pointer left the bar.
const FOLD_AFTER: Duration = Duration::from_secs(3);

pub struct Bar {
    /// Of the track that shows a row of windows.
    row: u64,
    studio_active: bool,
    studio_base: Option<BarsConfig>,
    studio_band: Option<DesktopRect>,
    studio_reveal: Option<(Value, Option<Instant>)>,
    /// A preview may show a normally disabled bar; it never owns a reservation.
    pub(super) studio_only: bool,
    pub surface: Surface,
    pub kind: BarKind,
    pub config: BarsConfig,
    pub monitor: Monitor,
    pub tokens: Tokens,
    pub frame: Frame,
    pub items: Vec<Item>,
    pub hover: Option<u32>,
    /// The item under a held button (drawn pressed while the pointer stays on it).
    pub pressed: Option<u32>,
    pub focus: Option<u32>,
    /// Active pin-reorder drag state for live insertion feedback in the dock view.
    pub dock_drag: Option<view::DockDrag>,
    /// Extra islands, each a separate rounded overlay client.
    islands: Vec<Surface>,
    offsets: Vec<Point>,
    windows: Vec<Rect>,
    presentation_dirty: bool,
    pub hidden: bool,
    pub dirty: bool,
    redraws: u64,
    pub hide_at: Option<Instant>,
    pub maximized: super::maximized::Debounce,
    /// A window fills the display, for a bar that looks different then.
    pub filled: super::maximized::Debounce,
    /// The look it doesn't have now: the one over a full window, or its usual one.
    other_look: Option<Tokens>,
    /// When what the fold hides goes away again.
    fold_at: Option<Instant>,
    pub pointer: Option<Point>,
    pub(super) reservation: Option<super::explorer::Band>,
    pub band: DesktopRect,
    pub edge_surface: Option<Surface>,
    slide: Value,
    /// Where along the dock, from its middle, the pointer was when it called it.
    called_at: Option<f32>,
    /// How evenly the running slide is drawn, for the log.
    pace: Option<Pace>,
    /// Other programs' small floating bars, clear of a hiding dock while it shows.
    lifted: Option<super::lift::Lifted>,
    presentation: Reveal,
    reveal_snapshots: Vec<Option<Snapshot>>,
    presentation_transforms: Vec<Transform>,
    /// The dock's magnification, as macOS's: how far in it is (one spring, 0 to 1, on enter and
    /// leave) and the pointer's place along the dock; each slot's (scale, shift) follows the
    /// pointer directly, so icons never trail it.
    presence: Value,
    along: Option<f32>,
    zoom: Vec<(f32, f32)>,
    zoom_due: bool,
    zoomed_at: Instant,
    /// Most of one display refresh, and at least 8 ms (at most 125 frames a second: a
    /// magnification frame costs ~0.8 ms of software rendering, and past 120 Hz that buys no
    /// visible smoothness): the zoom is laid out at most this often.
    frame_interval: Duration,
    pub animate: bool,
    magnify_animate: bool,
    magnify_settings: motion::Settings,
    bounce_settings: motion::Settings,
    attention_settings: motion::Settings,
    hover_settings: motion::Settings,
    press_settings: motion::Settings,
    interactions: HashMap<u32, (Value, Value)>,
    activation: HashMap<usize, motion::Transition>,
    /// Booby mode: dock icons still wobbling, and the bar itself after a click.
    jiggles: HashMap<usize, Jiggle>,
    jelly: Option<Jiggle>,
    switch: Option<motion::Transition>,
    animations: HashMap<String, (Instant, bool)>,
    /// A split dock's islands on their way to a new place or size: how far each end still is.
    glides: HashMap<String, (Value, Value)>,
    /// The floating dock's sprites (DWM places and scales its icons); none for other bars and
    /// styles, or when DirectComposition is unavailable.
    sprites: Option<super::sprites::Sprites>,
    /// DirectComposition failed once: draw everything in the window from then on.
    sprites_failed: bool,
}

pub fn edge(kind: BarKind, config: &BarsConfig) -> Edge {
    match kind {
        BarKind::Top => {
            if config.top.position == TopPosition::Top {
                Edge::Top
            } else {
                Edge::Bottom
            }
        }
        BarKind::Dock => match config.dock.position {
            DockPosition::Top => Edge::Top,
            DockPosition::Bottom => Edge::Bottom,
            DockPosition::Left => Edge::Left,
            DockPosition::Right => Edge::Right,
        },
    }
}

fn hide_mode(kind: BarKind, config: &BarsConfig) -> DockHide {
    match kind {
        BarKind::Top => config.top.hide_mode(),
        BarKind::Dock => config.dock.hide_mode(),
    }
}

/// Whether windows are kept clear of the bar while it shows.
fn reserves(kind: BarKind, config: &BarsConfig) -> bool {
    match kind {
        BarKind::Top => config.top.reserve,
        BarKind::Dock => config.dock.reserve,
    }
}

/// The strip at the edge that brings a hidden bar back.
fn reveal_strip(kind: BarKind) -> Result<Surface> {
    let name = if kind == BarKind::Top { "Reveal top bar" } else { "Reveal dock" };
    Surface::new_deferred_accessibility(Kind::Bar, name, Role::Toolbar)
}

pub fn included(kind: BarKind, config: &BarsConfig, monitor: &Monitor) -> bool {
    let (enabled, monitors) = match kind {
        BarKind::Top => (config.top.enabled, &config.top.monitors),
        BarKind::Dock => (config.dock.enabled, &config.dock.monitors),
    };
    enabled && monitors.includes(&monitor.device, monitor.primary)
}

struct Pace {
    start: Instant,
    last: Instant,
    longest: Duration,
    frames: u32,
}

impl Bar {
    pub fn new(
        kind: BarKind,
        config: BarsConfig,
        monitor: Monitor,
        tokens: Tokens,
        animate: bool,
    ) -> Result<Self> {
        let surface = Surface::new_deferred_accessibility(
            Kind::Bar,
            if kind == BarKind::Top {
                "Glaze top bar"
            } else {
                "Glaze dock"
            },
            Role::Toolbar,
        )?;
        let autohide = hide_mode(kind, &config) == DockHide::Always;
        let reservation = None;
        let edge_surface = autohide.then(|| reveal_strip(kind)).transpose()?;
        let band = monitor.rect;
        let motion = if kind == BarKind::Dock {
            &config.dock.animation
        } else {
            &config.top.animation
        };
        let performance = config.performance.active(glaze_desktop::on_battery());
        let dock = kind == BarKind::Dock;
        let slide_settings =
            motion::resolve(motion, dock, motion::Leaf::Show, animate, performance);
        let magnify_settings =
            motion::resolve(motion, dock, motion::Leaf::Magnify, animate, performance);
        let bounce_settings =
            motion::resolve(motion, dock, motion::Leaf::Bounce, animate, performance);
        let attention_settings =
            motion::resolve(motion, dock, motion::Leaf::Attention, animate, performance);
        let hover_settings =
            motion::resolve(motion, dock, motion::Leaf::Hover, animate, performance);
        let press_settings =
            motion::resolve(motion, dock, motion::Leaf::Press, animate, performance);
        let presentation = motion::reveal(motion::presentation(motion, dock, motion::Leaf::Show));
        let mut slide = Value::new(if autohide { 1.0 } else { 0.0 });
        slide.settings = slide_settings;
        let mut bar = Self {
            row: 0,
            studio_active: false,
            studio_base: None,
            studio_band: None,
            studio_reveal: None,
            studio_only: false,
            surface,
            kind,
            config,
            monitor,
            tokens,
            frame: Frame {
                list: Default::default(),
                targets: vec![],
                shapes: vec![],
                size: (1, 1),
                rest: vec![],
                slots: vec![],
                islands: vec![],
            },
            items: vec![],
            hover: None,
            pressed: None,
            focus: None,
            dock_drag: None,
            islands: vec![],
            offsets: vec![],
            windows: vec![],
            presentation_dirty: true,
            hidden: false,
            dirty: true,
            redraws: 0,
            hide_at: None,
            maximized: Default::default(),
            filled: Default::default(),
            other_look: None,
            fold_at: None,
            pointer: None,
            reservation,
            band,
            edge_surface,
            slide,
            called_at: None,
            pace: None,
            lifted: None,
            presentation,
            reveal_snapshots: Vec::new(),
            presentation_transforms: Vec::new(),
            presence: {
                let mut v = Value::new(0.0);
                v.settings = magnify_settings;
                v
            },
            along: None,
            zoom: vec![],
            zoom_due: false,
            zoomed_at: Instant::now(),
            frame_interval: glaze_ui::display_frame()
                .mul_f32(0.85)
                .max(Duration::from_millis(8)),
            animate: slide_settings.enabled,
            magnify_animate: magnify_settings.enabled,
            magnify_settings,
            bounce_settings,
            attention_settings,
            hover_settings,
            press_settings,
            interactions: HashMap::new(),
            activation: HashMap::new(),
            jiggles: HashMap::new(),
            jelly: None,
            switch: None,
            animations: HashMap::new(),
            glides: HashMap::new(),
            sprites: None,
            sprites_failed: false,
        };
        let thickness = ((if kind == BarKind::Top {
            bar.config.top.band()
        } else {
            bar.config.dock.band()
        }) as f32
            * bar.scale())
        .round() as i32;
        bar.band = appbar::settle(bar.monitor.rect, edge(kind, &bar.config), thickness);
        Ok(bar)
    }

    pub fn scale(&self) -> f32 {
        self.monitor.dpi as f32 / 96.0 * self.tokens.scale
    }

    pub fn studio_session(&mut self, active: bool) {
        self.studio_active = active;
        self.surface.set_no_activate(active);
        for island in &self.islands { island.set_no_activate(active); }
        if let Some(edge) = &self.edge_surface { edge.set_no_activate(active); }
    }
    /// Gives keyboard focus to the bar surface (main or island) that owns the focused hit.
    pub fn focus_surface(&self) {
        if let Some(hit) = self.focus
            && let Some(island) = self
                .islands
                .iter()
                .find(|s| s.shown().hits.iter().any(|h| h.id == hit))
        {
            island.take_focus();
            return;
        }
        self.surface.take_focus();
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.surface.id() == id || self.islands.iter().any(|s| s.id() == id)
    }
    /// Whether `hwnd` is this bar's surface, one of its islands or its edge strip.
    pub fn owns_hwnd(&self, hwnd: windows::Win32::Foundation::HWND) -> bool {
        self.windows_of().any(|own| own == hwnd)
    }
    /// All of this bar's windows: its surface, its islands and its edge strip.
    pub fn windows_of(&self) -> impl Iterator<Item = windows::Win32::Foundation::HWND> + '_ {
        std::iter::once(&self.surface).chain(&self.islands).chain(&self.edge_surface).map(Surface::hwnd)
    }
    pub fn input_offset(&self, id: SurfaceId) -> Point {
        let index = if self.surface.id() == id {
            0
        } else {
            self.islands
                .iter()
                .position(|s| s.id() == id)
                .map_or(0, |i| i + 1)
        };
        self.offsets.get(index).copied().unwrap_or_default()
    }
    pub fn input_point(&self, id: SurfaceId, point: Point) -> Point {
        let index = if self.surface.id() == id {
            0
        } else {
            self.islands
                .iter()
                .position(|s| s.id() == id)
                .map_or(0, |i| i + 1)
        };
        let point = self
            .presentation_transforms
            .get(index)
            .map_or(point, |t| t.inverse(point));
        let offset = self.input_offset(id);
        Point::new(point.x + offset.x, point.y + offset.y)
    }

    fn presentation_transform(&self, full: Rect) -> Transform {
        let edge = edge(self.kind, &self.config);
        let middle = Point::new(
            (full.left + full.right) / 2.0,
            (full.top + full.bottom) / 2.0,
        );
        let anchor = match edge {
            Edge::Top => Rect::new(middle.x, full.top, 1.0, 1.0),
            Edge::Bottom => Rect::new(middle.x, full.bottom, 1.0, 1.0),
            Edge::Left => Rect::new(full.left, middle.y, 1.0, 1.0),
            Edge::Right => Rect::new(full.right, middle.y, 1.0, 1.0),
        };
        Transform {
            from: full,
            to: self.presentation.body(full, anchor, 1.0 - self.slide.value),
        }
    }

    pub fn windows(&mut self, windows: &[Rect]) {
        if self.tracks_coverage() && self.windows != windows {
            // Only a change of provider (desktop plate vs. overlay) needs a new presentation.
            let (x, y) = self.origin();
            self.presentation_dirty |= self.frame.shapes.iter().any(|(rect, _)| {
                let body = rect.offset(x as f32, y as f32);
                self.windows.iter().any(|w| w.intersects(&body))
                    != windows.iter().any(|w| w.intersects(&body))
            });
            self.windows.clear();
            self.windows.extend_from_slice(windows);
        }
    }
    pub fn tracks_coverage(&self) -> bool {
        self.tokens.material.is_some() && !self.tokens.wallpaper_only && !self.tokens.live_blur
    }
    fn covered(&self, body: Rect) -> bool {
        if self.tokens.wallpaper_only {
            return false;
        }
        if self.tokens.live_blur {
            return true;
        }
        let origin = self.origin();
        let body = body.offset(origin.0 as f32, origin.1 as f32);
        self.windows.iter().any(|w| w.intersects(&body))
    }
    /// The plates' material in physical px (`tokens.material` is in DIPs; none when transparent).
    fn material(&self) -> Option<crate::glass::Material> {
        self.tokens.material.map(|m| crate::glass::Material {
            blur: m.blur * self.scale(),
            ..m
        })
    }

    /// The reservation can resize in place. Only a move to another display/edge or a
    /// change of auto-hide policy needs to release the old reservation.
    pub fn geometry(
        kind: BarKind,
        config: &BarsConfig,
        monitor: &Monitor,
    ) -> impl PartialEq + use<> {
        (
            kind,
            monitor.device.clone(),
            monitor.rect,
            monitor.dpi,
            edge(kind, config),
            hide_mode(kind, config) == DockHide::Always,
            reserves(kind, config),
        )
    }

    pub fn band_changed(&self, next: &BarsConfig) -> bool {
        let old = self.durable_config();
        match self.kind {
            BarKind::Top => old.top.band() != next.top.band(),
            BarKind::Dock => old.dock.band() != next.dock.band(),
        }
    }

    /// A changed design settles into the same HWND. Slider edits never restart a fade.
    fn switch_design(&mut self, next: &BarsConfig, timing: motion::Settings) {
        let changed = match self.kind {
            BarKind::Top => next.top.design != self.config.top.design || next.top.layout != self.config.top.layout,
            BarKind::Dock => next.dock.design != self.config.dock.design || next.dock.style != self.config.dock.style,
        };
        if !timing.enabled {
            self.switch = None;
        }
        if !changed { return; }
        self.hover = None;
        self.focus = None;
        self.clear_press();
        self.interactions.clear();
        self.activation.clear();
        self.jiggles.clear();
        self.presence = Value::new(0.0);
        self.presence.configure(self.magnify_settings);
        self.along = None;
        self.zoom.clear();
        self.switch = (timing.enabled && self.shows_content() && self.surface.is_visible())
            .then(|| timing.start(0.58, 1.0, Instant::now()));
    }

    /// Takes a new config and look that keep [`Bar::geometry`]: the same windows and
    /// reservation, repainted with the new content and material (the engine fades a plate's
    /// material change, since its id, the window, stays the same).
    pub fn restyle(&mut self, config: BarsConfig, tokens: Tokens, animate: bool) {
        self.studio_base = None;
        if let Some(band) = self.studio_band.take() { self.band = band; }
        if let Some((slide, hide_at)) = self.studio_reveal.take() { self.slide = slide; self.hide_at = hide_at; }
        let motion = if self.kind == BarKind::Dock {
            &config.dock.animation
        } else {
            &config.top.animation
        };
        let dock = self.kind == BarKind::Dock;
        let performance = config.performance.active(glaze_desktop::on_battery());
        let slide = motion::resolve(motion, dock, motion::Leaf::Show, animate, performance);
        self.magnify_settings =
            motion::resolve(motion, dock, motion::Leaf::Magnify, animate, performance);
        self.bounce_settings =
            motion::resolve(motion, dock, motion::Leaf::Bounce, animate, performance);
        self.attention_settings =
            motion::resolve(motion, dock, motion::Leaf::Attention, animate, performance);
        self.hover_settings =
            motion::resolve(motion, dock, motion::Leaf::Hover, animate, performance);
        self.press_settings =
            motion::resolve(motion, dock, motion::Leaf::Press, animate, performance);
        self.interactions.clear();
        self.dock_drag = None;
        self.presentation = motion::reveal(motion::presentation(motion, dock, motion::Leaf::Show));
        self.reveal_snapshots.clear();
        self.animations.clear();
        self.magnify_animate = self.magnify_settings.enabled;
        self.presence.configure(self.magnify_settings);
        self.zoom_due = true;
        self.animate = slide.enabled;
        self.slide.configure(slide);
        self.switch_design(&config, slide);
        self.activation.clear();
        self.jiggles.clear();
        if !self.magnify_animate || !config.dock.magnify.enabled {
            self.presence.target(0.0, false, Instant::now());
            self.along = None;
        }
        self.config = config;
        self.take_look(tokens);
    }
    /// Draws with `tokens` from now on.
    fn take_look(&mut self, tokens: Tokens) {
        let unfolded = self.tokens.unfolded;
        self.tokens = tokens;
        self.tokens.unfolded = unfolded;
        self.dirty = true;
        self.presentation_dirty = true;
    }
    /// Its look while a window fills the display, when that differs. Follows [`Bar::restyle`],
    /// which gave it the usual one.
    pub fn set_filled_look(&mut self, look: Option<Tokens>) {
        self.other_look = look;
        if self.filled.active {
            self.swap_looks();
        }
    }
    /// The same look again, in the color its window has now.
    pub fn recolor_filled_look(&mut self, look: Tokens) {
        if self.filled.active {
            self.take_look(look);
        } else {
            self.other_look = Some(look);
        }
    }
    pub fn follows_filled(&self) -> bool {
        self.other_look.is_some()
    }
    pub fn blends(&self) -> bool {
        self.follows_filled()
            && match self.kind {
                BarKind::Top => self.config.top.maximized,
                BarKind::Dock => self.config.dock.maximized,
            } == Some(glaze_bars::config::Filled::Blend)
    }
    /// The line of pixels beside the bar that says what color a window that fills the display has.
    pub fn blend_line(&self) -> Option<super::blend::Line> {
        let monitor = self.monitor.rect;
        let y = match edge(self.kind, &self.config) {
            Edge::Top => self.band.y + self.band.height + 2,
            Edge::Bottom => self.band.y - 3,
            _ => return None,
        };
        (self.blends() && (self.filled.active || self.filled.deadline().is_some())).then(|| {
            (self.monitor.device.clone(), DesktopRect { x: monitor.x, y, width: monitor.width, height: 1 })
        })
    }
    pub fn tick_filled(&mut self, now: Instant) {
        if self.filled.take_due(now).is_some() {
            self.swap_looks();
        }
    }
    fn swap_looks(&mut self) {
        if let Some(look) = self.other_look.take() {
            self.other_look = Some(self.tokens.clone());
            self.take_look(look);
        }
    }
    /// Whether it lists the open apps among its modules.
    pub fn lists_windows(&self) -> bool {
        glaze_bars::actions::bar_modules(self.kind, &self.config)
            .any(|m| *m == glaze_bars::ModuleRef::Builtin(glaze_bars::Module::Windows))
    }
    /// Shows or hides what the bar's fold hides.
    pub fn toggle_fold(&mut self) {
        self.tokens.unfolded = !self.tokens.unfolded;
        self.fold_at = None;
        // Hit ids move to other items.
        self.interactions.clear();
        self.tokens.interaction.clear();
        self.hover = None;
        self.focus = None;
        self.dirty = true;
    }
    pub fn horizontal(&self) -> bool {
        matches!(edge(self.kind, &self.config), Edge::Top | Edge::Bottom)
    }

    /// Repaint transient geometry without changing the appbar reservation or saved config.
    pub(super) fn durable_config(&self) -> &BarsConfig { self.studio_base.as_ref().unwrap_or(&self.config) }

    pub(super) fn studio_appearance(&mut self, config: BarsConfig, tokens: Tokens, transient: bool) {
        let timing = motion::Settings {
            enabled: tokens.glass_style.fade_ms > 0.0,
            duration: Duration::from_secs_f32(tokens.glass_style.fade_ms / 1000.0),
            easing: tokens.glass_style.fade_curve.unwrap_or(self.slide.settings.easing),
        };
        self.switch_design(&config, timing);
        if transient {
            self.studio_base.get_or_insert_with(|| self.config.clone());
            self.studio_band.get_or_insert(self.band);
            if self.studio_reveal.is_none() {
                let mut shown = Value::new(0.0);
                shown.settings = self.slide.settings;
                self.studio_reveal = Some((std::mem::replace(&mut self.slide, shown), self.hide_at.take()));
            }
            let thickness = if self.kind == BarKind::Top { config.top.band() } else { config.dock.band() };
            self.band = appbar::settle(self.monitor.rect, edge(self.kind, &config),
                (thickness as f32 * self.monitor.dpi as f32 / 96.0 * tokens.scale).round() as i32);
        } else {
            self.studio_base = None;
            if let Some(band) = self.studio_band.take() { self.band = band; }
            if let Some((slide, hide_at)) = self.studio_reveal.take() { self.slide = slide; self.hide_at = hide_at; }
        }
        self.config = config;
        self.take_look(tokens);
        self.zoom_due = true;
    }
    pub fn shows_content(&self) -> bool {
        !self.hidden && self.enabled() && self.slide.value < 0.999
    }
    // Only arm deadlines their consumers can service. An expired deadline
    // that paint skips during a game otherwise turns the next wait into a poll.
    pub fn hide_deadline(&self) -> Option<Instant> {
        [self.hide_at, self.fold_at].into_iter().flatten().min().filter(|_| !self.hidden && self.enabled())
    }
    pub fn maximized_deadline(&self) -> Option<Instant> {
        [self.maximized.deadline(), self.filled.deadline()]
            .into_iter()
            .flatten()
            .min()
            .filter(|_| !self.studio_only && self.studio_base.is_none())
    }
    fn enabled(&self) -> bool {
        self.studio_base.is_none() && !self.studio_only
            || included(self.kind, &self.config, &self.monitor)
    }
    pub fn topics(&self) -> std::collections::BTreeSet<glaze_bars::actions::Topic> {
        bar_topics(self.kind, &self.config)
    }
    pub fn hide_when_maximized(&self) -> bool {
        hide_mode(self.kind, &self.config) == DockHide::WhenFilled
    }
    fn auto_hides(&self) -> bool {
        hide_mode(self.kind, &self.config) == DockHide::Always || self.maximized.active
    }
    /// Whether windows are kept clear of it, or will be as soon as it stands still.
    fn holds_space(&self) -> bool {
        !self.auto_hides() && reserves(self.kind, &self.config)
    }
    fn pace(&mut self, moved: bool, moving: bool) {
        if moved {
            let now = Instant::now();
            let pace = self.pace.get_or_insert(Pace { start: now, last: now, longest: Duration::ZERO, frames: 0 });
            pace.longest = pace.longest.max(now - pace.last);
            pace.last = now;
            pace.frames += 1;
        }
        if !moving && let Some(pace) = self.pace.take() {
            log::debug!("{:?} slid {} in {} frames over {} ms, the longest gap {:.1} ms", self.kind,
                if self.slide.value < 0.5 { "in" } else { "out" }, pace.frames,
                (pace.last - pace.start).as_millis(), pace.longest.as_secs_f32() * 1000.0);
        }
    }
    pub fn sliding(&self) -> bool {
        !self.hidden && self.slide.moving()
    }
    /// It came in and stands still, but windows are not kept clear of it yet.
    pub fn space_due(&self) -> bool {
        !self.studio_only && self.studio_base.is_none()
            && self.reservation.is_none() && self.holds_space() && !self.slide.moving()
    }
    /// A visibility transition changes only this reservation. Explorer resizes maximized apps;
    /// restored windows keep their positions (no global work-area setter or window enumeration).
    /// A bar that comes back takes its space after it slid in: every program lays itself out for
    /// the new work area, and the slide would stutter along with them.
    pub fn tick_maximized(&mut self, now: Instant) -> Result<()> {
        if self.studio_only || self.studio_base.is_some() { return Ok(()); }
        self.tick_filled(now);
        if let Some(hidden) = self.maximized.take_due(now) {
            if hidden && self.edge_surface.is_none() {
                self.edge_surface = Some(reveal_strip(self.kind)?);
            }
            if hidden {
                self.reservation = None;
            }
            self.hide_at = None;
            self.slide
                .target(if self.auto_hides() { 1.0 } else { 0.0 }, self.animate, now);
            self.reserve();
            self.dirty = true;
        } else if self.space_due() {
            self.reserve();
        }
        Ok(())
    }
    pub fn reserve(&mut self) {
        if self.studio_only || self.studio_base.is_some() { return; }
        let thickness = ((if self.kind == BarKind::Top {
            self.config.top.band()
        } else {
            self.config.dock.band()
        }) as f32
            * self.scale())
        .round() as i32;
        let edge = edge(self.kind, &self.config);
        let monitor = self.monitor.rect;
        let request = (self.holds_space() && !self.slide.moving())
            .then_some(super::explorer::Band { monitor, edge, thickness });
        if self.reservation != request || request.is_none() {
            self.reservation = request;
            self.grant(appbar::settle(monitor, edge, thickness));
        }
    }

    pub(super) fn grant(&mut self, band: DesktopRect) {
        if let Some(saved) = &mut self.studio_band {
            *saved = band;
        } else if self.band != band {
            self.band = band;
            self.dirty = true;
        }
    }

    pub fn reveal(&mut self, now: Instant) {
        // An always-on-top app may have entered the band after our windows were shown.
        if self.hide_at.is_none() {
            for surface in std::iter::once(&self.surface).chain(&self.islands) {
                raise(surface.hwnd());
            }
        }
        if self.lifted.is_none() && self.kind == BarKind::Dock && self.auto_hides() && self.studio_base.is_none() {
            let (width, height) = (self.frame.size.0 as i32, self.frame.size.1 as i32);
            let edge = edge(self.kind, &self.config);
            // The dock's length along its edge, and the whole depth of its band.
            let dock = match edge {
                Edge::Top | Edge::Bottom => DesktopRect { x: self.band.x + (self.band.width - width) / 2, width, ..self.band },
                Edge::Left | Edge::Right => DesktopRect { y: self.band.y + (self.band.height - height) / 2, height, ..self.band },
            };
            self.lifted = Some(super::lift::Lifted::clear(dock, edge, self.monitor.rect));
        }
        if self.slide.value >= 0.999 {
            let mut at = windows::Win32::Foundation::POINT::default();
            // SAFETY: writes the point.
            let known = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut at) }.is_ok();
            let (x, y) = (at.x - self.band.x, at.y - self.band.y);
            self.called_at = known.then(|| match self.horizontal() {
                true => (x - self.band.width / 2) as f32,
                false => (y - self.band.height / 2) as f32,
            });
        }
        self.slide.target(0.0, self.animate, now);
        self.hide_at = Some(now + Duration::from_secs(1));
        self.dirty = true;
    }

    /// Reconcile only cheap native facts; healthy bars allocate and repaint nothing here.
    /// True when Windows no longer keeps other windows out of this bar's space.
    pub fn recover(&mut self, work: DesktopRect, now: Instant) -> bool {
        if self.studio_only || self.studio_base.is_some() {
            return false;
        }
        if self.auto_hides() && self.edge_surface.is_none() {
            self.edge_surface = reveal_strip(self.kind)
                .inspect_err(|e| log::warn!("recover reveal strip: {e:#}"))
                .ok();
            self.dirty = true;
        }
        if self.pointer.is_some() {
            let mut at = windows::Win32::Foundation::POINT::default();
            // SAFETY: read-only cursor/hit queries. A missed leave must not pin the dock open.
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint};
                if GetCursorPos(&mut at).is_ok() && !self.owns_hwnd(WindowFromPoint(at)) {
                    self.leave(now);
                }
            }
        }
        self.recover_edge();
        self.reservation.is_some_and(|held| !appbar::work_excludes_band(work, self.band, held.edge))
    }

    pub fn recover_edge(&self) {
        let Some(edge) = self.edge_surface.as_ref().filter(|s| s.is_visible()) else {
            return;
        };
        let rect = appbar::settle(self.monitor.rect, super::bar::edge(self.kind, &self.config), 1);
        // SAFETY: read-only hit test. Do not raise above another Glaze popup or bar.
        unsafe {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetWindowThreadProcessId, WindowFromPoint,
            };
            let at = POINT {
                x: rect.x + rect.width / 2,
                y: rect.y + rect.height / 2,
            };
            let mut pid = 0;
            GetWindowThreadProcessId(WindowFromPoint(at), Some(&mut pid));
            if pid != std::process::id() {
                raise(edge.hwnd());
            }
        }
    }
    pub fn update_items(&mut self, items: Vec<Item>) {
        if self.items == items {
            return;
        }
        // Interaction IDs refer to slots. A newly opened or moved app must
        // never inherit the previous occupant's animation or drag highlight.
        if self
            .items
            .iter()
            .map(|a| &a.key)
            .ne(items.iter().map(|a| &a.key))
        {
            self.interactions.clear();
            self.tokens.interaction.clear();
            self.activation.clear();
            self.jiggles.clear();
            self.tokens.activation.clear();
            self.hover = None;
            self.focus = None;
            self.clear_press();
            if self.pointer.is_some() && self.kind == BarKind::Dock {
                self.zoom_due = true;
            }
        } else if self.hover_settings.enabled && self.shows_content() {
            let now = Instant::now();
            for (i, (old, new)) in self.items.iter().zip(&items).enumerate() {
                let from = old.windows.iter().any(|w| w.active);
                let to = new.windows.iter().any(|w| w.active);
                if from != to {
                    let start = self.activation.get(&i).map_or(f32::from(from), |t| t.value(now));
                    self.activation.insert(i, self.hover_settings.start(start, f32::from(to), now));
                }
            }
        }
        self.items = items;
        self.dirty = true;
    }

    pub fn clear_press(&mut self) {
        if self.pressed.is_some() || self.dock_drag.is_some() {
            self.pressed = None;
            self.dock_drag = None;
            self.dirty = true;
        }
    }

    pub fn leave(&mut self, now: Instant) {
        self.pointer = None;
        self.hover = None;
        self.clear_press();
        self.dirty = true;
        if self.auto_hides() {
            self.hide_at = Some(now + Duration::from_secs(1));
        }
        if self.tokens.unfolded {
            self.fold_at = Some(now + FOLD_AFTER);
        }
        self.zoom_to(None, now);
    }
    pub fn zoom_to(&mut self, pointer: Option<Point>, now: Instant) {
        if self.kind != BarKind::Dock {
            return;
        }
        let enabled = self.config.dock.style == DockStyle::Floating
            && self.config.dock.magnify.enabled
            && self.magnify_animate;
        match pointer.filter(|_| enabled) {
            Some(p) => {
                self.along = Some(if self.horizontal() { p.x } else { p.y });
                self.presence.target(1.0, true, now);
            }
            // The pointer's last place holds while the dock settles back, as the Dock's does.
            None => self.presence.target(0.0, true, now),
        }
        self.zoom_due = true;
    }

    /// Steps the enter/leave spring and lays the slots out under the pointer, at most once per
    /// display frame (mouse moves come faster). Returns whether the zoom changed.
    fn step_zoom(&mut self, now: Instant, force: bool, moving: &mut bool) -> bool {
        if self.kind != BarKind::Dock {
            return false;
        }
        let before = self.presence.value;
        let springing = self.presence.step(now);
        *moving |= springing;
        if !self.zoom_due && before == self.presence.value {
            return false;
        }
        if !force && now.saturating_duration_since(self.zoomed_at) < self.frame_interval {
            // A tick is due within the frame; the pointer's latest place is drawn then.
            self.zoom_due = true;
            *moving = true;
            return false;
        }
        self.zoom_due = false;
        self.zoomed_at = now;
        let size = (self.config.dock.size() as f32 * self.scale()).round();
        let presence = self.presence.value.clamp(0.0, 1.0);
        let max = 1.0 + (self.config.dock.magnify.scale as f32 - 1.0) * presence;
        let rest = &self.frame.rest;
        let next = match self.along {
            Some(p) if presence > 0.001 => motion::magnify(
                rest,
                p,
                size,
                max,
                self.config.dock.magnify.range as f32 * size,
            ),
            _ => vec![(1.0, 0.0); rest.len()],
        };
        let changed = next != self.zoom;
        self.zoom = next;
        changed
    }

    /// Sends every island whose place changed since the last frame to it from where it stands; one
    /// that is new grows out of the gap between its neighbours. Whether one has to go.
    fn glide(&mut self, next: &[view::Island], now: Instant) -> bool {
        let old = std::mem::take(&mut self.frame.islands);
        let timing = self.slide.settings;
        if old.is_empty() || !timing.enabled || self.presentation_dirty || !self.shows_content() {
            self.glides.clear();
            self.tokens.glide.clear();
            return false;
        }
        let stood = |key: &str| {
            let island = old.iter().find(|island| island.key == key)?;
            let (from, to) = self.tokens.glide.get(key).copied().unwrap_or_default();
            Some((island.from + from, island.to + to))
        };
        let mut order: Vec<_> = next.iter().collect();
        order.sort_by(|a, b| a.from.total_cmp(&b.from));
        let mut going = Vec::new();
        for (i, island) in order.iter().enumerate() {
            let rested = old.iter().find(|o| o.key == island.key);
            // Rounding moves everything by half a pixel now and then.
            if rested.is_some_and(|o| (o.from - island.from).abs() <= 1.0 && (o.to - island.to).abs() <= 1.0) {
                continue;
            }
            let (from, to) = stood(&island.key).unwrap_or_else(|| {
                let before = order[..i].iter().rev().find_map(|o| stood(&o.key)).map(|(_, to)| to);
                let after = order[i + 1..].iter().find_map(|o| stood(&o.key)).map(|(from, _)| from);
                let at = match (before, after) {
                    (Some(before), Some(after)) => (before + after) / 2.0,
                    (Some(end), None) | (None, Some(end)) => end,
                    _ => (island.from + island.to) / 2.0,
                };
                (at, at)
            });
            going.push((island.key.clone(), (from - island.from, to - island.to)));
        }
        let gone = |key: &String| !next.iter().any(|island| island.key == *key);
        self.glides.retain(|key, _| !gone(key));
        self.tokens.glide.retain(|key, _| !gone(key));
        let away = |by: f32| {
            let mut value = Value::new(by);
            value.settings = timing;
            value.target(0.0, true, now);
            value
        };
        let any = !going.is_empty();
        for (key, by) in going {
            self.glides.insert(key.clone(), (away(by.0), away(by.1)));
            self.tokens.glide.insert(key, by);
        }
        any
    }

    fn step_glides(&mut self, now: Instant) {
        let glide = &mut self.tokens.glide;
        self.glides.retain(|key, (from, to)| {
            let moving = from.step(now) | to.step(now);
            if moving {
                glide.insert(key.clone(), (from.value, to.value));
            } else {
                glide.remove(key);
            }
            moving
        });
    }

    /// Tracks only entered items. Settlement removes resting entries and disarms the ticker.
    fn step_interactions(&mut self, now: Instant, moving: &mut bool) -> bool {
        for id in [self.hover, self.pressed].into_iter().flatten() {
            self.interactions.entry(id).or_insert_with(|| {
                let (mut hover, mut press) = (Value::new(0.0), Value::new(0.0));
                hover.configure(self.hover_settings);
                press.configure(self.press_settings);
                (hover, press)
            });
        }
        let mut changed = false;
        for (&id, (hover, press)) in &mut self.interactions {
            let before = (hover.value, press.value);
            let hot = self.hover == Some(id);
            // Keep `hover` lit underneath `press` on the pressed item so releasing while still
            // hovering blends monotonically from pressed back to hover without a wash dip.
            hover.target(
                f32::from(hot && (self.pressed.is_none() || self.pressed == Some(id))),
                true,
                now,
            );
            press.target(f32::from(hot && self.pressed == Some(id)), true, now);
            *moving |= hover.step(now) | press.step(now);
            changed |= before != (hover.value, press.value);
            self.tokens
                .interaction
                .insert(id, (hover.value, press.value));
        }
        self.interactions.retain(|id, (hover, press)| {
            let keep = self.hover == Some(*id)
                || self.pressed == Some(*id)
                || hover.value != 0.0
                || press.value != 0.0;
            if !keep {
                self.tokens.interaction.remove(id);
            }
            keep
        });
        changed
    }

    /// Booby mode: the item under the pointer jiggles, or the whole bar where nothing in it can.
    /// `poked` is a click; otherwise the pointer only came over it.
    pub fn jiggle(&mut self, poked: bool, now: Instant) {
        let Some(jiggle) = (if poked { Jiggle::poke(now) } else { Jiggle::brush(now) }) else { return };
        let item = self.hover.and_then(|id| match self.frame.targets.get(id as usize - 1)? {
            view::Target::Dock(app) if self.kind == BarKind::Dock => self.items.iter().position(|i| i.key == app.key),
            _ => None,
        });
        match item {
            Some(i) => {
                self.jiggles.insert(i, jiggle);
            }
            None if poked => self.jelly = Some(jiggle),
            None => return,
        }
        self.dirty = true;
    }

    /// The pointer is on it.
    pub fn enter(&mut self, at: Point) {
        self.pointer = Some(at);
        self.hide_at = None;
        self.fold_at = None;
    }

    pub fn animate_item(&mut self, key: String, launch: bool, now: Instant) {
        if self.kind != BarKind::Dock {
            return;
        }
        if (if launch {
            self.bounce_settings.enabled
        } else {
            self.attention_settings.enabled
        }) && (if launch {
            self.config.dock.bounce
        } else {
            self.config.dock.attention != glaze_bars::config::AttentionStyle::None
        }) {
            self.animations.insert(key, (now, launch));
            self.dirty = true;
        }
    }
    pub fn paint(
        &mut self,
        ui: &mut Ui,
        model: &Model,
        images: &mut Images,
        now: Instant,
        keep_open: bool,
    ) -> Result<bool> {
        let row = crate::tiling::indicator::revision();
        self.dirty |= std::mem::replace(&mut self.row, row) != row;
        if self.hidden || !self.enabled() {
            if self.reveal_snapshots.iter().any(Option::is_some) {
                self.surface.release();
                for island in &mut self.islands {
                    island.release();
                }
                self.reveal_snapshots.clear();
                self.presentation_dirty = true;
            }
            self.surface.hide();
            self.presentation_dirty = true;
            for island in &self.islands {
                island.hide();
            }
            if let Some(edge) = &self.edge_surface {
                edge.hide();
            }
            return Ok(false);
        }
        if self.fold_at.is_some_and(|t| t <= now) {
            if keep_open {
                self.fold_at = Some(now + Duration::from_secs(1));
            } else {
                self.toggle_fold();
            }
        }
        let first_paint = self.redraws == 0;
        let previous_slide = self.slide.value;
        if self.studio_base.is_some() {
            self.slide.target(0.0, false, now);
        }
        if self.hide_at.is_some_and(|t| t <= now) {
            self.hide_at = if keep_open {
                Some(now + Duration::from_secs(1))
            } else {
                None
            };
            if self.pointer.is_none() && !keep_open {
                self.slide.target(1.0, self.animate, now);
            }
        }
        let mut moving = self.slide.step(now);
        self.pace(previous_slide != self.slide.value, moving);
        let zoom_changed = self.step_zoom(now, self.dirty, &mut moving);
        let interaction_changed = self.step_interactions(now, &mut moving);
        let activation_changed = !self.activation.is_empty();
        self.activation.retain(|i, transition| {
            if transition.done(now) {
                self.tokens.activation.remove(i);
                false
            } else {
                self.tokens.activation.insert(*i, transition.value(now).clamp(0.0, 1.0));
                true
            }
        });
        moving |= !self.activation.is_empty();
        let jiggling = !self.jiggles.is_empty();
        self.tokens.squash.clear();
        self.jiggles.retain(|_, jiggle| !jiggle.over(now));
        self.tokens.squash.extend(self.jiggles.iter().map(|(&i, jiggle)| (i, jiggle.squash(now))));
        self.presentation_dirty |= self.jelly.is_some();
        self.jelly = self.jelly.filter(|jelly| !jelly.over(now));
        moving |= !self.jiggles.is_empty() || self.jelly.is_some();
        let had_animation = !self.animations.is_empty();
        let attention = self.config.dock.attention;
        self.animations.retain(|key, (start, launch)| {
            now.duration_since(*start).as_secs_f32()
                < if *launch {
                    self.bounce_settings.duration
                } else {
                    self.attention_settings.duration
                }
                .as_secs_f32()
                && (!*launch
                    || self
                        .items
                        .iter()
                        .find(|i| i.key == *key)
                        .is_none_or(|i| i.windows.is_empty()))
        });
        let animated: &[Item] = if self.animations.is_empty() { &[] } else { &self.items };
        let hops: Vec<_> = animated.iter()
            .map(|i| {
                self.animations.get(&i.key).map_or(0.0, |(start, launch)| {
                    let timing = if *launch {
                        self.bounce_settings
                    } else {
                        self.attention_settings
                    };
                    let t = timing
                        .start(0.0, timing.duration.as_secs_f32(), *start)
                        .value(now);
                    if !*launch && attention == glaze_bars::config::AttentionStyle::Pulse {
                        -(0.7 + 0.3 * (t * std::f32::consts::TAU / 0.4).cos())
                    } else {
                        (t * std::f32::consts::PI / 0.6).sin().abs() * 8.0 * self.scale()
                    }
                })
            })
            .collect();
        moving |= !self.animations.is_empty();
        let gliding = !self.glides.is_empty();
        self.step_glides(now);
        let rebuilt = self.dirty || zoom_changed || interaction_changed || had_animation || activation_changed || jiggling || gliding;
        let timing = Instant::now();
        if rebuilt {
            self.reveal_snapshots.clear();
            let scale = self.scale();
            let hot = glaze_ui::Interaction {
                hover: self.hover,
                pressed: self.pressed,
                focus: self.focus,
                focus_visible: self.focus.is_some(),
            };
            let mut draw = |bar: &Self| if bar.kind == BarKind::Top {
                view::top(
                    bar.band.width as u32,
                    &bar.config,
                    model,
                    &bar.tokens,
                    scale,
                    ui,
                    images,
                    Some(&hot),
                )
            } else {
                view::dock_with_drag(
                    &bar.config,
                    model,
                    &bar.items,
                    &bar.tokens,
                    scale,
                    (bar.band.width as u32, bar.band.height as u32),
                    &bar.zoom,
                    &hops,
                    ui,
                    images,
                    Some(&hot),
                    bar.dock_drag.as_ref(),
                )
            };
            let mut frame = draw(self);
            // Islands that got another place or size go there from where they are.
            if self.glide(&frame.islands, now) {
                frame = draw(self);
            }
            moving |= !self.glides.is_empty();
            let (margin, grow) = self.float();
            if margin > 0 {
                frame.reach_edge(edge(self.kind, &self.config), margin as f32, grow as f32);
            }
            if self.presence.value > 0.0 && frame.rest != self.frame.rest {
                self.zoom_due = true;
                moving = true;
            }
            self.frame = frame;
            if zoom_changed
                && self.kind == BarKind::Dock
                && self.pressed.is_none()
                && let Some(at) = self.pointer
            {
                let hit = self.frame.hit_at(at).map(|h| h.id);
                if hit != self.hover {
                    self.hover = hit;
                    moving = true;
                }
            }
            self.focus = self
                .focus
                .filter(|id| self.frame.list.hits.iter().any(|h| h.id == *id));
            if self.kind == BarKind::Top {
                let color = self.tokens.theme.color.label;
                crate::tiling::indicator::draw(&mut self.frame, &self.monitor.device, scale, color);
            }
            // The view drew the kit's focus ring for it (keyboard focus only).
            self.frame.list.focus = self.focus;
            self.dirty = false;
        }
        let built = timing.elapsed();
        if rebuilt || previous_slide != self.slide.value || self.presentation_dirty {
            self.present(ui)?;
            self.presentation_dirty = false;
        }
        // The window and native frost share one opacity. This path never rebuilds pixels.
        if let Some(switch) = self.switch {
            let alpha = (switch.value(now).clamp(0.0, 1.0) * self.reveal_alpha() as f32).round() as u8;
            self.surface.set_alpha(alpha)?;
            for island in &mut self.islands { island.set_alpha(alpha)?; }
            if switch.done(now) { self.switch = None; } else { moving = true; }
        }
        if rebuilt && self.kind == BarKind::Dock {
            dock_timing(built, timing.elapsed() - built);
        }
        if self.slide.value >= 0.999 && self.auto_hides() {
            self.lifted = None;
            if self.surface.is_visible() {
                self.surface.hide();
            }
        } else if !self.surface.is_visible() {
            self.surface.show();
        }
        if first_paint && self.surface.is_visible() {
            glaze_desktop::startup::ready("shell", "first_paint_ms");
        }
        let auto_hides = self.auto_hides();
        if let Some(edge) = &mut self.edge_surface {
            if !auto_hides {
                edge.hide();
                return Ok(moving);
            }
            let e = appbar::settle(
                self.monitor.rect,
                super::bar::edge(self.kind, &self.config),
                1,
            );
            if edge.is_visible() && edge.origin() == (e.x, e.y)
                && edge.client_size() == (e.width as u32, e.height as u32)
            {
                return Ok(moving);
            }
            let list = glaze_ui::DisplayList {
                ops: vec![glaze_ui::Op::Fill {
                    rect: Rect::new(0.0, 0.0, e.width as f32, e.height as f32),
                    radius: 0.0,
                    color: glaze_ui::Rgba::HIT,
                }],
                ..Default::default()
            };
            edge.present(ui, (e.x, e.y), (e.width as u32, e.height as u32), list)?;
            if !edge.is_visible() {
                edge.show();
            }
        }
        Ok(moving)
    }

    /// Each CPU backdrop belongs to exactly one HWND. A split glass dock therefore
    /// needs one per group, with the entire cross-axis envelope for bouncing icons.
    fn split_dock(&self) -> bool {
        self.kind == BarKind::Dock && self.tokens.material.is_some() && self.frame.shapes.len() > 1
    }

    fn reveal_alpha(&self) -> u8 {
        if self.presentation == Reveal::Fade || self.presentation.scales() {
            ((1.0 - self.slide.value).clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            255
        }
    }

    fn present(&mut self, ui: &mut Ui) -> Result<()> {
        let split = self.split_dock();
        if split {
            self.sprites = None;
        }
        let count = if self.kind == BarKind::Top || split {
            self.frame.shapes.len().max(1)
        } else {
            1
        };
        while self.islands.len() + 1 < count {
            self.islands.push(Surface::new_deferred_accessibility(
                Kind::Bar,
                "Glaze bar island",
                Role::Toolbar,
            )?);
        }
        self.islands.truncate(count - 1);
        self.offsets.clear();
        self.presentation_transforms.clear();
        self.reveal_snapshots.resize_with(count, || None);
        let origin = self.origin();
        let visible = self.shows_content();
        let alpha = self.reveal_alpha();
        let material = self.material().filter(|_| visible);
        let native = material.is_some() && glaze_ui::glass::synchronous();
        for i in 0..count {
            let (body, radius) = self.frame.shapes.get(i).copied().unwrap_or((
                Rect::new(0.0, 0.0, self.frame.size.0 as f32, self.frame.size.1 as f32),
                0.0,
            ));
            let crop = if self.kind == BarKind::Top {
                body.inflate(
                    self.tokens
                        .shadow_outset(self.scale())
                        .max((4.0 * self.scale()).ceil()),
                )
            } else if split {
                let margin = (3.0 * self.scale()).ceil();
                if self.horizontal() {
                    Rect::new(body.left - margin, 0.0, body.width() + 2.0 * margin, self.frame.size.1 as f32)
                } else {
                    Rect::new(0.0, body.top - margin, self.frame.size.0 as f32, body.height() + 2.0 * margin)
                }
            } else {
                Rect::new(0.0, 0.0, self.frame.size.0 as f32, self.frame.size.1 as f32)
            };
            let (mut list, offset, size) = if self.kind == BarKind::Top || split {
                self.frame.crop(crop)
            } else {
                (self.dock_list(ui), Point::default(), self.frame.size)
            };
            let full = if self.kind == BarKind::Top {
                body.offset(-offset.x, -offset.y)
            } else {
                Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32)
            };
            if let Some(jelly) = self.jelly {
                // Upright only: a bar as wide as the display would swing its ends far too much.
                let most = if self.horizontal() { (0.0, 0.16) } else { (0.16, 0.0) };
                jelly.apply(&mut list, full, most, Instant::now());
            }
            let transform = self.presentation_transform(full);
            self.presentation_transforms.push(transform);
            if self.presentation.scales() && self.slide.value > 0.0 && self.slide.value < 1.0 {
                if self.reveal_snapshots[i].is_none() {
                    self.reveal_snapshots[i] = Snapshot::new(ui, list.clone(), size).ok();
                }
                if let Some(snapshot) = &self.reveal_snapshots[i] {
                    list = snapshot.frame(transform.from, transform.to);
                }
            } else {
                self.reveal_snapshots[i] = None;
            }
            self.offsets.push(offset);
            let lag = if split && native { self.lag(body) } else { (0, 0) };
            let glass = material
                .filter(|_| native || self.covered(body))
                .map(|material| Glass {
                    body: transform.rect(body.offset(-offset.x, -offset.y)),
                    radius: radius * transform.scale(),
                    material,
                });
            let surface = if i == 0 {
                &mut self.surface
            } else {
                &mut self.islands[i - 1]
            };
            surface.set_no_activate(self.studio_active);
            surface.set_click_activates(
                list
                    .hits
                    .iter()
                    .filter(|h| {
                        self.frame
                            .targets
                            .get(h.id as usize - 1)
                            .is_some_and(view::claims_foreground)
                    })
                    .map(|h| h.rect)
                    .collect(),
            );
            if surface.present_sparse(
                ui,
                (origin.0 + offset.x as i32 + lag.0, origin.1 + offset.y as i32 + lag.1),
                size,
                list,
            )? {
                self.redraws += 1;
                REPAINTS.with(|count| count.set(count.get() + 1));
                log::debug!(
                    "bar {:?} {} redraw={} island={i}",
                    self.kind,
                    self.monitor.device,
                    self.redraws
                );
            }
            if self.switch.is_none() { surface.set_alpha(alpha)?; }
            // After the move: the surface opens or places its glass at the origin it has now.
            // Before it, glass opened at the previous frame's origin, ~a magnified dock's headroom
            // too high, and the engine's asynchronous open could miss the correcting place.
            surface.set_glass_style(self.tokens.glass_style);
            surface.set_glass(glass);
            if visible {
                if !surface.is_visible() {
                    surface.show();
                }
            } else {
                surface.hide();
            }
        }
        Ok(())
    }

    /// What the dock's window draws: only its hit mask when its plate is glass (or bare) and
    /// the rest goes to sprites, else the whole frame.
    fn dock_list(&mut self, ui: &mut Ui) -> glaze_ui::DisplayList {
        let t = &self.tokens;
        let glass_plate =
            t.bare || (t.fill.is_none() && t.material.is_some() && t.theme.glass.is_some());
        // Off by default: with the exact hit mask still re-uploaded each frame, a sweep cost more
        // CPU than drawing it all (27.6 % vs 20.1 %, 2026-11-05). `GLAZE_DOCK_SPRITES=1` turns
        // it on; `=full` also keeps the whole window hit while composing (measures the floor).
        static MODE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
        let mode = *MODE.get_or_init(|| match std::env::var("GLAZE_DOCK_SPRITES").as_deref() {
            Ok("1") => Some(false),
            Ok("full") => Some(true),
            _ => None,
        });
        let Some(full_mask) = mode else {
            self.sprites = None;
            return self.frame.list.clone();
        };
        if self.sprites_failed
            || self.config.dock.style != DockStyle::Floating
            || !glass_plate
            || (self.presentation.scales() && self.slide.value > 0.0)
        {
            self.sprites = None;
            return self.frame.list.clone();
        }
        if self.sprites.is_none() {
            match super::sprites::Sprites::new(self.surface.hwnd()) {
                Ok(s) => self.sprites = Some(s),
                Err(e) => {
                    log::warn!("dock sprites: {e:#}");
                    self.sprites_failed = true;
                    return self.frame.list.clone();
                }
            }
        }
        let sprites = self.sprites.as_mut().expect("made above");
        match sprites.update(ui, &self.frame.list) {
            Ok(Some(mut mask)) if full_mask => {
                let (w, h) = self.frame.size;
                mask.ops = vec![glaze_ui::Op::Fill {
                    rect: Rect::new(0.0, 0.0, w as f32, h as f32),
                    radius: 0.0,
                    color: glaze_ui::Rgba::HIT,
                }];
                mask
            }
            Ok(Some(mask)) => mask,
            Ok(None) => self.frame.list.clone(),
            Err(e) => {
                log::warn!("dock sprites: {e:#}");
                self.sprites = None;
                self.sprites_failed = true;
                self.frame.list.clone()
            }
        }
    }

    /// How far the dock stands off its screen edge, and how much of that its window covers
    /// beyond the room for its shadow (px).
    fn float(&self) -> (i32, i32) {
        if self.kind != BarKind::Dock {
            return (0, 0);
        }
        let margin = (self.config.dock.margin.unwrap_or(6.0) as f32 * self.scale()).round() as i32;
        (margin, (margin - self.tokens.shadow_outset(self.scale()) as i32).max(0))
    }

    pub fn origin(&self) -> (i32, i32) {
        let (w, h) = (self.frame.size.0 as i32, self.frame.size.1 as i32);
        let e = edge(self.kind, &self.config);
        let (margin, grow) = self.float();
        let margin = margin - grow;
        let (mut x, mut y) = match e {
            Edge::Top => (
                self.band.x + (self.band.width - w) / 2,
                self.band.y + margin,
            ),
            Edge::Bottom => (
                self.band.x + (self.band.width - w) / 2,
                self.band.y + self.band.height - h - margin,
            ),
            Edge::Left => (
                self.band.x + margin,
                self.band.y + (self.band.height - h) / 2,
            ),
            Edge::Right => (
                self.band.x + self.band.width - w - margin,
                self.band.y + (self.band.height - h) / 2,
            ),
        };
        if self.kind == BarKind::Dock {
            let outset = self.tokens.shadow_outset(self.scale()) as i32;
            match e {
                Edge::Top => y -= outset,
                Edge::Bottom => y += outset,
                Edge::Left => x -= outset,
                Edge::Right => x += outset,
            }
        }
        let (dx, dy) = if self.presentation == Reveal::Slide { self.slid(self.slide.value) } else { (0, 0) };
        (x + dx, y + dy)
    }

    /// How far a bar `part` of the way out of the screen is from its place.
    fn slid(&self, part: f32) -> (i32, i32) {
        let (margin, grow) = self.float();
        let by = |size: u32| ((size as i32 + margin - grow) as f32 * part).round() as i32;
        match edge(self.kind, &self.config) {
            Edge::Top => (0, -by(self.frame.size.1)),
            Edge::Bottom => (0, by(self.frame.size.1)),
            Edge::Left => (-by(self.frame.size.0), 0),
            Edge::Right => (by(self.frame.size.0), 0),
        }
    }

    /// How much further out the island at `body` is than the dock while that slides: the ones by
    /// the pointer come first and go last.
    fn lag(&self, body: Rect) -> (i32, i32) {
        let slide = self.slide.value;
        let Some(called) = self.called_at.filter(|_| self.presentation == Reveal::Slide && slide > 0.0 && slide < 1.0) else {
            return (0, 0);
        };
        let (at, length) = if self.horizontal() {
            ((body.left + body.right) / 2.0, self.frame.size.0 as f32)
        } else {
            ((body.top + body.bottom) / 2.0, self.frame.size.1 as f32)
        };
        let far = ((at - length / 2.0 - called).abs() / (length / 2.0).max(1.0)).min(1.0);
        let (now, late) = (self.slid(slide), self.slid(slide.powf(1.0 / (1.0 + 0.9 * far))));
        (late.0 - now.0, late.1 - now.1)
    }

    /// Popup geometry from the last presented pixels/hits, including magnification and reveal.
    pub fn menu_attachment(&self,point:(i32,i32))->Option<(glaze_ui::menu::Attachment,Option<u32>)> {
        let origin=self.origin();
        let hit=self.frame.hit_at(Point::new((point.0-origin.0) as f32,(point.1-origin.1) as f32)).map(|h|h.id);
        self.menu_attachment_for(hit,Some(point))
    }

    pub fn menu_attachment_for(&self,hit:Option<u32>,point:Option<(i32,i32)>)->Option<(glaze_ui::menu::Attachment,Option<u32>)> {
        use glaze_ui::menu::{Attachment,Side};
        let mut bounds:Option<Rect>=None;
        let mut item=None;let mut selected=hit;
        for (index,surface) in std::iter::once(&self.surface).chain(&self.islands).enumerate() {
            if !surface.is_visible(){continue;}
            let origin=surface.origin();
            let screen=|r:Rect|r.offset(origin.0 as f32,origin.1 as f32);
            let body=if self.kind==BarKind::Dock && !self.split_dock() {
                self.frame.shapes.iter().map(|(r,_)|*r).reduce(|a,b|a.union(b))
            }else{self.frame.shapes.get(index).map(|(r,_)|*r)};
            if let Some(body)=body {
                let offset=self.offsets.get(index).copied().unwrap_or_default();
                let local=body.offset(-offset.x,-offset.y);
                let r=screen(self.presentation_transforms.get(index).map_or(local,|t|t.rect(local)));
                bounds=Some(bounds.map_or(r,|b|b.union(r)));
            }
            for h in &surface.shown().hits {
                let r=screen(h.rect);bounds=Some(bounds.map_or(r,|b|b.union(r)));
                if hit==Some(h.id) || point.is_some_and(|p|r.contains(Point::new(p.0 as f32,p.1 as f32))) {item=Some(r);selected=Some(h.id);}
            }
        }
        let bar=bounds?;
        if let Some(p)=point && item.is_none() && !bar.contains(Point::new(p.0 as f32,p.1 as f32)){return None;}
        let item=item.unwrap_or_else(||point.map_or(bar,|p|Rect::new(p.0 as f32,p.1 as f32,1.0,1.0)));
        let side=match edge(self.kind,&self.config){Edge::Bottom=>Side::Above,Edge::Top=>Side::Below,Edge::Left=>Side::Right,Edge::Right=>Side::Left};
        Some((Attachment{item,bar,side,gap:(6.0*self.scale()).round() as i32},selected))
    }

    /// The top of what it shows, on the screen.
    pub fn upper_edge(&self) -> Option<i32> {
        let top = self.frame.shapes.iter().map(|(rect, _)| rect.top).reduce(f32::min)?;
        self.shows_content().then(|| self.origin().1 + top as i32)
    }

    pub fn plates(&self) -> Vec<Plate> {
        if !self.shows_content() {
            return vec![];
        }
        let Some(material) = self.material() else {
            return vec![];
        };
        if glaze_ui::glass::synchronous() {
            return vec![];
        }
        let (x, y) = self.origin();
        self.frame
            .shapes
            .iter()
            .enumerate()
            .filter(|(_, (rect, _))| !self.covered(*rect) || !glaze_ui::glass::available())
            .map(|(i, (rect, radius))| {
                let window = if self.kind == BarKind::Top || self.split_dock() { i } else { 0 };
                let offset = self.offsets.get(window).copied().unwrap_or_default();
                let transform =
                    self.presentation_transforms
                        .get(window)
                        .copied()
                        .unwrap_or(Transform {
                            from: *rect,
                            to: *rect,
                        });
                let rect = transform
                    .rect(rect.offset(-offset.x, -offset.y))
                    .offset(offset.x, offset.y);
                Plate {
                    id: window.checked_sub(1).and_then(|n| self.islands.get(n)).map_or_else(
                        || (self.surface.hwnd().0 as u64).wrapping_add((i as u64) << 32),
                        |surface| surface.hwnd().0 as u64,
                    ),
                    rect: rect.offset(
                        (x - self.monitor.rect.x) as f32,
                        (y - self.monitor.rect.y) as f32,
                    ),
                    radius: *radius * transform.scale(),
                    material,
                    style: self.tokens.plate_style,
                }
            })
            .collect()
    }
}

fn raise(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
    };
    // SAFETY: changes only our surface's z-order, never focus or coordinates.
    let _ = unsafe {
        SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_ui::GlassMaterial;
    use glaze_ui::glass::{Backdrop, Shape};
    use windows::Win32::Foundation::HWND;
    struct Available;

    #[test]
    fn top_bar_stays_at_monitor_edge_even_when_work_area_already_reserves_its_band() {
        let mut config = BarsConfig::parse(
            r#"{"top":{"enabled":true,"layout":"floating","height":32,"margin":4,"hide_when_maximized":true}}"#,
        )
        .unwrap();
        config.resolve(Vec::new);
        let tokens = Tokens::resolve(
            &config.top.look,
            &Default::default(),
            &glaze_bars::accent::read(),
        );
        // Two 2560x1440 monitors whose work area already excludes the 40 px top band.
        for x in [0, -2560] {
            let monitor = Monitor {
                device: format!("DISPLAY_{x}"),
                dpi: 96,
                primary: x == 0,
                rect: DesktopRect {
                    x,
                    y: 0,
                    width: 2560,
                    height: 1440,
                },
                work: DesktopRect {
                    x,
                    y: 40,
                    width: 2560,
                    height: 1400,
                },
            };
            let mut bar = Bar::new(BarKind::Top, config.clone(), monitor, tokens.clone(), false).unwrap();
            assert_eq!(bar.band, DesktopRect { x, y: 0, width: 2560, height: 40 });
            // Auto-hide (maximized) drops the reservation and falls back without SHAppBarMessage;
            // band must remain anchored to monitor.rect.y (0), never monitor.work.y (40).
            bar.maximized.active = true;
            bar.reserve();
            assert_eq!(bar.band, DesktopRect { x, y: 0, width: 2560, height: 40 });
            bar.frame.size = (2560, 40);
            assert_eq!(bar.origin(), (x, 0));
        }
    }

    #[test]
    fn always_hidden_dock_reveals_over_filled_windows_and_hides_one_second_after_leaving() {
        let config = BarsConfig::parse(r#"{"dock":{"enabled":true,"autohide":true,"hide_when_maximized":true}}"#).unwrap();
        let tokens = Tokens::resolve(&config.dock.look, &Default::default(), &glaze_bars::accent::read());
        // Native surfaces stay offscreen; no input or user windows are touched.
        let monitor = Monitor {
            device: "test".into(), dpi: 96, primary: true,
            rect: DesktopRect { x: -30000, y: -30000, width: 1280, height: 720 },
            work: DesktopRect { x: -30000, y: -29968, width: 1280, height: 688 },
        };
        let mut bar = Bar::new(BarKind::Dock, config, monitor, tokens, false).unwrap();
        let mut ui = Ui::new().unwrap();
        let model = super::super::tests::model();
        let mut images = Images::default();
        let now = Instant::now();
        bar.reserve();
        assert!(bar.reservation.is_none());
        assert!(bar.auto_hides());
        bar.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(!bar.surface.is_visible());
        assert!(bar.edge_surface.as_ref().unwrap().is_visible());
        bar.maximized.active = true;
        bar.reveal(now);
        bar.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(bar.surface.is_visible());
        bar.pointer = Some(Point::new(10.0, 10.0));
        bar.paint(&mut ui, &model, &mut images, now + Duration::from_secs(2), false).unwrap();
        assert!(bar.surface.is_visible());
        let leave = now + Duration::from_secs(2);
        bar.leave(leave);
        assert_eq!(bar.hide_deadline(), Some(leave + Duration::from_secs(1)));
        bar.paint(&mut ui, &model, &mut images, leave + Duration::from_millis(999), false).unwrap();
        assert!(bar.surface.is_visible());
        bar.paint(&mut ui, &model, &mut images, leave + Duration::from_secs(1), false).unwrap();
        assert!(!bar.surface.is_visible());
        assert!(bar.reservation.is_none());
        bar.maximized.active = false;
        bar.recover(bar.monitor.work, now);
        assert!(bar.auto_hides());
        assert!(bar.reservation.is_none());
        // A game starts in the one-second grace period. On returning, the
        // overdue hide must run immediately without having woken the loop.
        bar.reveal(leave);
        bar.leave(leave);
        bar.hidden = true;
        let later = leave + Duration::from_secs(2);
        bar.paint(&mut ui, &model, &mut images, later, false).unwrap();
        assert_eq!(bar.hide_deadline(), None);
        bar.hidden = false;
        assert!(bar.hide_deadline().is_some_and(|at| at <= later));
        bar.paint(&mut ui, &model, &mut images, later, false).unwrap();
        assert_eq!(bar.hide_deadline(), None);
        assert!(!bar.surface.is_visible());
        bar.maximized.observe(true, later);
        assert!(bar.maximized_deadline().is_some());
        bar.studio_only = true;
        assert_eq!(bar.maximized_deadline(), None);
    }

    /// A top bar on a display that isn't there: no input or user windows are touched.
    fn offscreen_top(json: &str) -> Bar {
        let config = BarsConfig::parse(json).unwrap();
        let tokens = Tokens::resolve(&config.top.look, &Default::default(), &crate::flyouts::look::fixed_system());
        let rect = DesktopRect { x: -30000, y: -30000, width: 1280, height: 720 };
        let monitor = Monitor { device: "test".into(), dpi: 96, primary: true, rect, work: rect };
        Bar::new(BarKind::Top, config, monitor, tokens, false).unwrap()
    }

    #[test]
    fn a_top_bar_can_hide_or_float_over_windows_without_taking_their_space() {
        let mut ui = Ui::new().unwrap();
        let (model, mut images, now) = (super::super::tests::model(), Images::default(), Instant::now());
        let mut hiding = offscreen_top(r#"{"top":{"autohide":true}}"#);
        hiding.reserve();
        assert!(hiding.auto_hides() && hiding.reservation.is_none());
        hiding.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(!hiding.surface.is_visible());
        assert!(hiding.edge_surface.as_ref().unwrap().is_visible());
        hiding.reveal(now);
        hiding.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(hiding.surface.is_visible());

        let mut over = offscreen_top(r#"{"top":{"reserve":false}}"#);
        over.reserve();
        assert!(!over.auto_hides() && over.reservation.is_none());
        over.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(over.surface.is_visible());
    }

    #[test]
    fn a_window_that_fills_the_display_changes_the_look_and_back() {
        let mut bar = offscreen_top("{}");
        let usual = bar.tokens.theme.color.label;
        let mut other = bar.tokens.clone();
        other.theme.color.label = glaze_ui::Rgba::new(1.0, 0.0, 0.0, 1.0);
        bar.set_filled_look(Some(other.clone()));
        let (now, later) = (Instant::now(), Duration::from_secs(1));
        bar.filled.observe(true, now);
        bar.tick_filled(now);
        assert_eq!(bar.tokens.theme.color.label, usual, "not at once: windows come and go");
        bar.tick_filled(now + later);
        assert_eq!(bar.tokens.theme.color.label, other.theme.color.label);
        bar.filled.observe(false, now + later);
        bar.tick_filled(now + later * 2);
        assert_eq!(bar.tokens.theme.color.label, usual);
    }

    #[test]
    fn a_fold_closes_a_while_after_the_pointer_left() {
        let mut ui = Ui::new().unwrap();
        let (model, mut images, now) = (super::super::tests::model(), Images::default(), Instant::now());
        let mut bar = offscreen_top(r#"{"top":{"left":["fold","app"]}}"#);
        bar.toggle_fold();
        bar.leave(now);
        bar.paint(&mut ui, &model, &mut images, now, false).unwrap();
        assert!(bar.tokens.unfolded);
        bar.enter(Point::new(4.0, 4.0));
        assert_eq!(bar.hide_deadline(), None, "it stays while it is used");
        bar.leave(now);
        bar.paint(&mut ui, &model, &mut images, now + FOLD_AFTER, false).unwrap();
        assert!(!bar.tokens.unfolded);
        assert_eq!(bar.hide_deadline(), None);
    }

    #[test]
    fn studio_preview_restores_auto_hide_and_keeps_reservations_untouched() {
        let config = BarsConfig::parse(r#"{"preset":"macos","dock":{"enabled":true,"autohide":true}}"#).unwrap();
        let tokens = Tokens::resolve(&config.dock.look, &Default::default(), &glaze_bars::accent::read());
        let monitor = Monitor {
            device: "test".into(), dpi: 96, primary: true,
            rect: DesktopRect { x: 0, y: 0, width: 1280, height: 720 },
            work: DesktopRect { x: 0, y: 32, width: 1280, height: 688 },
        };
        let mut bar = Bar::new(BarKind::Dock, config.clone(), monitor, tokens.clone(), false).unwrap();
        let original_band = bar.band;
        assert_eq!(bar.slide.value, 1.0);
        let preview = BarsConfig::parse(r#"{"preset":"windows11"}"#).unwrap();
        bar.studio_appearance(preview, tokens.clone(), true);
        assert_eq!(bar.slide.value, 0.0);
        bar.reserve();
        assert!(bar.reservation.is_none());
        assert!(bar.studio_reveal.is_some());
        bar.studio_appearance(config, tokens, false);
        assert_eq!(bar.band, original_band);
        assert_eq!(bar.slide.value, 1.0);
        assert!(bar.reservation.is_none());
    }
    impl Backdrop for Available {
        fn available(&self) -> bool {
            true
        }
        fn open(&self, _: HWND, _: Shape, _: f32, _: &GlassMaterial) -> bool {
            true
        }
        fn place(&self, _: HWND, _: Shape, _: f32) {}
        fn material(&self, _: HWND, _: &GlassMaterial) {}
        fn close(&self, _: HWND) {}
    }

    #[test]
    fn split_live_docks_give_every_group_glass_and_route_local_hits() {
        glaze_ui::glass::install(std::rc::Rc::new(Available));
        let mut ui = Ui::new().unwrap();
        let model = super::super::tests::model();
        let mut config = BarsConfig::parse(r#"{"preset":"macos","dock":{"enabled":true,
            "islands":true,"pinned":[],"look":{"background":{"type":"blur"}}}}"#).unwrap();
        config.resolve(Vec::new);
        let monitor = Monitor {
            device: "test".into(), dpi: 144, primary: true,
            rect: DesktopRect { x: -30000, y: -30000, width: 1920, height: 1080 },
            work: DesktopRect { x: -30000, y: -30000, width: 1920, height: 1080 },
        };
        let tokens = Tokens::resolve(&config.dock.look, &Default::default(), &glaze_bars::accent::read());
        for position in [DockPosition::Bottom, DockPosition::Left] {
            config.dock.position = position;
            let mut bar = Bar::new(BarKind::Dock, config.clone(), monitor.clone(), tokens.clone(), false).unwrap();
            bar.items = super::super::tests::apps();
            bar.paint(&mut ui, &model, &mut Images::default(), Instant::now(), false).unwrap();
            assert_eq!(bar.frame.shapes.len(), 3);
            assert_eq!(bar.islands.len(), 2);
            let mut ids = Vec::new();
            for surface in std::iter::once(&bar.surface).chain(&bar.islands) {
                assert!(surface.has_glass());
                for hit in &surface.shown().hits {
                    let at = bar.input_point(surface.id(), hit.rect.center());
                    assert_eq!(bar.frame.target(at).unwrap().0, hit.id);
                    ids.push(hit.id);
                }
            }
            ids.sort_unstable();
            assert_eq!(ids, vec![1, 2, 3, 4]);
            assert!(bar.plates().is_empty());
        }
    }

    #[test]
    fn islands_glide_to_make_room_for_the_live_pill() {
        let mut ui = Ui::new().unwrap();
        let mut model = super::super::tests::model();
        model.media = None;
        let mut config = BarsConfig::parse(r#"{"dock":{"design":"row","enabled":true,"look":{"style":"solid"}}}"#).unwrap();
        config.resolve(Vec::new);
        let rect = DesktopRect { x: -30000, y: -30000, width: 1920, height: 1080 };
        let monitor = Monitor { device: "test".into(), dpi: 96, primary: true, rect, work: rect };
        let tokens = Tokens::resolve(&config.dock.look, &Default::default(), &crate::flyouts::look::fixed_system());
        let mut bar = Bar::new(BarKind::Dock, config, monitor, tokens, true).unwrap();
        bar.items = super::super::tests::apps();
        let mut images = Images::default();
        let start = Instant::now();
        // Where every plate is, from the middle of the screen.
        let mut plates = |bar: &mut Bar, model: &Model, after: u64| {
            let moving = bar.paint(&mut ui, model, &mut images, start + Duration::from_millis(after), false).unwrap();
            let middle = bar.frame.size.0 as f32 / 2.0;
            let mut plates: Vec<_> = bar.frame.shapes.iter().map(|(r, _)| (r.left - middle, r.right - middle)).collect();
            plates.sort_by(|a, b| a.0.total_cmp(&b.0));
            (plates, moving)
        };
        let (before, _) = plates(&mut bar, &model, 0);
        model.media = Some(glaze_bars::media::MediaInfo { title: "A Quiet Place".into(), artist: "Hania Rani".into(), app: String::new(), playing: true });
        bar.dirty = true;
        let (first, moving) = plates(&mut bar, &model, 10);
        assert!(moving);
        assert_eq!(first.len(), before.len() + 1);
        assert!((first[0].0 - before[0].0).abs() < 2.0, "nothing jumps: {before:?} {first:?}");
        let new = first.iter().position(|p| p.1 - p.0 < 3.0).expect("the pill starts as nothing");
        let (half, _) = plates(&mut bar, &model, 80);
        assert!(half[new].1 - half[new].0 > 3.0);
        assert!(half.windows(2).all(|two| two[0].1 <= two[1].0 + 1.0), "and never over its neighbours: {half:?}");
        let (last, _) = plates(&mut bar, &model, 5000);
        assert!(last[0].0 < before[0].0 - 20.0, "the row grew to both sides");
        assert!(last.windows(2).all(|two| (two[1].0 - two[0].1 - 8.0).abs() <= 1.0), "even gaps: {last:?}");
        assert!(!plates(&mut bar, &model, 5010).1, "at rest nothing ticks");
        // A digit that changes moves nothing.
        bar.dirty = true;
        assert_eq!(plates(&mut bar, &model, 5020), (last, false));
        // Called from its middle, its ends come last.
        bar.called_at = Some(0.0);
        let (middle, half) = (bar.frame.size.0 as f32 / 2.0, Rect::new(0.0, 0.0, 10.0, 40.0));
        let lag = |bar: &Bar, x: f32| bar.lag(half.offset(x - 5.0, 0.0)).1;
        assert_eq!(lag(&bar, 0.0), 0, "at rest every island is in its place");
        bar.slide = Value::new(0.5);
        assert_eq!(lag(&bar, middle), 0);
        assert!(lag(&bar, middle / 2.0) > 0 && lag(&bar, 0.0) > lag(&bar, middle / 2.0));
    }

    #[test]
    fn a_click_between_dock_icons_or_against_the_screen_edge_still_reaches_an_icon() {
        let mut ui = Ui::new().unwrap();
        let (model, mut images) = (super::super::tests::model(), Images::default());
        let rect = DesktopRect { x: -30000, y: -30000, width: 1280, height: 720 };
        let monitor = Monitor { device: "test".into(), dpi: 120, primary: true, rect, work: rect };
        for position in [DockPosition::Bottom, DockPosition::Top, DockPosition::Left, DockPosition::Right] {
            for shadow in [false, true] {
                let mut config = BarsConfig::parse(r#"{"preset":"macos"}"#).unwrap();
                config.dock.position = position;
                let mut tokens = Tokens::resolve(&config.dock.look, &Default::default(), &crate::flyouts::look::fixed_system());
                if shadow {
                    (tokens.material, tokens.shadow, tokens.styles.outset) = (None, true, 12.0);
                }
                let mut bar = Bar::new(BarKind::Dock, config, monitor.clone(), tokens, false).unwrap();
                bar.items = super::super::tests::apps();
                bar.slide.target(0.0, false, Instant::now());
                bar.paint(&mut ui, &model, &mut images, Instant::now(), false).unwrap();
                let (first, second) = (bar.frame.list.hits[0].rect, bar.frame.list.hits[1].rect);
                let origin = bar.origin();
                // The pixel row or column at the screen's edge, in the dock's own coordinates.
                let (left, top) = ((rect.x - origin.0) as f32 + 0.5, (rect.y - origin.1) as f32 + 0.5);
                let (right, bottom) = (left + rect.width as f32 - 1.0, top + rect.height as f32 - 1.0);
                let middle = first.center();
                let (gap, edge) = match position {
                    DockPosition::Bottom => (Point::new(first.right + 1.0, middle.y), Point::new(middle.x, bottom)),
                    DockPosition::Top => (Point::new(first.right + 1.0, middle.y), Point::new(middle.x, top)),
                    DockPosition::Left => (Point::new(middle.x, first.bottom + 1.0), Point::new(left, middle.y)),
                    DockPosition::Right => (Point::new(middle.x, first.bottom + 1.0), Point::new(right, middle.y)),
                };
                assert!(bar.frame.list.hit_at(gap).is_none() && !second.contains(gap), "{position:?}: not between icons");
                assert_eq!(bar.frame.target(gap).map(|t| t.0), Some(1), "{position:?}: the gap");
                assert_eq!(bar.frame.target(edge).map(|t| t.0), Some(1), "{position:?}, shadow {shadow}: the screen edge");
                // A pixel with no alpha would hand the click to the window behind.
                assert!(
                    bar.frame.list.ops.iter().any(|op| matches!(op, glaze_ui::Op::Fill { rect, color, .. } if color.a > 0.0 && rect.contains(edge))),
                    "{position:?}, shadow {shadow}: the window is see-through at the edge"
                );
                assert!(edge.x < bar.frame.size.0 as f32 && edge.y < bar.frame.size.1 as f32 && edge.x >= 0.0 && edge.y >= 0.0);
            }
        }
    }

    #[test]
    fn only_the_covered_island_loses_its_plate_and_uncover_restores_it() {
        glaze_ui::glass::install(std::rc::Rc::new(Available));
        let config = BarsConfig::default();
        let tokens = Tokens::resolve(
            &config.top.look,
            &Default::default(),
            &glaze_bars::accent::read(),
        );
        let monitor = Monitor {
            device: "test".into(),
            rect: DesktopRect {
                x: -1280,
                y: 0,
                width: 1280,
                height: 720,
            },
            work: DesktopRect {
                x: -1280,
                y: 32,
                width: 1280,
                height: 688,
            },
            dpi: 96,
            primary: true,
        };
        let mut bar = Bar::new(BarKind::Top, config, monitor, tokens, false).unwrap();
        bar.frame.size = (1280, 32);
        bar.frame.shapes = [0.0, 500.0, 1000.0]
            .map(|x| (Rect::new(x, 0.0, 100.0, 32.0), 10.0))
            .to_vec();
        for _ in 0..2 {
            bar.islands.push(
                Surface::new_deferred_accessibility(Kind::Bar, "Test island", Role::Toolbar)
                    .unwrap(),
            );
        }
        assert_eq!(bar.plates().len(), 3);
        bar.windows(&[Rect::new(-760.0, 0.0, 40.0, 200.0)]);
        let plates = bar.plates();
        assert_eq!(plates.len(), 2);
        assert_eq!(plates[0].rect.left, 0.0);
        assert_eq!(plates[1].rect.left, 1000.0);
        bar.windows(&[]);
        assert_eq!(bar.plates().len(), 3);
        bar.kind = BarKind::Dock;
        bar.islands.clear();
        let plates = bar.plates();
        assert_eq!(plates.len(), 3);
        assert_ne!(plates[0].id, plates[1].id);
        assert_ne!(plates[1].id, plates[2].id);
    }

    #[test]
    fn switching_design_resizes_in_place_and_reduced_motion_settles_immediately() {
        let mut config = BarsConfig::parse(r#"{"preset":"graphite","performance":"off","dock":{"enabled":true}}"#).unwrap();
        config.resolve(Vec::new);
        let mut next = BarsConfig::parse(r#"{"preset":"paper","performance":"off","dock":{"enabled":true}}"#).unwrap();
        next.resolve(Vec::new);
        let monitor = Monitor {
            device: "test".into(), dpi: 96, primary: true,
            rect: DesktopRect { x: -30000, y: -30000, width: 1280, height: 720 },
            work: DesktopRect { x: -30000, y: -30000, width: 1280, height: 720 },
        };
        let kind = BarKind::Dock;
        assert!(Bar::geometry(kind, &config, &monitor) == Bar::geometry(kind, &next, &monitor));
        let system = crate::flyouts::look::fixed_system();
        let tokens = |c: &BarsConfig| Tokens::resolve(&c.dock.look, &Default::default(), &system);
        let mut bar = Bar::new(kind, config.clone(), monitor, tokens(&config), true).unwrap();
        bar.items = super::super::tests::apps();
        let mut ui = Ui::new().unwrap();
        let model = super::super::tests::model();
        let mut images = Images::default();
        bar.paint(&mut ui, &model, &mut images, Instant::now(), false).unwrap();
        assert!(bar.band_changed(&next));
        bar.restyle(next.clone(), tokens(&next), true);
        assert!(bar.switch.is_some());
        bar.restyle(config.clone(), tokens(&config), false);
        assert!(bar.switch.is_none());
        assert!(!bar.animate);
    }

    #[test]
    fn press_and_release_on_hovered_item_keeps_hover_monotonic_without_dip() {
        let mut config = BarsConfig::parse(
            r#"{"dock":{"enabled":true,"animation":{"hover":{"curve":"linear","duration":120},"press":{"curve":"linear","duration":90}}}}"#,
        )
        .unwrap();
        config.resolve(Vec::new);
        let tokens = Tokens::resolve(
            &config.dock.look,
            &Default::default(),
            &glaze_bars::accent::read(),
        );
        let monitor = Monitor {
            device: "test".into(),
            dpi: 96,
            primary: true,
            rect: DesktopRect {
                x: -30000,
                y: -30000,
                width: 1280,
                height: 720,
            },
            work: DesktopRect {
                x: -30000,
                y: -29968,
                width: 1280,
                height: 688,
            },
        };
        let mut bar = Bar::new(BarKind::Dock, config, monitor, tokens, true).unwrap();
        let t0 = Instant::now();
        // Settle hover to 1.0 on item 1.
        bar.hover = Some(1);
        let mut moving = false;
        bar.step_interactions(t0, &mut moving);
        let t1 = t0 + Duration::from_millis(120);
        bar.step_interactions(t1, &mut moving);
        assert_eq!(bar.tokens.interaction.get(&1), Some(&(1.0, 0.0)));

        // Press item 1: hover stays 1.0 while press ramps smoothly to 1.0.
        bar.pressed = Some(1);
        bar.step_interactions(t1, &mut moving);
        let t2 = t1 + Duration::from_millis(90);
        bar.step_interactions(t2, &mut moving);
        assert_eq!(bar.tokens.interaction.get(&1), Some(&(1.0, 1.0)));

        // Release while still hovering: hover never drops below 1.0 while press eases back to 0.0.
        bar.pressed = None;
        bar.step_interactions(t2, &mut moving);
        let t3 = t2 + Duration::from_millis(45);
        bar.step_interactions(t3, &mut moving);
        let (h, p) = bar.tokens.interaction[&1];
        assert_eq!(h, 1.0, "hover must not dip while releasing a hovered item");
        assert!((p - 0.5).abs() < 0.02, "press should be halfway back: {p}");
        let t4 = t2 + Duration::from_millis(90);
        bar.step_interactions(t4, &mut moving);
        assert_eq!(bar.tokens.interaction.get(&1), Some(&(1.0, 0.0)));
    }

    /// Slides a dock on the real display and says how evenly: how long a frame takes to make, and
    /// how many refreshes of the display showed no new position. No input, no focus.
    #[test]
    #[ignore = "shows a dock on the display for a few seconds"]
    fn live_slide() {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
        use windows::Win32::System::Performance::QueryPerformanceCounter;
        use windows::Win32::System::Threading::WaitForSingleObject;
        crate::overlay_client::install();
        let mut config = BarsConfig::parse(r#"{"preset":"macos","look":{"style":"liquid","scheme":"dark"},"dock":{"enabled":true}}"#).unwrap();
        config.resolve(Vec::new);
        let tokens = Tokens::resolve(&config.dock.look, &Default::default(), &glaze_bars::accent::read());
        let monitor = glaze_desktop::monitor_infos().into_iter().find(|m| m.primary).unwrap();
        let mut ui = Ui::new().unwrap();
        let (model, mut images) = (super::super::tests::model(), Images::default());
        let mut bar = Bar::new(BarKind::Dock, config, monitor, tokens, true).unwrap();
        bar.items = super::super::tests::apps();
        let mut ticker = glaze_ui::Ticker::new().unwrap();
        for round in 0..6 {
            let long_ago = Instant::now() - Duration::from_secs(1);
            bar.maximized.observe(round % 2 == 0, long_ago);
            bar.tick_maximized(Instant::now()).unwrap();
            let (mut made, mut refreshes, mut first) = (Vec::new(), Vec::new(), None);
            loop {
                let start = Instant::now();
                let moving = bar.paint(&mut ui, &model, &mut images, start, false).unwrap();
                made.push(start.elapsed().as_secs_f32() * 1000.0);
                let mut timing = DWM_TIMING_INFO { cbSize: size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
                let mut now = 0i64;
                // SAFETY: queries into locals, and a bounded wait for our own timer.
                unsafe {
                    DwmGetCompositionTimingInfo(HWND::default(), &mut timing).unwrap();
                    QueryPerformanceCounter(&mut now).unwrap();
                    let (vblank, period) = (timing.qpcVBlank as i64, timing.qpcRefreshPeriod as i64);
                    refreshes.push((now - *first.get_or_insert(vblank)).div_euclid(period));
                    if !bar.slide.moving() {
                        break;
                    }
                    ticker.schedule(moving);
                    WaitForSingleObject(ticker.handle(), 100);
                }
            }
            let shown = refreshes.last().unwrap() - refreshes[0] + 1;
            let mut distinct = refreshes.clone();
            distinct.dedup();
            made.sort_by(f32::total_cmp);
            println!("{} frames over {shown} refreshes, {} without a new position, {} twice in one; making one took {:.2} ms, at most {:.2} ms",
                refreshes.len(), shown as usize - distinct.len(), refreshes.len() - distinct.len(), made[made.len() / 2], made[made.len() - 1]);
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
