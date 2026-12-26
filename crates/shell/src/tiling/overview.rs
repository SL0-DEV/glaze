//! The desk from further away (Win+W): every workspace of every display, with live pictures of its
//! windows where they are, also of those beyond the screen. A click goes to a window or a
//! workspace, and a drag takes a window to another place. The keys of the tiler work in it too.
//! There is nothing of it while it is closed.

use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use glaze_config::tiling::{Axis, Layout, Monitor, Rect, Target, WindowId, WorkspaceId};
use glaze_ui::icons::Icon;
use glaze_ui::{
    Align, Button, DisplayList, Event, Frame, Interaction, Kind, Op, Rect as Place, Rgba, Role, Scheme, Surface, SurfaceId,
    TextRole, Theme, Ui,
};
use windows::Win32::Foundation::HWND;

use super::glide::Glide;
use super::picture::Picture;
use super::platform::{self, hwnd};

/// How large everything is, seen from there.
const ZOOM: f64 = 0.5;
/// Between two workspaces, at 100 %.
const GAP: f64 = 28.0;
/// The button that closes a window, at 100 %.
const CLOSE: f64 = 26.0;
/// So far the pointer goes before it drags.
const DRAGS: f64 = 6.0;

/// What the person wants.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Take(WindowId),
    Show(WorkspaceId),
    Close(WindowId),
    /// The point and the picture as they were on the workspace in its real size.
    Drop { window: WindowId, to: WorkspaceId, at: (f64, f64), picture: Rect },
}

/// How a workspace is seen: `zoom` of its size, with its corner at `at`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct View {
    full: Rect,
    zoom: f64,
    at: (f64, f64),
}

impl View {
    /// Of workspace `i`, with the one at `middle` in the middle of the display, or as near to it as it
    /// can be without room left beside the first or the last.
    fn of(m: &Monitor, i: usize, middle: usize, zoom: f64) -> Self {
        let row = m.axis == Axis::Horizontal;
        let step = if row { m.full.h } else { m.full.w } * zoom + GAP * m.scale;
        let centered = |size: f64| size * (1.0 - zoom) / 2.0;
        let (x, y) = (centered(m.full.w), centered(m.full.h));
        let (long, start) = if row { (m.full.h, y) } else { (m.full.w, x) };
        let mut first = start - middle as f64 * step;
        if zoom < 1.0 {
            let (edge, all) = (GAP * m.scale, m.workspaces.len() as f64 * step - GAP * m.scale);
            let last = long - edge - all;
            first = if last > edge { (long - all) / 2.0 } else { first.clamp(last, edge) };
        }
        let far = first + i as f64 * step;
        let at = if row { (m.full.x + x, m.full.y + far) } else { (m.full.x + far, m.full.y + y) };
        Self { full: m.full, zoom, at }
    }

    fn small(&self, r: Rect) -> Rect {
        let z = self.zoom;
        Rect { x: self.at.0 + (r.x - self.full.x) * z, y: self.at.1 + (r.y - self.full.y) * z, w: r.w * z, h: r.h * z }
    }

    fn large(&self, r: Rect) -> Rect {
        let z = self.zoom;
        Rect { x: self.full.x + (r.x - self.at.0) / z, y: self.full.y + (r.y - self.at.1) / z, w: r.w / z, h: r.h / z }
    }
}

/// What a picture shows, and what of the display it covers in its real size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    /// The wallpaper and what is on it.
    Desk(WorkspaceId),
    Window(WindowId),
    /// The bars, which fade away.
    Bar,
}

struct Shown {
    item: Item,
    source: HWND,
    glide: Glide,
    picture: Picture,
}

/// One display's.
struct Show {
    monitor: Monitor,
    /// The workspace in the middle, and which of them had the focus then.
    middle: usize,
    active: WorkspaceId,
    /// Under the pictures, which Windows draws over all that is in it. It takes the input.
    surface: Surface,
    /// Over them, and click-through.
    marks: Surface,
    desk: Vec<HWND>,
    bars: Vec<HWND>,
    shown: Vec<Shown>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Hit {
    Window(WindowId),
    Close(WindowId),
    Workspace(WorkspaceId),
}

/// The left button is down.
struct Held {
    hit: Hit,
    from: (f64, f64),
    at: (f64, f64),
    /// Where the picture was, once it is dragged.
    picture: Option<Rect>,
}

pub struct Overview {
    shows: Vec<Show>,
    /// The bars' opacity is its x, 0..=1000.
    fade: Glide,
    slides: bool,
    leaves: bool,
    /// Something moves.
    moves: bool,
    hover: Option<Hit>,
    held: Option<Held>,
    theme: Theme,
}

fn faded(part: f64) -> Rect {
    Rect { x: part * 1000.0, y: 0.0, w: 1.0, h: 1.0 }
}

impl Overview {
    pub fn open(ui: &mut Ui, layout: &Layout, theme: Theme, slides: bool) -> Result<Self> {
        let now = Instant::now();
        let ours = std::process::id();
        let windows: Vec<HWND> = platform::all()
            .into_iter()
            .filter(|&h| platform::is_shown(h) && !platform::is_minimized(h) && platform::cloaked(h) == 0)
            .collect();
        let (bars, desk): (Vec<_>, Vec<_>) = windows
            .into_iter()
            .rev()
            .filter(|&h| {
                let class = glaze_bars::apps::class_name(h);
                class == "Progman" || class == "WorkerW" || class == "glaze.ui" && platform::process(h) == ours
            })
            .partition(|&h| platform::is_pinned(h));
        let mut shows = Vec::new();
        for m in &layout.monitors {
            let here = |all: &[HWND]| -> Vec<HWND> {
                all.iter().copied().filter(|&h| platform::outer(h).is_some_and(|r| r.meets(m.full))).collect()
            };
            let popup = || Kind::Popup { activate: false };
            let surface = Surface::new(popup(), "Workspaces", Role::Group)?;
            surface.set_no_activate(true);
            let marks = Surface::new(popup(), "Workspaces: what is chosen", Role::Group)?;
            marks.set_click_through(true);
            shows.push(Show {
                middle: m.workspaces.iter().position(|w| w.id == m.active).unwrap_or(0),
                active: m.active,
                monitor: m.clone(),
                surface,
                marks,
                desk: here(&desk),
                bars: here(&bars),
                shown: Vec::new(),
            });
        }
        let fade = Glide::at(faded(1.0), now).on_to(faded(0.0), now);
        let mut open = Self { shows, fade, slides, leaves: false, moves: true, hover: None, held: None, theme };
        for show in &mut open.shows {
            show.follow(&layout.targets(), 1.0, now, false)?;
            show.follow(&layout.targets(), ZOOM, now, slides)?;
            let (origin, size) = show.place();
            let color = if open.theme.scheme == Scheme::Light { [205, 207, 212] } else { [24, 24, 27] };
            let mut list = DisplayList::default();
            let all = Place::new(0.0, 0.0, size.0 as f32, size.1 as f32);
            list.ops.push(Op::Fill { rect: all, radius: 0.0, color: Rgba::rgb8(color, 1.0) });
            show.surface.present(ui, origin, size, list)?;
            show.marks.present(ui, origin, size, DisplayList::default())?;
        }
        open.draw(now);
        for show in &open.shows {
            show.surface.show();
            show.marks.show();
        }
        Ok(open)
    }

    /// The windows were arranged anew, or others are there.
    pub fn follow(&mut self, ui: &mut Ui, layout: &Layout) {
        let (now, targets) = (Instant::now(), layout.targets());
        let zoom = if self.leaves { 1.0 } else { ZOOM };
        for show in &mut self.shows {
            let Some(m) = layout.monitors.iter().find(|m| m.id == show.monitor.id) else { continue };
            show.monitor = m.clone();
            if show.active != m.active || self.leaves {
                show.active = m.active;
                show.middle = m.workspaces.iter().position(|w| w.id == m.active).unwrap_or(0);
            }
            show.middle = show.middle.min(m.workspaces.len().saturating_sub(1));
            if let Err(e) = show.follow(&targets, zoom, now, self.slides) {
                log::warn!("a picture for the overview: {e:#}");
            }
        }
        self.moves = true;
        self.mark(ui, layout);
    }

    /// Everything goes back to its real size, and then it is over.
    pub fn leave(&mut self, ui: &mut Ui, layout: &Layout) {
        if std::mem::replace(&mut self.leaves, true) {
            return;
        }
        (self.held, self.hover) = (None, None);
        self.fade = self.fade.on_to(faded(1.0), Instant::now());
        for show in &self.shows {
            // What is under it is where it seems to be.
            show.surface.set_click_through(true);
        }
        self.follow(ui, layout);
    }

    pub fn is_leaving(&self) -> bool {
        self.leaves
    }

    /// Whether [`Self::tick`] is wanted at once.
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// The next picture. False when it is over.
    pub fn tick(&mut self, ui: &mut Ui, layout: &Layout) -> bool {
        if !self.moves {
            return true;
        }
        let now = Instant::now();
        self.draw(now);
        let still = |s: &Show| s.shown.iter().all(|s| s.glide.is_there(now));
        let opened = self.fade.is_there(now);
        if self.shows.iter().all(still) && (opened || !self.slides) {
            self.moves = false;
            if self.leaves {
                return false;
            }
            self.mark(ui, layout);
        }
        super::animation::flush();
        true
    }

    fn draw(&self, now: Instant) {
        let part = if self.slides { self.fade.rect(now).x / 1000.0 } else if self.leaves { 1.0 } else { 0.0 };
        let opacity = (part.clamp(0.0, 1.0) * 255.0).round() as u8;
        for s in &self.shows {
            for shown in &s.shown {
                let Some(outer) = platform::outer(shown.source) else { continue };
                let (from, opacity) = match shown.item {
                    Item::Window(_) => {
                        let [x, y, w, h] = platform::border(shown.source).unwrap_or_default();
                        (Rect { x: -x, y: -y, w: outer.w - w, h: outer.h - h }, 255)
                    }
                    Item::Desk(_) => (within(outer, s.monitor.full, (outer.x, outer.y)), 255),
                    Item::Bar => (within(outer, s.monitor.full, (outer.x, outer.y)), opacity),
                };
                let held = self.held.as_ref().filter(|h| h.hit == Hit::Window(platform::id(shown.source)));
                let at = held.and_then(Held::picture).unwrap_or_else(|| shown.glide.rect(now));
                shown.picture.show(at, from, s.monitor.full, opacity);
            }
        }
    }

    /// What is chosen, under the pointer or about to get a window.
    fn mark(&mut self, ui: &mut Ui, layout: &Layout) {
        let quiet = self.leaves || !self.fade.is_there(Instant::now()) && self.slides;
        let chosen = layout.focused();
        let dragged = self.held.as_ref().and_then(|h| Some((h, h.picture()?)));
        for show in &mut self.shows {
            let (origin, size) = show.place();
            let input = Interaction::default();
            let mut f = Frame::new(&mut ui.text, &self.theme, show.monitor.scale as f32, &input);
            let c = self.theme.color;
            let at = |r: Rect| {
                let (x, y) = ((r.x - show.monitor.full.x) as f32, (r.y - show.monitor.full.y) as f32);
                Place::new(x.round(), y.round(), (r.w as f32).round(), (r.h as f32).round())
            };
            let line = f.px(2.5);
            let radius = f.px(8.0 * ZOOM as f32) + line;
            if !quiet {
                for i in 0..show.monitor.workspaces.len() {
                    let card = at(show.view(i, ZOOM).small(show.monitor.full));
                    let color = if self.theme.scheme == Scheme::Light { [205, 207, 212] } else { [24, 24, 27] };
                    corners(&mut f, card, Rgba::rgb8(color, 1.0));
                }
                if let Some(r) = chosen.and_then(|w| show.goal(w)).filter(|_| dragged.is_none()) {
                    outline(&mut f, at(r).inflate(line), radius, line, c.accent);
                }
            }
            if let Some((held, _)) = dragged {
                let Hit::Window(window) = held.hit else { continue };
                if let Some((view, id)) = show.workspace_at(held.at) {
                    let p = view.large(Rect { x: held.at.0, y: held.at.1, w: 1.0, h: 1.0 });
                    if let Some(hint) = layout.hint(window, id, p.x, p.y) {
                        let r = at(view.small(hint));
                        f.fill(r, radius, c.accent.with_alpha(0.28));
                        outline(&mut f, r, radius, line, c.accent);
                    }
                }
            } else if let Some(Hit::Window(window) | Hit::Close(window)) = self.hover.filter(|_| !quiet)
                && let Some(r) = show.goal(window)
            {
                let rect = at(r);
                if Some(window) != chosen {
                    outline(&mut f, rect.inflate(line), radius, line, Rgba::new(1.0, 1.0, 1.0, 0.7));
                }
                name(&mut f, rect, &platform::title(hwnd(window)));
                let x = at(show.close(r));
                let on = matches!(self.hover, Some(Hit::Close(_)));
                let ink = Rgba::new(1.0, 1.0, 1.0, 1.0);
                f.fill(x, x.width() / 2.0, if on { c.destructive } else { Rgba::new(0.08, 0.08, 0.1, 0.78) });
                f.icon(x, Icon::Close, 13.0, ink);
            }
            let list = f.list;
            if let Err(e) = show.marks.present_sparse(ui, origin, size, list) {
                log::warn!("the overview's marks: {e:#}");
            }
        }
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.shows.iter().any(|s| s.surface.id() == id || s.marks.id() == id)
    }

    pub fn event(&mut self, ui: &mut Ui, layout: &Layout, event: &Event) -> Option<Act> {
        if self.leaves {
            return None;
        }
        let place = |p: &glaze_ui::Pointer| (f64::from(p.screen.0), f64::from(p.screen.1));
        match event {
            Event::Move(p) => {
                let at = place(p);
                if let Some(held) = &mut self.held {
                    held.at = at;
                    let far = (at.0 - held.from.0).hypot(at.1 - held.from.1);
                    if held.picture.is_none()
                        && far > DRAGS
                        && let Hit::Window(window) = held.hit
                    {
                        held.picture = self.shows.iter().find_map(|s| s.goal(window));
                        // Over all others from now on.
                        self.lift(window);
                    }
                    if held_is_dragged(self.held.as_ref()) {
                        self.draw(Instant::now());
                        self.mark(ui, layout);
                    }
                    return None;
                }
                self.point(ui, layout, Some(at));
            }
            Event::Leave => self.point(ui, layout, None),
            Event::Press(p, Button::Left) => {
                let at = place(p);
                self.held = self.hit(at).map(|hit| Held { hit, from: at, at, picture: None });
            }
            Event::Release(p, Button::Left) => {
                let held = self.held.take()?;
                let at = place(p);
                let Some(picture) = Held { at, ..held }.picture() else {
                    return match held.hit {
                        Hit::Window(window) => Some(Act::Take(window)),
                        Hit::Workspace(id) => Some(Act::Show(id)),
                        Hit::Close(window) => (self.hit(at) == Some(held.hit)).then_some(Act::Close(window)),
                    };
                };
                let Hit::Window(window) = held.hit else { return None };
                // It goes on from where it was let go.
                let now = Instant::now();
                for shown in self.shows.iter_mut().flat_map(|s| &mut s.shown) {
                    if shown.item == Item::Window(window) {
                        shown.glide = Glide::at(picture, now);
                    }
                }
                let to = self.shows.iter().find_map(|s| s.workspace_at(at));
                let Some((view, to)) = to else {
                    self.follow(ui, layout);
                    return None;
                };
                let point = view.large(Rect { x: at.0, y: at.1, w: 1.0, h: 1.0 });
                return Some(Act::Drop { window, to, at: (point.x, point.y), picture: view.large(picture) });
            }
            Event::Release(p, Button::Middle) => {
                if let Some(Hit::Window(window) | Hit::Close(window)) = self.hit(place(p)) {
                    return Some(Act::Close(window));
                }
            }
            Event::CaptureLost if self.held.take().is_some() => self.follow(ui, layout),
            Event::Wheel(p, delta) => {
                let at = place(p);
                let show = self.shows.iter_mut().find(|s| s.monitor.full.contains(at.0, at.1))?;
                let last = show.monitor.workspaces.len().saturating_sub(1);
                let next = if *delta > 0 { show.middle.saturating_sub(1) } else { (show.middle + 1).min(last) };
                if std::mem::replace(&mut show.middle, next) != next {
                    self.follow(ui, layout);
                }
            }
            _ => {}
        }
        None
    }

    fn point(&mut self, ui: &mut Ui, layout: &Layout, at: Option<(f64, f64)>) {
        let hover = at.and_then(|at| self.hit(at));
        if std::mem::replace(&mut self.hover, hover) != hover {
            self.mark(ui, layout);
        }
    }

    fn hit(&self, at: (f64, f64)) -> Option<Hit> {
        let show = self.shows.iter().find(|s| s.monitor.full.contains(at.0, at.1))?;
        let on = show.shown.iter().rev().find_map(|s| match s.item {
            Item::Window(window) => Some((window, s.glide.goal())).filter(|(_, r)| r.contains(at.0, at.1)),
            _ => None,
        });
        match on {
            Some((window, r)) if show.close(r).contains(at.0, at.1) => Some(Hit::Close(window)),
            Some((window, _)) => Some(Hit::Window(window)),
            None => show.workspace_at(at).map(|(_, id)| Hit::Workspace(id)),
        }
    }

    /// A window's picture comes over the others, on every display.
    fn lift(&mut self, window: WindowId) {
        let found = self.shows.iter().flat_map(|s| &s.shown).find(|s| s.item == Item::Window(window));
        let Some((source, glide)) = found.map(|s| (s.source, s.glide)) else { return };
        for show in &mut self.shows {
            show.shown.retain(|s| s.item != Item::Window(window));
            if let Some(picture) = Picture::of(source, show.surface.hwnd()) {
                show.shown.push(Shown { item: Item::Window(window), source, glide, picture });
            }
        }
    }
}

fn held_is_dragged(held: Option<&Held>) -> bool {
    held.is_some_and(|h| h.picture.is_some())
}

impl Held {
    /// Where the picture is, if it is dragged.
    fn picture(&self) -> Option<Rect> {
        let r = self.picture?;
        Some(Rect { x: r.x + self.at.0 - self.from.0, y: r.y + self.at.1 - self.from.1, ..r })
    }
}

impl Show {
    fn place(&self) -> ((i32, i32), (u32, u32)) {
        let r = self.monitor.full;
        ((r.x as i32, r.y as i32), (r.w as u32, r.h as u32))
    }

    fn view(&self, i: usize, zoom: f64) -> View {
        View::of(&self.monitor, i, self.middle, zoom)
    }

    /// Where a window's picture is, or is going.
    fn goal(&self, window: WindowId) -> Option<Rect> {
        self.shown.iter().find(|s| s.item == Item::Window(window)).map(|s| s.glide.goal())
    }

    fn close(&self, r: Rect) -> Rect {
        let size = CLOSE * self.monitor.scale;
        Rect { x: r.x + r.w - size * 1.25, y: r.y + size * 0.25, w: size, h: size }
    }

    /// The workspace at a point: all that is beside it in its row belongs to it too.
    fn workspace_at(&self, at: (f64, f64)) -> Option<(View, WorkspaceId)> {
        self.monitor.full.contains(at.0, at.1).then_some(())?;
        self.monitor.workspaces.iter().enumerate().find_map(|(i, w)| {
            let view = self.view(i, ZOOM);
            let card = view.small(self.monitor.full);
            let inside = match self.monitor.axis {
                Axis::Horizontal => at.1 >= card.y && at.1 < card.y + card.h,
                Axis::Vertical => at.0 >= card.x && at.0 < card.x + card.w,
            };
            inside.then_some((view, w.id))
        })
    }

    /// Brings every picture on its way to where it belongs.
    fn follow(&mut self, targets: &[Target], zoom: f64, now: Instant, slides: bool) -> Result<()> {
        let full = self.monitor.full;
        let mut wanted: Vec<(Item, HWND, Rect)> = Vec::new();
        for (i, w) in self.monitor.workspaces.iter().enumerate() {
            let view = self.view(i, zoom);
            let desk = self.desk.iter().filter_map(|h| Some((*h, platform::outer(*h)?)));
            wanted.extend(desk.map(|(h, r)| (Item::Desk(w.id), h, view.small(within(r, full, (0.0, 0.0))))));
            let windows = targets.iter().filter(|t| t.workspace == w.id && !t.covered);
            wanted.extend(windows.map(|t| (Item::Window(t.window), hwnd(t.window), view.small(t.rect))));
        }
        let bars = self.bars.iter().filter_map(|h| Some((*h, platform::outer(*h)?)));
        wanted.extend(bars.map(|(h, r)| (Item::Bar, h, within(r, full, (0.0, 0.0)))));
        let same = |(s, w): (&Shown, &(Item, HWND, Rect))| (s.item, s.source) == (w.0, w.1);
        if self.shown.len() != wanted.len() || !self.shown.iter().zip(&wanted).all(same) {
            let old = std::mem::take(&mut self.shown);
            for (item, source, rect) in &wanted {
                let Some(picture) = Picture::of(*source, self.surface.hwnd()) else { continue };
                let was = old.iter().find(|s| s.item == *item && s.source == *source);
                let glide = was.map_or(Glide::at(*rect, now), |s| s.glide);
                self.shown.push(Shown { item: *item, source: *source, glide, picture });
            }
        }
        for shown in &mut self.shown {
            let Some((.., to)) = wanted.iter().find(|w| (w.0, w.1) == (shown.item, shown.source)) else { continue };
            if shown.glide.goal() != *to {
                shown.glide = if slides { shown.glide.on_to(*to, now) } else { Glide::at(*to, now) };
            }
        }
        Ok(())
    }
}

/// What of `r` is on `full`, seen from `from`.
fn within(r: Rect, full: Rect, from: (f64, f64)) -> Rect {
    let (x, y) = (r.x.max(full.x), r.y.max(full.y));
    let (right, bottom) = ((r.x + r.w).min(full.x + full.w), (r.y + r.h).min(full.y + full.h));
    Rect { x: x - from.0, y: y - from.1, w: (right - x).max(1.0), h: (bottom - y).max(1.0) }
}

fn outline(f: &mut Frame, rect: Place, radius: f32, width: f32, color: Rgba) {
    f.push(Op::Stroke { rect: rect.inflate(-width / 2.0), radius: radius - width / 2.0, width, color });
}

/// Rounds a card off with the color that is around it.
fn corners(f: &mut Frame, card: Place, color: Rgba) {
    let r = f.px(10.0);
    let ring: Arc<[Op]> = Arc::from(vec![Op::Stroke { rect: card.inflate(r / 2.0), radius: r * 1.5, width: r, color }]);
    for left in [card.left, card.right - r] {
        for top in [card.top, card.bottom - r] {
            f.push(Op::Clipped { rect: Place::new(left, top, r, r), ops: ring.clone() });
        }
    }
}

/// A window's title, in the middle of its lower edge.
fn name(f: &mut Frame, window: Place, title: &str) {
    let (pad, height) = (f.px(12.0), f.px(28.0));
    let font = f.font(TextRole::Callout);
    let room = window.width() - f.px(24.0);
    let width = (f.text.measure(title, &font).0.ceil() + pad * 2.0).min(room);
    if title.is_empty() || width < pad * 3.0 {
        return;
    }
    let left = (window.left + (window.width() - width) / 2.0).round();
    let pill = Place::new(left, window.bottom - height - f.px(12.0), width, height);
    f.fill(pill, height / 2.0, Rgba::new(0.08, 0.08, 0.1, 0.82));
    let text = Place::new(pill.left + pad, pill.top, pill.width() - pad * 2.0, height);
    f.text_in(text, title, TextRole::Callout, Rgba::new(1.0, 1.0, 1.0, 1.0), Align::Center);
}

#[cfg(test)]
mod tests {
    use glaze_config::tiling::{Command, Constraints, Settings, Style};

    use super::*;

    #[test]
    fn every_point_of_a_small_workspace_is_one_of_the_real_one() {
        let area = Rect { x: 1920.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let mut layout = Layout::new(Settings { style: Style::Scroll, ..Settings::default() });
        layout.add_monitor("a".into(), area, area, 1.0);
        layout.insert(WindowId(1), Constraints::default(), None, None, true);
        layout.command(Command::Workspace(glaze_config::tiling::Direction::Down));
        let m = &layout.monitors[0];
        let (first, second) = (View::of(m, 0, 1, ZOOM), View::of(m, 1, 1, ZOOM));
        let r = Rect { x: 2000.0, y: 100.0, w: 640.0, h: 480.0 };
        let back = first.large(first.small(r));
        assert!((back.x - r.x).abs() < 1e-9 && (back.h - r.h).abs() < 1e-9);
        let (above, below) = (first.small(area), second.small(area));
        assert!((below.x + below.w / 2.0 - 2880.0).abs() < 1e-9, "in the middle of its row");
        assert!((below.y - above.y - above.h - GAP).abs() < 1e-9);
        assert!((below.y + below.h - (1080.0 - GAP)).abs() < 1e-9, "no room is left below the last");
        assert!((View::of(m, 0, 0, ZOOM).at.1 - GAP).abs() < 1e-9, "nor above the first");
        assert_eq!(View::of(m, 1, 1, 1.0).small(r), r, "from here everything has its real size");
    }
}
