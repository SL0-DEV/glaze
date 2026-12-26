//! Where the picture of a window ends that isn't on the screen afterwards: beside its display, on the
//! side that it leaves to. (The window itself is parked elsewhere.)

use glaze_config::tiling::{Axis, Direction, Layout, Rect, Target};

/// `rect` right outside `display` on that side, or where it is, if that is farther.
fn outside(mut rect: Rect, display: Rect, side: Direction, gap: f64) -> Rect {
    match side {
        Direction::Left => rect.x = rect.x.min(display.x - rect.w - gap),
        Direction::Right => rect.x = rect.x.max(display.x + display.w + gap),
        Direction::Up => rect.y = rect.y.min(display.y - rect.h - gap),
        Direction::Down => rect.y = rect.y.max(display.y + display.h + gap),
    }
    rect
}

/// Windows leave along the row they are in, and whole workspaces across it.
pub fn end(layout: &Layout, target: &Target) -> Rect {
    let mut rect = target.rect;
    if target.visible {
        return rect;
    }
    let Some((mi, wi)) = layout.locate(target.window) else { return rect };
    let m = &layout.monitors[mi];
    let (row, gap) = (m.axis == Axis::Horizontal, layout.settings.gaps * m.scale);
    let active = m.workspaces.iter().position(|w| w.id == m.active).unwrap_or(wi);
    let across = |before: bool| match (row, before) {
        (true, true) => Direction::Up,
        (true, false) => Direction::Down,
        (false, true) => Direction::Left,
        (false, false) => Direction::Right,
    };
    if wi != active {
        let far = wi as f64 - active as f64;
        if row {
            rect.y += far * m.full.h;
        } else {
            rect.x += far * m.full.w;
        }
        return outside(rect, m.full, across(wi < active), gap);
    }
    let a = m.area;
    let side = if row && rect.x < a.x {
        Direction::Left
    } else if row && rect.x + rect.w > a.x + a.w {
        Direction::Right
    } else if !row && rect.y < a.y {
        Direction::Up
    } else if !row && rect.y + rect.h > a.y + a.h {
        Direction::Down
    } else {
        // A tab that isn't the one in front has the same place as that one.
        let before = m.workspaces[wi].columns.iter().any(|c| {
            c.tiles.iter().position(|t| t.id == target.window).is_some_and(|i| i < c.active)
        });
        across(before)
    };
    outside(rect, m.full, side, gap)
}

#[cfg(test)]
mod tests {
    use glaze_config::tiling::{Command, Constraints, Settings, Style, WindowId};

    use super::*;

    /// The end of the first window's picture after `last`, on a display of this size with `n` windows.
    fn end_of_first(w: f64, h: f64, n: u64, last: Option<Command>) -> (Rect, Rect) {
        let display = Rect { x: 0.0, y: 0.0, w, h };
        let mut layout = Layout::new(Settings { style: Style::Scroll, ..Default::default() });
        layout.add_monitor("test".into(), display, display, 1.0);
        for id in 1..=n {
            layout.insert(WindowId(id), Constraints::default(), None, None, true);
        }
        last.map(|c| layout.command(c));
        let first = layout.targets().into_iter().find(|t| t.window == WindowId(1)).unwrap();
        assert!(!first.visible);
        (end(&layout, &first), first.rect)
    }

    #[test]
    fn a_picture_leaves_along_the_row_and_a_workspace_across_it() {
        let (end, _) = end_of_first(1200.0, 800.0, 3, None);
        assert!(end.x + end.w <= 0.0);
        let (end, _) = end_of_first(800.0, 1200.0, 3, None);
        assert!(end.y + end.h <= 0.0);
        let (end, place) = end_of_first(1200.0, 800.0, 1, Some(Command::Workspace(Direction::Down)));
        assert!(end.y + end.h <= 0.0 && end.x == place.x);
    }
}
