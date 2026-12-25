//! The frame that shows what of the screen a window gets, before it is there: for the arrows with
//! the Windows key, a window that is dragged, and one that is dragged out of the dock.

use std::time::{Duration, Instant};

use anyhow::Result;
use glaze_desktop::Rect as Screen;
use glaze_ui::{DisplayList, Kind, Op, Rect, Rgba, Role, Surface, Ui};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};

const TAKES: Duration = Duration::from_millis(140);
const FRAME: Duration = Duration::from_millis(16);

/// What is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub area: Screen,
    /// The other zones that the window could have.
    pub zones: Vec<Screen>,
    pub scale: f32,
    pub accent: Rgba,
}

/// Click-through. Its window exists only while something is shown.
#[derive(Default)]
pub struct Plate {
    shown: Option<Shown>,
}

struct Shown {
    surface: Surface,
    frame: Frame,
    /// Where the frame came from, and when it left there.
    from: Option<(Screen, Instant)>,
}

impl Plate {
    /// Shows `frame`, under the window `below` if there is one. It slides there from where it is,
    /// or first from `from`; without that it is there at once.
    pub fn show(&mut self, ui: &mut Ui, frame: Frame, below: Option<HWND>, from: Option<Screen>) -> Result<()> {
        let now = Instant::now();
        let fresh = self.shown.is_none();
        let shown = match &mut self.shown {
            Some(shown) if shown.frame == frame => return Ok(()),
            Some(shown) => {
                shown.from = from.map(|_| (shown.at(now), now));
                shown.frame = frame;
                shown
            }
            None => {
                let surface = Surface::new(Kind::Popup { activate: false }, "Where the window goes", Role::Group)?;
                surface.set_click_through(true);
                self.shown.insert(Shown { surface, frame, from: from.map(|from| (from, now)) })
            }
        };
        shown.paint(ui, now)?;
        if fresh {
            shown.surface.show();
        }
        if let Some(below) = below {
            // SAFETY: puts a window of ours right under another; a stale one just fails.
            let _ = unsafe {
                SetWindowPos(shown.surface.hwnd(), Some(below), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)
            };
        }
        Ok(())
    }

    pub fn hide(&mut self) {
        self.shown = None;
    }

    #[cfg(test)]
    pub fn is_visible(&self) -> bool {
        self.shown.as_ref().is_some_and(|s| s.surface.is_visible())
    }

    pub fn due(&self) -> Option<Instant> {
        self.shown.as_ref().filter(|s| s.from.is_some()).map(|_| Instant::now() + FRAME)
    }

    pub fn tick(&mut self, ui: &mut Ui, now: Instant) {
        if let Some(shown) = self.shown.as_mut().filter(|s| s.from.is_some())
            && let Err(e) = shown.paint(ui, now)
        {
            log::warn!("where the window goes: {e:#}");
            self.shown = None;
        }
    }
}

impl Shown {
    /// Where the frame is at `now`.
    fn at(&self, now: Instant) -> Screen {
        let to = self.frame.area;
        let Some((from, left)) = self.from else { return to };
        let gone = ((now - left).as_secs_f32() / TAKES.as_secs_f32()).min(1.0);
        let eased = 1.0 - (1.0 - gone).powi(3);
        let along = |from: i32, to: i32| from + ((to - from) as f32 * eased).round() as i32;
        Screen {
            x: along(from.x, to.x),
            y: along(from.y, to.y),
            width: along(from.width, to.width),
            height: along(from.height, to.height),
        }
    }

    fn paint(&mut self, ui: &mut Ui, now: Instant) -> Result<()> {
        self.from = self.from.filter(|(_, left)| now - *left < TAKES);
        let area = self.at(now);
        // The window is as large as all of it, and stays so while the frame slides.
        let mut all = self.frame.zones.clone();
        all.extend([area, self.frame.area]);
        all.extend(self.from.map(|(from, _)| from));
        let around = all.into_iter().reduce(union).unwrap_or(area);
        let size = (around.width.max(1) as u32, around.height.max(1) as u32);
        self.surface.present(ui, (around.x, around.y), size, self.frame.list(area, around))?;
        Ok(())
    }
}

impl Frame {
    /// The frame at `area` and the other zones, in a window at `around`.
    pub fn list(&self, area: Screen, around: Screen) -> DisplayList {
        let mut list = DisplayList::default();
        let width = (2.0 * self.scale).round();
        let radius = 8.0 * self.scale;
        let mut add = |at: Screen, fill: Rgba, line: Rgba| {
            let rect = Rect::new((at.x - around.x) as f32, (at.y - around.y) as f32, at.width as f32, at.height as f32)
                .inflate(-width / 2.0);
            list.ops.push(Op::Fill { rect, radius, color: fill });
            list.ops.push(Op::Stroke { rect, radius, width, color: line });
        };
        for zone in &self.zones {
            add(*zone, Rgba::new(0.1, 0.1, 0.12, 0.28), Rgba::new(1.0, 1.0, 1.0, 0.35));
        }
        add(area, self.accent.with_alpha(0.18), self.accent.with_alpha(0.75));
        list
    }
}

fn union(a: Screen, b: Screen) -> Screen {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Screen {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}
