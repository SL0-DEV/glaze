//! One native bar and its reservation, with a cropped software surface and shell-owned motion.
use super::{
    look::Tokens,
    motion::{self, Value},
    services::Model,
    view::{self, Frame, Images},
};
use crate::glass::Plate;
use anyhow::Result;
use glaze_bars::{
    BarsConfig,
    actions::{BarKind, bar_topics},
    appbar::{self, Edge},
    apps::Item,
    config::{DockHide, DockPosition, DockStyle, TopPosition},
    events::Reservation,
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

pub struct Bar {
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
    pub pointer: Option<Point>,
    pub reservation: Option<Reservation>,
    pub band: DesktopRect,
    pub edge_surface: Option<Surface>,
    slide: Value,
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
    /// Explorer has accepted this bar's current work-area reservation.
    pub reserved: bool,
    magnify_animate: bool,
    magnify_settings: motion::Settings,
    bounce_settings: motion::Settings,
    attention_settings: motion::Settings,
    hover_settings: motion::Settings,
    press_settings: motion::Settings,
    interactions: HashMap<u32, (Value, Value)>,
    animations: HashMap<String, (Instant, bool)>,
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
        let autohide = kind == BarKind::Dock && config.dock.hide_mode() == DockHide::Always;
        let reservation = None;
        let edge_surface = autohide
            .then(|| Surface::new_deferred_accessibility(Kind::Bar, "Reveal dock", Role::Toolbar))
            .transpose()?;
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
            pointer: None,
            reservation,
            band,
            edge_surface,
            slide,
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
            reserved: autohide,
            magnify_animate: magnify_settings.enabled,
            magnify_settings,
            bounce_settings,
            attention_settings,
            hover_settings,
            press_settings,
            interactions: HashMap::new(),
            animations: HashMap::new(),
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
        self.surface.hwnd() == hwnd
            || self.islands.iter().any(|s| s.hwnd() == hwnd)
            || self.edge_surface.as_ref().is_some_and(|s| s.hwnd() == hwnd)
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
        if self.windows != windows {
            self.windows = windows.to_vec();
            self.presentation_dirty = true;
        }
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

    /// What decides this bar's window and work-area reservation: its monitor, edge, band and
    /// auto-hide. A config change that keeps it updates the bar in place ([`Bar::restyle`]);
    /// only a change of it builds a new bar and reserves again.
    pub fn geometry(
        kind: BarKind,
        config: &BarsConfig,
        monitor: &Monitor,
    ) -> impl PartialEq + use<> {
        let band = if kind == BarKind::Top {
            config.top.band()
        } else {
            config.dock.band()
        };
        (
            kind,
            monitor.device.clone(),
            monitor.rect,
            monitor.dpi,
            edge(kind, config),
            band,
            kind == BarKind::Dock && config.dock.autohide,
        )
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
        self.config = config;
        self.tokens = tokens;
        self.dirty = true;
        self.presentation_dirty = true;
    }
    pub fn horizontal(&self) -> bool {
        matches!(edge(self.kind, &self.config), Edge::Top | Edge::Bottom)
    }

    /// Repaint transient geometry without changing the appbar reservation or saved config.
    pub(super) fn durable_config(&self) -> &BarsConfig { self.studio_base.as_ref().unwrap_or(&self.config) }

    pub(super) fn studio_appearance(&mut self, config: BarsConfig, tokens: Tokens, transient: bool) {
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
        self.tokens = tokens;
        self.dirty = true;
        self.presentation_dirty = true;
        self.zoom_due = true;
    }
    pub fn shows_content(&self) -> bool {
        !self.hidden && self.enabled() && self.slide.value < 0.999
    }
    // Only arm deadlines their consumers can service. An expired deadline
    // that paint skips during a game otherwise turns the next wait into a poll.
    pub fn hide_deadline(&self) -> Option<Instant> {
        self.hide_at.filter(|_| !self.hidden && self.enabled())
    }
    pub fn maximized_deadline(&self) -> Option<Instant> {
        self.maximized.deadline().filter(|_| !self.studio_only && self.studio_base.is_none())
    }
    fn enabled(&self) -> bool {
        self.studio_base.is_none() && !self.studio_only
            || if self.kind == BarKind::Top { self.config.top.enabled } else { self.config.dock.enabled }
    }
    pub fn topics(&self) -> std::collections::BTreeSet<glaze_bars::actions::Topic> {
        let mut topics = bar_topics(self.kind, &self.config);
        topics.extend(
            super::visible_modules(self.kind, &self.config)
                .filter_map(glaze_bars::actions::module_topic),
        );
        topics
    }
    pub fn hide_when_maximized(&self) -> bool {
        match self.kind {
            BarKind::Top => self.config.top.hide_when_maximized,
            BarKind::Dock => self.config.dock.hide_mode() == DockHide::WhenFilled,
        }
    }
    fn auto_hides(&self) -> bool {
        (self.kind == BarKind::Dock && self.config.dock.hide_mode() == DockHide::Always)
            || self.maximized.active
    }
    /// A visibility transition changes only this reservation. Explorer resizes maximized apps;
    /// restored windows keep their positions (no global work-area setter or window enumeration).
    pub fn tick_maximized(&mut self, now: Instant) -> Result<()> {
        if self.studio_only || self.studio_base.is_some() { return Ok(()); }
        if let Some(hidden) = self.maximized.take_due(now) {
            if hidden && self.edge_surface.is_none() {
                self.edge_surface = Some(Surface::new_deferred_accessibility(
                    Kind::Bar,
                    "Reveal dock",
                    Role::Toolbar,
                )?);
            }
            if hidden {
                self.reservation = None;
            }
            self.reserve();
            self.hide_at = None;
            self.slide
                .target(if self.auto_hides() { 1.0 } else { 0.0 }, self.animate, now);
            self.dirty = true;
        }
        Ok(())
    }
    pub fn reserve(&mut self) {
        if self.studio_only || self.studio_base.is_some() { return; }
        if self.auto_hides() {
            self.reservation = None;
        }
        if self.reservation.is_none() && !self.auto_hides() {
            self.reservation = Reservation::new(edge(self.kind, &self.config))
                .inspect_err(|e| log::error!("app-bar reservation: {e:#}"))
                .ok();
        }
        let thickness = ((if self.kind == BarKind::Top {
            self.config.top.band()
        } else {
            self.config.dock.band()
        }) as f32
            * self.scale())
        .round() as i32;
        let old_band = self.band;
        let granted = self
            .reservation
            .as_mut()
            .and_then(|r| r.try_reserve(self.monitor.rect, thickness));
        self.reserved = granted.is_some() || self.auto_hides();
        self.band = appbar::resolve_band(
            self.monitor.rect,
            edge(self.kind, &self.config),
            thickness,
            granted,
        );
        if self.band != old_band {
            self.dirty = true;
        }
    }
    pub fn next_repair(&self) -> Option<Instant> {
        if self.studio_only || self.studio_base.is_some() || self.auto_hides() {
            return None;
        }
        self.reservation.as_ref().and_then(Reservation::next_repair)
    }
    pub fn reveal(&mut self, now: Instant) {
        // An always-on-top app may have entered the band after our windows were shown.
        if self.hide_at.is_none() {
            for surface in std::iter::once(&self.surface).chain(&self.islands) {
                raise(surface.hwnd());
            }
        }
        self.slide.target(0.0, self.animate, now);
        self.hide_at = Some(now + Duration::from_secs(1));
        self.dirty = true;
    }

    /// Reconcile only cheap native facts; healthy bars allocate and repaint nothing here.
    pub fn recover(&mut self, work: DesktopRect, now: Instant) {
        if self.studio_only || self.studio_base.is_some() {
            return;
        }
        if let Some(r) = &mut self.reservation {
            r.observe_work(work);
        }
        if !self.reserved
            || self
                .reservation
                .as_ref()
                .is_some_and(|r| r.repair_due(work, now))
        {
            self.reserve();
        }
        if self.auto_hides() && self.edge_surface.is_none() {
            self.edge_surface = Surface::new_deferred_accessibility(
                Kind::Bar, "Reveal dock", Role::Toolbar,
            )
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
            self.hover = None;
            self.focus = None;
            self.clear_press();
            if self.pointer.is_some() && self.kind == BarKind::Dock {
                self.zoom_due = true;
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

    pub fn animate_item(&mut self, key: String, launch: bool, now: Instant) {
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
            for island in &self.islands {
                island.hide();
            }
            if let Some(edge) = &self.edge_surface {
                edge.hide();
            }
            return Ok(false);
        }
        let first_paint = self.redraws == 0;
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
        let previous_slide = self.slide.value;
        let mut moving = self.slide.step(now);
        let zoom_changed = self.step_zoom(now, self.dirty, &mut moving);
        let interaction_changed = self.step_interactions(now, &mut moving);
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
        let hops: Vec<_> = self
            .items
            .iter()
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
        let rebuilt = self.dirty || zoom_changed || interaction_changed || had_animation;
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
            let frame = if self.kind == BarKind::Top {
                view::top(
                    self.band.width as u32,
                    &self.config,
                    model,
                    &self.tokens,
                    scale,
                    ui,
                    images,
                    Some(&hot),
                )
            } else {
                view::dock_with_drag(
                    &self.config,
                    model,
                    &self.items,
                    &self.tokens,
                    scale,
                    (self.band.width as u32, self.band.height as u32),
                    &self.zoom,
                    &hops,
                    ui,
                    images,
                    Some(&hot),
                    self.dock_drag.as_ref(),
                )
            };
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
                let hit = self.frame.list.hit_at(at).map(|h| h.id);
                if hit != self.hover {
                    self.hover = hit;
                    moving = true;
                }
            }
            self.focus = self
                .focus
                .filter(|id| self.frame.list.hits.iter().any(|h| h.id == *id));
            // The view drew the kit's focus ring for it (keyboard focus only).
            self.frame.list.focus = self.focus;
            self.dirty = false;
        }
        let built = timing.elapsed();
        if rebuilt || previous_slide != self.slide.value || self.presentation_dirty {
            self.present(ui)?;
            self.presentation_dirty = false;
        }
        if rebuilt && self.kind == BarKind::Dock {
            dock_timing(built, timing.elapsed() - built);
        }
        if self.slide.value >= 0.999 && self.auto_hides() {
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

    /// One HWND per island; dock keeps its envelope so magnified icons stay clickable.
    fn present(&mut self, ui: &mut Ui) -> Result<()> {
        let count = if self.kind == BarKind::Top {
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
            } else {
                Rect::new(0.0, 0.0, self.frame.size.0 as f32, self.frame.size.1 as f32)
            };
            let (mut list, offset, size) = if self.kind == BarKind::Top {
                self.frame.crop(crop)
            } else {
                (self.dock_list(ui), Point::default(), self.frame.size)
            };
            let full = if self.kind == BarKind::Top {
                body.offset(-offset.x, -offset.y)
            } else {
                Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32)
            };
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
            let glass = self
                .material()
                .filter(|_| glaze_ui::glass::synchronous() || self.covered(body))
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
                self.frame
                    .list
                    .hits
                    .iter()
                    .filter(|h| {
                        self.frame
                            .targets
                            .get(h.id as usize - 1)
                            .is_some_and(view::claims_foreground)
                    })
                    .map(|h| transform.rect(h.rect.offset(-offset.x, -offset.y)))
                    .collect(),
            );
            let alpha = if self.presentation == Reveal::Fade {
                ((1.0 - self.slide.value).clamp(0.0, 1.0) * 255.0).round() as u8
            } else {
                255
            };
            if surface.present_sparse(
                ui,
                (origin.0 + offset.x as i32, origin.1 + offset.y as i32),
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
            surface.set_alpha(alpha)?;
            // After the move: the surface opens or places its glass at the origin it has now.
            // Before it, glass opened at the previous frame's origin, ~a magnified dock's headroom
            // too high, and the engine's asynchronous open could miss the correcting place.
            surface.set_glass_style(self.tokens.glass_style);
            surface.set_glass(glass.filter(|_| visible));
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

    pub fn origin(&self) -> (i32, i32) {
        let (w, h) = (self.frame.size.0 as i32, self.frame.size.1 as i32);
        let e = edge(self.kind, &self.config);
        let margin = if self.kind == BarKind::Dock {
            (self.config.dock.margin.unwrap_or(6.0) as f32 * self.scale()).round() as i32
        } else {
            0
        };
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
        let slide = if self.presentation == Reveal::Slide {
            self.slide.value
        } else {
            0.0
        };
        match e {
            Edge::Top => y -= ((h + margin) as f32 * slide).round() as i32,
            Edge::Bottom => y += ((h + margin) as f32 * slide).round() as i32,
            Edge::Left => x -= ((w + margin) as f32 * slide).round() as i32,
            Edge::Right => x += ((w + margin) as f32 * slide).round() as i32,
        }
        (x, y)
    }

    /// Popup geometry from the last presented pixels/hits, including magnification and reveal.
    pub fn menu_attachment(&self,point:(i32,i32))->Option<(glaze_ui::menu::Attachment,Option<u32>)> {
        self.menu_attachment_for(None,Some(point))
    }

    pub fn menu_attachment_for(&self,hit:Option<u32>,point:Option<(i32,i32)>)->Option<(glaze_ui::menu::Attachment,Option<u32>)> {
        use glaze_ui::menu::{Attachment,Side};
        let mut bounds:Option<Rect>=None;
        let mut item=None;let mut selected=hit;
        for (index,surface) in std::iter::once(&self.surface).chain(&self.islands).enumerate() {
            if !surface.is_visible(){continue;}
            let origin=surface.origin();
            let screen=|r:Rect|r.offset(origin.0 as f32,origin.1 as f32);
            let body=if self.kind==BarKind::Dock {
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
        if let Some(p)=point && !bar.contains(Point::new(p.0 as f32,p.1 as f32)){return None;}
        let item=item.unwrap_or_else(||point.map_or(bar,|p|Rect::new(p.0 as f32,p.1 as f32,1.0,1.0)));
        let side=match edge(self.kind,&self.config){Edge::Bottom=>Side::Above,Edge::Top=>Side::Below,Edge::Left=>Side::Right,Edge::Right=>Side::Left};
        Some((Attachment{item,bar,side,gap:(6.0*self.scale()).round() as i32},selected))
    }

    pub fn plates(&self) -> Vec<Plate> {
        if !self.shows_content() {
            return vec![];
        }
        let Some(material) = self.material() else {
            return vec![];
        };
        let (x, y) = self.origin();
        self.frame
            .shapes
            .iter()
            .enumerate()
            .filter(|(_, (rect, _))| !glaze_ui::glass::synchronous() && (!self.covered(*rect) || !glaze_ui::glass::available()))
            .map(|(i, (rect, radius))| {
                let window = if self.kind == BarKind::Top { i } else { 0 };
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
                    id: if self.kind == BarKind::Top && i > 0 {
                        self.islands[i - 1].hwnd().0 as u64
                    } else {
                        (self.surface.hwnd().0 as u64).wrapping_add((i as u64) << 32)
                    },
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
}
