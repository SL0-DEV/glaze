//! The window switcher (Alt+Tab; Win+Tab without Explorer): the open windows, the last used
//! first, each with its live picture, in the middle of the monitor in use. Typing leaves those
//! whose title or app has it, Space those of one app. It never has the keyboard: the key hook
//! sends it what its keys mean (`glaze_bars::flyouts::winkey`), and a short press switches without
//! it ever showing.
use super::look::Tokens;
use super::preview::{Cell, corner, covering, glass, masks};
use super::services::OpenWindow;
use anyhow::Result;
use glaze_bars::flyouts::language;
use glaze_bars::flyouts::winkey::Switch;
use glaze_bars::{preview::Previews, system};
use glaze_ui::{
    Align, DisplayList, Frame, Image, Interaction, Kind, Op, Rect, Rgba, Role, Surface, SurfaceId, TextRole,
    Ui, icons::Icon,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A press and release within this switches without a picture.
const DELAY: Duration = Duration::from_millis(90);
const TITLE: f32 = 36.0;
const INSET: f32 = 8.0;
const ICON: f32 = 18.0;
/// Of the monitor's room, at most.
const ROOM: (f32, f32) = (0.88, 0.84);

/// The row over the windows with what was typed.
const HEAD: f32 = 34.0;
/// The popup is at least as wide with that row.
const NARROWEST: f32 = 320.0;

pub struct Switcher {
    windows: Vec<OpenWindow>,
    icons: Vec<Option<Arc<Image>>>,
    /// Which of `windows` are left by what was typed, and shown.
    shown: Vec<usize>,
    /// Of `shown`.
    chosen: usize,
    /// What was typed, as the layout in use has it and as a US keyboard does.
    typed: [String; 2],
    /// Only this app's windows.
    only: Option<String>,
    tokens: Tokens,
    scale: f32,
    work: (i32, i32, i32, i32),
    due: Option<Instant>,
    popup: Option<Popup>,
}

struct Popup {
    surface: Surface,
    /// Click-through, over `surface`: the pictures' rounding masks.
    corners: Surface,
    pictures: Previews,
    cells: Vec<Cell>,
    size: (u32, u32),
    origin: (i32, i32),
    hover: Option<u32>,
    /// Where the pointer was when it opened: a pointer that only rests there chooses nothing.
    pointer: Option<(i32, i32)>,
}

/// What a key or the pointer led to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Open,
    Closed,
}

/// The cells of windows of `aspects` (width / height) in rows, each centred, and the popup's
/// size: the pictures share the largest height at which all of them fit `room`.
fn layout(aspects: &[f32], room: (f32, f32), scale: f32) -> (Vec<Cell>, (u32, u32)) {
    let px = |v: f32| (v * scale).round();
    let (pad, gap, title, inset) = (px(14.0), px(6.0), px(TITLE), px(INSET));
    let at_height = |h: f32| {
        let mut rows: Vec<(f32, Vec<(f32, f32)>)> = vec![(0.0, Vec::new())];
        for &aspect in aspects {
            let thumb = (h * aspect.clamp(0.1, 10.0)).min(px(420.0)).round();
            let width = thumb.max(px(130.0)) + inset * 2.0;
            let row = rows.last_mut().unwrap();
            if !row.1.is_empty() && row.0 + gap + width + pad * 2.0 > room.0 {
                rows.push((width, vec![(width, thumb)]));
            } else {
                row.0 += width + if row.1.is_empty() { 0.0 } else { gap };
                row.1.push((width, thumb));
            }
        }
        rows
    };
    let row_height = |h: f32| title + h + inset;
    let mut h = px(196.0);
    let rows = loop {
        let rows = at_height(h);
        let height = rows.len() as f32 * (row_height(h) + gap) - gap + pad * 2.0;
        if height <= room.1 || h <= px(64.0) {
            break rows;
        }
        h = (h * 0.92).round();
    };
    let inner = rows.iter().map(|r| r.0).fold(0.0, f32::max);
    let mut cells = Vec::with_capacity(aspects.len());
    let mut y = pad;
    for (width, row) in &rows {
        // More windows than any size has room for: the least used ones stay out.
        if y > pad && y + row_height(h) + pad > room.1 {
            break;
        }
        let mut x = pad + ((inner - width) / 2.0).round();
        for &(cell, thumb) in row {
            let aspect = aspects[cells.len()].clamp(0.1, 10.0);
            let tall = (thumb / aspect).min(h).round();
            cells.push(Cell {
                rect: Rect::new(x, y, cell, row_height(h)),
                thumb: Rect::new(
                    x + ((cell - thumb) / 2.0).round(),
                    y + title + ((h - tall) / 2.0).round(),
                    thumb,
                    tall,
                ),
            });
            x += cell + gap;
        }
        y += row_height(h) + gap;
    }
    (cells, ((inner + pad * 2.0).ceil() as u32, (y - gap + pad).ceil() as u32))
}

/// [`layout`], with room over it for what was typed.
fn place(aspects: &[f32], room: (f32, f32), scale: f32, head: bool) -> (Vec<Cell>, (u32, u32)) {
    if !head {
        return layout(aspects, room, scale);
    }
    let px = |v: f32| (v * scale).round();
    let (mut cells, size) = match aspects {
        [] => (vec![], (0, px(56.0) as u32)),
        _ => layout(aspects, (room.0, room.1 - px(HEAD)), scale),
    };
    let wide = size.0.max(px(NARROWEST) as u32);
    let aside = ((wide - size.0) as f32 / 2.0).round();
    for cell in &mut cells {
        (cell.rect, cell.thumb) = (cell.rect.offset(aside, px(HEAD)), cell.thumb.offset(aside, px(HEAD)));
    }
    (cells, (wide, size.1 + px(HEAD) as u32))
}

/// The cell `key` leads to from `at`.
fn step(cells: &[Cell], at: usize, key: Switch) -> usize {
    let count = cells.len();
    let Some(from) = cells.get(at) else { return 0 };
    let middle = |c: &Cell| (c.rect.left + c.rect.right) / 2.0;
    let vertical = |down: bool| {
        let row = cells
            .iter()
            .map(|c| c.rect.top)
            .filter(|&top| if down { top > from.rect.top } else { top < from.rect.top })
            .reduce(if down { f32::min } else { f32::max });
        let near = |i: &usize| (middle(&cells[*i]) - middle(from)).abs();
        row.and_then(|top| {
            (0..count).filter(|&i| cells[i].rect.top == top).min_by(|a, b| near(a).total_cmp(&near(b)))
        })
        .unwrap_or(at)
    };
    match key {
        Switch::Next | Switch::Right | Switch::Same => (at + 1) % count,
        Switch::Back | Switch::Left | Switch::SameBack => (at + count - 1) % count,
        Switch::Up => vertical(false),
        Switch::Down => vertical(true),
        _ => at,
    }
}

/// Which of `windows` have what was typed: at the start of a word if any do, else anywhere.
fn found(windows: &[OpenWindow], typed: &[String; 2]) -> Vec<usize> {
    let texts: Vec<_> = windows.iter().map(|w| [w.title.to_lowercase(), w.app.to_lowercase()]).collect();
    let starts = |text: &str, typed: &str| {
        text.match_indices(typed).any(|(at, _)| !text[..at].chars().next_back().is_some_and(char::is_alphanumeric))
    };
    let having = |has: &dyn Fn(&str, &str) -> bool| {
        let left = |typed: &String| -> Vec<usize> {
            (0..windows.len()).filter(|&i| texts[i].iter().any(|text| has(text, typed))).collect()
        };
        typed.iter().map(left).find(|left| !left.is_empty())
    };
    having(&starts).or_else(|| having(&|text, typed| text.contains(typed))).unwrap_or_default()
}

/// Shown window `i`'s cell is hit `2i + 1`, its close button `2i + 2`, there only while the pointer
/// is over the cell.
fn view(s: &Switcher, cells: &[Cell], size: (u32, u32), hover: Option<u32>, ui: &mut Ui) -> DisplayList {
    let input = Interaction { hover, ..Default::default() };
    let mut f = Frame::new(&mut ui.text, &s.tokens.theme, s.scale, &input);
    let body = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
    let radius = f.px(s.tokens.radius);
    f.fill(body, radius, Rgba::HIT);
    f.surface_shaped(body, radius, glass(&s.tokens, s.scale, size).is_some());
    let c = s.tokens.theme.color;
    if s.has_head() {
        head(s, &mut f, body);
    }
    if cells.is_empty() {
        let rest = Rect { top: body.top + f.px(HEAD), ..body };
        f.text_in(rest, "No window has that in its name", TextRole::Subheadline, c.secondary, Align::Center);
    }
    for (i, (cell, &at)) in cells.iter().zip(&s.shown).enumerate() {
        let window = &s.windows[at];
        let id = i as u32 * 2 + 1;
        let hovered = hover == Some(id) || hover == Some(id + 1);
        if i == s.chosen {
            f.fill(cell.rect, radius - f.px(6.0), c.label.with_alpha(0.16));
        }
        f.fill(cell.thumb, corner(&s.tokens, s.scale), c.surface.with_alpha(1.0));
        let (bar, _) = cell.rect.take_top(f.px(TITLE), 0.0);
        let mut text = Rect::new(bar.left + f.px(INSET), bar.top, bar.width() - f.px(INSET) * 2.0, bar.height());
        if hovered {
            let (close, rest) = text.take_right(f.px(24.0), f.px(4.0));
            text = rest;
            f.icon_button(id + 1, close, Icon::Close, 20.0, &format!("Close {}", window.title), false);
        }
        if let Some(icon) = &s.icons[at] {
            let glyph = f.px(ICON);
            let slot = Rect::new(text.left + f.px(2.0), (text.top + (text.height() - glyph) / 2.0).round(), glyph, glyph);
            f.push(Op::Image { rect: slot, image: icon.clone(), opacity: 1.0, source: None });
            text = Rect::new(slot.right + f.px(8.0), text.top, text.right - slot.right - f.px(8.0), text.height());
        }
        f.hit(id, cell.rect, Role::Button, &window.title, true, None);
        let ink = if i == s.chosen || hovered { c.label } else { c.secondary };
        f.text_in(text, &window.title, TextRole::Subheadline, ink, Align::Start);
    }
    glaze_ui::geom::continuous::surface(&mut f.list, body, s.tokens.glass_style.smoothing);
    f.list
}

/// What was typed, in the middle, after the app they are all of.
fn head(s: &Switcher, f: &mut Frame, body: Rect) {
    let c = s.tokens.theme.color;
    let row = Rect { top: body.top + f.px(6.0), bottom: body.top + f.px(6.0 + HEAD), ..body };
    let room = body.width() - f.px(48.0);
    let (of, typed) = (s.only.as_deref().unwrap_or_default(), s.typed[0].as_str());
    let (font, gap, glyph) = (f.font(TextRole::Headline), f.px(8.0), f.px(15.0));
    let mut width = |text: &str| if text.is_empty() { 0.0 } else { f.text.measure(text, &font).0.ceil() };
    let (of_width, typed_width) = (width(of).min(room / 2.0), width(typed).min(room / 2.0));
    let typing = if typed.is_empty() { 0.0 } else { glyph + gap + typed_width + f.px(3.0) };
    let between = if of.is_empty() || typed.is_empty() { 0.0 } else { f.px(16.0) };
    let mut x = (body.left + (body.width() - of_width - between - typing) / 2.0).round();
    if !of.is_empty() {
        f.text_in(Rect { left: x, right: x + of_width, ..row }, of, TextRole::Headline, c.secondary, Align::Start);
        x += of_width + between;
    }
    if !typed.is_empty() {
        f.icon(Rect { left: x, right: x + glyph, ..row }, Icon::Search, 15.0, c.secondary);
        x += glyph + gap;
        f.text_in(Rect { left: x, right: x + typed_width, ..row }, typed, TextRole::Headline, c.label, Align::Start);
        x += typed_width + f.px(1.0);
        let caret = Rect { left: x, right: x + f.px(1.5).max(1.0), ..row }.place(f.px(1.5).max(1.0), f.px(17.0), Align::Start, Align::Center);
        f.fill(caret, 0.0, c.accent);
    }
}

impl Switcher {
    /// Starts on `windows` (the last used first, `front` the one in use, if any) with the key
    /// that asked for it; `None` with nothing to switch to.
    pub fn new(
        windows: Vec<OpenWindow>,
        front: Option<isize>,
        key: Switch,
        tokens: Tokens,
        scale: f32,
        work: (i32, i32, i32, i32),
    ) -> Option<Self> {
        let now = Instant::now();
        let in_front = windows.first().filter(|w| Some(w.hwnd) == front);
        let one_app = matches!(key, Switch::Same | Switch::SameBack);
        // Windows nobody used last stand for the app in front as well as any.
        let only = one_app.then(|| in_front.or(windows.first()).map(|w| w.app.clone())).flatten();
        let first = usize::from(in_front.is_some());
        let mut open = Self {
            icons: vec![None; windows.len()],
            shown: Vec::new(),
            windows,
            chosen: 0,
            typed: Default::default(),
            only,
            tokens: covering(tokens),
            scale,
            work,
            due: Some(if key == Switch::Stay { now } else { now + DELAY }),
            popup: None,
        };
        open.narrow(None);
        let last = open.shown.len().checked_sub(1)?;
        if one_app && last == 0 {
            return None;
        }
        open.chosen = if matches!(key, Switch::Back | Switch::SameBack) { last } else { first.min(last) };
        Some(open)
    }

    fn has_head(&self) -> bool {
        self.only.is_some() || !self.typed[0].is_empty()
    }

    fn chosen(&self) -> Option<&OpenWindow> {
        self.windows.get(*self.shown.get(self.chosen)?)
    }

    /// Finds the windows to show again, and stays on `chosen` if it is one of them.
    fn narrow(&mut self, chosen: Option<isize>) {
        self.shown = if self.typed[0].is_empty() { (0..self.windows.len()).collect() } else { found(&self.windows, &self.typed) };
        if let Some(app) = &self.only {
            self.shown.retain(|&i| self.windows[i].app == *app);
        }
        self.chosen = self.shown.iter().position(|&i| Some(self.windows[i].hwnd) == chosen).unwrap_or(0);
    }

    /// After typing or changing the app: the windows that are left.
    fn show_left(&mut self, ui: &mut Ui, chosen: Option<isize>) -> Outcome {
        self.narrow(chosen);
        self.due = self.due.map(|_| Instant::now());
        if let Some(popup) = &mut self.popup {
            popup.hover = None;
        }
        let _ = self.lay_out(ui);
        Outcome::Open
    }

    pub fn windows(&self) -> &[OpenWindow] {
        &self.windows
    }

    pub fn icon_px(&self) -> u32 {
        (ICON * self.scale).round() as u32
    }

    /// The windows' icons, one for each, which may come after it opened.
    pub fn set_icons(&mut self, ui: &mut Ui, icons: Vec<Option<Arc<Image>>>) {
        self.icons = icons;
        let _ = self.present(ui);
    }

    /// Goes on with those of its windows that are still `there`.
    pub fn keep(&mut self, ui: &mut Ui, there: &[OpenWindow]) -> Outcome {
        let gone = |w: &OpenWindow| !there.iter().any(|t| t.hwnd == w.hwnd);
        if !self.windows.iter().any(gone) {
            return Outcome::Open;
        }
        while let Some(i) = self.windows.iter().position(gone) {
            self.remove(i);
        }
        self.go_on(ui)
    }

    fn remove(&mut self, i: usize) -> OpenWindow {
        self.icons.remove(i);
        if let Some(at) = self.shown.iter().position(|&shown| shown == i) {
            self.shown.remove(at);
            self.chosen -= usize::from(at < self.chosen);
        }
        for shown in self.shown.iter_mut().filter(|shown| **shown > i) {
            *shown -= 1;
        }
        self.windows.remove(i)
    }

    /// Without a window that was in it.
    fn go_on(&mut self, ui: &mut Ui) -> Outcome {
        if self.windows.is_empty() {
            return Outcome::Closed;
        }
        // The last one of an app or of what was typed: the others come back.
        if self.shown.is_empty() {
            (self.typed, self.only) = Default::default();
        }
        self.chosen = self.chosen.min(self.shown.len().saturating_sub(1));
        let chosen = self.chosen().map(|w| w.hwnd);
        self.show_left(ui, chosen)
    }

    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    pub fn tick(&mut self, ui: &mut Ui, now: Instant) -> Result<()> {
        if self.due.is_some_and(|due| due <= now) {
            self.due = None;
            let popup = Popup::new()?;
            self.popup = Some(popup);
            self.lay_out(ui)?;
            let popup = self.popup.as_ref().unwrap();
            popup.surface.show();
            // Shown after the popup, so stacked over it and its pictures.
            popup.corners.show();
        }
        Ok(())
    }

    /// Registers the windows' pictures and presents the popup around them.
    fn lay_out(&mut self, ui: &mut Ui) -> Result<()> {
        let head = self.has_head();
        let Some(popup) = &mut self.popup else { return Ok(()) };
        let wanted: Vec<_> = self.shown.iter().map(|&i| self.windows[i].hwnd).collect();
        let sizes = popup.pictures.open(popup.surface.hwnd(), &wanted);
        let aspects: Vec<_> = wanted
            .iter()
            .map(|h| sizes.iter().find(|s| s.hwnd == *h).map_or(1.6, |s| s.width as f32 / s.height as f32))
            .collect();
        let room = ((self.work.2 - self.work.0) as f32 * ROOM.0, (self.work.3 - self.work.1) as f32 * ROOM.1);
        let (cells, size) = place(&aspects, room, self.scale, head);
        self.shown.truncate(cells.len());
        self.chosen = self.chosen.min(cells.len().saturating_sub(1));
        popup.origin = (
            (self.work.0 + self.work.2 - size.0 as i32) / 2,
            (self.work.1 + self.work.3 - size.1 as i32) / 2,
        );
        popup.size = size;
        popup.surface.set_glass_style(self.tokens.glass_style);
        popup.surface.set_glass(glass(&self.tokens, self.scale, size));
        popup.corners.present(ui, popup.origin, size, masks(&cells, &self.tokens, self.scale))?;
        let places: Vec<_> = wanted
            .iter()
            .zip(&cells)
            .map(|(h, c)| (*h, [c.thumb.left, c.thumb.top, c.thumb.width(), c.thumb.height()].map(f64::from)))
            .collect();
        popup.cells = cells;
        self.present(ui)?;
        if let Some(popup) = &self.popup {
            popup.pictures.place(&places, 1.0);
        }
        Ok(())
    }

    fn present(&mut self, ui: &mut Ui) -> Result<()> {
        let Some(popup) = &self.popup else { return Ok(()) };
        let list = view(self, &popup.cells, popup.size, popup.hover, ui);
        let popup = self.popup.as_mut().unwrap();
        popup.surface.present(ui, popup.origin, popup.size, list)?;
        Ok(())
    }

    pub fn key(&mut self, ui: &mut Ui, key: Switch) -> Outcome {
        match key {
            Switch::Take => self.take(),
            Switch::Cancel => return Outcome::Closed,
            Switch::End => return self.end(ui, self.chosen),
            Switch::Stay => {}
            Switch::Letter(vk) => {
                let characters = language::characters(vk, self.windows.first().map(|w| w.hwnd));
                for (typed, new) in self.typed.iter_mut().zip(characters) {
                    typed.extend(new);
                }
                return self.show_left(ui, None);
            }
            Switch::Erase => {
                for typed in &mut self.typed {
                    typed.pop();
                }
                let chosen = self.chosen().map(|w| w.hwnd);
                return self.show_left(ui, chosen);
            }
            Switch::Only => {
                let chosen = self.chosen().map(|w| (w.hwnd, w.app.clone()));
                self.only = if self.only.is_some() { None } else { chosen.as_ref().map(|c| c.1.clone()) };
                return self.show_left(ui, chosen.map(|c| c.0));
            }
            _ => {
                if matches!(key, Switch::Same | Switch::SameBack)
                    && self.only.is_none()
                    && let Some((hwnd, app)) = self.chosen().map(|w| (w.hwnd, w.app.clone()))
                {
                    self.only = Some(app);
                    self.show_left(ui, Some(hwnd));
                }
                let count = self.shown.len().max(1);
                self.chosen = match &self.popup {
                    Some(popup) => step(&popup.cells, self.chosen, key),
                    // Without a picture yet, there are no rows to go up and down in.
                    None if matches!(key, Switch::Back | Switch::SameBack | Switch::Left | Switch::Up) => (self.chosen + count - 1) % count,
                    None => (self.chosen + 1) % count,
                };
                let _ = self.present(ui);
            }
        }
        if key == Switch::Take { Outcome::Closed } else { Outcome::Open }
    }

    fn take(&self) {
        if let Some(window) = self.chosen() {
            system::activate(system::hwnd(window.hwnd));
        }
    }

    /// Asks the shown window `i` to close and goes on without it.
    fn end(&mut self, ui: &mut Ui, i: usize) -> Outcome {
        if let Some(&at) = self.shown.get(i) {
            system::close(system::hwnd(self.remove(at).hwnd));
        }
        self.go_on(ui)
    }

    pub fn owns(&self, id: SurfaceId) -> bool {
        self.popup.as_ref().is_some_and(|p| p.surface.id() == id)
    }

    pub fn event(&mut self, ui: &mut Ui, event: &glaze_ui::Event) -> Outcome {
        use glaze_ui::{Button, Event};
        let Some(popup) = &mut self.popup else { return Outcome::Open };
        let hit = |popup: &Popup, p: glaze_ui::Point| popup.surface.shown().hit_at(p).map(|h| h.id);
        match event {
            Event::Move(p) => {
                let from = *popup.pointer.get_or_insert(p.screen);
                if (p.screen.0 - from.0).abs() + (p.screen.1 - from.1).abs() < 4 {
                    return Outcome::Open;
                }
                let hover = hit(popup, p.at);
                if hover != popup.hover {
                    popup.hover = hover;
                    if let Some(id) = hover {
                        self.chosen = (id as usize - 1) / 2;
                    }
                    let _ = self.present(ui);
                }
            }
            Event::Leave if popup.hover.take().is_some() => {
                let _ = self.present(ui);
            }
            Event::Release(p, button @ (Button::Left | Button::Middle)) => {
                let Some(id) = hit(popup, p.at) else { return Outcome::Open };
                let i = (id as usize - 1) / 2;
                if id % 2 == 0 || *button == Button::Middle {
                    return self.end(ui, i);
                }
                self.chosen = i;
                self.take();
                return Outcome::Closed;
            }
            _ => {}
        }
        Outcome::Open
    }
}

impl Popup {
    fn new() -> Result<Self> {
        let kind = || Kind::Popup { activate: false };
        let surface = Surface::new(kind(), "Windows", Role::Toolbar)?;
        surface.set_no_activate(true);
        let corners = Surface::new(kind(), "Window switcher corners", Role::Group)?;
        corners.set_click_through(true);
        Ok(Self {
            surface,
            corners,
            pictures: Previews::default(),
            cells: Vec::new(),
            size: (1, 1),
            origin: (0, 0),
            hover: None,
            pointer: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_window_fits_and_rows_are_centred() {
        for (count, scale) in [(1, 1.0), (4, 1.0), (13, 1.5), (40, 1.0)] {
            let aspects: Vec<f32> = (0..count).map(|i| [1.78, 0.6, 1.3, 3.0][i % 4]).collect();
            let room = (1600.0 * scale, 860.0 * scale);
            let (cells, size) = layout(&aspects, room, scale);
            assert_eq!(cells.len(), count);
            assert!(size.0 as f32 <= room.0 && size.1 as f32 <= room.1, "{count}: {size:?}");
            for (cell, aspect) in cells.iter().zip(&aspects) {
                let (r, t) = (cell.rect, cell.thumb);
                assert!(r.left >= 0.0 && r.right <= size.0 as f32 && r.bottom <= size.1 as f32);
                assert!(t.left >= r.left && t.right <= r.right && t.bottom <= r.bottom);
                assert!((t.width() / t.height() / aspect - 1.0).abs() < 0.05, "a window keeps its shape");
            }
            let last = cells.last().unwrap().rect.top;
            let row: Vec<_> = cells.iter().filter(|c| c.rect.top == last).collect();
            let (left, right) = (row[0].rect.left, size.0 as f32 - row.last().unwrap().rect.right);
            assert!((left - right).abs() <= 1.0, "{left} {right}");
        }
    }

    #[test]
    fn a_window_that_closes_leaves_and_the_chosen_one_stays() {
        let mut ui = Ui::new().unwrap();
        let tokens = Tokens::resolve(&Default::default(), &Default::default(), &crate::flyouts::look::fixed_system());
        let window = |hwnd| OpenWindow { hwnd, title: String::new(), app: String::new(), icon: None };
        let mut open =
            Switcher::new([1, 2, 3].map(window).into(), Some(1), Switch::Next, tokens, 1.0, (0, 0, 1600, 900))
                .unwrap();
        open.key(&mut ui, Switch::Next);
        assert_eq!(open.chosen().unwrap().hwnd, 3);
        assert_eq!(open.keep(&mut ui, &[window(3), window(1), window(4)]), Outcome::Open);
        assert_eq!(open.windows.iter().map(|w| w.hwnd).collect::<Vec<_>>(), [1, 3]);
        assert_eq!((open.chosen().unwrap().hwnd, open.icons.len()), (3, 2));
        assert_eq!(open.keep(&mut ui, &[window(1)]), Outcome::Open);
        assert_eq!(open.chosen().unwrap().hwnd, 1);
        assert_eq!(open.keep(&mut ui, &[]), Outcome::Closed);
    }

    fn sample(front: Option<isize>, key: Switch) -> Option<Switcher> {
        let tokens = Tokens::resolve(&Default::default(), &Default::default(), &crate::flyouts::look::fixed_system());
        let windows = [
            (1, "Inbox - Mail", "Chrome"),
            (2, "budget.xlsx", "Excel"),
            (3, "Release notes", "Chrome"),
            (4, "Quick notes", "Glaze Notes"),
            (5, "رسائل العائلة", "WhatsApp"),
        ];
        let windows = windows.map(|(hwnd, title, app)| OpenWindow { hwnd, title: title.into(), app: app.into(), icon: None });
        Switcher::new(windows.into(), front, key, tokens, 1.0, (0, 0, 1600, 900))
    }

    fn left(open: &Switcher) -> Vec<isize> {
        open.shown.iter().map(|&i| open.windows[i].hwnd).collect()
    }

    #[test]
    fn typing_leaves_the_windows_that_have_it() {
        let open = sample(Some(1), Switch::Next).unwrap();
        let typed = |own: &str, latin: &str| {
            let left = found(&open.windows, &[own.to_owned(), latin.to_owned()]);
            left.iter().map(|&i| open.windows[i].hwnd).collect::<Vec<_>>()
        };
        assert_eq!(typed("notes", "notes"), [3, 4]);
        // The start of a word before the middle of one: not the x of "Inbox".
        assert_eq!(typed("x", "x"), [2]);
        assert_eq!(typed("otes", "otes"), [3, 4]);
        // The keys of "chrome" with an Arabic layout, and an Arabic title with it.
        assert_eq!(typed("ؤاقخةث", "chrome"), [1, 3]);
        assert_eq!(typed("رسا", "vsh"), [5]);
        assert!(typed("zz", "zz").is_empty());
    }

    #[test]
    fn typing_and_one_app_narrow_the_switcher() {
        let mut ui = Ui::new().unwrap();
        let mut open = sample(Some(1), Switch::Next).unwrap();
        for letter in "NOTES".bytes() {
            open.key(&mut ui, Switch::Letter(letter.into()));
        }
        assert_eq!((left(&open), open.chosen().unwrap().hwnd), (vec![3, 4], 3));
        open.key(&mut ui, Switch::Next);
        for _ in 0..5 {
            open.key(&mut ui, Switch::Erase);
        }
        assert_eq!((left(&open).len(), open.chosen().unwrap().hwnd), (5, 4));
        open.key(&mut ui, Switch::Back);
        open.key(&mut ui, Switch::Only);
        assert_eq!((left(&open), open.chosen().unwrap().hwnd), (vec![1, 3], 3));
        // The last of them closes: the others are back.
        let there = sample(None, Switch::Next).unwrap().windows.into_iter().filter(|w| w.app != "Chrome");
        let there: Vec<_> = there.collect();
        assert_eq!(open.keep(&mut ui, &there), Outcome::Open);
        assert_eq!(left(&open), [2, 4, 5]);
        for letter in "ZZ".bytes() {
            open.key(&mut ui, Switch::Letter(letter.into()));
        }
        assert!(left(&open).is_empty() && open.chosen().is_none());
        assert_eq!(open.key(&mut ui, Switch::Next), Outcome::Open);
    }

    #[test]
    fn the_key_above_tab_goes_through_one_apps_windows() {
        let mut ui = Ui::new().unwrap();
        let mut open = sample(Some(1), Switch::Same).unwrap();
        assert_eq!((left(&open), open.chosen().unwrap().hwnd), (vec![1, 3], 3));
        open.key(&mut ui, Switch::Same);
        assert_eq!(open.chosen().unwrap().hwnd, 1);
        let mut open = sample(None, Switch::Next).unwrap();
        open.key(&mut ui, Switch::SameBack);
        assert_eq!((left(&open), open.chosen().unwrap().hwnd), (vec![1, 3], 3));
        // Excel has one window: nothing to go through.
        let tokens = open.tokens.clone();
        let excel = open.windows.swap_remove(1);
        assert!(Switcher::new(vec![excel, open.windows.remove(0)], Some(2), Switch::Same, tokens, 1.0, (0, 0, 1600, 900)).is_none());
    }

    #[test]
    fn what_was_typed_is_over_the_windows() {
        let mut ui = Ui::new().unwrap();
        let mut open = sample(Some(1), Switch::Next).unwrap();
        let mut picture = |open: &Switcher, name: &str| {
            let (cells, size) = place(&vec![1.6; open.shown.len()], (1400.0, 760.0), 1.0, open.has_head());
            let list = view(open, &cells, size, None, &mut ui);
            let image = glaze_ui::render(&mut ui, &list, size.0, size.1).unwrap();
            let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/bars");
            glaze_ui::golden::check(&image, &golden.join(format!("{name}.png"))).unwrap();
        };
        open.typed = ["notes".into(), "notes".into()];
        open.narrow(None);
        picture(&open, "switcher-typed");
        open.typed = ["quarterly".into(), "quarterly".into()];
        open.narrow(None);
        picture(&open, "switcher-none");
        open.typed = Default::default();
        open.only = Some("Chrome".into());
        open.narrow(None);
        picture(&open, "switcher-one-app");
    }

    #[test]
    fn arrows_move_between_rows_and_tab_goes_round() {
        let (cells, _) = layout(&[1.78; 9], (1000.0, 860.0), 1.0);
        let row = cells.iter().filter(|c| c.rect.top == cells[0].rect.top).count();
        assert!(row > 1 && row < 9);
        assert_eq!(step(&cells, 8, Switch::Next), 0);
        assert_eq!(step(&cells, 0, Switch::Back), 8);
        assert_eq!(step(&cells, 0, Switch::Down), row);
        assert_eq!(step(&cells, row, Switch::Up), 0);
        assert_eq!(step(&cells, 0, Switch::Up), 0);
    }
}
