//! Which part of a row of windows is on the screen: a small track at the lower edge of the top bar,
//! while something of the row is beyond the screen.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use glaze_config::tiling::{Axis, Layout, Style};
use glaze_ui::{Op, Rect, Rgba};

/// A display and what of its row is seen: from and to, 0..=1.
type Tracks = Vec<(String, f32, f32)>;

static TRACKS: Mutex<Tracks> = Mutex::new(Vec::new());
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Another number after each change.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

fn set(tracks: Tracks) {
    let mut now = TRACKS.lock().unwrap_or_else(PoisonError::into_inner);
    if *now != tracks {
        *now = tracks;
        REVISION.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn clear() {
    set(Vec::new());
}

pub fn publish(layout: &Layout, displays: &[glaze_desktop::Monitor]) {
    if layout.settings.style != Style::Scroll {
        return clear();
    }
    let targets = layout.targets();
    let track = |m: &glaze_config::tiling::Monitor| {
        let display = displays.iter().find(|d| f64::from(d.rect.x) == m.full.x && f64::from(d.rect.y) == m.full.y)?;
        let row = m.axis == Axis::Horizontal;
        let (first, last) = if row { (m.area.x, m.area.x + m.area.w) } else { (m.area.y, m.area.y + m.area.h) };
        let ends = targets.iter().filter(|t| t.workspace == m.active && !t.floating).map(|t| t.rect);
        let ends = ends.map(|r| if row { (r.x, r.x + r.w) } else { (r.y, r.y + r.h) });
        let (from, to) = ends.reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))?;
        let (from, to) = (from.min(first), to.max(last));
        let part = |v: f64| ((v - from) / (to - from)) as f32;
        (part(last) - part(first) < 0.995).then(|| (display.device.clone(), part(first), part(last)))
    };
    set(layout.monitors.iter().filter_map(track).collect());
}

/// The bar gets no higher for it.
pub fn draw(frame: &mut crate::bars::view::Frame, device: &str, scale: f32, color: Rgba) {
    let tracks = TRACKS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((_, from, to)) = tracks.iter().find(|(d, ..)| d == device) else { return };
    // A bar without a plate has no shape.
    let all = Rect::new(0.0, 0.0, frame.size.0 as f32, frame.size.1 as f32);
    let body = frame.shapes.first().map_or(all, |(body, _)| *body);
    let width = (64.0 * scale).min(body.width() * 0.3);
    let (x, y) = (body.left + (body.width() - width) / 2.0, body.bottom - 4.0 * scale);
    let mut line = |from: f32, to: f32, color: Rgba| {
        let rect = Rect::new(x + width * from, y, width * (to - from), 2.0 * scale);
        frame.list.ops.push(Op::Fill { rect, radius: scale, color });
    };
    line(0.0, 1.0, color.with_alpha(0.2));
    line(*from, *to, color.with_alpha(0.75));
}

#[cfg(test)]
mod tests {
    use glaze_config::tiling::{Constraints, Rect, Settings, WindowId};
    use glaze_desktop::{Monitor, Rect as Screen};

    use super::*;

    #[test]
    fn the_track_shows_only_while_something_is_beyond_the_screen() {
        let screen = Screen { x: 0, y: 0, width: 1200, height: 800 };
        let display = Monitor { device: "one".into(), rect: screen, work: screen, dpi: 96, primary: true };
        let area = Rect { x: 0.0, y: 0.0, w: 1200.0, h: 800.0 };
        let mut layout = Layout::new(Settings { style: Style::Scroll, ..Default::default() });
        layout.add_monitor("test".into(), area, area, 1.0);
        let mut track = |id| {
            layout.insert(WindowId(id), Constraints::default(), None, None, true);
            publish(&layout, std::slice::from_ref(&display));
            TRACKS.lock().unwrap().clone()
        };
        assert!(track(1).is_empty());
        track(2);
        let seen = track(4);
        assert_eq!(seen.len(), 1);
        // The last one of the row has the focus.
        assert!(seen[0].1 > 0.0 && (seen[0].2 - 1.0).abs() < 0.02);
        clear();
        assert!(TRACKS.lock().unwrap().is_empty());
    }
}
