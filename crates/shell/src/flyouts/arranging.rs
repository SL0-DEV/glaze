//! Choosing where a window goes: Win and an arrow show a frame there, the same arrow again goes
//! on to the next place, and letting go of the Windows key puts the window in it. A window that
//! is dragged shows its frame here too. Windows that arrange themselves live here as well.

use std::time::{Duration, Instant};

use glaze_bars::actions::Direction;
use glaze_bars::arrange::{self, Landing, Place, Shape};
use glaze_bars::drag::{Aim, Zones};
use glaze_bars::flyouts::winkey::{Step, WinKey};
use glaze_bars::wake::Waker;
use glaze_bars::{apps, layouts, system};
use glaze_desktop::{Monitor, Rect};
use glaze_ui::{Event, SurfaceId, Ui};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::launcher::windows_work;
use super::look::Look;
use crate::landing::{Frame, Plate};
use crate::tiling::Tiler;
use glaze_config::tiling::{Command, Settings, Style};

/// A shortcut that is only tapped moves the window at once, without a frame that flashes.
const HELD: Duration = Duration::from_millis(120);
/// How often it is made sure that the Windows key is still held.
const CHECK: Duration = Duration::from_millis(300);
/// Windows arrange themselves this long after that was switched on: a style that is only passed on
/// the way to another moves nothing.
const STARTS: Duration = Duration::from_millis(300);

#[derive(Default)]
pub struct Arranging {
    chosen: Option<Chosen>,
    plate: Plate,
    zones: Option<Zones>,
    tiler: Option<Tiler>,
    /// The tiler that is about to start.
    starts: Option<(Settings, Instant)>,
    /// A game is played.
    paused: bool,
}

/// The window that was in front, and where it goes.
struct Chosen {
    window: isize,
    size: (i32, i32),
    /// Where it is now.
    seen: Rect,
    gap: u8,
    /// It is no smaller than this.
    least: (i32, i32),
    /// None: the same part of the display that it has of its own.
    place: Option<Place>,
    to: Landing,
    display: Monitor,
    /// When the frame shows, until it does.
    shows: Option<Instant>,
    check: Instant,
    /// The key wasn't held at the last check.
    lost: bool,
}

impl Arranging {
    /// Whether zones are shown while Windows drags a window: `waker` hears of them.
    pub fn follow(&mut self, zones: bool, waker: &Waker) {
        if zones != self.zones.is_some() {
            self.zones = zones.then(|| Zones::follow(waker.clone()));
        }
    }

    /// Whether windows arrange themselves, and how.
    pub fn tile(&mut self, settings: Settings) {
        self.starts = None;
        if settings.style == Style::Off {
            if self.tiler.take().is_some() {
                self.plate.hide();
            }
        } else if let Some(tiler) = &mut self.tiler {
            tiler.update(settings);
        } else {
            self.starts = Some((settings, Instant::now() + STARTS));
        }
    }

    /// While a game is played nothing here moves windows.
    pub fn pause(&mut self, on: bool) {
        self.paused = on;
        if let Some(tiler) = &mut self.tiler {
            tiler.pause(on);
            self.plate.hide();
        }
    }

    pub fn displays_changed(&mut self) {
        if let Some(tiler) = &mut self.tiler {
            tiler.displays_changed();
        }
    }

    pub fn command(&mut self, command: Command) {
        if let Some(tiler) = &mut self.tiler {
            tiler.command(command);
        }
    }

    /// The overview of the workspaces.
    pub fn owns(&self, id: SurfaceId) -> bool {
        self.tiler.as_ref().is_some_and(|t| t.owns(id))
    }

    pub fn event(&mut self, ui: &mut Ui, event: &Event) {
        if let Some(tiler) = &mut self.tiler {
            tiler.pointed(ui, event);
        }
    }

    fn follow_tiler(&mut self, ui: &mut Ui, look: &Look, now: Instant) {
        if let Some((settings, _)) = self.starts.take_if(|(_, at)| *at <= now && !self.paused) {
            match Tiler::start(settings) {
                Ok(tiler) => self.tiler = Some(tiler),
                Err(e) => log::warn!("windows don't arrange themselves: {e:#}"),
            }
        }
        let Some(tiler) = &mut self.tiler else { return };
        tiler.slides = look.opening.enabled;
        tiler.process(now);
        tiler.show(ui, || look.theme());
        let Some(landing) = tiler.landing() else { return self.plate.hide() };
        let (area, scale) = (landing.area, landing.scale);
        let frame = Frame { area, zones: Vec::new(), scale, accent: look.theme().color.accent };
        let from = look.opening.enabled.then_some(area);
        if let Err(e) = self.plate.show(ui, frame, Some(landing.window), from) {
            log::warn!("where the window goes: {e:#}");
        }
    }

    pub fn step(&mut self, ui: &mut Ui, look: &Look, step: Step) {
        // The first frame waits a moment (`tick`); from then on each press shows at once.
        let again = self.chosen.is_some();
        match step {
            Step::Put => {
                self.plate.hide();
                if let Some(Chosen { window, to, display, .. }) = self.chosen.take() {
                    windows_work(move || {
                        layouts::remember(window);
                        to.put(system::hwnd(window), &display);
                        Ok(())
                    });
                }
            }
            Step::Leave => self.leave(),
            Step::Go(arrow) => {
                if self.begin()
                    && let Some(chosen) = &mut self.chosen
                {
                    let place = Place::after(chosen.place, arrow);
                    (chosen.place, chosen.to) = (Some(place), place.landing(chosen.size, &chosen.display));
                    if again {
                        self.show(ui, look);
                    }
                }
            }
            Step::Display(side) => {
                if self.begin()
                    && let Some(chosen) = &mut self.chosen
                    && let Some(next) = beside(&chosen.display, side, glaze_desktop::monitor_infos())
                {
                    let window = system::hwnd(chosen.window);
                    let to = match chosen.place {
                        Some(place) => Some(place.landing(chosen.size, &next)),
                        None => Landing::beside(window, &next),
                    };
                    if let Some(to) = to {
                        (chosen.to, chosen.display) = (to, next);
                        if again {
                            self.show(ui, look);
                        }
                    }
                }
            }
        }
    }

    /// A window is dragged: where it would go, or none.
    pub fn aim(&mut self, ui: &mut Ui, look: &Look, aim: Option<Aim>) {
        let Some(aim) = aim else { return self.plate.hide() };
        let frame = Frame { area: aim.area, zones: aim.zones, scale: scale(&aim.display), accent: look.theme().color.accent };
        let below = Some(system::hwnd(aim.window));
        if let Err(e) = self.plate.show(ui, frame, below, None) {
            log::warn!("where the window goes: {e:#}");
        }
    }

    /// Takes the window in front, if none is chosen yet. Whether there is one.
    fn begin(&mut self) -> bool {
        if self.chosen.is_some() {
            return true;
        }
        // SAFETY: no preconditions.
        self.chosen = chosen(unsafe { GetForegroundWindow() });
        self.chosen.is_some()
    }

    fn show(&mut self, ui: &mut Ui, look: &Look) {
        let Some(chosen) = &mut self.chosen else { return };
        chosen.shows = None;
        let frame = Frame {
            area: chosen.to.area(&chosen.display, chosen.gap, chosen.least),
            zones: Vec::new(),
            scale: scale(&chosen.display),
            accent: look.theme().color.accent,
        };
        let from = look.opening.enabled.then_some(chosen.seen);
        if let Err(e) = self.plate.show(ui, frame, None, from) {
            log::warn!("where the window goes: {e:#}");
        }
    }

    fn leave(&mut self) {
        self.plate.hide();
        self.chosen = None;
    }

    pub fn due(&self) -> Option<Instant> {
        let chosen = self.chosen.as_ref();
        let starts = self.starts.as_ref().filter(|_| !self.paused).map(|(_, at)| *at);
        let tiler = self.tiler.as_ref().and_then(Tiler::due);
        let own = [self.plate.due(), chosen.map(|c| c.check), chosen.and_then(|c| c.shows)];
        own.into_iter().chain([starts, tiler]).flatten().min()
    }

    pub fn tick(&mut self, ui: &mut Ui, look: &Look, now: Instant) {
        self.follow_tiler(ui, look, now);
        self.plate.tick(ui, now);
        let Some(chosen) = &mut self.chosen else { return };
        if chosen.check <= now {
            // The session was locked, say, and the key came up where nobody saw it.
            let held = WinKey::held();
            if !held && chosen.lost {
                return self.leave();
            }
            (chosen.lost, chosen.check) = (!held, now + CHECK);
        }
        if chosen.shows.is_some_and(|at| at <= now) {
            self.show(ui, look);
        }
    }
}

fn chosen(window: HWND) -> Option<Chosen> {
    if !apps::is_movable(window) {
        return None;
    }
    let (display, shape, now) = (arrange::display_of(window)?, Shape::of(window)?, Instant::now());
    Some(Chosen {
        window: window.0 as isize,
        size: shape.size_on(&display),
        seen: shape.seen(),
        gap: arrange::chosen().gap,
        least: shape.least(window, &display),
        place: Place::of(window, &display),
        to: Landing::beside(window, &display)?,
        display,
        shows: Some(now + HELD),
        check: now + CHECK,
        lost: false,
    })
}

fn scale(display: &Monitor) -> f32 {
    display.dpi.max(96) as f32 / 96.0
}

/// The display on that side of `here`.
fn beside(here: &Monitor, side: Direction, mut displays: Vec<Monitor>) -> Option<Monitor> {
    displays.sort_by_key(|m| (m.rect.x, m.rect.y));
    let at = displays.iter().position(|m| m.rect == here.rect)?;
    let next = match side {
        Direction::Left => at.checked_sub(1)?,
        Direction::Right => at + 1,
    };
    displays.into_iter().nth(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_goes_to_the_display_on_that_side_and_no_further() {
        let display = |x: i32| {
            let rect = Rect { x, y: 0, width: 1920, height: 1080 };
            Monitor { device: x.to_string(), rect, work: rect, dpi: 96, primary: x == 0 }
        };
        let all = || vec![display(0), display(1920), display(-1920)];
        let next = |from: i32, side| beside(&display(from), side, all()).map(|m| m.rect.x);
        assert_eq!((next(0, Direction::Left), next(0, Direction::Right)), (Some(-1920), Some(1920)));
        assert_eq!((next(-1920, Direction::Left), next(1920, Direction::Right)), (None, None));
    }
}
