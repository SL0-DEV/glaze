//! Where windows go when Glaze arranges them, independent of HWNDs, clocks and Win32. A workspace
//! has columns, a column has windows above one another. They share the screen ([`Style::Share`]),
//! or keep their width and form a strip that goes on beside it ([`Style::Scroll`]).
//! Mutations are immediate; callers animate from their previous rectangles to `targets()`.
#![forbid(unsafe_code)]
mod settings;
use serde::{Deserialize, Serialize};
pub use settings::{Binding, Center, Command, Direction, Settings, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct WindowId(pub u64);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkspaceId(pub u64);
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn meets(self, o: Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Constraints {
    pub min_w: f64,
    pub min_h: f64,
    pub max_w: Option<f64>,
    pub max_h: Option<f64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}
impl Axis {
    fn length(self, r: Rect) -> f64 {
        match self {
            Self::Horizontal => r.w,
            Self::Vertical => r.h,
        }
    }
    fn breadth(self, r: Rect) -> f64 {
        match self {
            Self::Horizontal => r.h,
            Self::Vertical => r.w,
        }
    }
    /// Where a rectangle begins and ends along this axis.
    fn span(self, r: Rect) -> (f64, f64) {
        match self {
            Self::Horizontal => (r.x, r.x + r.w),
            Self::Vertical => (r.y, r.y + r.h),
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }
    fn rect(self, along: f64, across: f64, length: f64, breadth: f64) -> Rect {
        match self {
            Self::Horizontal => Rect {
                x: along,
                y: across,
                w: length,
                h: breadth,
            },
            Self::Vertical => Rect {
                x: across,
                y: along,
                w: breadth,
                h: length,
            },
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    FullWidth,
    Maximized,
}
#[derive(Debug, Clone)]
pub struct Tile {
    pub id: WindowId,
    pub constraints: Constraints,
    pub height: f64,
}
#[derive(Debug, Clone)]
pub struct Column {
    pub tiles: Vec<Tile>,
    pub active: usize,
    /// Of the strip, the part of the screen it takes; of a shared screen, its weight.
    pub width: f64,
    pub tabbed: bool,
    pub mode: Mode,
}
impl Column {
    fn of(tile: Tile, width: f64) -> Self {
        Self {
            tiles: vec![tile],
            active: 0,
            width,
            tabbed: false,
            mode: Mode::Normal,
        }
    }
    /// How many windows are seen above one another.
    fn rows(&self) -> usize {
        if self.tabbed { 1 } else { self.tiles.len() }
    }
    /// The least it takes along `axis`.
    fn least(&self, axis: Axis) -> f64 {
        self.tiles
            .iter()
            .map(|t| match axis {
                Axis::Horizontal => t.constraints.min_w,
                Axis::Vertical => t.constraints.min_h,
            })
            .fold(0.0, f64::max)
    }
    /// Retain the selected window's identity when a preceding tab leaves the stack.
    fn remove(&mut self, window: WindowId) {
        let active = self.tiles.get(self.active).map(|t| t.id);
        self.tiles.retain(|t| t.id != window);
        self.active = active
            .and_then(|id| self.tiles.iter().position(|t| t.id == id))
            .unwrap_or_else(|| self.active.min(self.tiles.len().saturating_sub(1)));
    }
}
#[derive(Debug, Clone)]
pub struct Floating {
    pub id: WindowId,
    pub rect: Rect,
    pub owner: Option<WindowId>,
    pub constraints: Constraints,
}
#[derive(Debug, Clone)]
struct FloatingMemory {
    window: Floating,
    area: Rect,
    scale: f64,
}
impl FloatingMemory {
    /// Restore logical size and work-area-relative position on the current output.
    fn rect(&self, area: Rect, scale: f64) -> Rect {
        let r = self.window.rect;
        let mut r = Rect {
            x: area.x + (r.x - self.area.x) / self.area.w.max(1.0) * area.w,
            y: area.y + (r.y - self.area.y) / self.area.h.max(1.0) * area.h,
            w: r.w * scale / self.scale,
            h: r.h * scale / self.scale,
        };
        r.x = r.x.clamp(area.x, (area.x + area.w - r.w).max(area.x));
        r.y = r.y.clamp(area.y, (area.y + area.h - r.h).max(area.y));
        r
    }
}
/// The previous column is an anchor, so deleting columns to its left cannot corrupt the view.
#[derive(Debug, Clone)]
struct RememberedView {
    opened: WindowId,
    previous: WindowId,
    offset: f64,
    position: Option<f64>,
}
#[derive(Debug, Clone)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub columns: Vec<Column>,
    pub floating: Vec<Floating>,
    pub focused: Option<WindowId>,
    pub view: f64,
    pub original_output: String,
    remembered: Option<RememberedView>,
    tiled_focus: Option<WindowId>,
    floating_focus: Option<WindowId>,
    floating_output: Option<(Rect, f64)>,
    /// On a shared screen, the window that has all of it for now.
    zoomed: Option<WindowId>,
}
impl Workspace {
    /// Keep floating positions relative to the work area across migration, resolution and DPI changes.
    fn reflow_floating(&mut self, area: Rect, scale: f64) {
        let previous = self.floating_output.replace((area, scale));
        let Some((old, old_scale)) = previous.filter(|old| *old != (area, scale)) else {
            return;
        };
        for f in &mut self.floating {
            let r = &mut f.rect;
            r.x = area.x + (r.x - old.x) / old.w.max(1.0) * area.w;
            r.y = area.y + (r.y - old.y) / old.h.max(1.0) * area.h;
            r.w *= scale / old_scale;
            r.h *= scale / old_scale;
            let visible_x = (r.w / 4.0).clamp(10.0 * scale, 75.0 * scale);
            let visible_y = (r.h / 4.0).clamp(10.0 * scale, 75.0 * scale);
            r.x =
                r.x.clamp(area.x - r.w + visible_x, area.x + area.w - visible_x);
            r.y =
                r.y.clamp(area.y - r.h + visible_y, area.y + area.h - visible_y);
        }
    }
    /// Keep the selected tab and each layer's return focus aligned with the focused identity.
    fn sync_focus(&mut self) {
        let Some(window) = self.focused else {
            return;
        };
        if let Some(ci) = self.column(window) {
            let c = &mut self.columns[ci];
            c.active = c.tiles.iter().position(|t| t.id == window).unwrap();
            self.tiled_focus = Some(window);
        } else if self.floating.iter().any(|f| f.id == window) {
            self.floating_focus = Some(window);
        }
    }
    /// The weight of a column that comes to the others.
    fn weight(&self) -> f64 {
        match self.columns.len() {
            0 => 1.0,
            n => self.columns.iter().map(|c| c.width).sum::<f64>() / n as f64,
        }
    }
    /// The first `most` columns' one with the fewest windows, the last of several.
    fn fewest(&self, most: usize) -> usize {
        let columns = self.columns.iter().take(most).enumerate();
        columns.min_by_key(|(i, c)| (c.tabbed, c.rows(), usize::MAX - i)).map_or(0, |(i, _)| i)
    }
    /// At most `most` columns, all with about as many windows. Those at the ends move.
    fn balance(&mut self, most: usize) {
        while self.columns.len() > most {
            for tile in self.columns.remove(most).tiles {
                let to = self.fewest(most);
                self.columns[to].tiles.push(tile);
            }
        }
        loop {
            let stacks = self.columns.iter().enumerate().filter(|(_, c)| c.rows() > 1);
            let Some((from, rows)) = stacks.map(|(i, c)| (i, c.rows())).max_by_key(|(_, rows)| *rows) else { return };
            let to = self.fewest(most);
            let alone = self.columns.len() < most;
            if !alone && self.columns[to].rows() + 1 >= rows {
                return;
            }
            let Some(tile) = self.columns[from].tiles.last().cloned() else { return };
            self.columns[from].remove(tile.id);
            if alone {
                let weight = self.weight();
                self.columns.push(Column::of(tile, weight));
            } else {
                self.columns[to].tiles.push(tile);
            }
        }
    }
    fn empty(&self) -> bool {
        self.columns.is_empty() && self.floating.is_empty()
    }
    fn column(&self, id: WindowId) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.tiles.iter().any(|t| t.id == id))
    }
}
#[derive(Debug, Clone)]
pub struct Monitor {
    pub id: String,
    pub area: Rect,
    pub full: Rect,
    pub scale: f64,
    pub axis: Axis,
    pub workspaces: Vec<Workspace>,
    pub active: WorkspaceId,
}
impl Monitor {
    /// How many windows stand beside one another at most where they share the screen.
    fn most(&self) -> usize {
        if self.axis.length(self.area) / self.scale >= 3000.0 { 3 } else { 2 }
    }
}
/// Where a window goes that is let go somewhere.
enum Goes {
    /// It and this one change places.
    Swap(WindowId),
    /// Beside the column of this one, after it if true.
    Beside(WindowId, bool),
    /// Under this one.
    Under(WindowId),
    /// To this display.
    Monitor(String),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub window: WindowId,
    pub workspace: WorkspaceId,
    pub rect: Rect,
    pub visible: bool,
    /// Another one of its tabs, or one that has all of the screen, is in front of it.
    pub covered: bool,
    pub floating: bool,
}
#[derive(Debug, Clone)]
pub struct Layout {
    pub settings: Settings,
    pub monitors: Vec<Monitor>,
    pub detached: Vec<Workspace>,
    pub focused_monitor: Option<String>,
    next_workspace: u64,
    remembered_active: std::collections::HashMap<String, WorkspaceId>,
    floating_memory: std::collections::HashMap<WindowId, FloatingMemory>,
}

impl Layout {
    pub fn is_floating(&self, window: WindowId) -> bool {
        self.locate(window).is_some_and(|(mi, wi)| {
            self.monitors[mi].workspaces[wi]
                .floating
                .iter()
                .any(|f| f.id == window)
        })
    }
    /// Floating geometry is screen-fixed within its workspace and follows user/app moves.
    pub fn move_floating(&mut self, window: WindowId, rect: Rect) -> Vec<Target> {
        if let Some((mi, wi)) = self.locate(window)
            && let Some(f) = self.monitors[mi].workspaces[wi].floating.iter_mut().find(|f| f.id == window)
        {
            f.rect = rect;
        }
        self.targets()
    }
    fn share(&self) -> bool {
        self.settings.style == Style::Share
    }
    /// Other settings. Another style starts over from the windows' order.
    pub fn configure(&mut self, settings: Settings) -> Vec<Target> {
        let other = settings.style != self.settings.style;
        self.settings = settings;
        let width = self.settings.default_width;
        for w in self.monitors.iter_mut().flat_map(|m| &mut m.workspaces).chain(&mut self.detached) {
            if other {
                w.zoomed = None;
                w.remembered = None;
                w.columns = std::mem::take(&mut w.columns)
                    .into_iter()
                    .flat_map(|c| c.tiles)
                    .map(|t| Column::of(Tile { height: 1.0, ..t }, width))
                    .collect();
            }
        }
        for mi in 0..self.monitors.len() {
            for wi in 0..self.monitors[mi].workspaces.len() {
                self.balance(mi, wi);
                self.fit(mi, wi);
            }
        }
        self.normalize();
        self.targets()
    }
    fn balance(&mut self, mi: usize, wi: usize) {
        if self.share() {
            let m = &mut self.monitors[mi];
            let most = m.most();
            m.workspaces[wi].balance(most);
            m.workspaces[wi].sync_focus();
        }
    }
    /// A side of `window` was pulled, and it is at `rect` now: the one beside it gives the room or
    /// takes it. In a strip nobody else changes along it.
    pub fn resize(&mut self, window: WindowId, rect: Rect) -> Vec<Target> {
        let before = self.targets().into_iter().find(|t| t.window == window && !t.floating);
        let (Some(before), Some((mi, wi))) = (before, self.locate(window)) else { return self.targets() };
        let (axis, scale) = (self.monitors[mi].axis, self.monitors[mi].scale);
        // How much larger it is along an axis, and whether its beginning moved.
        let pulled = |axis: Axis| {
            let (was, now) = (axis.span(before.rect), axis.span(rect));
            let (first, last) = (was.0 - now.0, now.1 - was.1);
            let larger = (first + last) / scale;
            (larger.abs() >= 1.0).then_some((larger, first.abs() > last.abs()))
        };
        let beside = |at: usize, n: usize, first: bool| {
            if first { at.checked_sub(1) } else { Some(at + 1).filter(|i| *i < n) }
        };
        // `now` are the sizes; the two at `at` and `next` share theirs anew.
        let shared = |now: &mut [f64], at: usize, next: usize, larger: f64, least: (f64, f64)| {
            let both = now[at] + now[next];
            let (least, most) = (least.0.max(80.0), both - least.1.max(80.0));
            if least < most {
                now[at] = (now[at] + larger).clamp(least, most);
                now[next] = both - now[at];
            }
        };
        let Some(ci) = self.monitors[mi].workspaces[wi].column(window) else { return self.targets() };
        if let Some((larger, first)) = pulled(axis) {
            if self.share() {
                let mut widths = self.widths(mi, wi);
                let columns = &mut self.monitors[mi].workspaces[wi].columns;
                if let Some(next) = beside(ci, columns.len(), first) {
                    let least = (columns[ci].least(axis), columns[next].least(axis));
                    shared(&mut widths, ci, next, larger, least);
                    for (c, width) in columns.iter_mut().zip(widths) {
                        c.width = width;
                    }
                }
            } else {
                self.resize_column(window, axis.length(rect) / scale);
            }
        }
        if let Some((larger, first)) = pulled(axis.other()) {
            let m = &mut self.monitors[mi];
            let breadth = axis.breadth(m.area) / scale - self.settings.gaps * 2.0;
            let c = &mut m.workspaces[wi].columns[ci];
            let mut now = heights(c, axis, breadth.max(1.0), self.settings.gaps);
            let ti = c.tiles.iter().position(|t| t.id == window).unwrap_or(0);
            if let Some(next) = beside(ti, c.tiles.len(), first).filter(|_| c.rows() > 1) {
                let least = |t: &Tile| match axis {
                    Axis::Horizontal => t.constraints.min_h,
                    Axis::Vertical => t.constraints.min_w,
                };
                let least = (least(&c.tiles[ti]), least(&c.tiles[next]));
                shared(&mut now, ti, next, larger, least);
                for (t, height) in c.tiles.iter_mut().zip(now) {
                    t.height = height;
                }
            }
        }
        self.targets()
    }
    /// An app's own wish for a width, or a pulled side in a strip, replaces the proportional one.
    pub fn resize_column(&mut self, window: WindowId, logical_size: f64) -> Vec<Target> {
        if logical_size.is_finite() && logical_size > 0.0 {
            if let Some((mi, wi)) = self.locate(window) {
                let before = self.focus_position(mi, wi);
                let w = &self.monitors[mi].workspaces[wi];
                let focused = w
                    .column(window)
                    .is_some_and(|ci| w.focused.and_then(|id| w.column(id)) == Some(ci));
                let m = &mut self.monitors[mi];
                let length = m.axis.length(m.area) / m.scale;
                let w = &mut m.workspaces[wi];
                if let Some(ci) = w.column(window) {
                    w.columns[ci].width = ((logical_size + self.settings.gaps)
                        / (length - self.settings.gaps).max(1.0))
                    .clamp(0.05, 1.0);
                }
                if focused {
                    self.fit(mi, wi);
                } else if let Some(before) = before {
                    self.preserve_focus(mi, wi, before);
                }
            }
        }
        self.targets()
    }
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            monitors: Vec::new(),
            detached: Vec::new(),
            focused_monitor: None,
            next_workspace: 1,
            remembered_active: std::collections::HashMap::new(),
            floating_memory: std::collections::HashMap::new(),
        }
    }
    fn workspace(&mut self, output: &str) -> Workspace {
        let id = WorkspaceId(self.next_workspace);
        self.next_workspace += 1;
        Workspace {
            id,
            columns: Vec::new(),
            floating: Vec::new(),
            focused: None,
            view: 0.0,
            original_output: output.into(),
            remembered: None,
            tiled_focus: None,
            floating_focus: None,
            floating_output: None,
            zoomed: None,
        }
    }
    /// Update by stable output identity. Portrait outputs use a vertical strip.
    pub fn add_monitor(&mut self, id: String, area: Rect, full: Rect, scale: f64) -> Vec<Target> {
        let focused = self.focused();
        let scale = if scale.is_finite() {
            scale.clamp(0.5, 8.0)
        } else {
            1.0
        };
        if let Some(m) = self.monitors.iter_mut().find(|m| m.id == id) {
            m.area = area;
            m.full = full;
            m.scale = scale;
            m.axis = if full.h > full.w {
                Axis::Vertical
            } else {
                Axis::Horizontal
            };
        } else {
            let mut workspaces = std::mem::take(&mut self.detached);
            for m in &mut self.monitors {
                let mut i = 0;
                while i < m.workspaces.len() {
                    if m.workspaces[i].original_output == id && !m.workspaces[i].empty() {
                        workspaces.push(m.workspaces.remove(i));
                    } else {
                        i += 1;
                    }
                }
            }
            workspaces.push(self.workspace(&id));
            let active = self
                .remembered_active
                .get(&id)
                .copied()
                .filter(|id| workspaces.iter().any(|w| w.id == *id))
                .unwrap_or(workspaces[0].id);
            self.monitors.push(Monitor {
                id: id.clone(),
                area,
                full,
                scale,
                axis: if full.h > full.w {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                },
                workspaces,
                active,
            });
            if self.focused_monitor.is_none() {
                self.focused_monitor = Some(id.clone());
            }
        }
        self.normalize();
        if let Some((mi, wi)) = focused.and_then(|window| self.locate(window)) {
            self.focused_monitor = Some(self.monitors[mi].id.clone());
            self.monitors[mi].active = self.monitors[mi].workspaces[wi].id;
        }
        if let Some(mi) = self.monitors.iter().position(|m| m.id == id) {
            for wi in 0..self.monitors[mi].workspaces.len() {
                self.balance(mi, wi);
                self.fit(mi, wi);
            }
        }
        self.targets()
    }
    pub fn remove_monitor(&mut self, id: &str) -> Vec<Target> {
        let mut migrated = Vec::new();
        if let Some(index) = self.monitors.iter().position(|m| m.id == id) {
            let m = self.monitors.remove(index);
            self.remembered_active.insert(m.id.clone(), m.active);
            let occupied: Vec<_> = m.workspaces.into_iter().filter(|w| !w.empty()).collect();
            migrated = occupied.iter().map(|w| w.id).collect();
            if let Some(other) = self.monitors.first_mut() {
                if self.focused_monitor.as_deref() == Some(id) && migrated.contains(&m.active) {
                    other.active = m.active;
                }
                other.workspaces.extend(occupied);
            } else {
                self.detached.extend(occupied);
            }
            if self.focused_monitor.as_deref() == Some(id) {
                self.focused_monitor = self.monitors.first().map(|m| m.id.clone());
            }
        }
        self.normalize();
        for mi in 0..self.monitors.len() {
            for wi in 0..self.monitors[mi].workspaces.len() {
                if migrated.contains(&self.monitors[mi].workspaces[wi].id) {
                    self.balance(mi, wi);
                    self.fit(mi, wi);
                }
            }
        }
        self.targets()
    }
    fn current(&self) -> Option<(usize, usize)> {
        let mi = self
            .monitors
            .iter()
            .position(|m| Some(&m.id) == self.focused_monitor.as_ref())?;
        Some((
            mi,
            self.monitors[mi]
                .workspaces
                .iter()
                .position(|w| w.id == self.monitors[mi].active)?,
        ))
    }
    pub fn locate(&self, id: WindowId) -> Option<(usize, usize)> {
        self.monitors.iter().enumerate().find_map(|(mi, m)| {
            m.workspaces
                .iter()
                .position(|w| w.column(id).is_some() || w.floating.iter().any(|f| f.id == id))
                .map(|wi| (mi, wi))
        })
    }
    pub fn focused(&self) -> Option<WindowId> {
        let (mi, wi) = self.current()?;
        self.monitors[mi].workspaces[wi].focused
    }
    /// Open after the owner or focus. Background opens preserve the focused tile's position.
    pub fn insert(
        &mut self,
        id: WindowId,
        constraints: Constraints,
        owner: Option<WindowId>,
        floating: Option<Rect>,
        activate: bool,
    ) -> Vec<Target> {
        if self.locate(id).is_some() {
            return self.targets();
        }
        let Some((mi, wi)) = owner
            .and_then(|o| self.locate(o))
            .or_else(|| self.current())
        else {
            return self.targets();
        };
        let output = self.monitors[mi].id.clone();
        let before = self.focus_position(mi, wi);
        let (share, most) = (self.share(), self.monitors[mi].most());
        let w = &mut self.monitors[mi].workspaces[wi];
        let old = w.focused;
        let old_view = w.view;
        w.original_output = output;
        if let Some(rect) = floating {
            w.floating.push(Floating {
                id,
                rect,
                owner,
                constraints,
            });
        } else {
            let tile = Tile { id, constraints, height: 1.0 };
            if share {
                // The others keep their order: it comes to the end of the row, or of a column.
                w.zoomed = None;
                if w.columns.len() < most {
                    let weight = w.weight();
                    w.columns.push(Column::of(tile, weight));
                } else {
                    let to = w.fewest(most);
                    let c = &mut w.columns[to];
                    let height = c.tiles.iter().map(|t| t.height).sum::<f64>() / c.tiles.len() as f64;
                    c.tiles.push(Tile { height, ..tile });
                }
            } else {
                let index = owner
                    .or(old)
                    .and_then(|id| w.column(id))
                    .map_or(w.columns.len(), |i| i + 1);
                w.columns.insert(index, Column::of(tile, self.settings.default_width));
            }
        }
        if activate || old.is_none() {
            w.focused = Some(id);
            w.remembered = old.map(|previous| RememberedView {
                opened: id,
                previous,
                offset: old_view,
                position: before,
            });
            self.monitors[mi].active = self.monitors[mi].workspaces[wi].id;
            self.focused_monitor = Some(self.monitors[mi].id.clone());
            self.fit_from(mi, wi, old);
        } else if let Some(before) = before {
            self.preserve_focus(mi, wi, before);
        }
        if activate || old.is_none() {
            let w = &mut self.monitors[mi].workspaces[wi];
            if w.column(id).is_some() {
                w.tiled_focus = Some(id);
            } else {
                w.floating_focus = Some(id);
            }
        }
        self.normalize();
        self.targets()
    }
    /// Close without shifting an unrelated focused tile; one temporary view is restored.
    pub fn remove(&mut self, id: WindowId) -> Vec<Target> {
        self.floating_memory.remove(&id);
        self.remove_inner(id)
    }
    /// Temporary transfers preserve per-window floating preferences until an actual close.
    fn remove_inner(&mut self, id: WindowId) -> Vec<Target> {
        if let Some((mi, wi)) = self.locate(id) {
            let before = self.focus_position(mi, wi);
            let mut restored_position = None;
            let w = &mut self.monitors[mi].workspaces[wi];
            let index = w.column(id);
            if let Some(ci) = index {
                let c = &mut w.columns[ci];
                c.remove(id);
                if c.tiles.is_empty() {
                    w.columns.remove(ci);
                }
            }
            w.floating.retain(|f| f.id != id);
            self.balance(mi, wi);
            let w = &mut self.monitors[mi].workspaces[wi];
            if w.focused == Some(id) {
                if let Some(saved) = w.remembered.take().filter(|saved| saved.opened == id) {
                    let previous = saved.previous;
                    if w.column(previous).is_some() || w.floating.iter().any(|f| f.id == previous) {
                        w.focused = Some(previous);
                        if let Some(ci) = w.column(previous) {
                            w.columns[ci].active = w.columns[ci]
                                .tiles
                                .iter()
                                .position(|t| t.id == previous)
                                .unwrap();
                        }
                        w.view = saved.offset;
                        restored_position = saved.position;
                        self.close_up(mi, wi);
                    } else {
                        w.focused = w
                            .columns
                            .first()
                            .map(|c| c.tiles[c.active].id)
                            .or_else(|| w.floating.last().map(|f| f.id));
                        self.fit(mi, wi);
                    }
                } else {
                    w.focused = index
                        .and_then(|i| w.columns.get(i.min(w.columns.len().saturating_sub(1))))
                        .map(|c| c.tiles[c.active].id)
                        .or_else(|| w.floating.last().map(|f| f.id))
                        .or_else(|| w.tiled_focus.filter(|id| w.column(*id).is_some()))
                        .or_else(|| w.columns.first().map(|c| c.tiles[c.active].id));
                    self.fit(mi, wi);
                }
            } else if let Some(before) = before {
                self.preserve_focus(mi, wi, before);
            }
            if let Some(position) = restored_position {
                self.preserve_focus(mi, wi, position);
            }
        } else {
            for w in &mut self.detached {
                w.columns.iter_mut().for_each(|c| c.remove(id));
                w.columns.retain(|c| !c.tiles.is_empty());
                for c in &mut w.columns {
                    c.active = c.active.min(c.tiles.len() - 1);
                }
                w.floating.retain(|f| f.id != id);
                if w.focused == Some(id) {
                    w.focused = w
                        .columns
                        .first()
                        .map(|c| c.tiles[c.active].id)
                        .or_else(|| w.floating.last().map(|f| f.id));
                }
            }
        }
        self.normalize();
        self.targets()
    }
    pub fn focus(&mut self, id: WindowId) -> Vec<Target> {
        if let Some((mi, wi)) = self.locate(id) {
            let w = &mut self.monitors[mi].workspaces[wi];
            let previous = w.focused;
            if w.focused != Some(id) {
                w.remembered = None;
            }
            w.focused = Some(id);
            if w.column(id).is_some() {
                w.tiled_focus = Some(id);
            } else {
                w.floating_focus = Some(id);
            }
            if let Some(ci) = w.column(id) {
                w.columns[ci].active = w.columns[ci]
                    .tiles
                    .iter()
                    .position(|t| t.id == id)
                    .unwrap_or(0);
            }
            self.monitors[mi].active = self.monitors[mi].workspaces[wi].id;
            self.focused_monitor = Some(self.monitors[mi].id.clone());
            self.fit_from(mi, wi, previous);
        }
        self.normalize();
        self.targets()
    }
    fn width(settings: &Settings, m: &Monitor, c: &Column) -> f64 {
        let length = m.axis.length(m.area) / m.scale;
        if c.mode == Mode::Maximized {
            return length;
        }
        let min = c.least(m.axis).min(length);
        let max = c
            .tiles
            .iter()
            .filter_map(|t| match m.axis {
                Axis::Horizontal => t.constraints.max_w,
                Axis::Vertical => t.constraints.max_h,
            })
            .filter(|v| v.is_finite())
            .fold(length, f64::min)
            .max(min);
        let requested = if c.mode == Mode::FullWidth {
            length - settings.gaps * 2.0
        } else {
            (length - settings.gaps) * c.width - settings.gaps
        };
        requested.max(1.0).clamp(min.max(1.0), max.max(1.0))
    }
    /// The columns' widths, without the room between them.
    fn widths(&self, mi: usize, wi: usize) -> Vec<f64> {
        let m = &self.monitors[mi];
        let columns = &m.workspaces[wi].columns;
        if !self.share() {
            return columns.iter().map(|c| Self::width(&self.settings, m, c)).collect();
        }
        let length = m.axis.length(m.area) / m.scale;
        let room = length - self.settings.gaps * (columns.len() + 1) as f64;
        let parts: Vec<_> = columns.iter().map(|c| (c.width, c.least(m.axis).min(length), None)).collect();
        divide(&parts, room)
    }
    fn start(&self, mi: usize, wi: usize, ci: usize) -> f64 {
        self.settings.gaps + self.widths(mi, wi)[..ci].iter().map(|width| width + self.settings.gaps).sum::<f64>()
    }
    fn focus_position(&self, mi: usize, wi: usize) -> Option<f64> {
        let w = &self.monitors[mi].workspaces[wi];
        Some(self.start(mi, wi, w.column(w.focused?)?) - w.view)
    }
    fn preserve_focus(&mut self, mi: usize, wi: usize, position: f64) {
        if self.share() {
            return;
        }
        if let Some(new) = self.focus_position(mi, wi) {
            self.monitors[mi].workspaces[wi].view += new - position;
        }
        self.close_up(mi, wi);
    }
    /// The row leaves no room empty at its ends while windows wait outside of the screen.
    fn close_up(&mut self, mi: usize, wi: usize) {
        if self.settings.center_focused_column == Center::Always {
            return;
        }
        let row = self.start(mi, wi, self.monitors[mi].workspaces[wi].columns.len());
        let m = &mut self.monitors[mi];
        let end = (row - m.axis.length(m.area) / m.scale).max(0.0);
        let w = &mut m.workspaces[wi];
        w.view = w.view.clamp(0.0, end);
    }
    fn fit(&mut self, mi: usize, wi: usize) {
        self.fit_from(mi, wi, None);
    }
    /// On-overflow compares the target with its neighbour in the direction focus came from.
    fn fit_from(&mut self, mi: usize, wi: usize, previous: Option<WindowId>) {
        if self.share() {
            self.monitors[mi].workspaces[wi].view = 0.0;
            return;
        }
        let m = &self.monitors[mi];
        let w = &m.workspaces[wi];
        let Some(ci) = w.focused.and_then(|id| w.column(id)) else {
            return;
        };
        let c = &w.columns[ci];
        let length = m.axis.length(m.area) / m.scale;
        let width = Self::width(&self.settings, m, c);
        let start = self.start(mi, wi, ci);
        let pad = self.settings.gaps.min((length - width).max(0.0) / 2.0);
        let pair_overflows = previous
            .and_then(|id| w.column(id))
            .is_some_and(|previous| {
                if previous == ci {
                    return false;
                }
                let neighbor = if previous > ci {
                    (ci + 1).min(w.columns.len() - 1)
                } else {
                    ci.saturating_sub(1)
                };
                width
                    + Self::width(&self.settings, m, &w.columns[neighbor])
                    + self.settings.gaps * 3.0
                    > length + 0.001
            });
        let view = if width >= length || c.mode == Mode::Maximized {
            start
        } else if self.settings.center_focused_column == Center::Always
            || (self.settings.center_focused_column == Center::OnOverflow && pair_overflows)
        {
            start - (length - width) / 2.0
        } else if start - pad < w.view {
            start - pad
        } else if start + width + pad > w.view + length {
            start + width + pad - length
        } else {
            w.view
        };
        let centered = self.settings.center_focused_column == Center::OnOverflow && pair_overflows;
        self.monitors[mi].workspaces[wi].view = view;
        if !centered {
            self.close_up(mi, wi);
        }
    }
    /// A window refused to be smaller than this; it is never asked to again.
    pub fn learn_minimum(&mut self, id: WindowId, width: f64, height: f64) -> Vec<Target> {
        if let Some((mi, wi)) = self.locate(id) {
            let before = self.focus_position(mi, wi);
            let w = &self.monitors[mi].workspaces[wi];
            let focused = w
                .column(id)
                .is_some_and(|ci| w.focused.and_then(|id| w.column(id)) == Some(ci));
            let w = &mut self.monitors[mi].workspaces[wi];
            let tiles = w.columns.iter_mut().flat_map(|c| &mut c.tiles);
            if let Some(t) = tiles.into_iter().find(|t| t.id == id) {
                t.constraints.min_w = t.constraints.min_w.max(width);
                t.constraints.min_h = t.constraints.min_h.max(height);
            }
            if focused {
                self.fit(mi, wi);
            } else if let Some(before) = before {
                self.preserve_focus(mi, wi, before);
            }
        }
        self.targets()
    }
    /// Move a tile between overview workspaces; an insertion slot creates a fresh workspace.
    pub fn drop_on_workspace(
        &mut self,
        id: WindowId,
        monitor: &str,
        index: usize,
        new_workspace: bool,
    ) -> Vec<Target> {
        let Some(target_monitor) = self.monitors.iter().position(|m| m.id == monitor) else {
            return self.targets();
        };
        let target_workspace = self.monitors[target_monitor]
            .workspaces
            .get(index)
            .map(|w| w.id);
        let Some(saved) = self.suspend(id) else {
            return self.targets();
        };
        if let Some(mi) = self.monitors.iter().position(|m| m.id == monitor) {
            let resolved = target_workspace
                .and_then(|id| self.monitors[mi].workspaces.iter().position(|w| w.id == id));
            let index =
                resolved.unwrap_or(index.min(self.monitors[mi].workspaces.len().saturating_sub(1)));
            if new_workspace || resolved.is_none() {
                let w = self.workspace(monitor);
                self.monitors[mi].workspaces.insert(index, w);
            }
            self.monitors[mi].active = self.monitors[mi].workspaces[index].id;
            self.focused_monitor = Some(monitor.into());
            self.insert(id, saved.constraints, None, saved.floating, true);
        }
        self.normalize();
        self.targets()
    }
    /// Whether a display lies in this direction of `mi`.
    fn beside(&self, mi: usize, d: Direction) -> bool {
        let from = self.monitors[mi].full;
        self.monitors.iter().any(|m| match d {
            Direction::Left => m.full.x < from.x,
            Direction::Right => m.full.x > from.x,
            Direction::Up => m.full.y < from.y,
            Direction::Down => m.full.y > from.y,
        })
    }
    /// The window with the focus goes one place on: past its neighbour, into the column beside it
    /// or out of its own. False at the end of the screen.
    fn step(&mut self, mi: usize, wi: usize, ci: usize, along: bool, forward: bool) -> bool {
        let share = self.share();
        let w = &mut self.monitors[mi].workspaces[wi];
        let (stacked, active, n) = (w.columns[ci].tiles.len() > 1, w.columns[ci].active, w.columns.len());
        let beside = |at: usize, n: usize| if forward { Some(at + 1).filter(|i| *i < n) } else { at.checked_sub(1) };
        w.remembered = None;
        if !along {
            if let Some(next) = beside(active, w.columns[ci].tiles.len()) {
                let c = &mut w.columns[ci];
                c.tiles.swap(active, next);
                c.active = next;
                return true;
            }
            if stacked || n < 2 {
                return false;
            }
            let c = w.columns.remove(ci);
            let to = &mut w.columns[ci.saturating_sub(1)];
            let at = if forward { to.tiles.len() } else { 0 };
            to.tiles.splice(at..at, c.tiles);
            to.active = at;
            return true;
        }
        let next = beside(ci, n);
        match next {
            Some(next) if share => {
                let row = active.min(w.columns[next].tiles.len() - 1);
                let (here, there) = (w.columns[ci].tiles[active].clone(), w.columns[next].tiles[row].clone());
                // Each place keeps its height.
                w.columns[next].tiles[row] = Tile { height: there.height, ..here };
                w.columns[ci].tiles[active] = Tile { height: here.height, ..there };
                w.columns[next].active = row;
                true
            }
            _ if stacked && !w.columns[ci].tabbed => {
                let tile = w.columns[ci].tiles[active].clone();
                w.columns[ci].remove(tile.id);
                let width = w.columns[ci].width;
                w.columns.insert(ci + usize::from(forward), Column::of(Tile { height: 1.0, ..tile }, width));
                true
            }
            Some(next) => {
                w.columns.swap(ci, next);
                true
            }
            None => false,
        }
    }
    pub fn command(&mut self, command: Command) -> Vec<Target> {
        let Some((mi, wi)) = self.current() else {
            return self.targets();
        };
        let focused = self.monitors[mi].workspaces[wi].focused;
        if self.share() && matches!(command, Command::FullWidth | Command::Maximize) {
            let w = &mut self.monitors[mi].workspaces[wi];
            let tiled = focused.filter(|id| w.column(*id).is_some());
            w.zoomed = if w.zoomed.is_some() { None } else { tiled };
            return self.targets();
        }
        let ci = focused.and_then(|id| self.monitors[mi].workspaces[wi].column(id));
        match command {
            Command::Focus(d) | Command::Move(d) => {
                if let Some(ci) = ci {
                    let along = matches!(
                        (self.monitors[mi].axis, d),
                        (Axis::Horizontal, Direction::Left | Direction::Right)
                            | (Axis::Vertical, Direction::Up | Direction::Down)
                    );
                    let forward = matches!(d, Direction::Right | Direction::Down);
                    if matches!(command, Command::Move(_)) {
                        // Past the last place there it goes to the display on that side.
                        if self.beside(mi, d) && self.at_end(mi, wi, ci, along, forward)
                            || !self.step(mi, wi, ci, along, forward)
                        {
                            return self.command(Command::MoveMonitor(d));
                        }
                    } else {
                        let w = &mut self.monitors[mi].workspaces[wi];
                        w.remembered = None;
                        let (at, n) = if along {
                            (ci, w.columns.len())
                        } else {
                            (w.columns[ci].active, w.columns[ci].tiles.len())
                        };
                        let next = if forward { Some(at + 1).filter(|i| *i < n) } else { at.checked_sub(1) };
                        let Some(next) = next else {
                            return self.command(Command::FocusMonitor(d));
                        };
                        let c = if along { &w.columns[next] } else { &w.columns[ci] };
                        w.focused = Some(c.tiles[if along { c.active } else { next }].id);
                    }
                    self.normalize();
                    self.fit_from(mi, wi, focused);
                } else if let Some(id) = focused {
                    let m = &mut self.monitors[mi];
                    let area = m.area;
                    let scale = m.scale;
                    let w = &mut m.workspaces[wi];
                    if let Some(index) = w.floating.iter().position(|f| f.id == id) {
                        let origin = w.floating[index].rect;
                        if matches!(command, Command::Move(_)) {
                            let (dx, dy) = match d {
                                Direction::Left => (-50.0, 0.0),
                                Direction::Right => (50.0, 0.0),
                                Direction::Up => (0.0, -50.0),
                                Direction::Down => (0.0, 50.0),
                            };
                            let r = &mut w.floating[index].rect;
                            r.x += dx * scale;
                            r.y += dy * scale;
                            let min_x = (r.w / 4.0).clamp(10.0 * scale, 75.0 * scale);
                            let min_y = (r.h / 4.0).clamp(10.0 * scale, 75.0 * scale);
                            r.x = r.x.clamp(area.x - r.w + min_x, area.x + area.w - min_x);
                            r.y = r.y.clamp(area.y - r.h + min_y, area.y + area.h - min_y);
                        } else {
                            let (x, y) = (origin.x + origin.w / 2.0, origin.y + origin.h / 2.0);
                            let next = w
                                .floating
                                .iter()
                                .filter(|f| f.id != id)
                                .filter_map(|f| {
                                    let (dx, dy) = (
                                        f.rect.x + f.rect.w / 2.0 - x,
                                        f.rect.y + f.rect.h / 2.0 - y,
                                    );
                                    let direction = match d {
                                        Direction::Left => dx < 0.0,
                                        Direction::Right => dx > 0.0,
                                        Direction::Up => dy < 0.0,
                                        Direction::Down => dy > 0.0,
                                    };
                                    direction.then_some((f.id, dx.hypot(dy)))
                                })
                                .min_by(|(_, a), (_, b)| a.total_cmp(b))
                                .map(|(id, _)| id);
                            if let Some(next) = next {
                                w.focused = Some(next);
                                w.floating_focus = Some(next);
                            }
                        }
                    }
                }
            }
            Command::CycleWidth
            | Command::CycleHeight
            | Command::FullWidth
            | Command::Maximize
            | Command::Tabbed => {
                if let Some(ci) = ci {
                    if command == Command::CycleHeight || command == Command::CycleWidth && self.share() {
                        self.cycle(mi, wi, ci, command == Command::CycleWidth);
                        return self.targets();
                    }
                    let c = &mut self.monitors[mi].workspaces[wi].columns[ci];
                    match command {
                        Command::CycleWidth => {
                            if c.mode == Mode::FullWidth {
                                c.mode = Mode::Normal;
                            }
                            let next = self
                                .settings
                                .preset_widths
                                .iter()
                                .copied()
                                .find(|v| *v > c.width + 0.001)
                                .unwrap_or(self.settings.preset_widths[0]);
                            c.width = next;
                        }
                        Command::FullWidth => {
                            c.mode = if c.mode == Mode::FullWidth {
                                Mode::Normal
                            } else {
                                Mode::FullWidth
                            };
                        }
                        Command::Maximize => {
                            c.mode = if c.mode == Mode::Maximized {
                                Mode::Normal
                            } else {
                                Mode::Maximized
                            }
                        }
                        Command::Tabbed => c.tabbed = !c.tabbed,
                        _ => {}
                    }
                    self.fit(mi, wi);
                }
            }
            Command::Center => {
                if let Some(ci) = ci {
                    let m = &self.monitors[mi];
                    let width = Self::width(&self.settings, m, &m.workspaces[wi].columns[ci]);
                    let view =
                        self.start(mi, wi, ci) - (m.axis.length(m.area) / m.scale - width) / 2.0;
                    self.monitors[mi].workspaces[wi].view = view;
                }
            }
            Command::Workspace(d) | Command::MoveWorkspace(d) => {
                let count = self.monitors[mi].workspaces.len();
                let next = if matches!(d, Direction::Down | Direction::Right) {
                    (wi + 1).min(count - 1)
                } else {
                    wi.saturating_sub(1)
                };
                if let (Command::MoveWorkspace(_), Some(id)) = (command, focused) {
                    let monitor = self.monitors[mi].id.clone();
                    return self.move_column_to_workspace(id, &monitor, next);
                }
                self.monitors[mi].active = self.monitors[mi].workspaces[next].id;
            }
            Command::FocusMonitor(d) | Command::MoveMonitor(d) => {
                let from = self.monitors[mi].full;
                let next = self
                    .monitors
                    .iter()
                    .enumerate()
                    .filter(|(i, m)| {
                        *i != mi
                            && match d {
                                Direction::Left => m.full.x < from.x,
                                Direction::Right => m.full.x > from.x,
                                Direction::Up => m.full.y < from.y,
                                Direction::Down => m.full.y > from.y,
                            }
                    })
                    .min_by(|(_, a), (_, b)| {
                        ((a.full.x - from.x).hypot(a.full.y - from.y))
                            .total_cmp(&((b.full.x - from.x).hypot(b.full.y - from.y)))
                    })
                    .map(|(i, _)| i);
                if let Some(next) = next {
                    let monitor = self.monitors[next].id.clone();
                    if let (Command::MoveMonitor(_), Some(id)) = (command, focused) {
                        let index = self.monitors[next]
                            .workspaces
                            .iter()
                            .position(|w| w.id == self.monitors[next].active)
                            .unwrap_or(0);
                        return self.move_column_to_workspace(id, &monitor, index);
                    }
                    self.focused_monitor = Some(monitor);
                }
            }
            Command::Consume => {
                if let Some(ci) = ci.filter(|ci| *ci > 0) {
                    let w = &mut self.monitors[mi].workspaces[wi];
                    let active = w.columns[ci].active;
                    let tile = w.columns[ci].tiles.remove(active);
                    w.columns[ci].active = w.columns[ci]
                        .active
                        .min(w.columns[ci].tiles.len().saturating_sub(1));
                    w.columns[ci - 1].tiles.push(tile);
                    w.columns[ci - 1].active = w.columns[ci - 1].tiles.len() - 1;
                    if w.columns[ci].tiles.is_empty() {
                        w.columns.remove(ci);
                    }
                    self.fit(mi, wi);
                }
            }
            Command::Expel => {
                if let Some(ci) = ci {
                    let w = &mut self.monitors[mi].workspaces[wi];
                    if w.columns[ci].tiles.len() > 1 {
                        let c = &mut w.columns[ci];
                        let tile = c.tiles.remove(c.active);
                        c.active = c.active.min(c.tiles.len() - 1);
                        let width = c.width;
                        w.columns.insert(
                            ci + 1,
                            Column {
                                tiles: vec![tile],
                                active: 0,
                                width,
                                                    tabbed: false,
                                mode: Mode::Normal,
                            },
                        );
                        self.fit(mi, wi);
                    }
                }
            }
            Command::Floating => {
                if let Some(id) = focused {
                    if let Some(ci) = ci {
                        let rect = self
                            .targets()
                            .into_iter()
                            .find(|t| t.window == id)
                            .map(|t| t.rect)
                            .unwrap_or_default();
                        let constraints = self.monitors[mi].workspaces[wi].columns[ci]
                            .tiles
                            .iter()
                            .find(|t| t.id == id)
                            .unwrap()
                            .constraints;
                        let m = &self.monitors[mi];
                        let rect = self.floating_memory.get(&id).map_or_else(
                            || {
                                // The first time it comes to the middle, and leaves room around it.
                                let (w, h) = (rect.w.min(m.area.w * 0.7), rect.h.min(m.area.h * 0.8));
                                Rect {
                                    x: m.area.x + (m.area.w - w) / 2.0,
                                    y: m.area.y + (m.area.h - h) / 2.0,
                                    w,
                                    h,
                                }
                            },
                            |memory| memory.rect(m.area, m.scale),
                        );
                        let owner = self.floating_memory.get(&id).and_then(|m| m.window.owner);
                        self.remove_inner(id);
                        self.floating_memory.remove(&id);
                        return self.insert(id, constraints, owner, Some(rect), true);
                    } else {
                        self.remember_float(mi, wi, id);
                        let constraints = self.floating_memory[&id].window.constraints;
                        self.remove_inner(id);
                        return self.insert(id, constraints, None, None, true);
                    }
                }
            }
            Command::Overview => {}
            Command::FocusLayer => {
                let w = &mut self.monitors[mi].workspaces[wi];
                let next = if focused.is_some_and(|id| w.column(id).is_some()) {
                    w.floating_focus
                        .filter(|id| w.floating.iter().any(|f| f.id == *id))
                        .or_else(|| w.floating.last().map(|f| f.id))
                } else {
                    w.tiled_focus
                        .filter(|id| w.column(*id).is_some())
                        .or_else(|| w.columns.first().map(|c| c.tiles[c.active].id))
                };
                if let Some(id) = next {
                    self.focus(id);
                }
            }
        }
        self.normalize();
        self.targets()
    }
    /// Whether nothing of this display lies on that side of the window with the focus.
    fn at_end(&self, mi: usize, wi: usize, ci: usize, along: bool, forward: bool) -> bool {
        let w = &self.monitors[mi].workspaces[wi];
        let c = &w.columns[ci];
        let (at, n) = if along { (ci, w.columns.len()) } else { (c.active, c.tiles.len()) };
        if forward { at + 1 == n } else { at == 0 }
    }
    /// The next preset for the column of the window with the focus, or for that window in it. The
    /// others share the rest as they did.
    fn cycle(&mut self, mi: usize, wi: usize, ci: usize, width: bool) {
        let m = &self.monitors[mi];
        let c = &m.workspaces[wi].columns[ci];
        let (at, mut sizes) = if width {
            (ci, self.widths(mi, wi))
        } else {
            (c.active, heights(c, m.axis, 1000.0, 0.0))
        };
        let (all, presets) = (sizes.iter().sum::<f64>(), &self.settings.preset_widths);
        let rest = all - sizes[at];
        if rest < 1.0 || !width && c.tabbed {
            return;
        }
        let part = presets.iter().copied().find(|v| *v > sizes[at] / all + 0.01).unwrap_or(presets[0]).min(0.9);
        for (i, size) in sizes.iter_mut().enumerate() {
            *size = if i == at { all * part } else { *size / rest * all * (1.0 - part) };
        }
        let columns = &mut self.monitors[mi].workspaces[wi].columns;
        if width {
            columns.iter_mut().zip(sizes).for_each(|(c, size)| c.width = size);
        } else {
            columns[ci].tiles.iter_mut().zip(sizes).for_each(|(t, size)| t.height = size);
        }
    }
    /// Keyboard transfers carry the entire column of a strip; pointer drops still move one tile.
    fn move_column_to_workspace(
        &mut self,
        window: WindowId,
        monitor: &str,
        index: usize,
    ) -> Vec<Target> {
        let Some((mi, wi)) = self.locate(window) else {
            return self.targets();
        };
        let source = &self.monitors[mi].workspaces[wi];
        if self
            .monitors
            .iter()
            .find(|m| m.id == monitor)
            .and_then(|m| m.workspaces.get(index))
            .is_some_and(|w| w.id == source.id)
        {
            return self.targets();
        }
        let column = source.column(window).map(|ci| source.columns[ci].clone());
        let Some(column) = column.filter(|_| !self.share()) else {
            return self.drop_on_workspace(window, monitor, index, false);
        };
        for tile in column.tiles.iter().filter(|t| t.id != window) {
            self.remove_inner(tile.id);
        }
        self.drop_on_workspace(window, monitor, index, false);
        if let Some((mi, wi)) = self.locate(window) {
            let w = &mut self.monitors[mi].workspaces[wi];
            if let Some(ci) = w.column(window) {
                w.columns[ci] = column;
            }
            self.fit(mi, wi);
        }
        self.normalize();
        self.targets()
    }
    fn normalize(&mut self) {
        for mi in 0..self.monitors.len() {
            let m = &mut self.monitors[mi];
            let active = m.active;
            m.workspaces.retain(|w| !w.empty() || w.id == active);
            for w in &mut m.workspaces {
                w.reflow_floating(m.area, m.scale);
                w.sync_focus();
                // Another window came to the front.
                w.zoomed = w.zoomed.filter(|id| w.focused == Some(*id));
            }
            if !m.workspaces.iter().any(|w| w.id == m.active)
                && let Some(w) = m.workspaces.first()
            {
                m.active = w.id;
            }
            if m.workspaces.last().is_none_or(|w| !w.empty()) {
                let output = m.id.clone();
                let w = self.workspace(&output);
                self.monitors[mi].workspaces.push(w);
            }
            if !self.monitors[mi]
                .workspaces
                .iter()
                .any(|w| w.id == self.monitors[mi].active)
            {
                self.monitors[mi].active = self.monitors[mi].workspaces[0].id;
            }
        }
        for w in &mut self.detached {
            w.sync_focus();
        }
    }
    /// Target rectangles in physical screen coordinates. Invisible targets must be parked by the host.
    pub fn targets(&self) -> Vec<Target> {
        let mut result = Vec::new();
        let share = self.share();
        for (mi, m) in self.monitors.iter().enumerate() {
            let length = m.axis.length(m.area) / m.scale;
            for (wi, w) in m.workspaces.iter().enumerate() {
                let mut along = self.settings.gaps - w.view;
                for (c, width) in w.columns.iter().zip(self.widths(mi, wi)) {
                    let area = m.area;
                    let cross_gap = if matches!(c.mode, Mode::Normal | Mode::FullWidth) {
                        self.settings.gaps
                    } else {
                        0.0
                    };
                    let breadth = (m.axis.breadth(area) / m.scale - cross_gap * 2.0).max(1.0);
                    let heights = heights(c, m.axis, breadth, self.settings.gaps);
                    let mut across = cross_gap;
                    for (ti, t) in c.tiles.iter().enumerate() {
                        // Too large to fit beside the others, windows overlap rather than leave the
                        // screen; along a strip there is always room.
                        let down = across.min((breadth + cross_gap - heights[ti]).max(0.0));
                        let (a, b, len, br) = if share && w.zoomed == Some(t.id) {
                            let gap = self.settings.gaps;
                            (gap, gap, length - gap * 2.0, breadth)
                        } else if share {
                            let along = along.min((length - self.settings.gaps - width).max(0.0));
                            (along, down, width, heights[ti])
                        } else {
                            (along, down, width, heights[ti])
                        };
                        let mut r = m.axis.rect(a, b, len, br);
                        r.x = area.x + r.x * m.scale;
                        r.y = area.y + r.y * m.scale;
                        r.w *= m.scale;
                        r.h *= m.scale;
                        // The next one of a row peeks in, unless its other end were on another display.
                        let (first, last) = m.axis.span(r);
                        let (begin, end) = m.axis.span(area);
                        let whole = first >= begin - 0.5 && last <= end + 0.5;
                        let peeks = || {
                            let seen = last.min(end) - first.max(begin);
                            seen > self.settings.gaps * m.scale + 0.5
                                && !self.monitors.iter().any(|o| o.id != m.id && o.full.meets(r))
                        };
                        let covered = w.zoomed.is_some_and(|id| id != t.id)
                            || (c.tabbed || c.mode == Mode::Maximized) && ti != c.active;
                        result.push(Target {
                            window: t.id,
                            workspace: w.id,
                            rect: r,
                            covered,
                            visible: w.id == m.active && !covered && (share || whole || peeks()),
                            floating: false,
                        });
                        if !c.tabbed {
                            across += heights[ti] + self.settings.gaps;
                        }
                    }
                    along += width + self.settings.gaps;
                }
                for f in &w.floating {
                    result.push(Target {
                        window: f.id,
                        workspace: w.id,
                        rect: f.rect,
                        covered: false,
                        visible: w.id == m.active,
                        floating: true,
                    });
                }
            }
        }
        result
    }
}

/// The place of a window that is minimized, say, which it gets again.
#[derive(Debug, Clone)]
pub struct Suspended {
    window: WindowId,
    monitor: String,
    workspace: WorkspaceId,
    column: usize,
    width: f64,
    constraints: Constraints,
    floating: Option<Rect>,
    neighbor: Option<WindowId>,
    tile_index: usize,
    height: f64,
    tabbed: bool,
    mode: Mode,
}
impl Layout {
    /// Remember a float before moving it into the strip, including its minimum size.
    fn remember_float(&mut self, mi: usize, wi: usize, window: WindowId) {
        let m = &self.monitors[mi];
        if let Some(window) = m.workspaces[wi].floating.iter().find(|f| f.id == window) {
            self.floating_memory.insert(
                window.id,
                FloatingMemory {
                    window: window.clone(),
                    area: m.area,
                    scale: m.scale,
                },
            );
        }
    }
    /// Untile a fixed-size or incompatible client while preserving its workspace.
    pub fn float_at(&mut self, window: WindowId, rect: Rect) -> Vec<Target> {
        if let Some(mut saved) = self.suspend(window) {
            saved.floating = Some(rect);
            self.resume(saved, false)
        } else {
            self.targets()
        }
    }
    pub fn suspend(&mut self, window: WindowId) -> Option<Suspended> {
        let (mi, wi) = self.locate(window)?;
        let m = &self.monitors[mi];
        let w = &m.workspaces[wi];
        let column = w.column(window);
        let source = column.map(|ci| &w.columns[ci]);
        let saved = Suspended {
            window,
            monitor: m.id.clone(),
            workspace: w.id,
            column: column.unwrap_or(0),
            width: column.map_or(self.settings.default_width, |i| w.columns[i].width),
            constraints: column
                .and_then(|i| w.columns[i].tiles.iter().find(|t| t.id == window))
                .map(|t| t.constraints)
                .or_else(|| {
                    w.floating
                        .iter()
                        .find(|f| f.id == window)
                        .map(|f| f.constraints)
                })
                .unwrap_or_default(),
            floating: w.floating.iter().find(|f| f.id == window).map(|f| f.rect),
            neighbor: source
                .and_then(|c| c.tiles.iter().find(|t| t.id != window))
                .map(|t| t.id),
            tile_index: source
                .and_then(|c| c.tiles.iter().position(|t| t.id == window))
                .unwrap_or(0),
            height: source
                .and_then(|c| c.tiles.iter().find(|t| t.id == window))
                .map_or(1.0, |t| t.height),
            tabbed: source.is_some_and(|c| c.tabbed),
            mode: source.map_or(Mode::Normal, |c| c.mode),
        };
        self.remove_inner(window);
        Some(saved)
    }
    pub fn resume(&mut self, saved: Suspended, activate: bool) -> Vec<Target> {
        let Some(mi) = self
            .monitors
            .iter()
            .position(|m| m.id == saved.monitor)
            .or_else(|| (!self.monitors.is_empty()).then_some(0))
        else {
            return self.targets();
        };
        let wi = self.monitors[mi]
            .workspaces
            .iter()
            .position(|w| w.id == saved.workspace)
            .unwrap_or(0);
        let previous = self.focused_monitor.clone();
        let active = self.monitors[mi].active;
        self.focused_monitor = Some(self.monitors[mi].id.clone());
        self.monitors[mi].active = self.monitors[mi].workspaces[wi].id;
        let before = self.focus_position(mi, wi);
        self.insert(
            saved.window,
            saved.constraints,
            None,
            saved.floating,
            activate,
        );
        if let Some((mi, wi)) = self.locate(saved.window) {
            let w = &mut self.monitors[mi].workspaces[wi];
            let tile = w.column(saved.window).and_then(|ci| {
                let c = &mut w.columns[ci];
                let tile = c.tiles.iter().find(|t| t.id == saved.window).cloned();
                c.remove(saved.window);
                w.columns.retain(|c| !c.tiles.is_empty());
                tile
            });
            if let Some(tile) = tile {
                if let Some(neighbor) = saved.neighbor.and_then(|id| w.column(id)) {
                    let c = &mut w.columns[neighbor];
                    let active = c.tiles[c.active].id;
                    let index = saved.tile_index.min(c.tiles.len());
                    c.tiles.insert(
                        index,
                        Tile {
                            height: saved.height,
                            ..tile
                        },
                    );
                    c.active = if activate {
                        index
                    } else {
                        c.tiles.iter().position(|t| t.id == active).unwrap()
                    };
                } else {
                    let c = Column {
                        tabbed: saved.tabbed,
                        mode: saved.mode,
                        ..Column::of(Tile { height: saved.height, ..tile }, saved.width)
                    };
                    w.columns.insert(saved.column.min(w.columns.len()), c);
                }
            }
            self.balance(mi, wi);
            if !activate && let Some(before) = before {
                self.preserve_focus(mi, wi, before);
            } else {
                self.fit(mi, wi);
            }
        }
        if !activate {
            self.focused_monitor = previous;
            self.monitors[mi].active = active;
        }
        self.normalize();
        self.targets()
    }
    /// Where `window` goes when it is let go at this point of a display; none: back to its place.
    /// `all`: what is beyond the screen counts too.
    fn goes(&self, window: WindowId, m: &Monitor, x: f64, y: f64, all: bool) -> Option<Goes> {
        let shown = |t: &Target| (t.visible || all && !t.covered) && !t.floating && t.workspace == m.active;
        let targets = self.targets();
        let there = targets.iter().find(|t| t.window != window && shown(t) && t.rect.contains(x, y));
        let far = self.locate(window).is_none_or(|(mi, wi)| self.monitors[mi].workspaces[wi].id != m.active);
        let Some(t) = there.filter(|_| !(far && self.share())) else {
            return (far || !targets.iter().any(shown)).then(|| Goes::Monitor(m.id.clone()));
        };
        if self.share() {
            return Some(Goes::Swap(t.window));
        }
        let (first, last) = m.axis.span(t.rect);
        let part = (if m.axis == Axis::Horizontal { x } else { y } - first) / (last - first);
        let middle = (0.3..=0.7).contains(&part);
        Some(if middle { Goes::Under(t.window) } else { Goes::Beside(t.window, part > 0.7) })
    }
    fn goes_on_screen(&self, window: WindowId, x: f64, y: f64) -> Option<Goes> {
        let m = self.monitors.iter().find(|m| m.full.contains(x, y))?;
        self.goes(window, m, x, y, false)
    }
    /// What of the screen `window` gets if it is let go here; none: it goes back to its place.
    pub fn landing(&self, window: WindowId, x: f64, y: f64) -> Option<Rect> {
        self.goes_on_screen(window, x, y)?;
        let after = self.clone().drop_at(window, x, y);
        after.into_iter().find(|t| t.window == window && t.visible).map(|t| t.rect)
    }
    /// `window` was dragged by its title bar and let go here.
    pub fn drop_at(&mut self, window: WindowId, x: f64, y: f64) -> Vec<Target> {
        match self.goes_on_screen(window, x, y) {
            Some(goes) => self.put(window, goes),
            None => self.targets(),
        }
    }
    /// `window` was let go at a point of a workspace that needn't be on the screen, with its picture
    /// at `picture`.
    pub fn drop_in(&mut self, window: WindowId, to: WorkspaceId, (x, y): (f64, f64), picture: Rect) -> Vec<Target> {
        let Some((mi, wi)) = self.find(to) else { return self.targets() };
        let stays = self.locate(window) == Some((mi, wi));
        let m = &mut self.monitors[mi];
        m.active = to;
        let id = m.id.clone();
        if !self.is_floating(window) {
            return match self.goes(window, &self.monitors[mi], x, y, true) {
                Some(goes) => self.put(window, goes),
                None => self.focus(window),
            };
        }
        if !stays {
            self.drop_on_workspace(window, &id, wi, false);
        }
        self.move_floating(window, picture);
        self.focus(window)
    }
    /// What to mark while `window` is held at that point of a workspace: the part of it that it gets.
    pub fn hint(&self, window: WindowId, to: WorkspaceId, x: f64, y: f64) -> Option<Rect> {
        let (mi, _) = self.find(to)?;
        if self.is_floating(window) {
            return None;
        }
        let m = Monitor { active: to, ..self.monitors[mi].clone() };
        let gap = self.settings.gaps * m.scale;
        let of = |id| self.targets().into_iter().find(|t| t.window == id).map(|t| t.rect);
        Some(match self.goes(window, &m, x, y, true)? {
            Goes::Monitor(_) => Rect { x: m.area.x + gap, y: m.area.y + gap, w: m.area.w - gap * 2.0, h: m.area.h - gap * 2.0 },
            Goes::Swap(other) => of(other)?,
            Goes::Under(other) => {
                let r = of(other)?;
                Rect { y: r.y + r.h / 2.0, h: r.h / 2.0, ..r }
            }
            Goes::Beside(other, after) => {
                let r = of(other)?;
                let part = 0.3 * m.axis.span(r).1 - 0.3 * m.axis.span(r).0;
                match (m.axis, after) {
                    (Axis::Horizontal, false) => Rect { w: part, ..r },
                    (Axis::Horizontal, true) => Rect { x: r.x + r.w - part, w: part, ..r },
                    (Axis::Vertical, false) => Rect { h: part, ..r },
                    (Axis::Vertical, true) => Rect { y: r.y + r.h - part, h: part, ..r },
                }
            }
        })
    }
    fn find(&self, workspace: WorkspaceId) -> Option<(usize, usize)> {
        let on = |m: &Monitor| m.workspaces.iter().position(|w| w.id == workspace);
        self.monitors.iter().enumerate().find_map(|(mi, m)| Some((mi, on(m)?)))
    }
    /// A workspace comes to the front, with the focus on what had it there.
    pub fn show(&mut self, workspace: WorkspaceId) -> Vec<Target> {
        if let Some((mi, _)) = self.find(workspace) {
            self.monitors[mi].active = workspace;
            self.focused_monitor = Some(self.monitors[mi].id.clone());
        }
        self.targets()
    }
    fn put(&mut self, window: WindowId, goes: Goes) -> Vec<Target> {
        match goes {
            Goes::Monitor(id) => {
                let m = self.monitors.iter().find(|m| m.id == id);
                let at = m.and_then(|m| m.workspaces.iter().position(|w| w.id == m.active));
                return self.drop_on_workspace(window, &id, at.unwrap_or(0), false);
            }
            Goes::Swap(other) => self.swap(window, other),
            Goes::Beside(other, _) | Goes::Under(other) => {
                let Some(saved) = self.suspend(window) else { return self.targets() };
                let Some((mi, wi)) = self.locate(other) else { return self.resume(saved, true) };
                let tile = Tile { id: window, constraints: saved.constraints, height: 1.0 };
                let w = &mut self.monitors[mi].workspaces[wi];
                let Some(ci) = w.column(other) else { return self.resume(saved, true) };
                if let Goes::Beside(_, after) = goes {
                    w.columns.insert(ci + usize::from(after), Column::of(tile, saved.width));
                } else {
                    let under = w.columns[ci].tiles.iter().position(|t| t.id == other).unwrap_or(0) + 1;
                    w.columns[ci].tiles.insert(under, tile);
                }
            }
        }
        self.focus(window)
    }
    /// Two windows change places.
    fn swap(&mut self, a: WindowId, b: WindowId) {
        let least = |l: &Self, id| {
            let tiles = l.monitors.iter().flat_map(|m| &m.workspaces).flat_map(|w| &w.columns).flat_map(|c| &c.tiles);
            tiles.into_iter().find(|t| t.id == id).map(|t| t.constraints)
        };
        let (Some(of_a), Some(of_b)) = (least(self, a), least(self, b)) else { return };
        for w in self.monitors.iter_mut().flat_map(|m| &mut m.workspaces) {
            let other = |id| if id == a { Some((b, of_b)) } else if id == b { Some((a, of_a)) } else { None };
            for t in w.columns.iter_mut().flat_map(|c| &mut c.tiles) {
                if let Some((id, constraints)) = other(t.id) {
                    (t.id, t.constraints) = (id, constraints);
                }
            }
            for id in [&mut w.focused, &mut w.tiled_focus].into_iter().flatten() {
                *id = other(*id).map_or(*id, |(id, _)| id);
            }
            (w.remembered, w.zoomed) = (None, None);
        }
    }
}

/// Weighted auto heights honor every minimum, even when that overflows the work area.
fn heights(c: &Column, axis: Axis, breadth: f64, gap: f64) -> Vec<f64> {
    if c.tabbed || c.mode == Mode::Maximized {
        return vec![breadth; c.tiles.len()];
    }
    let parts: Vec<_> = c
        .tiles
        .iter()
        .map(|t| match axis {
            Axis::Horizontal => (t.height, t.constraints.min_h, t.constraints.max_h),
            Axis::Vertical => (t.height, t.constraints.min_w, t.constraints.max_w),
        })
        .collect();
    divide(&parts, breadth - gap * c.tiles.len().saturating_sub(1) as f64)
}
/// Shares `room` by weight. Each part is a weight, the least it takes, which it gets in any case,
/// and the most.
fn divide(parts: &[(f64, f64, Option<f64>)], room: f64) -> Vec<f64> {
    let mut remaining = room.max(1.0);
    let mut result = vec![0.0; parts.len()];
    let mut pending: Vec<usize> = (0..parts.len()).collect();
    loop {
        let weight: f64 = pending.iter().map(|&i| parts[i].0).sum();
        let mut fixed = false;
        pending.retain(|&i| {
            let (own, min, max) = parts[i];
            let min = min.max(1.0);
            if min > remaining * own / weight || max == Some(min) {
                result[i] = min;
                remaining -= min;
                fixed = true;
                false
            } else {
                true
            }
        });
        if pending.is_empty() {
            break;
        }
        if !fixed {
            let weight: f64 = pending.iter().map(|&i| parts[i].0).sum();
            for &i in &pending {
                result[i] = (remaining * parts[i].0 / weight).max(1.0);
            }
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests;
