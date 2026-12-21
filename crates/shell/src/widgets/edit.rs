//! Grid placement and edit chrome. Layout is committed only at the end of a gesture; a rejected
//! drop leaves the saved layout intact. Motion itself stays in physical pixels, at display rate.
use glaze_bars::config::{BarsConfig, DockPosition, TopPosition};
use glaze_ui::icons::Icon;
use glaze_ui::{
    Accessory, Align, ButtonKind, DisplayList, Frame, HitId, Interaction, Lead, ListRow, Op, Rect,
    Rgba, Scheme, Scroll, Text, TextField, TextRole, Theme,
};
use glaze_widgets::layout::{Grid, Instance};
use glaze_widgets::{layout::RectF, manifest::WidgetManifest};

/// Intersect the OS work area with bands derived from config, even if appbar registration
/// failed. An autohiding dock reserves nothing: widgets reach the bottom edge and the dock
/// slides over them when it shows (as on macOS). All coordinates are DIPs.
pub fn usable_area(
    area: RectF,
    work: RectF,
    bars: &BarsConfig,
    device: &str,
    primary: bool,
) -> RectF {
    let mut inset = [0.0_f64; 4]; // left, top, right, bottom
    if bars.top.enabled && bars.top.monitors.includes(device, primary) {
        inset[if bars.top.position == TopPosition::Top {
            1
        } else {
            3
        }] += bars.top.band();
    }
    if bars.dock.enabled && !bars.dock.autohide && bars.dock.monitors.includes(device, primary) {
        inset[match bars.dock.position {
            DockPosition::Left => 0,
            DockPosition::Right => 2,
            DockPosition::Top => 1,
            DockPosition::Bottom => 3,
        }] += bars.dock.band();
    }
    let left = (area.x + inset[0]).max(work.x).min(area.x + area.width);
    let top = (area.y + inset[1]).max(work.y).min(area.y + area.height);
    let right = (area.x + area.width - inset[2])
        .min(work.x + work.width)
        .max(left);
    let bottom = (area.y + area.height - inset[3])
        .min(work.y + work.height)
        .max(top);
    RectF {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    }
}

/// Snaps the pointer's requested rectangle to a supported size. Top/left resizing keeps
/// the opposite edge fixed; a side handle never changes the other dimension.
pub fn resize_target(
    grid: &Grid,
    manifest: &WidgetManifest,
    cell: [u32; 2],
    size: [u32; 2],
    requested: RectF,
    edges: [bool; 4],
) -> Option<([u32; 2], [u32; 2])> {
    let (cell, size) = grid.clamp(cell, size);
    let moving = [edges[0] || edges[2], edges[1] || edges[3]];
    let desired = [
        (requested.width + grid.gap) / (grid.cell[0] + grid.gap),
        (requested.height + grid.gap) / (grid.cell[1] + grid.gap),
    ];
    let limits = [0, 1].map(|i| {
        if edges[i] {
            cell[i] + size[i]
        } else {
            [grid.cols, grid.rows][i].saturating_sub(cell[i])
        }
    });
    // A side handle keeps the other dimension; every size from min to max is allowed.
    let desired = [0, 1].map(|i| if moving[i] { desired[i] } else { f64::from(size[i]) });
    let next = if manifest.resizable {
        manifest.fit_size(desired, limits)?
    } else {
        size
    };
    let at = [0, 1].map(|i| {
        if edges[i] {
            cell[i] + size[i] - next[i]
        } else {
            cell[i]
        }
    });
    Some((at, next))
}

/// Shift-arrow grows or shrinks one cell along `axis`; None at the widget's min or max.
pub fn nudge_size(
    manifest: &WidgetManifest,
    size: [u32; 2],
    axis: usize,
    delta: i32,
    limits: [u32; 2],
) -> Option<[u32; 2]> {
    if !manifest.resizable {
        return None;
    }
    let mut requested = size;
    requested[axis] = size[axis].saturating_add_signed(delta);
    manifest
        .fit_size(requested.map(f64::from), limits)
        .filter(|&next| next != size)
}

/// Clamps a physical pointer-following rectangle inside `bounds`, shrinking only when
/// `bounds` itself is smaller than `rect`.
pub fn clamp_rect(rect: Rect, bounds: Rect) -> Rect {
    let w = rect.width().min(bounds.width().max(0.0));
    let h = rect.height().min(bounds.height().max(0.0));
    Rect::new(
        rect.left.clamp(bounds.left, (bounds.right - w).max(bounds.left)),
        rect.top.clamp(bounds.top, (bounds.bottom - h).max(bounds.top)),
        w,
        h,
    )
}

/// Target monitor for a pointer drag: the monitor containing `pointer`, else the nearest
/// monitor (preventing dead-zone snap-backs between mismatched display heights), else `fallback`.
pub fn drag_monitor(
    monitors: &[glaze_desktop::Monitor],
    pointer: (i32, i32),
    fallback: usize,
) -> usize {
    if let Some(index) = monitors
        .iter()
        .position(|m| m.rect.contains_point(pointer.0, pointer.1))
    {
        return index;
    }
    monitors
        .iter()
        .enumerate()
        .min_by_key(|(_, m)| {
            let r = m.rect;
            let max_x = r.x.saturating_add(r.width.saturating_sub(1)).max(r.x);
            let max_y = r.y.saturating_add(r.height.saturating_sub(1)).max(r.y);
            let dx = i64::from(pointer.0 - pointer.0.clamp(r.x, max_x));
            let dy = i64::from(pointer.1 - pointer.1.clamp(r.y, max_y));
            dx * dx + dy * dy
        })
        .map_or(fallback, |(i, _)| i)
}

/// Places a dragged widget of `size` (target monitor physical pixels) so the original relative
/// grab point stays under `pointer` across DPI or grid transitions, clamped to `bounds`.
pub fn drag_move_rect(
    original: Rect,
    start: (i32, i32),
    pointer: (i32, i32),
    size: (f32, f32),
    bounds: Rect,
) -> Rect {
    let fx = if original.width() > 0.0 {
        ((start.0 as f32 - original.left) / original.width()).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let fy = if original.height() > 0.0 {
        ((start.1 as f32 - original.top) / original.height()).clamp(0.0, 1.0)
    } else {
        0.5
    };
    clamp_rect(
        Rect::new(
            pointer.0 as f32 - fx * size.0,
            pointer.1 as f32 - fy * size.1,
            size.0,
            size.1,
        ),
        bounds,
    )
}

/// A cropped, click-through target window under the dragged widget; it never redraws the
/// monitor-sized grid. A soft wash, no outline: the label's ink where the drop fits, the
/// palette's destructive tone where it would be refused.
pub fn ghost_view(theme: &Theme, size: (u32, u32), radius: f32, valid: bool) -> DisplayList {
    let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let c = theme.color;
    let color = if valid { c.label.with_alpha(0.14) } else { c.destructive.with_alpha(0.22) };
    DisplayList {
        ops: vec![Op::Fill { rect, radius, color }],
        ..Default::default()
    }
}

/// Where the edit pill sits: top centre, or bottom centre when widgets block the top and the
/// bottom is clear.
pub fn pill_origin(bounds: Rect, size: (u32, u32), scale: f32, widgets: &[Rect]) -> (i32, i32) {
    let x = bounds.left + (bounds.width() - size.0 as f32) / 2.0;
    let top = bounds.top + 10.0 * scale;
    let bottom = (bounds.bottom - size.1 as f32 - 10.0 * scale).max(bounds.top);
    let blocked = |y| {
        let bar = Rect::new(x, y, size.0 as f32, size.1 as f32);
        widgets.iter().any(|r| r.intersects(&bar))
    };
    let y = if blocked(top) && !blocked(bottom) {
        bottom
    } else {
        top
    };
    (x.round() as i32, y.ceil() as i32)
}

pub fn overlaps(a: [u32; 2], size: [u32; 2], b: [u32; 2], other: [u32; 2]) -> bool {
    (0..2).all(|i| {
        u64::from(a[i]) < u64::from(b[i]) + u64::from(other[i])
            && u64::from(b[i]) < u64::from(a[i]) + u64::from(size[i])
    })
}
pub fn free(
    grid: &Grid,
    cell: [u32; 2],
    size: [u32; 2],
    instances: &[Instance],
    monitor: &str,
    except: Option<&str>,
) -> bool {
    grid.clamp(cell, size) == (cell, size)
        && !instances.iter().any(|i| {
            i.monitor == monitor
                && Some(i.instance.as_str()) != except
                && overlaps(cell, size, i.cell, i.size)
        })
}
pub fn vacancy(
    grid: &Grid,
    size: [u32; 2],
    instances: &[Instance],
    monitor: &str,
) -> Option<[u32; 2]> {
    (0..grid.rows)
        .flat_map(|row| (0..grid.cols).map(move |col| [col, row]))
        .find(|&cell| free(grid, cell, size, instances, monitor, None))
}

/// Reflows only instances on `monitor` affected by a bounds/size change into non-overlapping
/// cells on `grid`. Valid neighbors keep their cells; widgets that no longer fit anywhere on
/// `grid` are omitted from the shown result without mutating the saved layout.
pub fn constrain(
    grid: &Grid,
    instances: &[Instance],
    monitor: &str,
    registry: &glaze_widgets::registry::Registry,
) -> Vec<Instance> {
    let mut kept: Vec<Option<Instance>> = vec![None; instances.len()];
    let mut placed: Vec<Instance> = Vec::new();
    let mut reflow: Vec<(usize, [u32; 2], [u32; 2])> = Vec::new();
    for (index, instance) in instances.iter().enumerate() {
        if instance.monitor != monitor {
            kept[index] = Some(instance.clone());
            continue;
        }
        let Some(manifest) = registry.get(&instance.widget).map(|i| &i.manifest) else {
            continue;
        };
        let Some(size) = manifest.fit_size(instance.size.map(f64::from), [grid.cols, grid.rows])
        else {
            continue;
        };
        let (cell, size) = grid.clamp(instance.cell, size);
        if instance.cell == cell
            && instance.size == size
            && free(grid, cell, size, &placed, monitor, None)
        {
            placed.push(instance.clone());
            kept[index] = Some(instance.clone());
        } else {
            reflow.push((index, cell, size));
        }
    }
    for (index, clamped_cell, size) in reflow {
        let spot = if free(grid, clamped_cell, size, &placed, monitor, None) {
            Some(clamped_cell)
        } else {
            vacancy(grid, size, &placed, monitor)
        };
        if let Some(cell) = spot {
            let mut moved = instances[index].clone();
            moved.cell = cell;
            moved.size = size;
            placed.push(moved.clone());
            kept[index] = Some(moved);
        }
    }
    kept.into_iter().flatten().collect()
}

/// Computes the non-overlapping displayed placement of `instances` across `monitors` and their
/// corresponding `grids`, without mutating the saved layout:
/// 1. Home instances on each connected monitor are constrained to that monitor's grid.
/// 2. Offline-display instances are placed on the primary display without colliding with home
///    widgets, skipping widgets whose minimum size cannot fit on the primary grid.
pub fn shown_instances(
    instances: &[Instance],
    monitors: &[glaze_desktop::Monitor],
    grids: &[Grid],
    registry: &glaze_widgets::registry::Registry,
) -> Vec<Instance> {
    let mut constrained = instances.to_vec();
    for (monitor, grid) in monitors.iter().zip(grids) {
        constrained = constrain(grid, &constrained, &monitor.device, registry);
    }
    let devices: Vec<String> = monitors.iter().map(|m| m.device.clone()).collect();
    let primary = monitors.iter().position(|m| m.primary).unwrap_or(0);
    let Some(main_grid) = grids.get(primary) else {
        return constrained;
    };
    let candidates: Vec<Instance> = constrained
        .into_iter()
        .filter(|i| {
            devices.contains(&i.monitor)
                || registry
                    .get(&i.widget)
                    .and_then(|w| {
                        w.manifest
                            .fit_size(i.size.map(f64::from), [main_grid.cols, main_grid.rows])
                    })
                    .is_some()
        })
        .collect();
    glaze_widgets::layout::as_shown(&candidates, &devices, primary, main_grid, |i| {
        registry
            .get(&i.widget)
            .and_then(|w| {
                w.manifest
                    .fit_size(i.size.map(f64::from), [main_grid.cols, main_grid.rows])
            })
            .unwrap_or(i.size)
    })
}
pub fn snapped(grid: &Grid, rect: Rect, scale: f64) -> ([u32; 2], [u32; 2]) {
    let cell = [
        ((rect.left as f64 / scale - grid.origin[0]) / (grid.cell[0] + grid.gap))
            .round()
            .max(0.0) as u32,
        ((rect.top as f64 / scale - grid.origin[1]) / (grid.cell[1] + grid.gap))
            .round()
            .max(0.0) as u32,
    ];
    let size = [
        ((rect.width() as f64 / scale + grid.gap) / (grid.cell[0] + grid.gap))
            .round()
            .max(1.0) as u32,
        ((rect.height() as f64 / scale + grid.gap) / (grid.cell[1] + grid.gap))
            .round()
            .max(1.0) as u32,
    ];
    grid.clamp(cell, size)
}

/// Old arranging policy: one neighbor swaps into the original cell on a move; otherwise
/// overlapped neighbors shift down, then right. Failure leaves the entire layout unchanged.
pub fn resolve(
    grid: &Grid,
    instances: &[Instance],
    id: &str,
    monitor: &str,
    cell: [u32; 2],
    size: [u32; 2],
    resize: bool,
) -> Option<Vec<Instance>> {
    if grid.clamp(cell, size) != (cell, size) {
        return None;
    }
    let original = instances.iter().find(|i| i.instance == id)?;
    let mut next = instances.to_vec();
    let moved = next.iter_mut().find(|i| i.instance == id)?;
    moved.cell = cell;
    moved.size = size;
    moved.monitor = monitor.into();
    let mut displaced: Vec<_> = next
        .iter()
        .filter(|i| {
            i.instance != id && i.monitor == monitor && overlaps(cell, size, i.cell, i.size)
        })
        .cloned()
        .collect();
    if displaced.is_empty() {
        return Some(next);
    }
    next.retain(|i| !displaced.iter().any(|d| d.instance == i.instance));
    if !resize && original.monitor == monitor && displaced.len() == 1 {
        let neighbor = &displaced[0];
        if free(grid, original.cell, neighbor.size, &next, monitor, None) {
            let mut swapped = neighbor.clone();
            swapped.cell = original.cell;
            next.push(swapped);
            return Some(
                instances
                    .iter()
                    .filter_map(|i| next.iter().find(|n| n.instance == i.instance).cloned())
                    .collect(),
            );
        }
    }
    displaced.sort_by_key(|i| (i.cell[1], i.cell[0]));
    for mut neighbor in displaced {
        let from = neighbor.cell;
        let spot = (from[0]..grid.cols)
            .flat_map(|col| {
                let first = from[1] + u32::from(col == from[0]);
                (first..grid.rows).map(move |row| [col, row])
            })
            .find(|&at| free(grid, at, neighbor.size, &next, monitor, None))?;
        neighbor.cell = spot;
        next.push(neighbor);
    }
    // Preserve instance order for predictable focus and future serialization.
    Some(
        instances
            .iter()
            .filter_map(|i| next.iter().find(|n| n.instance == i.instance).cloned())
            .collect(),
    )
}

/// Resolves an edit of `id` against displayed occupancy (`shown`) on `monitor`, then merges
/// only the intentional edit and displaced home neighbors back into `saved`. Offline fallback
/// widgets and untouched constrained neighbors keep their saved assignments.
#[allow(clippy::too_many_arguments)]
pub fn resolve_preserving(
    grid: &Grid,
    saved: &[Instance],
    shown: &[Instance],
    id: &str,
    monitor: &str,
    cell: [u32; 2],
    size: [u32; 2],
    resize: bool,
) -> Option<Vec<Instance>> {
    let resolved = resolve(grid, shown, id, monitor, cell, size, resize)?;
    if saved.len() != shown.len() || saved.len() != resolved.len() {
        return Some(resolved);
    }
    Some(
        saved
            .iter()
            .zip(shown.iter().zip(resolved.iter()))
            .map(|(saved_inst, (shown_inst, resolved_inst))| {
                if saved_inst.instance == id {
                    resolved_inst.clone()
                } else if saved_inst.monitor != monitor {
                    saved_inst.clone()
                } else if resolved_inst.cell != shown_inst.cell
                    || resolved_inst.size != shown_inst.size
                {
                    resolved_inst.clone()
                } else {
                    saved_inst.clone()
                }
            })
            .collect(),
    )
}
/// Edit mode's grid on one monitor: a faint dot at each cell corner, calm on any wallpaper.
/// The whole surface takes clicks (empty desktop: deselect, right-click: add).
pub fn grid_view(theme: &Theme, grid: &Grid, size: (u32, u32), scale: f32) -> DisplayList {
    let mut list = DisplayList::default();
    list.ops.push(Op::Fill {
        rect: Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32),
        radius: 0.0,
        color: Rgba::HIT,
    });
    let dot = (3.0 * scale).round().max(2.0);
    let color = theme.color.label.with_alpha(0.22);
    let edges = |origin: f64, cell: f64, count: u32| {
        (0..=count).map(move |i| {
            let x = origin + f64::from(i) * (cell + grid.gap);
            // Inner edges sit mid-gap; the last one on the grid's far edge.
            let x = if i == 0 { x } else if i == count { x - grid.gap } else { x - grid.gap / 2.0 };
            x as f32 * scale
        })
    };
    for y in edges(grid.origin[1], grid.cell[1], grid.rows) {
        for x in edges(grid.origin[0], grid.cell[0], grid.cols) {
            list.ops.push(Op::Fill {
                rect: Rect::new((x - dot / 2.0).round(), (y - dot / 2.0).round(), dot, dot),
                radius: dot / 2.0,
                color,
            });
        }
    }
    list
}

/// A grid click delivered above a widget needs the same local pixels as a click
/// sent straight to its HWND. Both screen coordinates and origins are physical.
pub fn route_grid_click(mut event: glaze_ui::Event, widget: Rect) -> Option<glaze_ui::Event> {
    use glaze_ui::{Event, Point};
    let (Event::Press(p, _) | Event::Release(p, _)) = &mut event else { return None };
    let screen = Point::new(p.screen.0 as f32, p.screen.1 as f32);
    if !widget.contains(screen) {
        return None;
    }
    p.at = Point::new(screen.x - widget.left, screen.y - widget.top);
    Some(event)
}

/// Hit ids of the edit pill.
pub const PILL_ADD: HitId = 1;
pub const PILL_DONE: HitId = 2;
pub const PILL_UNDO: HitId = 4;
pub const PILL_REDO: HitId = 5;
/// Hit ids of the picker: its Add button, and row `i` of the filtered list at `PICK_ROW + i`.
pub const PICK_ADD: HitId = 3;
pub const PICK_CLOSE: HitId = 6;
pub const PICK_ROW: HitId = 100;

/// The edit chrome's kit theme: the user's style, dark, and monochrome like the widgets (the
/// primary action takes the label's ink).
pub fn chrome_theme() -> Theme {
    let mut theme = Theme::new(
        glaze_ui::theme::active(),
        Scheme::Dark,
        glaze_ui::theme::SYSTEM_BLUE,
    );
    let p = &mut theme.color;
    (p.accent, p.on_accent) = (Rgba::rgb8([242; 3], 1.0), Rgba::rgb8([17, 17, 19], 1.0));
    p.accent_wash = p.accent.with_alpha(0.16);
    theme
}

/// The edit controls share the desktop's type, icons and explicit surface shape.
pub fn chrome_look(look: &glaze_config::Look, text: &Text) -> Theme {
    let mut theme = chrome_theme();
    if let Some(radius) = look.shape.corners { theme = theme.with_surface_radius(radius); }
    if let Some(edge) = look.shape.edge { theme.border = edge.then_some(theme.color.separator); }
    if let Some(font) = &look.text.font { theme.font.family = crate::look::settings::font(font, |f| text.has_family(f)).into(); }
    if let Some(icons) = crate::look::settings::icons(look, text) { theme.icons = icons; }
    theme
}

/// How the pill's status line reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    /// Keyboard and mouse hints.
    Hint,
    /// The outcome of the last action ("Removed Weather").
    Notice,
    /// Something blocks arranging (an unreadable layout, a refused move).
    Problem,
}

/// What the pill shows besides its buttons.
pub struct PillState<'a> {
    pub can_undo: bool,
    pub can_redo: bool,
    pub status: &'a str,
    pub tone: Tone,
}

/// The pill's width in design px: wide enough for its buttons and a status sentence.
const PILL_WIDTH: f32 = 440.0;

/// The edit pill that floats over the desktop: Add widget, Undo, Redo and Done, and under them
/// one status line (a hint, the last action's outcome, or what blocks arranging; problems take
/// two lines). Its size in device px.
pub fn pill(
    theme: &Theme,
    s: f32,
    hot: &Interaction,
    text: &mut Text,
    radius: Option<f32>,
    state: &PillState,
) -> (DisplayList, (u32, u32)) {
    let mut f = Frame::new(text, theme, s, hot);
    let pad = f.px(theme.metrics.pad - 4.0);
    let control = f.px(theme.metrics.control);
    let width = f.px(PILL_WIDTH);
    let line = f.line(TextRole::Footnote);
    let lines = f
        .line_count(state.status, TextRole::Footnote, width - 4.0 * pad, if state.tone == Tone::Problem { 2 } else { 1 })
        .max(1);
    let gap = f.px(6.0);
    let size = (width.ceil(), (pad * 2.0 + control + gap + line * lines as f32).ceil());
    let body = Rect::new(0.0, 0.0, size.0, size.1);
    match radius {
        Some(r) => f.surface_shaped(body, f.px(r).min(size.1 / 2.0), false),
        None => f.surface(body, false),
    };
    let inner = body.inflate(-pad);
    let (row, status) = inner.take_top(control, gap);
    let (add_w, _) = f.button_size("Add widget", true);
    let (add, rest) = row.take_left(add_w, f.px(theme.metrics.gap));
    f.button(PILL_ADD, add, "Add widget", Some(Icon::Add), ButtonKind::Gray, true);
    let (done_w, _) = f.button_size("Done", false);
    let (done, rest) = rest.take_right(done_w, f.px(theme.metrics.gap));
    f.button(PILL_DONE, done, "Done", None, ButtonKind::Filled, true);
    let icon = control;
    let (history, _) = rest.take_right(icon * 2.0 + f.px(2.0), 0.0);
    let (undo, redo) = history.take_left(icon, f.px(2.0));
    f.quiet_icon_button(PILL_UNDO, undo, Icon::Undo, "Undo (Ctrl+Z)", state.can_undo, false);
    f.quiet_icon_button(PILL_REDO, redo, Icon::Redo, "Redo (Ctrl+Y)", state.can_redo, false);
    let c = theme.color;
    let ink = match state.tone {
        Tone::Hint => c.tertiary,
        Tone::Notice => c.secondary,
        Tone::Problem => c.warning,
    };
    f.paragraph(status.left + pad, status.top, status.width() - 2.0 * pad, state.status, TextRole::Footnote, ink, lines);
    (f.list, (size.0 as u32, size.1 as u32))
}

/// A widget's quick sizes for its menu (macOS's Small, Medium and Large): two thirds of its
/// default size, the default, and four thirds, each fitted to the manifest and `limits`
/// (columns and rows from its cell to the grid's edge). Sizes that fit to the same cells show once.
pub fn size_presets(manifest: &WidgetManifest, limits: [u32; 2]) -> Vec<(&'static str, [u32; 2])> {
    if !manifest.resizable {
        return Vec::new();
    }
    let base = manifest.size.default.map(f64::from);
    let mut out: Vec<(&'static str, [u32; 2])> = Vec::new();
    for (name, k) in [("Small", 2.0 / 3.0), ("Medium", 1.0), ("Large", 4.0 / 3.0)] {
        if let Some(size) = manifest.fit_size(base.map(|v| (v * k).round()), limits)
            && out.iter().all(|(_, s)| *s != size)
        {
            out.push((name, size));
        }
    }
    out
}

/// Tab order for selecting widgets: reading order per monitor, monitors in their given order.
/// The one after `current` (`step` 1) or before it (-1), wrapping; the first or last without one.
pub fn step_selection(order: &[String], current: Option<&str>, step: i32) -> Option<String> {
    if order.is_empty() {
        return None;
    }
    let n = order.len() as i32;
    let next = match current.and_then(|id| order.iter().position(|o| o == id)) {
        Some(i) => (i as i32 + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    Some(order[next as usize].clone())
}

/// The display an arrow key leaves `from` towards (`axis` 0 is horizontal, `delta` the
/// direction): the nearest one wholly on that side that shares some of `from`'s span.
pub fn beyond(rects: &[glaze_desktop::Rect], from: usize, axis: usize, delta: i32) -> Option<usize> {
    let a = rects.get(from)?;
    let span = |r: &glaze_desktop::Rect| if axis == 0 { (r.y, r.y + r.height) } else { (r.x, r.x + r.width) };
    let along = |r: &glaze_desktop::Rect| if axis == 0 { (r.x, r.x + r.width) } else { (r.y, r.y + r.height) };
    let ((lo, hi), (start, end)) = (span(a), along(a));
    rects
        .iter()
        .enumerate()
        .filter(|&(i, r)| {
            let ((l, h), (s, e)) = (span(r), along(r));
            i != from && l < hi && lo < h && if delta < 0 { e <= start } else { s >= end }
        })
        .min_by_key(|(_, r)| {
            let (s, e) = along(r);
            if delta < 0 { start - e } else { s - end }
        })
        .map(|(i, _)| i)
}

/// The free spot nearest a duplicate's original: right of it, then below, left and above,
/// else the first free spot on the monitor.
pub fn beside(
    grid: &Grid,
    cell: [u32; 2],
    size: [u32; 2],
    instances: &[Instance],
    monitor: &str,
) -> Option<[u32; 2]> {
    let [x, y] = cell;
    [
        Some([x + size[0], y]),
        Some([x, y + size[1]]),
        x.checked_sub(size[0]).map(|x| [x, y]),
        y.checked_sub(size[1]).map(|y| [x, y]),
    ]
    .into_iter()
    .flatten()
    .find(|&at| free(grid, at, size, instances, monitor, None))
    .or_else(|| vacancy(grid, size, instances, monitor))
}

/// A widget the picker offers.
pub struct Choice {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    /// Its default size in cells.
    pub size: [u32; 2],
}

/// The picker's groups, in order; anything else lands after them, then "Other".
const CATEGORIES: [&str; 6] = ["Time", "Info", "Media", "Productivity", "System", "Integrations"];

/// Orders choices by category, then name.
pub fn sort_choices(choices: &mut [Choice]) {
    let rank = |c: &Choice| match CATEGORIES.iter().position(|&k| k == c.category) {
        Some(i) => (i, String::new()),
        None if c.category == "Other" => (CATEGORIES.len() + 1, String::new()),
        None => (CATEGORIES.len(), c.category.clone()),
    };
    choices.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
}

/// The choices a search shows: a case-insensitive match on name, category or id.
pub fn filter<'a>(choices: &'a [Choice], query: &str) -> Vec<&'a Choice> {
    let query = query.trim().to_lowercase();
    choices
        .iter()
        .filter(|c| {
            query.is_empty()
                || [&c.name, &c.category, &c.id]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
        })
        .collect()
}

/// Fit the entire picker including its Add action on the target monitor.
pub fn picker_scale(area: Rect, scale: f32) -> f32 {
    // Reserve the 8 DIP margin on each side even on a small, high-DPI panel.
    scale.min(area.width() / 616.0).min(area.height() / 436.0).max(0.1)
}

pub fn picker_size(s: f32) -> (u32, u32) {
    ((600.0 * s).round() as u32, (420.0 * s).round() as u32)
}

/// What the picker draws besides its choices.
pub struct PickerState<'a> {
    pub query: &'a str,
    pub field: Option<&'a TextField>,
    /// Index into the filtered choices (the preview's widget).
    pub selected: usize,
    pub scroll: &'a mut Scroll,
    pub reveal_selection: bool,
    pub now: std::time::Instant,
    /// A refusal to show under the preview ("No room on this display").
    pub notice: Option<&'a str>,
    /// The selected widget drawn at its default size, `(list, width, height)` in device px.
    pub preview: Option<(DisplayList, f32, f32)>,
}

/// The widget picker: a search field over a scrolling list grouped by category on the left,
/// and the selected widget's preview, name, size and Add on the right.
pub fn picker(
    theme: &Theme,
    s: f32,
    hot: &Interaction,
    text: &mut Text,
    shown: &[&Choice],
    state: PickerState,
) -> DisplayList {
    let mut f = Frame::new(text, theme, s, hot);
    let (w, h) = picker_size(s);
    let body = Rect::new(0.0, 0.0, w as f32, h as f32);
    f.surface(body, false);
    let inner = body.inset(glaze_ui::Insets::all(f.px(theme.metrics.pad)));
    let (list, pane) = inner.take_left(f.px(250.0), f.px(theme.metrics.gap));
    let (search, rows) = list.take_top(f.px(theme.metrics.control), f.px(8.0));
    let field_rect = f.field_frame(
        search,
        "Search widgets",
        state.query.is_empty(),
        state.field.is_some(),
        Some(Icon::Search),
    );
    if let Some(field) = state.field {
        field.set_style(&f.font(glaze_ui::TextRole::Body), theme.color.label);
        field.set_rect(field_rect);
        f.push(Op::TextField {
            rect: field_rect,
            field: field.clone(),
            revision: field.revision(),
        });
    }
    let row_h = f.px(theme.metrics.row_single);
    let header_h = (f.px(theme.metrics.row_single) * 2.0 / 3.0).round();
    if state.reveal_selection && state.selected < shown.len() {
        let headers = 1 + shown[..=state.selected].windows(2)
            .filter(|pair| pair[0].category != pair[1].category).count();
        let top = row_h * state.selected as f32 + header_h * headers as f32;
        let at = state.scroll.offset(state.now);
        let by = (top - at).min(0.0) + (top + row_h - at - rows.height()).max(0.0);
        state.scroll.scroll_by(by, false, state.now);
    }
    if shown.is_empty() {
        f.empty(rows, Some(Icon::Search), "No widgets match", None);
    } else {
        f.scroll(rows, state.scroll, state.now, |f, origin| {
            let mut y = origin.y;
            let mut category: Option<&str> = None;
            for (i, choice) in shown.iter().enumerate() {
                if category != Some(choice.category.as_str()) {
                    category = Some(&choice.category);
                    f.section_header(
                        Rect::new(origin.x, y, rows.width(), header_h),
                        &choice.category,
                        None,
                    );
                    y += header_h;
                }
                f.row(
                    &ListRow {
                        id: PICK_ROW + i as HitId,
                        lead: Lead::Icon(widget_icon(&choice.id)),
                        title: &choice.name,
                        subtitle: None,
                        accessory: Accessory::None,
                        selected: i == state.selected,
                        enabled: true,
                    },
                    Rect::new(origin.x, y, rows.width(), row_h),
                );
                y += row_h;
            }
            y - origin.y
        });
    }
    // The preview pane.
    let card = f.card(pane);
    let (top, card) = card.take_top(f.px(theme.metrics.control), f.px(4.0));
    let (close, heading) = top.take_right(top.height(), f.px(4.0));
    f.text_in(heading, "Preview", TextRole::Headline, theme.color.secondary, Align::Start);
    f.quiet_icon_button(PICK_CLOSE, close, Icon::Close, "Close gallery (Esc)", true, false);
    if let Some(choice) = shown.get(state.selected) {
        let c = theme.color;
        let (title, rest) = card.take_bottom(f.px(theme.metrics.control), f.px(10.0));
        let (info, stage) = rest.take_bottom(f.px(64.0), f.px(10.0));
        if let Some((preview, pw, ph)) = state.preview {
            let at = stage.place(pw, ph, Align::Center, Align::Center);
            f.push(Op::Clipped {
                rect: stage,
                ops: preview.translated(at.left, at.top).ops.into(),
            });
        }
        f.label(
            info.left,
            info.top,
            &choice.name,
            TextRole::Title3,
            c.label,
            info.width() - f.px(56.0),
        );
        let size = format!("{} × {}", choice.size[0], choice.size[1]);
        f.text_in(
            Rect::new(info.left, info.top, info.width(), f.line(TextRole::Title3)),
            &size,
            TextRole::Footnote,
            c.tertiary,
            Align::End,
        );
        let detail = state.notice.unwrap_or(&choice.description);
        f.paragraph(
            info.left,
            info.top + f.line(TextRole::Title3) + f.px(2.0),
            info.width(),
            detail,
            TextRole::Callout,
            if state.notice.is_some() { c.warning } else { c.secondary },
            2,
        );
        f.button(PICK_ADD, title, "Add widget", Some(Icon::Add), ButtonKind::Filled, true);
    } else {
        f.empty(card, Some(Icon::Apps), "No preview", Some("Try a different search"));
    }
    f.list
}

/// The picker's icon for a widget id (custom widgets get the generic one).
pub fn widget_icon(id: &str) -> Icon {
    match id {
        "calendar" => Icon::Calendar,
        "clock" => Icon::Clock,
        "countdown" | "timer" => Icon::Timer,
        "crypto" => Icon::Gauge,
        "heatmap" => Icon::Layers,
        "todo" => Icon::Tasks,
        "launcher" => Icon::Apps,
        "media-pill" | "now-playing" => Icon::Music,
        "notes" => Icon::Notes,
        "quote" => Icon::Message,
        "photo" => Icon::Photo,
        "quick-toggles" => Icon::Controls,
        "rss" => Icon::Feed,
        "system-monitor" => Icon::Cpu,
        "weather" => Icon::CloudSun,
        "discord" => Icon::Message,
        "grok" => Icon::Sparkles,
        _ => Icon::Apps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_widgets::layout::{GridSpec, Layout, RectF};

    #[test]
    fn grid_clicks_use_the_widget_origin_even_on_a_negative_screen() {
        use glaze_ui::{Button, Event, Point, Pointer};
        let widget = Rect::new(-1720.0, -127.0, 400.0, 240.0);
        let grid = Pointer { at: Point::new(219.0, 83.0), screen: (-1701, -107) };
        let local = Pointer { at: Point::new(19.0, 20.0), ..grid };
        for click in [Event::Press, Event::Release] {
            for button in [Button::Left, Button::Right] {
                assert_eq!(route_grid_click(click(grid, button), widget), Some(click(local, button)));
            }
        }
        let outside = Pointer { screen: (-1320, -107), ..grid };
        assert_eq!(route_grid_click(Event::Release(outside, Button::Right), widget), None);
    }

    #[test]
    fn configured_bands_apply_without_appbar_and_do_not_double_reserve() {
        let area = RectF {
            x: 0.0,
            y: 0.0,
            width: 2560.0,
            height: 1440.0,
        };
        let config=BarsConfig::parse(r#"{"top":{"height":32,"layout":"floating","margin":8},"dock":{"enabled":true,"autohide":true,"monitors":"all","position":"bottom","size":48,"padding":5,"margin":6}}"#).unwrap();
        // An autohiding dock reserves nothing: widgets reach the bottom edge.
        let usable = usable_area(area, area, &config, "DISPLAY1", true);
        assert_eq!(
            usable,
            RectF {
                x: 0.0,
                y: 48.0,
                width: 2560.0,
                height: 1392.0
            }
        );
        assert_eq!(usable_area(area, usable, &config, "DISPLAY1", true), usable);
        let fixed = BarsConfig::parse(r#"{"top":{"height":32,"layout":"floating","margin":8},"dock":{"enabled":true,"autohide":false,"monitors":"all","position":"bottom","size":48,"padding":5,"margin":6}}"#).unwrap();
        let usable = usable_area(area, area, &fixed, "DISPLAY1", true);
        assert_eq!((usable.y, usable.height), (48.0, 1322.0), "a fixed dock keeps its band");
        assert_eq!(usable_area(area, usable, &fixed, "DISPLAY1", true), usable);
        let overridden=BarsConfig::parse(r#"{"top":{"enabled":false},"dock":{"enabled":false},"overrides":{"secondary":{"top":{"enabled":true,"height":40,"position":"bottom","margin":0},"dock":{"enabled":true,"position":"left","monitors":"all","size":40,"padding":4,"margin":6}}}}"#).unwrap().for_monitor("DISPLAY2",false).unwrap();
        assert_eq!(
            usable_area(area, area, &overridden, "DISPLAY2", false),
            RectF {
                x: 60.0,
                y: 0.0,
                width: 2500.0,
                height: 1400.0
            }
        );
    }
    #[test]
    fn weather_resizes_one_cell_at_a_time_and_keeps_opposite_edges() {
        let registry = glaze_widgets::registry::builtins();
        let manifest = &registry.get("weather").unwrap().manifest;
        let grid = Grid {
            origin: [16.0, 64.0],
            cell: [96.0; 2],
            gap: 8.0,
            cols: 12,
            rows: 10,
        };
        // Every size between min and max, odd ones included (T3-style 3×4 on the old grid).
        for size in [[4, 4], [4, 5], [5, 5], [5, 6], [7, 3], [9, 9]] {
            let requested = grid.rect([2, 1], size);
            assert_eq!(
                resize_target(
                    &grid,
                    manifest,
                    [2, 1],
                    [3, 2],
                    requested,
                    [false, false, true, true]
                ),
                Some(([2, 1], size))
            );
        }
        let requested = grid.rect([0, 0], [5, 6]);
        assert_eq!(
            resize_target(
                &grid,
                manifest,
                [2, 3],
                [3, 3],
                requested,
                [true, true, false, false]
            ),
            Some(([0, 0], [5, 6]))
        );
        let huge = RectF {
            width: 5000.0,
            height: 5000.0,
            ..requested
        };
        assert_eq!(
            resize_target(
                &grid,
                manifest,
                [6, 8],
                [4, 2],
                huge,
                [false, false, true, true]
            ),
            Some(([6, 8], [6, 2])),
            "bounded by the grid"
        );
        // A side handle changes one dimension by one cell.
        let wider = grid.rect([2, 1], [5, 3]);
        assert_eq!(
            resize_target(&grid, manifest, [2, 1], [4, 3], wider, [false, false, true, false]),
            Some(([2, 1], [5, 3]))
        );
        // Every corner/side preserves the edge it did not grab.
        for edges in [
            [true, false, false, false],
            [false, true, false, false],
            [false, false, true, false],
            [false, false, false, true],
        ] {
            let (at, size) =
                resize_target(&grid, manifest, [2, 3], [3, 3], requested, edges).unwrap();
            for i in 0..2 {
                if edges[i] {
                    assert_eq!(at[i] + size[i], 5 + i as u32)
                } else {
                    assert_eq!(at[i], [2, 3][i])
                }
            }
        }
    }
    #[test]
    fn keyboard_steps_one_cell_and_clamped_layout_keeps_valid_neighbors() {
        let registry = glaze_widgets::registry::builtins();
        let timer = &registry.get("timer").unwrap().manifest;
        assert_eq!(nudge_size(timer, [4, 4], 1, -1, [6, 6]), Some([4, 3]));
        assert_eq!(nudge_size(timer, [4, 3], 1, 1, [6, 6]), Some([4, 4]));
        assert_eq!(nudge_size(timer, [2, 2], 0, -1, [6, 6]), None, "at its min");
        assert_eq!(nudge_size(timer, [6, 6], 0, 1, [6, 6]), None, "at the grid edge");
        let grid = Grid {
            origin: [0.0; 2],
            cell: [96.0; 2],
            gap: 8.0,
            cols: 8,
            rows: 6,
        };
        let mut layout = Layout::default();
        let stable = layout.add("notes", "m", [4, 2], [4, 4]);
        let clamped = layout.add("weather", "m", [9, 5], [2, 2]);
        let next = constrain(&grid, &layout.instances, "m", &registry);
        assert_eq!(
            next.iter().find(|i| i.instance == stable),
            layout.get(&stable)
        );
        let weather = next.iter().find(|i| i.instance == clamped).unwrap();
        assert_eq!(
            grid.clamp(weather.cell, weather.size),
            (weather.cell, weather.size)
        );
        assert!(free(
            &grid,
            weather.cell,
            weather.size,
            &next,
            "m",
            Some(&weather.instance)
        ));
        // There is no room for a 5x6 beside a 4x4: bounds still win; ordinary collision
        // resolution refuses a gesture atomically rather than cascading unrelated widgets.
        assert!(
            resolve(
                &grid,
                &layout.instances,
                &clamped,
                "m",
                [3, 0],
                [5, 6],
                true
            )
            .is_none()
        );
    }
    #[test]
    fn the_pill_uses_a_clear_edge_inside_the_usable_area() {
        let area = Rect::new(0.0, 48.0, 2560.0, 1322.0);
        let size = (954, 200);
        assert_eq!(pill_origin(area, size, 1.0, &[]), (803, 58));
        let widgets = [Rect::new(1072.0, 64.0, 415.0, 210.0)];
        assert_eq!(pill_origin(area, size, 1.0, &widgets), (803, 1160));
    }
    #[test]
    fn tiny_usable_areas_never_expand_back_to_the_nominal_icon_cell() {
        let work = RectF {
            x: 24.0,
            y: 80.0,
            width: 22.0,
            height: 30.0,
        };
        let grid = Grid::new(&GridSpec::default(), [96.0; 2], work);
        let rect = grid.rect([0, 0], [1, 1]);
        assert!(rect.x >= work.x && rect.y >= work.y);
        assert!(rect.x + rect.width <= work.x + work.width);
        assert!(rect.y + rect.height <= work.y + work.height);
        let bounds = Rect::new(-2560.0, 50.0, 2560.0, 1310.0);
        let live = clamp_rect(Rect::new(-2700.0, -100.0, 400.0, 500.0), bounds);
        assert_eq!(live, Rect::new(-2560.0, 50.0, 400.0, 500.0));
    }
    #[test]
    fn the_picker_groups_by_category_and_searches_names_categories_and_ids() {
        let choice = |id: &str, name: &str, category: &str| Choice {
            id: id.into(),
            name: name.into(),
            category: category.into(),
            description: String::new(),
            size: [4, 4],
        };
        let mut choices = vec![
            choice("my-gauge", "Gauge", "Other"),
            choice("t3", "T3 Code", "Integrations"),
            choice("weather", "Weather", "Info"),
            choice("clock", "Clock", "Time"),
            choice("calendar", "Calendar", "Time"),
            choice("stocks", "Stocks", "Finance"),
        ];
        sort_choices(&mut choices);
        let order: Vec<_> = choices.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(order, ["calendar", "clock", "weather", "t3", "stocks", "my-gauge"]);
        let ids = |q: &str| filter(&choices, q).iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids("  CLO "), ["clock"]);
        assert_eq!(ids("time"), ["calendar", "clock"]);
        assert_eq!(ids("my-"), ["my-gauge"]);
        assert_eq!(ids("").len(), 6);
        assert!(ids("zzz").is_empty());
    }
    #[test]
    fn quick_sizes_scale_the_default_and_fit_the_manifest_and_the_room_left() {
        let registry = glaze_widgets::registry::builtins();
        let clock = &registry.get("clock").unwrap().manifest;
        assert_eq!(size_presets(clock, [64, 64]), [("Small", [4, 3]), ("Medium", [6, 4]), ("Large", [8, 5])]);
        // Near the grid's edge Large fits what is left, and a size that fits twice shows once.
        assert_eq!(size_presets(clock, [6, 4]), [("Small", [4, 3]), ("Medium", [6, 4])]);
        let pill = &registry.get("media-pill").unwrap().manifest;
        assert_eq!(size_presets(pill, [64, 64]), [("Small", [4, 2]), ("Medium", [6, 2]), ("Large", [8, 2])]);
    }
    #[test]
    fn tab_selects_in_order_and_wraps_both_ways() {
        let order: Vec<String> = ["a", "b", "c"].map(String::from).into();
        assert_eq!(step_selection(&order, None, 1).as_deref(), Some("a"));
        assert_eq!(step_selection(&order, None, -1).as_deref(), Some("c"));
        assert_eq!(step_selection(&order, Some("c"), 1).as_deref(), Some("a"));
        assert_eq!(step_selection(&order, Some("a"), -1).as_deref(), Some("c"));
        assert_eq!(step_selection(&order, Some("gone"), 1).as_deref(), Some("a"));
        assert_eq!(step_selection(&[], None, 1), None);
    }
    #[test]
    fn arrows_past_the_edge_find_the_display_on_that_side() {
        let r = |x, y, width, height| glaze_desktop::Rect { x, y, width, height };
        // A main display, one to its left and one above that only the right half touches.
        let rects = [r(0, 0, 2560, 1440), r(-1920, 200, 1920, 1080), r(1280, -1080, 1920, 1080)];
        assert_eq!(beyond(&rects, 0, 0, -1), Some(1));
        assert_eq!(beyond(&rects, 0, 0, 1), None, "nothing to the right");
        assert_eq!(beyond(&rects, 0, 1, -1), Some(2));
        assert_eq!(beyond(&rects, 1, 0, 1), Some(0));
        assert_eq!(beyond(&rects, 1, 1, -1), None, "the upper display does not reach over it");
    }
    #[test]
    fn a_duplicate_lands_beside_its_original() {
        let grid = Grid { origin: [0.0; 2], cell: [44.0; 2], gap: 8.0, cols: 12, rows: 8 };
        let mut layout = Layout::default();
        layout.add("notes", "m", [0, 0], [4, 4]);
        assert_eq!(beside(&grid, [0, 0], [4, 4], &layout.instances, "m"), Some([4, 0]), "to the right");
        layout.add("notes", "m", [4, 0], [4, 4]);
        layout.add("notes", "m", [8, 0], [4, 4]);
        assert_eq!(beside(&grid, [8, 0], [4, 4], &layout.instances, "m"), Some([8, 4]), "below when the right is full");
    }
    #[test]
    fn arranging_swaps_shifts_and_refuses_atomically() {
        let grid = Grid {
            origin: [0.0; 2],
            cell: [96.0; 2],
            gap: 8.0,
            cols: 6,
            rows: 4,
        };
        let mut layout = Layout::default();
        let a = layout.add("notes", "m", [0, 0], [2, 2]);
        let b = layout.add("notes", "m", [2, 0], [2, 2]);
        let swapped = resolve(&grid, &layout.instances, &a, "m", [2, 0], [2, 2], false).unwrap();
        assert_eq!(
            swapped.iter().find(|i| i.instance == b).unwrap().cell,
            [0, 0]
        );
        let shifted = resolve(&grid, &layout.instances, &a, "m", [1, 0], [3, 2], true).unwrap();
        assert_eq!(
            shifted.iter().find(|i| i.instance == b).unwrap().cell,
            [2, 2]
        );
        let full = Grid {
            rows: 2,
            cols: 4,
            ..grid
        };
        assert!(resolve(&full, &layout.instances, &a, "m", [1, 0], [3, 2], true).is_none());
        assert_eq!(
            layout.get(&b).unwrap().cell,
            [2, 0],
            "refusal never mutates input"
        );
    }
    #[test]
    fn drag_resize_and_add_stay_on_grid_without_overlaps() {
        let grid = Grid::new(
            &GridSpec::default(),
            [96.0; 2],
            RectF {
                x: 0.0,
                y: 0.0,
                width: 1000.0,
                height: 800.0,
            },
        );
        let mut layout = Layout::default();
        layout.add("notes", "D1", [0, 0], [2, 2]);
        assert!(!free(&grid, [1, 1], [2, 2], &layout.instances, "D1", None));
        assert!(free(
            &grid,
            [0, 0],
            [3, 3],
            &layout.instances,
            "D1",
            Some("notes-1")
        ));
        assert_eq!(
            vacancy(&grid, [2, 2], &layout.instances, "D1"),
            Some([2, 0])
        );
        assert!(!free(
            &grid,
            [grid.cols - 1, 0],
            [2, 2],
            &layout.instances,
            "D1",
            None
        ));
        let r = grid.rect([3, 2], [2, 3]);
        assert_eq!(
            snapped(
                &grid,
                Rect::new(
                    r.x as f32 * 1.5,
                    r.y as f32 * 1.5,
                    r.width as f32 * 1.5,
                    r.height as f32 * 1.5
                ),
                1.5
            ),
            ([3, 2], [2, 3])
        );
    }

    #[test]
    fn constrain_never_stacks_on_a_full_shrunk_grid_and_keeps_first_clamped_widget() {
        let registry = glaze_widgets::registry::builtins();
        let grid = Grid {
            origin: [0.0; 2],
            cell: [44.0; 2],
            gap: 8.0,
            cols: 8,
            rows: 4,
        };
        let mut layout = Layout::default();
        let keep = layout.add("clock", "m", [0, 0], [4, 4]);
        let first = layout.add("clock", "m", [10, 0], [4, 4]);
        let overflow = layout.add("clock", "m", [14, 0], [4, 4]);
        let shown = constrain(&grid, &layout.instances, "m", &registry);
        assert_eq!(shown.len(), 2, "overflow is omitted rather than stacked");
        assert_eq!(shown[0].instance, keep);
        assert_eq!(shown[0].cell, [0, 0]);
        assert_eq!(shown[1].instance, first);
        assert_eq!(shown[1].cell, [4, 0]);
        assert!(!shown.iter().any(|i| i.instance == overflow));
        // Growing the grid back restores all three saved custom placements verbatim.
        let wide = Grid { cols: 20, ..grid };
        assert_eq!(constrain(&wide, &layout.instances, "m", &registry), layout.instances);
    }

    #[test]
    fn shown_instances_handles_disconnect_primary_switch_and_oversized_offline_widgets() {
        let registry = glaze_widgets::registry::builtins();
        let monitor = |device: &str, x: i32, width: i32, height: i32, dpi: u32, primary: bool| {
            glaze_desktop::Monitor {
                device: device.into(),
                rect: glaze_desktop::Rect { x, y: 0, width, height },
                work: glaze_desktop::Rect { x, y: 0, width, height },
                dpi,
                primary,
            }
        };
        let mut layout = Layout::default();
        let main_clock = layout.add("clock", "D1", [0, 0], [4, 3]);
        let side_clock = layout.add("clock", "D2", [0, 0], [4, 3]);
        // A tiny primary grid (8x4) with D2 disconnected: side_clock moves onto D1 without overlap.
        let d1 = monitor("D1", 0, 1280, 720, 192, true);
        let small_grid = Grid { origin: [0.0; 2], cell: [44.0; 2], gap: 8.0, cols: 8, rows: 4 };
        let shown = shown_instances(&layout.instances, &[d1.clone()], &[small_grid], &registry);
        assert_eq!(shown.len(), 2);
        let a = shown.iter().find(|i| i.instance == main_clock).unwrap();
        let b = shown.iter().find(|i| i.instance == side_clock).unwrap();
        assert_eq!((a.monitor.as_str(), a.cell), ("D1", [0, 0]));
        assert_eq!((b.monitor.as_str(), b.cell), ("D1", [4, 0]));
        // Even if an offline widget's minimum size cannot fit on a tiny primary grid, it must
        // not steal cells from smaller offline widgets.
        let mut with_big = Layout::default();
        // weather min is [4, 2] (too wide for 3 cols); clock min is [2, 2] (fits).
        let tiny_grid = Grid { origin: [0.0; 2], cell: [44.0; 2], gap: 8.0, cols: 3, rows: 2 };
        let _big_offline = with_big.add("weather", "D3", [0, 0], [6, 4]);
        let small_offline = with_big.add("clock", "D3", [0, 0], [2, 2]);
        let shown_tiny = shown_instances(&with_big.instances, &[d1], &[tiny_grid], &registry);
        assert_eq!(
            shown_tiny
                .iter()
                .map(|i| (i.instance.as_str(), i.monitor.as_str(), i.cell, i.size))
                .collect::<Vec<_>>(),
            [(small_offline.as_str(), "D1", [0, 0], [2, 2])]
        );
    }

    #[test]
    fn resolve_preserving_keeps_offline_and_untouched_constrained_widgets_safe() {
        let grid = Grid { origin: [0.0; 2], cell: [44.0; 2], gap: 8.0, cols: 12, rows: 4 };
        let mut layout = Layout::default();
        let a = layout.add("clock", "D1", [0, 0], [4, 4]);
        let constrained = layout.add("clock", "D1", [20, 0], [4, 4]);
        let offline = layout.add("weather", "D2", [0, 0], [4, 4]);
        // Displayed on D1: a at [0,0], constrained clamped to [8,0], offline fallback at [4,0].
        let mut shown = layout.instances.clone();
        shown[1].cell = [8, 0];
        shown[2].monitor = "D1".into();
        shown[2].cell = [4, 0];
        // Moving `a` onto `offline`'s temporary spot [4, 0] swaps in `shown`, preserves instance
        // order, keeps `offline` saved on D2 [0, 0], and keeps `constrained` saved at [20, 0].
        let next = resolve_preserving(&grid, &layout.instances, &shown, &a, "D1", [4, 0], [4, 4], false).unwrap();
        assert_eq!(next.iter().map(|i| i.instance.as_str()).collect::<Vec<_>>(), [a.as_str(), constrained.as_str(), offline.as_str()]);
        assert_eq!(next[0].cell, [4, 0]);
        assert_eq!((next[1].monitor.as_str(), next[1].cell), ("D1", [20, 0]));
        assert_eq!((next[2].monitor.as_str(), next[2].cell), ("D2", [0, 0]));
        // Growing `a` into `offline` on a completely full 12x4 grid is refused so `offline` isn't lost.
        assert!(resolve_preserving(&grid, &layout.instances, &shown, &a, "D1", [0, 0], [6, 4], true).is_none());
    }

    #[test]
    fn mixed_dpi_drag_stays_anchored_to_pointer_and_avoids_dead_zone_monitors() {
        let monitors = [
            glaze_desktop::Monitor {
                device: "left".into(),
                rect: glaze_desktop::Rect { x: 0, y: 0, width: 2560, height: 1440 },
                work: glaze_desktop::Rect { x: 0, y: 0, width: 2560, height: 1440 },
                dpi: 192,
                primary: true,
            },
            glaze_desktop::Monitor {
                device: "right".into(),
                rect: glaze_desktop::Rect { x: 2560, y: 0, width: 1920, height: 1080 },
                work: glaze_desktop::Rect { x: 2560, y: 0, width: 1920, height: 1080 },
                dpi: 96,
                primary: false,
            },
        ];
        assert_eq!(drag_monitor(&monitors, (2600, 500), 0), 1);
        // Dead zone below the shorter right monitor snaps to the nearest monitor (right) cleanly.
        assert_eq!(drag_monitor(&monitors, (2700, 1200), 0), 1);
        // Grabbed at 90% from left on a 400x200 (200% DPI) widget, dragged to a 200x100 (100% DPI) target.
        let orig = Rect::new(100.0, 100.0, 400.0, 200.0);
        let start = (460, 150); // fx = 0.9, fy = 0.25
        let pointer = (2800, 300);
        let bounds = Rect::new(2560.0, 0.0, 1920.0, 1080.0);
        let moved = drag_move_rect(orig, start, pointer, (200.0, 100.0), bounds);
        assert_eq!(moved, Rect::new(2620.0, 275.0, 200.0, 100.0));
        assert!(moved.contains(glaze_ui::Point::new(pointer.0 as f32, pointer.1 as f32)));
        // Degenerate/tiny bounds clamp without negative width or height.
        let tiny = clamp_rect(Rect::new(10.0, 10.0, 200.0, 100.0), Rect::new(50.0, 50.0, 0.0, 0.0));
        assert_eq!(tiny, Rect::new(50.0, 50.0, 0.0, 0.0));
    }
}
