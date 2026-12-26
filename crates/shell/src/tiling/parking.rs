//! Windows that aren't on the screen at the moment wait beside all displays: hidden or minimized
//! they would leave the dock and Alt+Tab.

use glaze_config::tiling::Rect;
use glaze_desktop::Monitor;

pub fn area(r: glaze_desktop::Rect) -> Rect {
    Rect { x: f64::from(r.x), y: f64::from(r.y), w: f64::from(r.width), h: f64::from(r.height) }
}

/// What all displays cover together.
pub fn all(displays: &[Monitor]) -> Option<Rect> {
    displays.iter().map(|m| area(m.rect)).reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        let (right, bottom) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
        Rect { x, y, w: right - x, h: bottom - y }
    })
}

/// A window's shadow is on no display from here.
const AWAY: f64 = 128.0;

/// Beside `all`, and on another side of it where a window's coordinates would end.
pub fn park(all: Rect, window: Rect) -> Rect {
    let (right, bottom, left) = (all.x + all.w + AWAY, all.y + all.h + AWAY, all.x - window.w - AWAY);
    if right + window.w < 32767.0 {
        Rect { x: right, y: all.y, ..window }
    } else if left >= -32768.0 {
        Rect { x: left, y: all.y, ..window }
    } else {
        Rect { x: all.x, y: bottom, ..window }
    }
}
