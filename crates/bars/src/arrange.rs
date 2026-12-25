//! Where windows go on the screen: a part of it, a zone of one's own, the next display, or where
//! one was let go. The launcher's commands, the Windows key with the arrows, a preview that is
//! dragged out of the dock and a window that is dragged itself put them there.

use glaze_desktop::{Monitor, Rect};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    FirstThird,
    CenterThird,
    LastThird,
    FirstTwoThirds,
    LastTwoThirds,
    Full,
    AlmostFull,
    Center,
}

/// The arrow keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrow {
    Left,
    Right,
    Up,
    Down,
}

/// The room left around windows, in px at 100 %, and the zones, as the person set them.
pub fn chosen() -> glaze_config::ArrangeConfig {
    glaze_config::Config::load().map(|c| c.arrange).unwrap_or_default()
}

impl Place {
    const ALL: [Self; 16] = [
        Self::LeftHalf,
        Self::RightHalf,
        Self::TopHalf,
        Self::BottomHalf,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::FirstThird,
        Self::CenterThird,
        Self::LastThird,
        Self::FirstTwoThirds,
        Self::LastTwoThirds,
        Self::Full,
        Self::AlmostFull,
        Self::Center,
    ];

    /// Where an arrow takes a window from `from`; none is anywhere else. The same arrow again
    /// goes through the widths of that side, another one to its corners and to the other side.
    pub fn after(from: Option<Self>, arrow: Arrow) -> Self {
        use Arrow::*;
        use Place::*;
        match (arrow, from) {
            (Left, Some(LeftHalf | CenterThird)) => FirstThird,
            (Left, Some(FirstThird)) => FirstTwoThirds,
            (Left, Some(LastThird)) | (Right, Some(FirstThird)) => CenterThird,
            (Left, Some(TopHalf | TopRight)) | (Up, Some(LeftHalf | FirstThird | FirstTwoThirds)) => TopLeft,
            (Left, Some(BottomHalf | BottomRight)) | (Down, Some(LeftHalf | FirstThird | FirstTwoThirds)) => BottomLeft,
            (Left, _) | (Down, Some(TopLeft)) | (Up, Some(BottomLeft)) => LeftHalf,
            (Right, Some(RightHalf | CenterThird)) => LastThird,
            (Right, Some(LastThird)) => LastTwoThirds,
            (Right, Some(TopHalf | TopLeft)) | (Up, Some(RightHalf | LastThird | LastTwoThirds)) => TopRight,
            (Right, Some(BottomHalf | BottomLeft)) | (Down, Some(RightHalf | LastThird | LastTwoThirds)) => BottomRight,
            (Right, _) | (Down, Some(TopRight)) | (Up, Some(BottomRight)) => RightHalf,
            (Up, Some(Center)) => AlmostFull,
            (Up, Some(Full | TopLeft | TopRight | BottomHalf)) => TopHalf,
            (Up, _) => Full,
            (Down, Some(Center | TopHalf | BottomLeft | BottomRight)) => BottomHalf,
            (Down, _) => Center,
        }
    }

    /// Where `window` is on `display`, if that is one of these.
    pub fn of(window: HWND, display: &Monitor) -> Option<Self> {
        // SAFETY: a read-only query; a stale handle isn't maximized.
        if unsafe { IsZoomed(window) }.as_bool() {
            return Some(Self::Full);
        }
        let shape = Shape::of(window)?;
        let (seen, gap, least) = (shape.seen, chosen().gap, shape.least(window, display));
        let near = |a: Rect, b: Rect| {
            [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height].iter().all(|d| d.abs() <= 3)
        };
        let size = (seen.width, seen.height);
        Self::ALL.into_iter().find(|p| near(p.landing(size, display).area(display, gap, least), seen))
    }
    /// Left, top, width and height, in fractions of the screen.
    pub fn area(self) -> [f32; 4] {
        const THIRD: f32 = 1.0 / 3.0;
        match self {
            Self::LeftHalf => [0.0, 0.0, 0.5, 1.0],
            Self::RightHalf => [0.5, 0.0, 0.5, 1.0],
            Self::TopHalf => [0.0, 0.0, 1.0, 0.5],
            Self::BottomHalf => [0.0, 0.5, 1.0, 0.5],
            Self::TopLeft => [0.0, 0.0, 0.5, 0.5],
            Self::TopRight => [0.5, 0.0, 0.5, 0.5],
            Self::BottomLeft => [0.0, 0.5, 0.5, 0.5],
            Self::BottomRight => [0.5, 0.5, 0.5, 0.5],
            Self::FirstThird => [0.0, 0.0, THIRD, 1.0],
            Self::CenterThird => [THIRD, 0.0, THIRD, 1.0],
            Self::LastThird => [2.0 * THIRD, 0.0, THIRD, 1.0],
            Self::FirstTwoThirds => [0.0, 0.0, 2.0 * THIRD, 1.0],
            Self::LastTwoThirds => [THIRD, 0.0, 2.0 * THIRD, 1.0],
            Self::Full => [0.0, 0.0, 1.0, 1.0],
            Self::AlmostFull => [0.05, 0.05, 0.9, 0.9],
            Self::Center => [0.2, 0.15, 0.6, 0.7],
        }
    }

    /// Where a window that is `size` large goes in `work`. Only its place changes for Center.
    fn target(self, work: Rect, size: (i32, i32), gap: i32) -> Rect {
        match self {
            Self::Center => centered(work, size),
            // Maximized, a window leaves no room.
            Self::Full | Self::AlmostFull => part(work, self.area(), 0),
            _ => part(work, self.area(), gap),
        }
    }

    /// This place for a window that is `size` large on `display`.
    pub fn landing(self, size: (i32, i32), display: &Monitor) -> Landing {
        match self {
            Self::Center => Landing::Here(centered(display.work, size)),
            place => Landing::Part(place),
        }
    }

    /// Puts `window` there on its own display.
    pub fn put(self, window: HWND) {
        if let Some(on) = display_of(window) {
            self.put_on(window, &on);
        }
    }

    pub fn put_on(self, window: HWND, display: &Monitor) {
        let Some(shape) = Shape::of(window) else { return };
        let size = shape.size_on(display);
        if self == Self::Full {
            // It fills the display its normal place is on.
            if display_of(window).as_ref() != Some(display) {
                shape.go(window, centered(display.work, size));
            }
            // SAFETY: asks another window's thread; a stale handle just fails.
            let _ = unsafe { ShowWindowAsync(window, SW_MAXIMIZE) };
            return;
        }
        self.landing(size, display).put(window, display);
    }
}

/// The part `area` of `work`, `gap` away from its edges and from the parts beside it.
fn part(work: Rect, area: [f32; 4], gap: i32) -> Rect {
    let [x, y, width, height] = area;
    // Both ends of a side: halves of the gap where another part begins.
    let side = |start: i32, span: i32, from: f32, to: f32| {
        let at = |share: f32| (span as f32 * share).round() as i32;
        let (from, to) = (at(from), at(to));
        let from = from + if from <= 1 { gap } else { gap / 2 };
        let to = to - if to >= span - 1 { gap } else { gap - gap / 2 };
        (start + from, (to - from).max(1))
    };
    let (x, width) = side(work.x, work.width, x, x + width);
    let (y, height) = side(work.y, work.height, y, y + height);
    Rect { x, y, width, height }
}

/// `to` at least as large as `least`, and then still whole on the screen.
fn fit(to: Rect, least: (i32, i32), work: Rect, gap: i32) -> Rect {
    let side = |start: i32, size: i32, least: i32, near: i32, room: i32| {
        let size = size.max(least);
        (start.min(near + room - gap - size).max(near), size)
    };
    let (x, width) = side(to.x, to.width, least.0, work.x, work.width);
    let (y, height) = side(to.y, to.height, least.1, work.y, work.height);
    Rect { x, y, width, height }
}

fn gap_on(display: &Monitor, gap: u8) -> i32 {
    i32::from(gap) * display.dpi as i32 / 96
}

fn centered(work: Rect, size: (i32, i32)) -> Rect {
    let (width, height) = (size.0.min(work.width), size.1.min(work.height));
    Rect { x: work.x + (work.width - width) / 2, y: work.y + (work.height - height) / 2, width, height }
}

/// The display `window` is on, or nearest to.
pub fn display_of(window: HWND) -> Option<Monitor> {
    let on = crate::apps::window_monitor(window);
    glaze_desktop::monitor_infos().into_iter().find(|m| crate::apps::monitor_handle(m.rect) == on)
}

/// Moves `window` to the display after its own, to the same part of it.
pub fn next_display(window: HWND) {
    let displays = glaze_desktop::monitor_infos();
    let Some(here) = display_of(window) else { return };
    let Some(at) = displays.iter().position(|m| m.rect == here.rect) else { return };
    let next = &displays[(at + 1) % displays.len()];
    if displays.len() < 2 {
        return;
    }
    // SAFETY: a read-only query; a stale handle isn't maximized.
    if unsafe { IsZoomed(window) }.as_bool() {
        return Place::Full.put_on(window, next);
    }
    if let Some(shape) = Shape::of(window) {
        let to = moved(shape.seen, here.work, next.work, shape.size_on(next));
        shape.go(window, to);
    }
}

/// Where a window `size` large at `from` in `work` goes in `to`: the same way in, whole on it.
fn moved(from: Rect, work: Rect, to: Rect, size: (i32, i32)) -> Rect {
    let (width, height) = (size.0.min(to.width), size.1.min(to.height));
    let along = |start: i32, near: i32, span: i32, new: i32, room: i32, size: i32| {
        let share = f64::from(start - near) / f64::from(span.max(1));
        (new + (f64::from(room) * share).round() as i32).clamp(new, new + room - size)
    };
    Rect {
        x: along(from.x, work.x, work.width, to.x, to.width, width),
        y: along(from.y, work.y, work.height, to.y, to.height, height),
        width,
        height,
    }
}

/// Where a window that is carried goes when it is let go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Landing {
    /// The edges and corners take it, as they take a window that is dragged by its title bar.
    Part(Place),
    /// A zone of one's own, in fractions of the work area.
    Zone([f32; 4]),
    /// Anywhere else it keeps its size.
    Here(Rect),
}

impl Landing {
    /// For the pointer at `at` over `display`, which holds the window by the point `held` of it
    /// (from 0 to 1 across and down). `size` is the window's there.
    pub fn at(at: (i32, i32), held: (f32, f32), size: (i32, i32), display: &Monitor) -> Self {
        let work = display.work;
        let near = (10 * display.dpi / 96) as i32;
        let (left, right) = (at.0 < work.x + near, at.0 >= work.x + work.width - near);
        let (up, down) = (at.1 < work.y + work.height / 5, at.1 >= work.y + work.height * 4 / 5);
        let part = match (left, right) {
            (true, _) if up => Some(Place::TopLeft),
            (true, _) if down => Some(Place::BottomLeft),
            (true, _) => Some(Place::LeftHalf),
            (_, true) if up => Some(Place::TopRight),
            (_, true) if down => Some(Place::BottomRight),
            (_, true) => Some(Place::RightHalf),
            _ => (at.1 < work.y + near).then_some(Place::Full),
        };
        part.map_or_else(
            || {
                let (width, height) = (size.0.min(work.width), size.1.min(work.height));
                let from = |at: i32, held: f32, size: i32| at - (held * size as f32).round() as i32;
                Self::Here(Rect {
                    x: from(at.0, held.0, width).clamp(work.x, work.x + work.width - width),
                    y: from(at.1, held.1, height).clamp(work.y, work.y + work.height - height),
                    width,
                    height,
                })
            },
            Self::Part,
        )
    }

    /// The zone at `at`: the smallest one there, else the one whose middle is nearest.
    pub fn zone(at: (i32, i32), display: &Monitor, zones: &[[f32; 4]]) -> Option<Self> {
        let work = display.work;
        let (x, y) = (
            (at.0 - work.x) as f32 / work.width.max(1) as f32,
            (at.1 - work.y) as f32 / work.height.max(1) as f32,
        );
        let rank = |&[left, top, width, height]: &[f32; 4]| {
            let inside = (left..left + width).contains(&x) && (top..top + height).contains(&y);
            let far = (x - left - width / 2.0).hypot(y - top - height / 2.0);
            // A place in a zone comes before any distance to one.
            if inside { width * height - 2.0 } else { far }
        };
        zones.iter().copied().min_by(|a, b| rank(a).total_cmp(&rank(b))).map(Self::Zone)
    }

    /// The same part of `to` as `window` has of its own display.
    pub fn beside(window: HWND, to: &Monitor) -> Option<Self> {
        let (here, shape) = (display_of(window)?, Shape::of(window)?);
        Some(Self::Here(moved(shape.seen, here.work, to.work, shape.size_on(to))))
    }

    /// What it covers of `display`, with this much room left around windows, for one that is no
    /// smaller than `least` ([`Shape::least`]).
    pub fn area(self, display: &Monitor, gap: u8, least: (i32, i32)) -> Rect {
        let (work, gap) = (display.work, gap_on(display, gap));
        match self {
            Self::Part(place) => fit(place.target(work, (0, 0), gap), least, work, gap),
            Self::Zone(area) => fit(part(work, area, gap), least, work, gap),
            Self::Here(rect) => rect,
        }
    }

    pub fn put(self, window: HWND, display: &Monitor) {
        match self {
            Self::Part(Place::Full) => Place::Full.put_on(window, display),
            _ => {
                if let Some(shape) = Shape::of(window) {
                    shape.go(window, self.area(display, chosen().gap, shape.least(window, display)));
                }
            }
        }
    }
}

/// A window's size and frame when it is neither minimized nor maximized.
pub struct Shape {
    /// What is seen of it. Windows adds an invisible border for resizing, which must stay outside.
    seen: Rect,
    /// That border: left, top, right, bottom.
    border: [i32; 4],
    resizes: bool,
    /// Its place is told in the coordinates of the screen: Windows counts others from the work area.
    tool: bool,
    dpi: u32,
}

impl Shape {
    pub fn of(window: HWND) -> Option<Self> {
        let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        let mut outer = RECT::default();
        // SAFETY: read-only queries of another window into locals; a stale handle fails them.
        unsafe {
            GetWindowPlacement(window, &mut placement).ok()?;
            let style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
            let resizes = style & WS_THICKFRAME.0 != 0;
            let tool = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let dpi = GetDpiForWindow(window).max(96);
            let border = if IsIconic(window).as_bool() || IsZoomed(window).as_bool() {
                outer = placement.rcNormalPosition;
                if !tool {
                    let (x, y) = bars_before(outer.into());
                    outer = RECT { left: outer.left + x, top: outer.top + y, right: outer.right + x, bottom: outer.bottom + y };
                }
                let metric = |of| GetSystemMetricsForDpi(of, dpi);
                let side = match style & WS_CAPTION.0 == WS_CAPTION.0 {
                    // One line of this border is seen.
                    _ if resizes => metric(SM_CXFRAME) + metric(SM_CXPADDEDBORDER) - 1,
                    true => metric(SM_CXFIXEDFRAME) + metric(SM_CXPADDEDBORDER),
                    false => 0,
                };
                [side, 0, side, side]
            } else {
                GetWindowRect(window, &mut outer).ok()?;
                let mut seen = RECT::default();
                let size = size_of::<RECT>() as u32;
                match DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut seen).cast(), size) {
                    Ok(()) => [seen.left - outer.left, seen.top - outer.top, outer.right - seen.right, outer.bottom - seen.bottom],
                    Err(_) => [0; 4],
                }
            };
            let [left, top, right, bottom] = border;
            let seen = RECT { left: outer.left + left, top: outer.top + top, right: outer.right - right, bottom: outer.bottom - bottom };
            Some(Self { seen: seen.into(), border, resizes, tool, dpi })
        }
    }

    /// What is seen of the window, where it is.
    pub fn seen(&self) -> Rect {
        self.seen
    }

    /// What is seen of it on `display`, which may be larger or smaller than its own.
    pub fn size_on(&self, display: &Monitor) -> (i32, i32) {
        let scaled = |v: i32| (i64::from(v) * i64::from(display.dpi) / i64::from(self.dpi)) as i32;
        (scaled(self.seen.width), scaled(self.seen.height))
    }

    /// The smallest that is seen of `window` on `display`. Asks the window, for a moment at most.
    pub fn least(&self, window: HWND, display: &Monitor) -> (i32, i32) {
        if !self.resizes {
            return (0, 0);
        }
        let mut info = MINMAXINFO::default();
        // SAFETY: Windows copies this message's structure to the other process and back; `info`
        // outlives the call, which gives up on a window that hangs.
        unsafe {
            let to = LPARAM(&raw mut info as isize);
            SendMessageTimeoutW(window, WM_GETMINMAXINFO, WPARAM(0), to, SMTO_ABORTIFHUNG, 150, None);
        }
        let [left, top, right, bottom] = self.border;
        let scaled = |v: i32| (i64::from(v.max(0)) * i64::from(display.dpi) / i64::from(self.dpi)) as i32;
        (scaled(info.ptMinTrackSize.x - left - right), scaled(info.ptMinTrackSize.y - top - bottom))
    }

    /// Puts what is seen of `window` at `to`, without bringing it to the front. One that can't be resized goes in
    /// the middle of it. The window does it when it gets to it, so one that hangs holds up nothing.
    /// Returns whether Windows allowed it: not for a window that runs as administrator.
    pub(crate) fn go(&self, window: HWND, to: Rect) -> bool {
        let to = if self.resizes { to } else { centered(to, (self.seen.width, self.seen.height)) };
        let [left, top, right, bottom] = self.border;
        let mut outer =
            RECT { left: to.x - left, top: to.y - top, right: to.x + to.width + right, bottom: to.y + to.height + bottom };
        if !self.tool {
            let (x, y) = bars_before(to);
            outer = RECT { left: outer.left - x, top: outer.top - y, right: outer.right - x, bottom: outer.bottom - y };
        }
        let placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            flags: WPF_ASYNCWINDOWPLACEMENT,
            showCmd: SW_SHOWNOACTIVATE.0 as u32,
            ptMinPosition: Default::default(),
            ptMaxPosition: Default::default(),
            rcNormalPosition: outer,
        };
        // Twice: on a display of another scale the first makes it resize itself.
        for _ in 0..2 {
            // SAFETY: `placement` has its length set and outlives the call; a stale handle just fails.
            if let Err(e) = unsafe { SetWindowPlacement(window, &placement) } {
                log::info!("the window could not be moved: {e}");
                return false;
            }
        }
        true
    }
}

/// How far the work area begins from the left and the top of the display that `rect` is on.
/// Windows counts the normal place of most windows from there.
fn bars_before(rect: Rect) -> (i32, i32) {
    let (x, y) = rect.center();
    let displays = glaze_desktop::monitor_infos();
    displays.iter().find(|m| m.rect.contains_point(x, y)).map_or((0, 0), |m| (m.work.x - m.rect.x, m.work.y - m.rect.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect { x, y, width, height }
    }

    const WORK: Rect = at(0, 40, 1920, 1040);

    #[test]
    fn the_parts_of_a_screen_cover_it_without_gaps() {
        let at = |place: Place| place.target(WORK, (800, 600), 0);
        let right = |r: Rect| r.x + r.width;
        assert_eq!(right(at(Place::LeftHalf)), at(Place::RightHalf).x);
        assert_eq!(right(at(Place::FirstThird)), at(Place::CenterThird).x);
        assert_eq!(right(at(Place::CenterThird)), at(Place::LastThird).x);
        assert_eq!(right(at(Place::LastThird)), 1920);
        assert_eq!(at(Place::TopLeft).y + at(Place::TopLeft).height, at(Place::BottomLeft).y);
        assert_eq!(at(Place::Center), super::tests::at(560, 260, 800, 600));
    }

    #[test]
    fn room_is_left_around_windows_and_shared_between_them() {
        let gap = |place: Place| place.target(WORK, (800, 600), 9);
        assert_eq!(gap(Place::LeftHalf), at(9, 49, 946, 1022));
        assert_eq!(gap(Place::RightHalf), at(964, 49, 947, 1022));
        assert_eq!(gap(Place::Full), WORK);
        let below = gap(Place::BottomLeft);
        assert_eq!(below.y - (gap(Place::TopLeft).y + gap(Place::TopLeft).height), 9);
    }

    #[test]
    fn the_arrows_go_through_widths_corners_and_sides() {
        use Arrow::*;
        let after = |arrows: &[Arrow]| arrows.iter().fold(None, |place, arrow| Some(Place::after(place, *arrow))).unwrap();
        assert_eq!(after(&[Left]), Place::LeftHalf);
        assert_eq!(after(&[Left, Left, Left]), Place::FirstTwoThirds);
        assert_eq!(after(&[Left; 4]), Place::LeftHalf);
        assert_eq!(after(&[Right; 4]), Place::RightHalf);
        assert_eq!(after(&[Left, Right]), Place::RightHalf);
        assert_eq!((after(&[Left, Up]), after(&[Up, Left, Down])), (Place::TopLeft, Place::BottomLeft));
        assert_eq!((after(&[Left, Up, Down]), after(&[Left, Up, Right])), (Place::LeftHalf, Place::TopRight));
        assert_eq!((after(&[Up]), after(&[Up, Up]), after(&[Up, Down])), (Place::Full, Place::TopHalf, Place::Center));
        assert_eq!((after(&[Down, Down]), after(&[Down, Up, Up])), (Place::BottomHalf, Place::Full));
        assert_eq!(after(&[Left, Left, Right, Right]), Place::LastThird);
        // Every place can be left again.
        for place in Place::ALL {
            for arrow in [Left, Right, Up, Down] {
                assert_ne!(Place::after(Some(place), arrow), place, "{place:?} {arrow:?}");
            }
        }
    }

    #[test]
    fn a_window_stays_whole_on_the_next_display() {
        assert_eq!(moved(at(1200, 500, 800, 600), WORK, at(1920, 0, 1280, 720), (800, 600)), at(2400, 120, 800, 600));
    }

    #[test]
    fn a_carried_window_lands_as_a_dragged_one_does() {
        let display =
            Monitor { device: String::new(), rect: at(0, 0, 1920, 1080), work: WORK, dpi: 96, primary: true };
        let land = |x, y| Landing::at((x, y), (0.25, 0.5), (800, 600), &display);
        assert_eq!(land(1000, 560), Landing::Here(at(800, 260, 800, 600)));
        // Whole on the screen, wherever it is let go.
        assert_eq!(land(60, 1000), Landing::Here(at(0, 480, 800, 600)));
        assert_eq!(land(4, 560), Landing::Part(Place::LeftHalf));
        assert_eq!(land(1919, 100), Landing::Part(Place::TopRight));
        assert_eq!(land(1919, 1000), Landing::Part(Place::BottomRight));
        // The top bar is part of the screen's edge.
        assert_eq!((land(900, 0), land(900, 45)), (Landing::Part(Place::Full), Landing::Part(Place::Full)));
        assert_eq!(land(4, 560).area(&display, 0, (0, 0)), at(0, 40, 960, 1040));
        // Of zones that lie over each other the smaller one is meant.
        let zones = [[0.0, 0.0, 0.5, 1.0], [0.1, 0.4, 0.2, 0.2], [0.6, 0.0, 0.4, 1.0]];
        let zone = |x, y| Landing::zone((x, y), &display, &zones).unwrap();
        assert_eq!((zone(20, 60), zone(300, 560)), (Landing::Zone(zones[0]), Landing::Zone(zones[1])));
        assert_eq!(zone(1140, 560), Landing::Zone(zones[2]));
        assert_eq!(zone(1400, 560).area(&display, 0, (0, 0)), at(1152, 40, 768, 1040));
        // One that can't be that small stays whole on the screen.
        assert_eq!(zone(1400, 560).area(&display, 10, (1000, 300)), at(910, 50, 1000, 1020));
        assert_eq!(land(1919, 1000).area(&display, 0, (500, 700)), at(960, 380, 960, 700));
        assert_eq!(Landing::zone((0, 0), &display, &[]), None);
    }

    /// A real window, which nobody sees: it is wholly transparent, has no taskbar button and is
    /// never in front.
    #[test]
    fn a_window_goes_where_it_is_put_from_any_state() {
        use windows::Win32::Foundation::COLORREF;
        use windows::core::w;
        let screen = glaze_desktop::monitor_infos().into_iter().find(|m| m.primary).unwrap();
        for resizes in [true, false] {
            let style = if resizes { WS_OVERLAPPEDWINDOW } else { WS_CAPTION | WS_SYSMENU };
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
            // SAFETY: windows of this test's own, on its own thread, destroyed at its end.
            let (owner, window) = unsafe {
                let owner = CreateWindowExW(Default::default(), w!("STATIC"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).unwrap();
                let window = CreateWindowExW(ex, w!("STATIC"), None, style, 200, 200, 500, 400, Some(owner), None, None, None).unwrap();
                SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA).unwrap();
                (owner, window)
            };
            let seen = || Shape::of(window).unwrap().seen;
            let half = Place::RightHalf.target(screen.work, (0, 0), 0);
            for from in ["normal", "minimized", "maximized"] {
                // SAFETY: as above. SW_MAXIMIZE would also ask for the front.
                unsafe {
                    let _ = match from {
                        "normal" => ShowWindow(window, SW_SHOWNOACTIVATE).as_bool(),
                        "minimized" => ShowWindow(window, SW_SHOWMINNOACTIVE).as_bool(),
                        _ => SetWindowLongPtrW(window, GWL_STYLE, GetWindowLongPtrW(window, GWL_STYLE) | WS_MAXIMIZE.0 as isize) != 0,
                    };
                    assert_eq!((IsIconic(window).as_bool(), IsZoomed(window).as_bool()), (from == "minimized", from == "maximized"));
                }
                Place::RightHalf.put(window);
                // SAFETY: as above.
                assert!(unsafe { !IsIconic(window).as_bool() && !IsZoomed(window).as_bool() }, "{from}");
                let now = seen();
                if resizes {
                    assert_eq!(now, half, "{from}");
                } else {
                    assert_eq!(now, centered(half, (now.width, now.height)), "{from}");
                    assert!(now.width < 520 * screen.dpi as i32 / 96, "it keeps its size");
                }
            }
            // SAFETY: as above.
            unsafe {
                DestroyWindow(window).unwrap();
                DestroyWindow(owner).unwrap();
            }
        }
    }
}
