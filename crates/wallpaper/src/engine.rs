//! The frame loop policy: when to draw, when to sleep, when to reload.
//!
//! The engine never animates a frame nobody can see: covered screens are skipped except for
//! one offscreen refresh on a source/settings change or Studio request. Static sources draw
//! once, animated ones are paced by their own fps cap, and the clock that
//! drives animation stops while everything is hidden. Once every screen has
//! been covered (or held for a game) for [`RELEASE_AFTER`], it also lets go of what drawing holds
//! (swapchains, kept frames, pyramids, the source; see [`Engine::release`]).

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_config::{Config, EngineConfig, RenderSettings};
use glaze_desktop::{
    DesktopHost, EXIT_RESTART, Rect, WindowEvents, covered_monitors, fullscreen_app_in_front,
    monitors, startup,
};
use glaze_theme::LoadedTheme;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use crate::backdrop::{Backdrop, Draw};
use crate::glass_pass::GlassPass;
use crate::gpu::{DeviceSlot, Gpu, KeptFrame, Opening, Screen};
use crate::hold::{Fact, HoldReasons, Holds, Reason, StatusFlags, WallpaperStatus};
use crate::palette;
use crate::snapshot::{Snapshot, Target};
use crate::sources::{self, Frame, Redraw, Source, Visibility};
use crate::window::Window;

/// Coalesces the burst of file events an editor save produces.
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(80);
/// Coalesces window-move storms before re-checking what is covered.
const COVER_DEBOUNCE: Duration = Duration::from_millis(100);
/// How long every screen must have been covered before the engine lets go of what it draws with
/// (`Engine::release`). An alt-tab or a window restored sooner keeps everything: no thrash.
const RELEASE_AFTER: Duration = Duration::from_secs(10);
/// Slack on the longest clock step between ticks, so a stall (or system
/// sleep) never jumps the clock ahead. The step may also cover the sleep the
/// engine itself planned (see `Engine::step_limit`), or a source scheduled
/// with `Redraw::At` would wake with the clock barely moved.
const MAX_STEP: Duration = Duration::from_millis(100);
/// How soon a frame whose swapchain image could not be acquired is tried again. The wait doubles
/// per miss up to [`RETRY_MAX`] and starts over once a frame is presented.
const RETRY_FIRST: Duration = Duration::from_millis(30);
const RETRY_MAX: Duration = Duration::from_secs(1);

pub enum Flow {
    /// Sleep until this deadline (or the next message, if `None`).
    Wait(Option<Instant>),
    Exit(u8),
}

pub struct Engine {
    theme: LoadedTheme,
    gpu: DeviceSlot<Gpu>,
    recovering_gpu: Option<(glaze_config::GpuPreference, wgpu::TextureFormat)>,
    source: Box<dyn Source>,
    /// Per screen: what `source` was last told via `Source::set_visible`.
    shown: Vec<Visibility>,
    screens: Vec<Screen>,
    /// Desktop host for z-order verification in desktop mode; `None` in dev mode.
    host: Option<DesktopHost>,
    /// Monitor rects for desktop mode; `None` in dev (windowed) mode.
    monitors: Option<Vec<Rect>>,
    /// True while `monitors()` temporarily returns empty during a display topology switch.
    display_unavailable: bool,
    /// Animation clock: advances only while some screen is visible.
    clock: Duration,
    last_tick: Option<Instant>,
    /// Longest clock step the next tick may take: the planned sleep plus `MAX_STEP`.
    step_limit: Duration,
    next_frame: Instant,
    frame: u32,
    reload_at: Option<Instant>,
    recheck_at: Option<Instant>,
    /// Pauses every screen regardless of coverage. Derived from `holds`.
    held: bool,
    /// Settings and system conditions that can hold the wallpaper.
    holds: Holds,
    /// The reasons behind the current `held`, for logging changes.
    reasons: HoldReasons,
    /// The loaded theme's palette has not been written yet (once per load).
    palette_due: bool,
    /// Publishes each screen's blurred frame for the bars (see `backdrop`).
    backdrop: Backdrop,
    /// Sets a still of the theme as the Windows wallpaper (desktop mode, `static_snapshot`).
    snapshot: Snapshot,
    /// Liquid glass under the widgets' (and bars') plates, when they ask for it.
    glass: GlassPass,
    /// Studio's preview requests (D3): idle unless Studio asks.
    preview: crate::preview::Preview,
    timing: Option<crate::timing::Timing>,
    renderer_config: EngineConfig,
    render_settings: RenderSettings,
    restart_due: bool,
    /// Since every screen was covered or a game held the wallpaper (desktop mode).
    covered_since: Option<Instant>,
    /// The drawing is released ([`release`](Self::release)): our windows are hidden.
    released: bool,
    /// Game hold reveals the installed theme still immediately, before the drawing is released.
    /// Cleared only after a fresh frame is presented, so a short hold never exposes a stale frame.
    game_still: bool,
    /// ... and so is the source, which [`resume`](Self::resume) loads again.
    source_released: bool,
    /// A change owes covered screens one offscreen frame, without starting their clock.
    refresh_due: bool,
    /// When the last resume began, until its first frame is presented (logged).
    resuming: Option<Instant>,
    /// Core's game signal, followed while `engine.during_games` is `pause` (desktop mode).
    game: crate::game::GameSignal,
    test_game_hold: bool,
    /// A screen in view is owed a frame its swapchain did not give: when to try again. A still
    /// wallpaper or a hold has no frame timer that would.
    retry: Option<Instant>,
    /// The wait after the next miss.
    retry_wait: Duration,
}

impl Engine {
    /// Takes the device `gpu` is opening (see [`Opening`]) and shows `theme` in `windows`.
    pub fn new(
        theme: LoadedTheme,
        gpu: Opening,
        windows: Vec<Window>,
        host: Option<DesktopHost>,
        monitors: Option<Vec<Rect>>,
        renderer_config: EngineConfig,
    ) -> Result<Self> {
        let (gpu, surfaces) = Gpu::new(gpu, &windows)?;
        startup::ready("wallpaper", "device_ms");
        let mut screens: Vec<Screen> = surfaces
            .into_iter()
            .zip(windows)
            .map(|(surface, window)| Screen::new(&gpu, surface, window))
            .collect::<Result<_>>()?;
        // Only what can be seen is drawn, from the first frame on: a screen a window already
        // covers starts paused, and makes its swapchain (the costliest part of a first frame,
        // 50-150 ms here) only once it's uncovered.
        if let Some(known) = &monitors {
            for (screen, covered) in screens.iter_mut().zip(covered_monitors(known)) {
                if covered {
                    let (w, h) = screen.size();
                    log::info!("pausing {w}x{h} screen");
                    screen.paused = true;
                }
            }
        }
        let hwnds: Vec<HWND> = screens.iter().map(|s| s.window.0).collect();
        let (source, loaded) = load_or_broken(&gpu, &theme, &hwnds);
        startup::ready("wallpaper", "source_ms");
        let mut snapshot = Snapshot::new();
        snapshot.theme_loaded(loaded);
        let backdrop = Backdrop::new(monitors.as_deref(), |i| source.native(i));
        let glass = GlassPass::new(monitors.as_deref())?;
        let timing = crate::timing::Timing::new(&gpu)?;
        let id = theme
            .dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let render_settings = renderer_config.resolve(id, theme.theme.engine);
        Ok(Self {
            theme,
            gpu: gpu.into(),
            recovering_gpu: None,
            source,
            shown: vec![Visibility::Live; screens.len()],
            screens,
            host,
            monitors,
            display_unavailable: false,
            clock: Duration::ZERO,
            last_tick: None,
            step_limit: MAX_STEP,
            next_frame: Instant::now(),
            frame: 0,
            reload_at: None,
            recheck_at: None,
            held: false,
            holds: Holds::default(),
            reasons: HoldReasons::default(),
            palette_due: true,
            backdrop,
            snapshot,
            glass,
            preview: crate::preview::Preview::new(),
            timing,
            renderer_config,
            render_settings,
            restart_due: false,
            covered_since: None,
            released: false,
            game_still: false,
            source_released: false,
            refresh_due: true,
            resuming: None,
            game: crate::game::GameSignal::default(),
            test_game_hold: std::env::var_os("GLAZE_TEST_GAME_HOLD").is_some(),
            retry: None,
            retry_wait: RETRY_FIRST,
        })
    }

    /// The device the glass overlays draw with: the engine's own (plan Rule 1).
    pub fn overlay_gpu(&self) -> crate::overlay::Gpu {
        let gpu = &self.gpu;
        let (adapter, device, queue) = (gpu.adapter.clone(), gpu.device.clone(), gpu.queue.clone());
        crate::overlay::Gpu {
            adapter,
            device,
            queue,
        }
    }

    /// Replace a removed shared device without restarting the shell or losing its overlays.
    /// Rest/hold state stays intact: only visible screens recreate drawing resources.
    pub fn recover_gpu(&mut self) -> Result<()> {
        let (preference, format) = *self
            .recovering_gpu
            .get_or_insert_with(|| (self.gpu.preference, self.gpu.format));
        self.source = Box::new(sources::Released);
        for screen in &mut self.screens {
            screen.release();
            screen.dirty = true;
        }
        self.glass = GlassPass::new(self.monitors.as_deref())?;
        self.backdrop.release();
        self.timing = None;
        self.gpu.clear();
        self.gpu.replace(Gpu::reopen(preference, format)?);
        self.recovering_gpu = None;
        self.timing = crate::timing::Timing::new(&self.gpu)?;
        self.source_released = true;
        if !self.released {
            let hwnds: Vec<_> = self.screens.iter().map(|s| s.window.0).collect();
            self.source = load_or_broken(&self.gpu, &self.theme, &hwnds).0;
            self.source_released = false;
            self.shown.fill(Visibility::Live);
            self.sync_visibility();
            if !self.game_still {
                self.show_screens();
            }
        }
        self.retry = None;
        self.retry_wait = RETRY_FIRST;
        self.next_frame = Instant::now();
        self.recheck_at = Some(Instant::now());
        self.refresh_due = true;
        self.last_tick = None;
        log::info!(
            "GPU: shared device recovered (drawing released: {})",
            self.released
        );
        Ok(())
    }

    /// Authoritative playback status for Studio's shared-memory status channel.
    pub fn status(&self, gpu_lost: bool, desktop_lost: bool) -> WallpaperStatus {
        let visible = self.screens.iter().filter(|s| !s.paused).count();
        compute_status(
            self.reasons,
            self.screens.len(),
            visible,
            self.released,
            gpu_lost,
            desktop_lost,
            self.display_unavailable,
        )
    }

    /// Windows broadcast `WM_DISPLAYCHANGE`: re-verify monitor topology, coverage and z-order.
    pub fn on_display_change(&mut self) {
        self.recheck_at = Some(Instant::now() + COVER_DEBOUNCE);
        self.mark_dirty();
    }

    /// Shows every screen window and repairs raised-desktop z-order if Explorer moved it.
    fn show_screens(&self) {
        for screen in &self.screens {
            screen.window.show(true);
            if let Some(host) = self.host {
                host.keep_behind_icons(screen.window.0);
            }
        }
    }

    /// Ensures active desktop windows remain behind desktop icons and above Explorer's static
    /// wallpaper `WorkerW` (24H2+ raised desktop).
    fn keep_behind_icons(&self) {
        if self.released || self.game_still {
            return;
        }
        let Some(host) = self.host else { return };
        for screen in &self.screens {
            host.keep_behind_icons(screen.window.0);
        }
    }

    pub fn gpu_lost(&self) -> bool {
        self.gpu.get().is_none() || self.overlay_gpu().removed_reason().is_err()
    }

    /// The shell's plates over screens whose wallpaper draws with windows of its own (web, app),
    /// which this engine has no frame to draw them into: the overlays draw them instead (P14,
    /// `overlay::Overlays::sync_plates`). Live on a visible screen; frozen (last glass kept,
    /// nothing captured) while it is covered or held; none once released. A plate across two
    /// screens belongs to the one holding its centre. Empty, at no cost, for every other source.
    pub fn native_plates(&self) -> Vec<crate::overlay::PlateOverlay> {
        let Some(monitors) = &self.monitors else {
            return Vec::new();
        };
        if self.released {
            return Vec::new();
        }
        let writer = self.glass.writer_pid();
        let mut plates = Vec::new();
        for (index, (screen, monitor)) in self.screens.iter().zip(monitors).enumerate() {
            if !self.source.native(index) {
                continue;
            }
            let live = !self.held && !screen.paused;
            for (plate, style) in self.glass.plates(index) {
                let [x, y, w, h] = plate.rect;
                let (cx, cy) = ((x + w / 2.0) as i32, (y + h / 2.0) as i32);
                if !monitor.contains_point(cx, cy) {
                    continue;
                }
                plates.extend(crate::overlay::PlateOverlay::of(plate, style, writer, live));
            }
        }
        plates
    }

    /// The frame-rate cap (`engine.fps`) for this theme, if any.
    pub fn fps(&self) -> Option<u32> {
        self.render_settings.fps
    }

    /// Named plate event plus the current writer's exit handle, both owned by GlassPass.
    pub fn glass_handles(&self) -> Vec<windows::Win32::Foundation::HANDLE> {
        let mut handles = self.glass.wait_handles();
        handles.extend(self.preview.handle());
        handles.extend(self.game.handle());
        handles
    }

    /// Follows `static_snapshot`: on, the theme's first frame becomes the Windows wallpaper;
    /// off, the user's own wallpaper is put back. Does nothing in the dev window, which must
    /// not touch the real desktop.
    pub fn set_static_snapshot(&mut self, on: bool) {
        if self.monitors.is_some() && self.snapshot.set_enabled(on) {
            self.refresh_due = true;
            self.mark_dirty();
        }
    }

    pub fn schedule_reload(&mut self) {
        self.reload_at = Some(Instant::now() + RELOAD_DEBOUNCE);
    }

    /// The folder of the theme being shown.
    pub fn theme_dir(&self) -> &Path {
        &self.theme.dir
    }

    pub fn preview_requested(&self) -> bool {
        self.preview.requested()
    }

    /// Takes the pause settings from `config` and re-evaluates the hold.
    pub fn apply_config(&mut self, config: &Config) {
        self.refresh_due = true;
        self.apply_renderer_config(&config.engine);
        self.holds.apply(config);
        self.game
            .set_enabled(self.monitors.is_some() && self.holds.wants_game());
        self.refresh_fullscreen();
        self.sync_hold();
    }

    /// FPS caps change in process. A GPU preference change asks the core supervisor to restart
    /// just this engine, releasing the old device before the new one is opened.
    pub fn apply_renderer_config(&mut self, config: &EngineConfig) {
        self.renderer_config = config.clone();
        self.refresh_renderer();
    }
    fn refresh_renderer(&mut self) {
        let id = self
            .theme
            .dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let next = self.renderer_config.resolve(id, self.theme.theme.engine);
        if next != self.render_settings {
            log::info!("renderer settings: {next:?}");
            self.next_frame = Instant::now();
            self.refresh_due = true;
        }
        self.render_settings = next;
        self.restart_due = next.gpu != self.gpu.preference;
    }
    fn redraw(&self) -> Redraw {
        cap_redraw(self.source.redraw(self.clock), self.render_settings.fps)
    }

    /// Records a system condition (battery, display, lock) and re-evaluates the hold.
    pub fn set_fact(&mut self, fact: Fact, value: bool) {
        let returning_from_unseen = !value
            && match fact {
                Fact::DisplayOff => self.reasons.contains(Reason::DisplayOff),
                Fact::SessionLocked => self.reasons.contains(Reason::Locked),
                Fact::OnBattery => false,
            };
        self.holds.set(fact, value);
        self.sync_hold();
        if returning_from_unseen {
            // Monitor layout, window coverage or Explorer z-order can change while displays are
            // off or the session is locked without emitting top-level window events afterwards.
            self.recheck_at = Some(Instant::now() + COVER_DEBOUNCE);
            self.mark_dirty();
        }
    }

    /// Re-checks for a fullscreen app in front. Only the desktop wallpaper
    /// yields to one; the dev window is a normal window.
    fn refresh_fullscreen(&mut self) {
        let fullscreen =
            self.monitors.is_some() && self.holds.wants_fullscreen() && fullscreen_app_in_front();
        self.holds.set_fullscreen(fullscreen);
    }

    /// Follows core's game signal into the holds (cheap unless it changed).
    fn refresh_game(&mut self) {
        // Opt-in live regression fixture: exercises the real game hold and resource release
        // without changing user settings or sending input. Remove it by restarting normally.
        let game = self.test_game_hold || self.game.refresh();
        self.holds.set_game(game);
    }

    /// Combines every hold reason into [`hold`](Self::hold), logging changes.
    fn sync_hold(&mut self) {
        let reasons = self.holds.reasons();
        if reasons == self.reasons {
            return;
        }
        if reasons.is_empty() {
            log::info!("released (was held: {})", self.reasons);
        } else {
            log::info!("held: {reasons}");
        }
        self.reasons = reasons;
        self.hold(!reasons.is_empty());
    }

    /// Pauses or resumes every screen regardless of coverage.
    fn hold(&mut self, held: bool) {
        if self.held != held {
            self.held = held;
            self.mark_dirty();
        }
    }

    /// One turn of the loop: react to changes, draw what is due, answer Studio's preview, and
    /// say how long the thread may sleep.
    pub fn tick(&mut self, events: Option<&WindowEvents>) -> Flow {
        let flow = self.step(events);
        if matches!(flow, Flow::Exit(_)) {
            return flow;
        }
        let refresh = self.monitors.is_some()
            && (std::mem::take(&mut self.refresh_due)
                || self.snapshot.due()
                || self.preview.requested())
            && self
                .screens
                .iter()
                .any(|s| s.paused || self.held || self.released);
        if refresh {
            self.refresh_hidden();
        }
        // After drawing, so a preview waiting for a frame gets the one just drawn. Any screen's
        // will do: a covered first screen has none.
        let kept = self
            .screens
            .iter()
            .filter_map(|s| s.kept.as_ref())
            .find(|k| k.drawn.get().is_some());
        self.preview
            .serve(&self.gpu, kept.map(|k| &k.texture), &mut self.glass);
        if refresh {
            // Answer Studio before dropping its temporary frame. No swapchain was opened.
            for screen in &mut self.screens {
                if screen.paused || self.held || self.released {
                    screen.kept = None;
                }
            }
            self.backdrop.release();
            if self.released && self.source.releasable() {
                self.source = Box::new(sources::Released);
                self.source_released = true;
            }
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            log::info!(
                "covered refresh: temporary drawing dropped, private {:.1} MiB",
                crate::trim::private_mib()
            );
        }
        match flow {
            Flow::Wait(frame) => Flow::Wait(self.deadline(frame)),
            other => other,
        }
    }

    fn step(&mut self, events: Option<&WindowEvents>) -> Flow {
        if self.restart_due {
            return Flow::Exit(EXIT_RESTART);
        }
        let now = Instant::now();
        if self.retry.is_some_and(|at| now >= at) {
            self.retry = None; // the still-marked screen is drawn below, or misses and waits again
        }
        self.refresh_game();
        self.sync_hold();
        if let Some(timing) = &mut self.timing {
            timing.collect(&self.gpu);
        }

        if events.is_some_and(WindowEvents::take_changed) {
            self.recheck_at.get_or_insert(now + COVER_DEBOUNCE);
        }
        if self.recheck_at.is_some_and(|t| now >= t) {
            self.recheck_at = None;
            if let Some(known) = &self.monitors {
                let current = monitors();
                match classify_monitors(known, &current) {
                    DisplayTransition::Unavailable => {
                        if !self.display_unavailable {
                            log::info!("no active displays; waiting for displays to return");
                            self.display_unavailable = true;
                        }
                        self.recheck_at = Some(now + Duration::from_secs(1));
                        self.last_tick = None;
                        return Flow::Wait(self.deadline(None));
                    }
                    DisplayTransition::Changed => {
                        log::info!("monitor layout changed; restarting");
                        return Flow::Exit(EXIT_RESTART);
                    }
                    DisplayTransition::Unchanged => {
                        if std::mem::take(&mut self.display_unavailable) {
                            log::info!("displays returned with the same layout");
                            self.mark_dirty();
                        }
                    }
                }
                for (screen, covered) in self.screens.iter_mut().zip(covered_monitors(&current)) {
                    if screen.paused != covered {
                        let (w, h) = screen.size();
                        let verb = if covered { "pausing" } else { "resuming" };
                        log::info!("{verb} {w}x{h} screen");
                        screen.dirty |= !covered;
                    }
                    screen.paused = covered;
                }
                self.keep_behind_icons();
            }
            // Same trigger: a game going fullscreen shows up as a window event.
            self.refresh_fullscreen();
            self.sync_hold();
        }
        if self.display_unavailable {
            self.last_tick = None;
            return Flow::Wait(self.deadline(None));
        }
        if self
            .reload_at
            .is_some_and(|t| now >= t || self.preview.requested())
        {
            self.reload_at = None;
            self.reload();
        }
        if self.monitors.is_none() {
            for screen in &mut self.screens {
                let minimized = screen.window.minimized();
                screen.dirty |= screen.paused && !minimized;
                screen.paused = minimized;
                screen.sync_size(&self.gpu);
            }
        }
        self.follow_cover(now);

        if self.game_still && !self.can_release() {
            self.game_still = false;
            if !self.released {
                self.show_screens();
            }
            self.mark_dirty();
        }
        let game = self.reasons.contains(Reason::Game);
        if !self.game_still && game && self.can_release() {
            for screen in &self.screens {
                screen.window.show(false);
            }
            self.game_still = true;
            log::info!("game hold: showing the theme still");
        }
        // The game is over but another reason still holds (a user pause, a fullscreen app on one
        // screen): the hold itself did not change, so nothing else marks the frame the hidden
        // windows wait for.
        if self.game_still && !game {
            self.mark_dirty();
        }
        // Self-heal stale hidden windows if neither release nor game_still owns them.
        if self.monitors.is_some() && !self.released && !self.game_still {
            for screen in &mut self.screens {
                if !screen.paused && !screen.window.visible() {
                    log::info!("restoring hidden wallpaper window");
                    screen.window.show(true);
                    if let Some(host) = self.host {
                        host.keep_behind_icons(screen.window.0);
                    }
                    screen.dirty = true;
                }
            }
        }

        self.sync_visibility();
        self.glass.reload();
        for (index, screen) in self.screens.iter_mut().enumerate() {
            let changed = self.source.take_dirty(index);
            screen.dirty |= changed;
            self.refresh_due |= changed && (screen.paused || self.held);
            screen.glass_dirty |= self.glass.take_dirty(index);
        }
        let active = !self.held && self.screens.iter().any(|s| !s.paused);
        if !active {
            self.last_tick = None; // the clock stops while nothing is visible
            // The same Windows still stays visible through the ten-second release. Do not
            // redraw hidden swapchains (or recreate drawing that has already been released).
            // Once the game is gone the still frame below is drawn even though the hold stays:
            // it is what shows the windows (and the glass in them) again.
            if (self.game_still && game) || self.released {
                return Flow::Wait(self.deadline(None));
            }
            // Held, but an uncovered screen is still seen (e.g. the second
            // monitor while a game is fullscreen): give it one still frame of
            // the current wallpaper rather than whatever was there before.
            if self
                .screens
                .iter()
                .any(|s| (s.dirty || s.glass_dirty) && !s.paused)
            {
                self.render(false);
            }
            return Flow::Wait(self.deadline(None));
        }
        self.clock += self
            .last_tick
            .map_or(Duration::ZERO, |t| (now - t).min(self.step_limit));
        self.last_tick = Some(now);

        self.source.update(&self.gpu, self.clock);
        let redraw = self.redraw();
        let due = match redraw {
            Redraw::Every(_) => now >= self.next_frame,
            Redraw::At(t) => self.clock >= t,
            Redraw::OnChange => false,
        };
        if due
            || self
                .screens
                .iter()
                .any(|s| (s.dirty || s.glass_dirty) && !s.paused)
        {
            self.render(due);
        }

        let frame_deadline = match redraw {
            Redraw::Every(interval) => {
                if due {
                    self.next_frame = (self.next_frame + interval).max(now);
                }
                Some(self.next_frame)
            }
            Redraw::At(t) => Some(now + t.saturating_sub(self.clock)),
            Redraw::OnChange => None,
        };
        self.step_limit =
            MAX_STEP + frame_deadline.map_or(Duration::ZERO, |t| t.saturating_duration_since(now));
        Flow::Wait(self.deadline(frame_deadline))
    }

    /// Releases the drawing once every screen has been covered, or a game held the wallpaper,
    /// for [`RELEASE_AFTER`], and resumes it as soon as neither is true.
    fn follow_cover(&mut self, now: Instant) {
        if self.monitors.is_none() {
            return;
        }
        if self.released && !self.snapshot.enabled() {
            self.resume(); // Snapshot was disabled while held: keep the wallpaper visible.
        }
        let game = self.reasons.contains(Reason::Game);
        if !game && self.screens.iter().any(|s| !s.paused) {
            self.covered_since = None;
            if self.released {
                self.resume();
            }
            return;
        }
        let since = *self.covered_since.get_or_insert(now);
        if !self.released && now >= since + RELEASE_AFTER && self.can_release() {
            self.release();
        }
    }

    /// Only while Windows shows the theme's still on every screen (the static snapshot): that is
    /// what a hidden window leaves on the desktop, and what covers the resume. Without it the
    /// user's own wallpaper would flash by on the way back, so the drawing is kept.
    fn can_release(&self) -> bool {
        self.snapshot.showing()
    }

    /// When the drawing is due to be released, if it will be.
    fn release_at(&self) -> Option<Instant> {
        let since = self.covered_since.filter(|_| !self.released)?;
        self.can_release().then_some(since + RELEASE_AFTER)
    }

    /// Lets go of what drawing holds while nobody can see it. Our windows hide, so Windows shows
    /// the theme's still in their place; every swapchain, kept frame, blur pyramid and backdrop
    /// pyramid is dropped, and so is the source when loading it again shows the same frame
    /// ([`Source::releasable`]). The device and its compiled pipelines stay: a new device
    /// recompiles every shader, ~1.6 s before a first frame on the RTX, against a few tens of ms
    /// to come back from this (docs/performance.md, "Hidden = free").
    fn release(&mut self) {
        let started = Instant::now();
        let before = crate::trim::private_mib();
        for screen in &mut self.screens {
            screen.window.show(false);
            screen.release();
        }
        self.glass.reset();
        self.backdrop.release();
        if self.source.releasable() {
            self.source = Box::new(sources::Released);
            self.source_released = true;
        }
        self.released = true;
        // wgpu frees what the last submissions used once they are seen done.
        for _ in 0..2 {
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        log::info!(
            "every screen covered or a game held for {RELEASE_AFTER:?}: drawing released in \
             {:.1?} (source too: {}), private {before:.0} -> {:.0} MiB",
            started.elapsed(),
            self.source_released,
            crate::trim::private_mib()
        );
    }

    /// Takes the drawing back: the source again if it went, and the windows, which show nothing
    /// (the still under them) until their first frame. Swapchains and kept frames are made by
    /// the frame that follows.
    fn resume(&mut self) {
        self.released = false;
        self.resuming = Some(Instant::now());
        if std::mem::take(&mut self.source_released) {
            let hwnds: Vec<HWND> = self.screens.iter().map(|s| s.window.0).collect();
            let (source, _) = load_or_broken(&self.gpu, &self.theme, &hwnds);
            self.source = source;
            // A new source starts with every screen visible.
            self.shown.fill(Visibility::Live);
        }
        for screen in &mut self.screens {
            if !self.game_still {
                screen.window.show(true);
                if let Some(host) = self.host {
                    host.keep_behind_icons(screen.window.0);
                }
            }
            screen.dirty = true;
        }
    }

    /// Tells the source about screens whose visibility changed since the last
    /// call, so it can suspend what it runs for them.
    fn sync_visibility(&mut self) {
        for (index, screen) in self.screens.iter().enumerate() {
            let visibility = Visibility::of(self.held, screen.paused);
            if self.shown[index] != visibility {
                self.shown[index] = visibility;
                self.source
                    .set_visibility(index, screen.window.0, visibility);
            }
        }
    }

    fn deadline(&self, frame: Option<Instant>) -> Option<Instant> {
        [
            frame,
            // A glass spring (materialize, a material fade) runs on a screen that is drawn:
            // present pacing sets the rate. A covered screen's spring waits for it, without wakes.
            self.screens
                .iter()
                .enumerate()
                .any(|(i, s)| {
                    !self.game_still && !self.released && !s.paused && self.glass.animating(i)
                })
                .then(|| Instant::now() + Duration::from_millis(4)),
            self.reload_at,
            self.recheck_at,
            self.retry,
            self.release_at(),
            self.snapshot.deadline(),
            self.timing
                .as_ref()
                .filter(|t| t.pending())
                .map(|_| Instant::now() + Duration::from_millis(2)),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Draws visible screens: all of them if a frame is `due`, otherwise
    /// only the dirty ones.
    fn render(&mut self, due: bool) {
        self.frame = self.frame.wrapping_add(1);
        let mut cursor = POINT::default();
        // SAFETY: `cursor` outlives the call.
        let _ = unsafe { GetCursorPos(&mut cursor) };
        let mut drew = false;
        let mut missed = false;
        let animated = !matches!(self.redraw(), Redraw::OnChange);
        let mut native = false;
        self.assign_kept_frames();
        for (index, screen) in self.screens.iter_mut().enumerate() {
            if screen.paused || !(due || screen.dirty || screen.glass_dirty) {
                continue;
            }
            if self.source.native(index) {
                // The source owns what is on screen: nothing to acquire or present.
                screen.dirty = false;
                screen.glass_dirty = false;
                screen.kept = None;
                native = true;
                self.source.layout(index, screen.window.0, screen.size());
                if self.palette_due {
                    startup::ready("wallpaper", "first_frame_ms");
                }
                continue;
            }
            let Some(texture) = screen.acquire(&self.gpu) else {
                missed = true; // still marked: the retry below draws it
                continue;
            };
            // Acquisition can wait for DWM/GPU availability. Late-latch the newest shell
            // snapshot after that wait, so a display-rate plate does not inherit its delay.
            self.glass.reload();
            self.glass.take_dirty(index);
            let kept = screen.kept.clone().expect("kept frame assigned");
            let wallpaper_due = due || screen.dirty || kept.drawn.get().is_none();
            // A kept frame shared with a screen drawn earlier in this frame already holds it.
            let draw_wallpaper = wallpaper_due && kept.drawn.get() != Some(self.frame);
            screen.dirty = false;
            screen.glass_dirty = false;
            let mut mouse = cursor;
            // SAFETY: valid window; `mouse` outlives the call.
            let _ = unsafe { ScreenToClient(screen.window.0, &mut mouse) };

            let view = texture.texture.create_view(&Default::default());
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            let size = kept.size();
            let timing_slot = self.timing.as_mut().and_then(|timing| {
                timing.begin(
                    &self.gpu,
                    &mut encoder,
                    crate::timing::Meta {
                        screen: index,
                        frame: self.frame,
                        wallpaper: wallpaper_due,
                        pass: draw_wallpaper,
                        sequence: self.glass.sequence,
                        published_qpc: self.glass.published_qpc,
                        ..Default::default()
                    },
                )
            });
            if draw_wallpaper {
                kept.drawn.set(Some(self.frame));
                self.source.render(
                    &self.gpu,
                    Frame {
                        screen: index,
                        size,
                        mouse: [
                            mouse.x as f32 * size.0 as f32 / screen.size().0 as f32,
                            mouse.y as f32 * size.1 as f32 / screen.size().1 as f32,
                        ],
                        clock: self.clock,
                        frame: self.frame,
                        view: &kept.view,
                        encoder: &mut encoder,
                    },
                );
            }
            if let (Some(timing), Some(slot)) = (&self.timing, timing_slot) {
                timing.stamp(slot, 1, &mut encoder);
            }
            kept.restore(&self.gpu, &texture.texture, &view, &mut encoder);
            let publish = wallpaper_due
                && self.backdrop.encode(
                    &self.gpu,
                    Draw {
                        screen: index,
                        frame: self.frame,
                        size: screen.size(),
                        kept: &kept,
                        held: self.held,
                        animated,
                    },
                    &mut encoder,
                );
            // After the backdrop's copy, so the bars' blurred wallpaper has no plates in it.
            if let (Some(timing), Some(slot)) = (&self.timing, timing_slot) {
                timing.stamp(slot, 2, &mut encoder);
            }
            let glass_drawn =
                self.glass
                    .encode(&self.gpu, index, &kept, &texture.texture, &mut encoder);
            if let (Some(timing), Some(slot)) = (&self.timing, timing_slot) {
                timing.stamp(slot, 3, &mut encoder);
                timing.resolve(slot, &mut encoder);
            }
            self.gpu.queue.submit([encoder.finish()]);
            if let (Some(timing), Some(slot)) = (&mut self.timing, timing_slot) {
                timing.submitted(slot, glass_drawn);
            }
            self.gpu.queue.present(texture);
            if publish {
                self.backdrop.finish(&self.gpu, index);
            }
            if wallpaper_due {
                self.source.presented(index);
            }
            drew = true;
        }

        // Nobody sees a screen that is off or locked: its frame waits for that hold to end.
        let unseen =
            self.reasons.contains(Reason::DisplayOff) || self.reasons.contains(Reason::Locked);
        self.retry = (missed && !unseen).then(|| Instant::now() + self.retry_wait);
        if self.retry.is_some() {
            self.retry_wait = (self.retry_wait * 2).min(RETRY_MAX);
        } else if drew {
            self.retry_wait = RETRY_FIRST;
        }

        let unhide_game_still = should_unhide_after_game(
            self.game_still,
            self.reasons.contains(Reason::Game),
            drew || native,
            missed && !unseen,
        );
        if unhide_game_still {
            self.game_still = false;
            // Present before showing: a short hold kept the old swapchain, and a released
            // hold just rebuilt it. Neither may flash the old contents on the way back.
            // If swapchain acquisition failed on a hidden window (e.g. DXGI_STATUS_OCCLUDED),
            // showing here breaks the hidden-window deadlock so the retry acquires cleanly.
            self.show_screens();
            log::info!(
                "game hold: {}",
                if drew || native {
                    "fresh frame shown"
                } else {
                    "showing windows to unblock swapchain recovery"
                }
            );
        }
        if drew && let Some(timing) = &mut self.timing {
            timing.presented(self.frame);
        }
        if drew && let Some(started) = self.resuming.take() {
            log::info!(
                "resumed: first frame presented {:.1?} after a screen was uncovered, private {:.0} MiB",
                started.elapsed(),
                crate::trim::private_mib()
            );
        }

        // First frame of a newly loaded theme: publish its palette, once.
        if drew && std::mem::take(&mut self.palette_due) {
            startup::ready("wallpaper", "first_frame_ms");
            if let Some(kept) = self.screens.iter().find_map(|s| s.kept.as_ref()) {
                palette::publish(&self.gpu, kept, &self.theme.dir);
            }
        }

        // Once per theme load, too: the same frame, full size, for the Windows wallpaper (a
        // native source has none to give, which the snapshot answers by restoring the original).
        if drew || native {
            self.capture_snapshot(cursor);
        }
    }

    fn capture_snapshot(&mut self, cursor: POINT) {
        if self.snapshot.due() {
            let monitors = self.monitors.iter().flatten();
            let targets: Vec<Target> = monitors
                .zip(&self.screens)
                .map(|(rect, screen)| Target {
                    rect: *rect,
                    size: screen.size(),
                    mouse: [(cursor.x - rect.x) as f32, (cursor.y - rect.y) as f32],
                })
                .collect();
            self.snapshot.capture(
                &self.gpu,
                self.source.as_mut(),
                &self.theme.dir,
                &targets,
                self.clock,
                self.frame,
            );
        }
    }

    /// Publish a changed wallpaper or answer Studio while covered. This never acquires a
    /// swapchain, presents, shows a window, or advances animation time.
    fn refresh_hidden(&mut self) {
        let started = Instant::now();
        let cpu = crate::trim::cpu_ms();
        let before = crate::trim::private_mib();
        if std::mem::take(&mut self.source_released) {
            let hwnds: Vec<HWND> = self.screens.iter().map(|s| s.window.0).collect();
            self.source = load_or_broken(&self.gpu, &self.theme, &hwnds).0;
            self.shown.fill(Visibility::Live);
            self.sync_visibility();
        }
        self.source.update(&self.gpu, self.clock);
        // Native windows cannot be read by wgpu. Their shipped poster is sufficient while
        // covered, and does not wake the browser or external app.
        let native = self
            .screens
            .iter()
            .enumerate()
            .all(|(i, _)| self.source.native(i));
        let original = if native {
            sources::poster(&self.gpu, &self.theme)
                .map(|poster| std::mem::replace(&mut self.source, poster))
        } else {
            None
        };
        self.frame = self.frame.wrapping_add(1);
        let mut drawn = 0;
        let mut gpu_ms = Some(0.0);
        for index in 0..self.screens.len() {
            let screen = &self.screens[index];
            if !(screen.paused || self.held || self.released) || self.source.native(index) {
                continue;
            }
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            let timing = crate::timing::OneOff::new(&self.gpu, &mut encoder);
            let size = self.source.render_size(screen.size());
            let sibling = self
                .screens
                .iter()
                .filter_map(|s| s.kept.as_ref())
                .find(|k| {
                    self.source.shared() && k.size() == size && k.drawn.get() == Some(self.frame)
                })
                .cloned();
            let kept = sibling.unwrap_or_else(|| Rc::new(KeptFrame::new(&self.gpu, size)));
            if kept.drawn.get() != Some(self.frame) {
                self.source.render(
                    &self.gpu,
                    Frame {
                        screen: index,
                        size,
                        mouse: [0.0, 0.0],
                        clock: self.clock,
                        frame: self.frame,
                        view: &kept.view,
                        encoder: &mut encoder,
                    },
                );
                kept.drawn.set(Some(self.frame));
            }
            // One-shot readback must finish now: there will be no later animated frame.
            self.backdrop.refresh_screen(index);
            let publish = self.backdrop.encode(
                &self.gpu,
                Draw {
                    screen: index,
                    frame: self.frame,
                    size: screen.size(),
                    kept: &kept,
                    held: false,
                    animated: false,
                },
                &mut encoder,
            );
            self.screens[index].kept = Some(kept);
            // A held screen in view keeps its mark: its swapchain frame is `render`'s to draw,
            // and is still owed if that could not acquire one.
            if self.screens[index].paused || self.released {
                self.screens[index].dirty = false;
            }
            if let Some(timing) = &timing {
                timing.finish(&mut encoder);
            }
            self.gpu.queue.submit([encoder.finish()]);
            gpu_ms = gpu_ms
                .zip(timing.and_then(|t| t.read()))
                .map(|(sum, ms)| sum + ms);
            if publish {
                self.backdrop.finish(&self.gpu, index);
            }
            drawn += 1;
        }
        if drawn != 0 && std::mem::take(&mut self.palette_due) {
            if let Some(kept) = self.screens.iter().find_map(|s| s.kept.as_ref()) {
                palette::publish(&self.gpu, kept, &self.theme.dir);
            }
        }
        self.capture_snapshot(POINT::default());
        if let Some(original) = original {
            self.source = original;
        }
        log::info!(
            "covered refresh: {drawn} screens, wall {:.1} ms, CPU {:.1} ms, GPU {} ms, private {before:.1} -> {:.1} MiB",
            started.elapsed().as_secs_f64() * 1000.0,
            crate::trim::cpu_ms() - cpu,
            gpu_ms.map_or_else(|| "unavailable".into(), |ms| format!("{ms:.3}")),
            crate::trim::private_mib(),
        );
    }

    /// Gives every visible swapchain screen a kept frame at the source's render size. When the
    /// source draws one frame for every screen, screens of one size share a single kept frame:
    /// one wallpaper pass and one texture instead of one per screen.
    fn assign_kept_frames(&mut self) {
        let shared = self.source.shared();
        for index in 0..self.screens.len() {
            let screen = &self.screens[index];
            let size = self.source.render_size(screen.size());
            if screen.paused
                || self.source.native(index)
                || screen.kept.as_ref().is_some_and(|k| k.size() == size)
            {
                continue;
            }
            let sibling = self
                .screens
                .iter()
                .filter_map(|s| s.kept.as_ref())
                .find(|k| shared && k.size() == size)
                .cloned();
            self.screens[index].kept =
                Some(sibling.unwrap_or_else(|| Rc::new(KeptFrame::new(&self.gpu, size))));
        }
    }

    /// Reloads the current theme after its files changed.
    fn reload(&mut self) {
        let dir = self.theme.dir.clone();
        if let Err(e) = self.switch_theme(&dir) {
            log::error!("{e:#}\n(keeping the current wallpaper)");
        }
    }

    /// Loads the theme in `dir` and swaps it in, in-process. On failure
    /// nothing changes and the current theme keeps running.
    pub fn switch_theme(&mut self, dir: &Path) -> Result<()> {
        let theme = LoadedTheme::load(dir)?;
        let id = theme
            .dir
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if self.renderer_config.resolve(id, theme.theme.engine).gpu != self.gpu.preference {
            self.theme = theme;
            self.refresh_renderer();
            return Ok(());
        }
        let started = Instant::now();
        let hwnds: Vec<HWND> = self.screens.iter().map(|s| s.window.0).collect();
        let source = sources::load(&self.gpu, &theme, &hwnds)?;
        log::info!("{} loaded in {:.1?}", theme.theme.name, started.elapsed());
        // A released engine stays hidden; tick publishes the new still offscreen.
        self.source_released = false;
        self.refresh_due = true;
        // A new theme has no installed still yet. Draw it normally until its snapshot is ready,
        // unless the engine is still released (showing a swapchain-less window would expose blanks).
        if std::mem::take(&mut self.game_still) && !self.released {
            self.show_screens();
        }
        self.glass.reset();
        for screen in &mut self.screens {
            screen.kept = None;
        }
        self.source = source;
        self.theme = theme;
        self.refresh_renderer();
        self.palette_due = true;
        self.backdrop.reset(|i| self.source.native(i));
        self.snapshot.theme_loaded(true);
        self.next_frame = Instant::now();
        // A new source starts with every screen visible.
        self.shown.fill(Visibility::Live);
        self.sync_visibility();
        self.mark_dirty();
        Ok(())
    }

    fn mark_dirty(&mut self) {
        for screen in &mut self.screens {
            screen.dirty = true;
        }
    }
}

/// A theme that fails at startup shows the red "broken" screen and keeps
/// watching for a fix, instead of exiting. Also says whether the theme loaded.
fn load_or_broken(gpu: &Gpu, theme: &LoadedTheme, screens: &[HWND]) -> (Box<dyn Source>, bool) {
    let started = Instant::now();
    match sources::load(gpu, theme, screens) {
        Ok(source) => {
            log::info!("{} ready in {:.1?}", theme.theme.name, started.elapsed());
            (source, true)
        }
        Err(e) => {
            log::error!("{e:#}");
            (Box::new(sources::Broken), false)
        }
    }
}

/// How a fresh `monitors()` sample compares to the layout the engine attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayTransition {
    /// Temporarily no active displays (e.g. KVM/DP/HDMI switch): wait instead of crash-looping.
    Unavailable,
    /// Layout matches what our windows cover.
    Unchanged,
    /// Active monitor geometry changed: restart cleanly to reattach.
    Changed,
}

fn classify_monitors(known: &[Rect], current: &[Rect]) -> DisplayTransition {
    if current.is_empty() {
        DisplayTransition::Unavailable
    } else if current == known {
        DisplayTransition::Unchanged
    } else {
        DisplayTransition::Changed
    }
}

/// Decides when to clear `game_still` and show the wallpaper windows again:
/// either a frame/native layout completed, or acquisition missed while visible after the game
/// ended (breaking a `DXGI_STATUS_OCCLUDED` deadlock on hidden windows).
fn should_unhide_after_game(
    game_still: bool,
    game_active: bool,
    presented_or_native: bool,
    missed_while_visible: bool,
) -> bool {
    game_still && (presented_or_native || (!game_active && missed_while_visible))
}

/// Pure projection of engine state into the authoritative status published to Studio.
fn compute_status(
    reasons: HoldReasons,
    screens_total: usize,
    screens_visible: usize,
    released: bool,
    gpu_lost: bool,
    desktop_lost: bool,
    display_unavailable: bool,
) -> WallpaperStatus {
    let flags = StatusFlags::default()
        .with(StatusFlags::COVERED, screens_total > 0 && screens_visible == 0)
        .with(StatusFlags::GPU_LOST, gpu_lost)
        .with(StatusFlags::DESKTOP_LOST, desktop_lost)
        .with(StatusFlags::DISPLAY_UNAVAILABLE, display_unavailable)
        .with(StatusFlags::RELEASED, released);
    WallpaperStatus {
        pid: 0,
        reasons,
        flags,
        screens_total: screens_total.min(u8::MAX as usize) as u8,
        screens_visible: screens_visible.min(u8::MAX as usize) as u8,
    }
}

/// A wallpaper cap never throttles plate geometry. Timed/static sources keep their own policy.
fn cap_redraw(redraw: Redraw, fps: Option<u32>) -> Redraw {
    match (redraw, fps) {
        (Redraw::Every(interval), Some(fps)) => {
            Redraw::Every(interval.max(Duration::from_secs(1) / fps))
        }
        (other, _) => other,
    }
}
#[cfg(test)]
mod renderer_tests {
    use super::*;
    #[test]
    fn caps_only_slow_animated_wallpaper_frames() {
        let frame = Duration::from_secs(1) / 60;
        assert_eq!(
            cap_redraw(Redraw::Every(frame), Some(30)),
            Redraw::Every(Duration::from_secs(1) / 30)
        );
        assert_eq!(
            cap_redraw(Redraw::Every(frame), Some(240)),
            Redraw::Every(frame)
        );
        assert_eq!(cap_redraw(Redraw::OnChange, Some(30)), Redraw::OnChange);
        assert_eq!(
            cap_redraw(Redraw::At(Duration::from_secs(5)), Some(30)),
            Redraw::At(Duration::from_secs(5))
        );
    }

    #[test]
    fn empty_monitor_snapshot_waits_instead_of_restarting_into_no_screens() {
        let m1 = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let m2 = Rect {
            x: 1920,
            y: 0,
            width: 2560,
            height: 1440,
        };
        assert_eq!(classify_monitors(&[m1], &[]), DisplayTransition::Unavailable);
        assert_eq!(classify_monitors(&[m1], &[m1]), DisplayTransition::Unchanged);
        assert_eq!(
            classify_monitors(&[m1], &[m1, m2]),
            DisplayTransition::Changed
        );
    }

    #[test]
    fn game_still_unhides_on_present_native_or_occluded_deadlock_after_game_ends() {
        assert!(!should_unhide_after_game(false, false, true, true));
        assert!(should_unhide_after_game(true, false, true, false));
        // While a game is still active, a missed acquire does not unhide.
        assert!(!should_unhide_after_game(true, true, false, true));
        // After the game ends, a missed acquire on a hidden window unhides to break deadlock.
        assert!(should_unhide_after_game(true, false, false, true));
    }

    #[test]
    fn compute_status_tracks_partial_vs_full_coverage_holds_and_recovery() {
        let partial = compute_status(HoldReasons::default(), 2, 1, false, false, false, false);
        assert!(partial.is_playing());
        assert!(!partial.is_covered());

        let covered = compute_status(HoldReasons::default(), 2, 0, true, false, false, false);
        assert!(covered.is_covered());
        assert!(covered.is_paused());
        assert!(covered.flags.contains(StatusFlags::RELEASED));

        let gpu = compute_status(HoldReasons::default(), 1, 1, false, true, false, false);
        assert!(gpu.is_recovering_gpu());
        assert!(!gpu.is_playing());

        let desktop = compute_status(HoldReasons::default(), 1, 1, false, false, true, false);
        assert!(desktop.is_waiting_desktop());
        assert!(!desktop.is_playing());

        let no_display = compute_status(HoldReasons::default(), 1, 1, false, false, false, true);
        assert!(no_display.is_display_unavailable());
        assert!(!no_display.is_playing());

        let game = compute_status(
            HoldReasons::default().with(Reason::Game, true),
            2,
            1,
            false,
            false,
            false,
            false,
        );
        assert!(game.is_paused());
        assert_eq!(game.pause_reason_text().as_deref(), Some("game running"));
    }
}
