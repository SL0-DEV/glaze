//! App-bar registration and work-area reservations, independent of visible surface geometry.
//! A floating bar reserves its complete band; auto-hide reserves nothing.

use std::time::{Duration, Instant};

use glaze_desktop::Rect;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    APPBARDATA, SHAppBarMessage,
};

/// Maximum consecutive re-registrations when Explorer keeps returning a work area that overlaps
/// the granted band (for example, an interior multi-monitor edge Windows will not carve).
const MAX_REPAIR_ATTEMPTS: u32 = 3;

/// Grace/backoff schedule after `ABM_SETPOS` leaves `rcWork` overlapping the granted band:
/// initial set gets a 1 s settle grace; consecutive repairs back off and then stop churning.
fn repair_backoff(attempts: u32) -> Option<Duration> {
    match attempts {
        0 => Some(Duration::from_secs(1)),
        1 => Some(Duration::from_secs(2)),
        2 => Some(Duration::from_secs(8)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct RepairState {
    attempts: u32,
    next_at: Option<Instant>,
    /// Overlapping work area already seen after exhausting retries; any change re-arms repair.
    exhausted_work: Option<Rect>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlapDecision {
    Defer,
    Repair,
}

impl RepairState {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn on_overlap(&mut self, work: Rect, now: Instant) -> OverlapDecision {
        if self.exhausted_work.is_some_and(|seen| seen == work) {
            return OverlapDecision::Defer;
        }
        if self.exhausted_work.is_some() {
            self.reset();
        }
        if self.next_at.is_some_and(|at| now < at) {
            return OverlapDecision::Defer;
        }
        OverlapDecision::Repair
    }

    fn record_post_set(&mut self, work: Rect, was_repair: bool, now: Instant) {
        let attempts = if was_repair {
            self.attempts.saturating_add(1)
        } else {
            0
        };
        if let Some(delay) = repair_backoff(attempts) {
            self.attempts = attempts;
            self.next_at = Some(now + delay);
            self.exhausted_work = None;
        } else {
            self.attempts = MAX_REPAIR_ATTEMPTS;
            self.next_at = None;
            self.exhausted_work = Some(work);
        }
    }

    fn can_repair(&self, work: Rect, now: Instant) -> bool {
        if self.exhausted_work.is_some_and(|seen| seen == work) {
            return false;
        }
        self.next_at.is_none_or(|at| now >= at)
    }

    fn next_repair(&self) -> Option<Instant> {
        self.exhausted_work
            .is_none()
            .then_some(self.next_at)
            .flatten()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    /// The `ABE_*` value.
    pub fn abe(self) -> u32 {
        match self {
            Self::Top => ABE_TOP,
            Self::Bottom => ABE_BOTTOM,
            Self::Left => ABE_LEFT,
            Self::Right => ABE_RIGHT,
        }
    }
}

/// Resolves a bar's screen band from its monitor rectangle (never `monitor.work`, which may
/// already exclude this bar's own reservation). Keeps Explorer's `granted` band when available,
/// otherwise falls back to `monitor`'s edge so failed registrations or auto-hide never double-offset.
pub fn resolve_band(monitor: Rect, edge: Edge, thickness: i32, granted: Option<Rect>) -> Rect {
    granted.unwrap_or_else(|| settle(monitor, edge, thickness))
}

/// Registers an app bar with `add`; if Explorer refuses (for example because a timed-out prior
/// forward left this HWND registered), clears the stale entry with `remove` and retries once so
/// re-registration converges instead of failing permanently.
fn register_converging(mut add: impl FnMut() -> bool, mut remove: impl FnMut()) -> bool {
    if add() {
        return true;
    }
    remove();
    add()
}

/// Keeps `thickness` px of `rect` on its `edge` side. Proposes a band from a monitor's rect, and
/// settles what `ABM_QUERYPOS` returns: the system moves the outer side past other app bars (the
/// taskbar, our other bars), and we keep our thickness from there.
pub fn settle(rect: Rect, edge: Edge, thickness: i32) -> Rect {
    let thickness = thickness.max(0);
    match edge {
        Edge::Top => Rect {
            height: thickness,
            ..rect
        },
        Edge::Bottom => Rect {
            y: rect.y + rect.height - thickness,
            height: thickness,
            ..rect
        },
        Edge::Left => Rect {
            width: thickness,
            ..rect
        },
        Edge::Right => Rect {
            x: rect.x + rect.width - thickness,
            width: thickness,
            ..rect
        },
    }
}

/// The window around `band`: `room` px more toward the middle of `monitor`, clipped to it.
pub fn window_rect(band: Rect, edge: Edge, room: i32, monitor: Rect) -> Rect {
    let bottom = monitor.y + monitor.height;
    let right = monitor.x + monitor.width;
    match edge {
        Edge::Top => Rect {
            height: (band.height + room).min(bottom - band.y),
            ..band
        },
        Edge::Bottom => {
            let top = (band.y - room).max(monitor.y);
            Rect {
                y: top,
                height: band.y + band.height - top,
                ..band
            }
        }
        Edge::Left => Rect {
            width: (band.width + room).min(right - band.x),
            ..band
        },
        Edge::Right => {
            let left = (band.x - room).max(monitor.x);
            Rect {
                x: left,
                width: band.x + band.width - left,
                ..band
            }
        }
    }
}

fn to_rect(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.x + r.width,
        bottom: r.y + r.height,
    }
}

/// A registered app bar; unregistered on drop.
pub struct AppBar {
    hwnd: HWND,
    edge: Edge,
    callback: u32,
    registered: bool,
    /// The monitor rectangle for which `band` was granted.
    monitor: Option<Rect>,
    /// The band last granted, so an unchanged band isn't set again (each set notifies every app
    /// bar, ours included).
    band: Option<Rect>,
    /// Bounded retry/backoff state when Explorer accepts `ABM_SETPOS` without carving `rcWork`.
    repair: RepairState,
}

impl AppBar {
    /// Registers `hwnd`; Explorer sends it `callback` with an `ABN_*` code in `wParam`.
    pub fn register(hwnd: HWND, edge: Edge, callback: u32) -> Option<Self> {
        let ok = register_hwnd(hwnd, callback);
        if !ok {
            log::warn!("couldn't register an app bar (is Explorer running?)");
        }
        ok.then_some(Self {
            hwnd,
            edge,
            callback,
            registered: true,
            monitor: None,
            band: None,
            repair: RepairState::default(),
        })
    }

    /// Reserves `thickness` px along the edge of `monitor`, past any other app bars there, and
    /// returns the band the system granted.
    pub fn reserve(&mut self, monitor: Rect, thickness: i32) -> Rect {
        self.try_reserve(monitor, thickness)
            .unwrap_or_else(|| settle(monitor, self.edge, thickness))
    }

    /// As [`reserve`](Self::reserve), but exposes an Explorer refusal so the shell can retry.
    pub fn try_reserve(&mut self, monitor: Rect, thickness: i32) -> Option<Rect> {
        let now = Instant::now();
        // Explorer can forget a registration without changing the queried band. A cached
        // rectangle alone is not evidence that Windows still excludes it from the work area.
        let mut was_repair = false;
        if self.monitor != Some(monitor) {
            self.repair.reset();
        } else if let Some(band) = self.band
            && let Some(work) = monitor_work(monitor)
        {
            if work_excludes_band(work, band, self.edge) {
                self.repair.reset();
            } else {
                match self.repair.on_overlap(work, now) {
                    OverlapDecision::Defer => return Some(band),
                    OverlapDecision::Repair => {
                        was_repair = true;
                        if self.repair.attempts == 0 {
                            log::warn!(
                                "app bar {:?}: work area overlaps reserved band; registering again",
                                self.edge
                            );
                        } else {
                            log::debug!(
                                "app bar {:?}: retry {} for overlapping work area",
                                self.edge,
                                self.repair.attempts + 1
                            );
                        }
                        let mut data = APPBARDATA {
                            cbSize: size_of::<APPBARDATA>() as u32,
                            hWnd: self.hwnd,
                            ..Default::default()
                        };
                        // SAFETY: removes only our own reservation; the HWND remains alive.
                        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
                        self.registered = false;
                        self.band = None;
                    }
                }
            }
        }
        if !self.registered {
            self.registered = register_hwnd(self.hwnd, self.callback);
            if !self.registered {
                return None;
            }
        }
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uEdge: self.edge.abe(),
            rc: to_rect(settle(monitor, self.edge, thickness)),
            ..Default::default()
        };
        // SAFETY: `data` is a valid APPBARDATA for our registered window.
        if unsafe { SHAppBarMessage(ABM_QUERYPOS, &mut data) } == 0 {
            self.band = None;
            self.monitor = None;
            return None;
        }
        let band = settle(data.rc.into(), self.edge, thickness);
        if !band_on_monitor(band, monitor) {
            self.band = None;
            self.monitor = None;
            return None;
        }
        if self.monitor == Some(monitor) && self.band == Some(band) {
            return Some(band);
        }
        data.rc = to_rect(band);
        // SAFETY: as above.
        if unsafe { SHAppBarMessage(ABM_SETPOS, &mut data) } == 0 {
            self.band = None;
            self.monitor = None;
            return None;
        }
        let granted: Rect = data.rc.into();
        if !band_on_monitor(granted, monitor) {
            self.band = None;
            self.monitor = None;
            return None;
        }
        self.monitor = Some(monitor);
        self.band = Some(granted);
        if let Some(work) = monitor_work(monitor) {
            if work_excludes_band(work, granted, self.edge) {
                self.repair.reset();
            } else {
                self.repair.record_post_set(work, was_repair, now);
            }
        }
        Some(granted)
    }

    /// Forgets the last band (Explorer restarted): the next [`reserve`](Self::reserve) sets it.
    pub fn invalidate(&mut self) {
        self.monitor = None;
        self.band = None;
        self.repair.reset();
    }

    pub fn needs_repair(&self, work: Rect) -> bool {
        self.band
            .is_some_and(|band| !work_excludes_band(work, band, self.edge))
    }

    /// Whether a work-area overlap repair is currently eligible to run (not in settle backoff
    /// or exhausted for this unchanged work area).
    pub fn repair_due(&self, work: Rect, now: Instant) -> bool {
        self.needs_repair(work) && self.repair.can_repair(work, now)
    }

    /// When a deferred overlap check/repair should next run, if any.
    pub fn next_repair(&self) -> Option<Instant> {
        self.repair.next_repair()
    }

    /// Clears pending repair backoff once `work` excludes the granted band.
    pub fn observe_work(&mut self, work: Rect) {
        if self
            .band
            .is_some_and(|band| work_excludes_band(work, band, self.edge))
        {
            self.repair.reset();
        }
    }
}

/// Queries the work area of `monitor`, returning `None` if `MonitorFromRect` resolved a
/// different monitor (for example, mid-topology change after a disconnect).
fn monitor_work(monitor: Rect) -> Option<Rect> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: read-only monitor queries with initialized storage.
    let ok = unsafe {
        GetMonitorInfoW(
            MonitorFromRect(&to_rect(monitor), MONITOR_DEFAULTTONEAREST),
            &mut info,
        )
    }
    .as_bool();
    (ok && Rect::from(info.rcMonitor) == monitor).then(|| info.rcWork.into())
}

/// Rejects empty or wrong-monitor rectangles returned by `ABM_QUERYPOS` / `ABM_SETPOS`.
fn band_on_monitor(band: Rect, monitor: Rect) -> bool {
    band.width > 0
        && band.height > 0
        && band.x >= monitor.x
        && band.y >= monitor.y
        && band.x + band.width <= monitor.x + monitor.width
        && band.y + band.height <= monitor.y + monitor.height
}

/// Registers `hwnd` with Explorer, removing any stale registration for `hwnd` and retrying once
/// if `ABM_NEW` initially fails.
fn register_hwnd(hwnd: HWND, callback: u32) -> bool {
    let mut add_data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: callback,
        ..Default::default()
    };
    let mut remove_data = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    register_converging(
        // SAFETY: `add_data` is a valid APPBARDATA for our own live window.
        || unsafe { SHAppBarMessage(ABM_NEW, &mut add_data) } != 0,
        // SAFETY: removes only our own HWND's stale registration; the window stays alive.
        || unsafe {
            SHAppBarMessage(ABM_REMOVE, &mut remove_data);
        },
    )
}

/// Other bars may shrink the work area further. Only intrusion into our band is a loss.
fn work_excludes_band(work: Rect, band: Rect, edge: Edge) -> bool {
    match edge {
        Edge::Top => work.y >= band.y + band.height,
        Edge::Bottom => work.y + work.height <= band.y,
        Edge::Left => work.x >= band.x + band.width,
        Edge::Right => work.x + work.width <= band.x,
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            ..Default::default()
        };
        // SAFETY: unregisters our own window.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    const SCREEN: Rect = rect(0, 0, 2560, 1440);
    const LEFT_SCREEN: Rect = rect(-2560, 9, 2560, 1440);

    #[test]
    fn work_area_reset_invalidates_an_unchanged_band_on_every_edge() {
        for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            let band = settle(LEFT_SCREEN, edge, 32);
            assert!(!work_excludes_band(LEFT_SCREEN, band, edge), "{edge:?}");
            let inset = rect(-2520, 49, 2480, 1360);
            assert!(work_excludes_band(inset, band, edge), "{edge:?}");
        }
    }

    #[test]
    #[ignore = "temporarily reserves 3 px of the live desktop; run under the desktop lock"]
    fn repairs_a_registration_removed_without_taskbar_created() {
        let window = crate::events::Broadcast::new().unwrap();
        let monitor = glaze_desktop::monitor_infos()
            .into_iter()
            .find(|m| m.primary)
            .unwrap();
        let mut bar = AppBar::register(window.hwnd(), Edge::Right, crate::events::APPBAR).unwrap();
        let band = bar.try_reserve(monitor.rect, 3).unwrap();
        let work = || {
            glaze_desktop::monitor_infos()
                .into_iter()
                .find(|m| m.primary)
                .unwrap()
                .work
        };
        assert!(!bar.needs_repair(work()));
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: window.hwnd(),
            ..Default::default()
        };
        // SAFETY: fault injection removes only the test's own appbar, never Explorer's.
        unsafe { SHAppBarMessage(ABM_REMOVE, &mut data) };
        assert!(
            bar.needs_repair(work()),
            "removal must expose the stale cached band"
        );
        assert_eq!(bar.try_reserve(monitor.rect, 3), Some(band));
        assert!(
            !bar.needs_repair(work()),
            "the unchanged rectangle must be reserved again"
        );
    }

    #[test]
    fn proposes_a_band_on_each_edge() {
        assert_eq!(settle(SCREEN, Edge::Top, 32), rect(0, 0, 2560, 32));
        assert_eq!(settle(SCREEN, Edge::Bottom, 64), rect(0, 1376, 2560, 64));
        assert_eq!(
            settle(LEFT_SCREEN, Edge::Left, 64),
            rect(-2560, 9, 64, 1440)
        );
        assert_eq!(settle(LEFT_SCREEN, Edge::Right, 64), rect(-64, 9, 64, 1440));
    }

    #[test]
    fn settles_past_other_app_bars() {
        // The taskbar (48 px) is at the bottom: QUERYPOS moves our band's bottom above it.
        let queried = rect(0, 1328, 2560, 64);
        assert_eq!(settle(queried, Edge::Bottom, 64), rect(0, 1328, 2560, 64));
        let queried = rect(0, 0, 2560, 1392);
        assert_eq!(settle(queried, Edge::Bottom, 64), rect(0, 1328, 2560, 64));
        // A top bar already took 32 px: a left dock starts below it.
        let queried = rect(0, 32, 2560, 1408);
        assert_eq!(settle(queried, Edge::Left, 64), rect(0, 32, 64, 1408));
        assert_eq!(settle(queried, Edge::Top, -5), rect(0, 32, 2560, 0));
    }

    #[test]
    fn resolve_band_anchors_to_monitor_rect_never_work_area() {
        // Two 2560x1440 monitors where Windows' work area already excludes a 40 px top bar.
        for monitor in [SCREEN, LEFT_SCREEN] {
            let work_with_top_reserved = rect(
                monitor.x,
                monitor.y + 40,
                monitor.width,
                monitor.height - 40,
            );
            // Fallback must come from monitor.rect (not work_with_top_reserved, which would place
            // the top bar at monitor.y + 40 and leave a strip of wallpaper above it).
            assert_eq!(
                resolve_band(monitor, Edge::Top, 40, None),
                rect(monitor.x, monitor.y, monitor.width, 40)
            );
            assert_ne!(
                resolve_band(monitor, Edge::Top, 40, None),
                settle(work_with_top_reserved, Edge::Top, 40)
            );
            let granted = rect(monitor.x, monitor.y, monitor.width, 40);
            assert_eq!(resolve_band(monitor, Edge::Top, 40, Some(granted)), granted);
        }
    }

    #[test]
    fn reregistration_clears_a_stale_hwnd_entry_and_converges() {
        use std::cell::Cell;
        // Simulate Explorer refusing ABM_NEW because this HWND is already registered.
        let explorer_registered = Cell::new(true);
        let mut adds = 0;
        let mut removes = 0;
        let ok = register_converging(
            || {
                adds += 1;
                if explorer_registered.get() {
                    false
                } else {
                    explorer_registered.set(true);
                    true
                }
            },
            || {
                removes += 1;
                explorer_registered.set(false);
            },
        );
        assert!(ok);
        assert_eq!((adds, removes), (2, 1));
        assert!(explorer_registered.get());

        // When Explorer truly refuses (e.g. down), it fails after one cleanup attempt.
        let mut down_adds = 0;
        let mut down_removes = 0;
        assert!(!register_converging(
            || {
                down_adds += 1;
                false
            },
            || down_removes += 1,
        ));
        assert_eq!((down_adds, down_removes), (2, 1));
    }

    #[test]
    fn windows_extend_toward_the_middle_and_stay_on_their_monitor() {
        let top = rect(0, 0, 2560, 32);
        assert_eq!(
            window_rect(top, Edge::Top, 360, SCREEN),
            rect(0, 0, 2560, 392)
        );
        let bottom = rect(0, 1376, 2560, 64);
        assert_eq!(
            window_rect(bottom, Edge::Bottom, 360, SCREEN),
            rect(0, 1016, 2560, 424)
        );
        let right = rect(-64, 9, 64, 1440);
        assert_eq!(
            window_rect(right, Edge::Right, 360, LEFT_SCREEN),
            rect(-424, 9, 424, 1440)
        );
        // A small screen clips the room.
        let tiny = rect(0, 0, 800, 300);
        assert_eq!(
            window_rect(rect(0, 0, 800, 32), Edge::Top, 360, tiny),
            rect(0, 0, 800, 300)
        );
        assert_eq!(
            window_rect(rect(0, 0, 64, 300), Edge::Left, 1000, tiny),
            rect(0, 0, 800, 300)
        );
    }

    #[test]
    fn overlap_repair_backs_off_stops_churning_and_rearms_when_work_changes() {
        let t0 = Instant::now();
        let mut state = RepairState::default();
        // Initial ABM_SETPOS left rcWork overlapping: defer immediate ABN_POSCHANGED for 1 s.
        state.record_post_set(SCREEN, false, t0);
        assert_eq!(
            state.on_overlap(SCREEN, t0 + Duration::from_millis(50)),
            OverlapDecision::Defer
        );
        assert!(!state.can_repair(SCREEN, t0 + Duration::from_millis(50)));
        assert_eq!(state.next_repair(), Some(t0 + Duration::from_secs(1)));

        // After 1 s grace, attempt 1 runs and backs off 2 s.
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(state.on_overlap(SCREEN, t1), OverlapDecision::Repair);
        state.record_post_set(SCREEN, true, t1);
        assert_eq!(
            state.on_overlap(SCREEN, t1 + Duration::from_secs(1)),
            OverlapDecision::Defer
        );

        // Attempt 2 backs off 8 s.
        let t2 = t1 + Duration::from_secs(2);
        assert_eq!(state.on_overlap(SCREEN, t2), OverlapDecision::Repair);
        state.record_post_set(SCREEN, true, t2);
        assert_eq!(
            state.on_overlap(SCREEN, t2 + Duration::from_secs(7)),
            OverlapDecision::Defer
        );

        // Attempt 3 exhausts retries for this exact work area (no timer, no further churn).
        let t3 = t2 + Duration::from_secs(8);
        assert_eq!(state.on_overlap(SCREEN, t3), OverlapDecision::Repair);
        state.record_post_set(SCREEN, true, t3);
        assert_eq!(state.next_repair(), None);
        assert_eq!(
            state.on_overlap(SCREEN, t3 + Duration::from_secs(3600)),
            OverlapDecision::Defer
        );

        // A changed work area re-arms repair cleanly.
        let changed = rect(0, 0, 2560, 1400);
        assert!(state.can_repair(changed, t3 + Duration::from_secs(3600)));
        assert_eq!(
            state.on_overlap(changed, t3 + Duration::from_secs(3600)),
            OverlapDecision::Repair
        );
    }

    #[test]
    fn band_on_monitor_rejects_empty_and_cross_monitor_rects() {
        assert!(band_on_monitor(settle(SCREEN, Edge::Top, 40), SCREEN));
        assert!(band_on_monitor(settle(LEFT_SCREEN, Edge::Bottom, 70), LEFT_SCREEN));
        assert!(!band_on_monitor(rect(0, 0, 2560, 0), SCREEN));
        assert!(!band_on_monitor(settle(SCREEN, Edge::Top, 40), LEFT_SCREEN));
    }
}
