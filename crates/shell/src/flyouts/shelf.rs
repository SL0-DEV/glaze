//! The shelf's panel: a tile for each thing on it, to be dragged into another program one by one,
//! a few together (a click chooses) or all at once.
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use glaze_config::shelf::Item;
use glaze_desktop::drag::Picture;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::theme::Radii;
use glaze_ui::{ButtonKind, DisplayList, Entry, Frame, HitId, Image, Interaction, Op, Rect, Role, Scroll, TextRole, Theme, Ui};

use super::kit::{Kit, header, note, note_height};
use super::{Cx, Effect, Panel, PanelCommand, Reply};
use crate::bars::modules::SHELF;
use crate::shelf::{self, Carry};

const KEEP: HitId = 1;
const ALL: HitId = 2;
const CLEAR: HitId = 3;
/// Two for each thing: its tile, and what takes it off.
const TILE: HitId = 100;
const ACROSS: usize = 3;
/// Design px.
const PICTURE: f32 = 64.0;
const GAP: f32 = 6.0;

/// What Windows says about one of the files.
#[derive(Clone, Default)]
struct Seen {
    there: bool,
    picture: Option<Arc<Image>>,
}

#[derive(Default)]
pub struct Shelf {
    items: Vec<Item>,
    keep: bool,
    revision: Option<u64>,
    seen: HashMap<u64, Seen>,
    chosen: Vec<u64>,
    scroll: Scroll,
    menu: Vec<Entry<PanelCommand>>,
    said: Option<String>,
}

/// What the menu of a thing does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Open,
    ShowInFolder,
    Copy,
    TakeOff,
}

/// Looks at a file for [`Reply::Shelf`], on the lane for pictures.
fn look(id: u64, path: &Path, side: u32) -> Reply {
    let there = path.try_exists().unwrap_or(true);
    let picture = there.then(|| super::launcher::picture(&path.to_string_lossy(), side)).flatten();
    Reply::Shelf { id, there, picture }
}

/// What follows the pointer: the first thing's picture, and how many come along.
pub fn picture(ui: &mut Ui, theme: &Theme, s: f32, image: Option<Arc<Image>>, count: usize) -> Option<Picture> {
    let (list, size) = card(ui, theme, s, image, count);
    let shown = glaze_ui::render(ui, &list, size.0, size.1).inspect_err(|e| log::warn!("the drag's picture: {e:#}")).ok()?;
    let grab = (size.0 as i32 / 2, size.1 as i32 / 2);
    Some(Picture { width: shown.width, height: shown.height, pixels: shown.pixels, grab })
}

fn card(ui: &mut Ui, theme: &Theme, s: f32, image: Option<Arc<Image>>, count: usize) -> (DisplayList, (u32, u32)) {
    let input = Interaction::default();
    let mut f = Frame::new(&mut ui.text, theme, s, &input);
    let c = f.theme.color;
    let (most, edge) = (f.px(PICTURE * 1.5), f.px(10.0));
    let (w, h) = image.as_ref().map_or((most / 2.0, most / 2.0), |image| {
        let fit = (most / image.width.max(image.height) as f32).min(1.0);
        ((image.width as f32 * fit).round(), (image.height as f32 * fit).round())
    });
    let rect = Rect::new(edge, edge, w, h);
    match image {
        Some(image) => f.push(Op::Image { rect, image, opacity: 1.0, source: None }),
        None => {
            f.fill(rect, f.px(10.0), c.elevated.with_alpha(1.0));
            f.icon(rect, Icon::File, 24.0, c.secondary);
        }
    }
    if count > 1 {
        let text = count.to_string();
        let high = f.px(20.0);
        let wide = (f.text.measure(&text, &f.font(TextRole::Footnote)).0 + f.px(12.0)).max(high);
        let badge = Rect::new((rect.right + edge - wide).max(0.0), 0.0, wide, high);
        f.fill(badge, high / 2.0, c.accent);
        f.text_in(badge, &text, TextRole::Footnote, c.on_accent, Align::Center);
    }
    (f.list, ((w + 2.0 * edge) as u32, (h + 2.0 * edge) as u32))
}

impl Shelf {
    pub fn new(cx: &mut Cx) -> Self {
        let mut shelf = Self { scroll: Scroll::new(&cx.look.theme().motion), ..Default::default() };
        shelf.follow(cx);
        shelf
    }

    #[cfg(test)]
    pub fn with(items: Vec<Item>, keep: bool, chosen: Vec<u64>, gone: &[u64], pictures: &[Option<Arc<Image>>]) -> Self {
        let seen = |(i, item): (usize, &Item)| {
            let there = !gone.contains(&item.id);
            (item.id, Seen { there, picture: pictures.get(i).cloned().flatten().filter(|_| there) })
        };
        Self { seen: items.iter().enumerate().map(seen).collect(), items, keep, chosen, ..Default::default() }
    }

    /// Takes over what is on the shelf now, and asks for the pictures of what is new.
    fn follow(&mut self, cx: &mut Cx) -> bool {
        let now = shelf::revision();
        if self.revision.replace(now) == Some(now) {
            return false;
        }
        (self.items, self.keep) = shelf::with(|shelf| (shelf.items.iter().rev().cloned().collect(), shelf.keep));
        self.chosen.retain(|id| self.items.iter().any(|item| item.id == *id));
        let side = (PICTURE * 1.5 * cx.scale) as u32;
        for item in self.items.iter().filter(|item| !self.seen.contains_key(&item.id)) {
            let (id, path) = (item.id, item.path.clone());
            cx.lanes.pictures(move || look(id, &path, side));
        }
        for item in &self.items {
            self.seen.entry(item.id).or_insert(Seen { there: true, picture: None });
        }
        true
    }

    fn at(&self, id: HitId) -> Option<&Item> {
        self.items.get((id.checked_sub(TILE)? / 2) as usize)
    }

    fn is_there(&self, item: &Item) -> bool {
        self.seen.get(&item.id).is_none_or(|seen| seen.there)
    }

    /// What is dragged from tile or row `id`: a chosen thing brings the other chosen ones along.
    fn dragged(&self, id: HitId) -> Vec<&Item> {
        let one = self.at(id).map(|item| item.id);
        let all = |item: &&Item| match one {
            Some(one) if self.chosen.contains(&one) => self.chosen.contains(&item.id),
            Some(one) => item.id == one,
            None => id == ALL && (self.chosen.is_empty() || self.chosen.contains(&item.id)),
        };
        self.items.iter().filter(all).filter(|item| self.is_there(item)).collect()
    }

    fn take_off(&mut self, ids: &[u64]) -> Effect {
        self.said = shelf::change(|shelf| {
            shelf.remove(ids);
            Ok(())
        })
        .err();
        Effect::Redraw
    }

    fn open(&mut self, id: HitId) -> Effect {
        let Some(item) = self.at(id) else { return Effect::None };
        if !self.is_there(item) {
            return Effect::None;
        }
        super::launcher::actions::open(&item.path.to_string_lossy(), "");
        Effect::Close
    }

    fn tile(&self, f: &mut Frame, rect: Rect, index: usize, item: &Item) {
        let c = f.theme.color;
        let (id, off) = (TILE + 2 * index as HitId, TILE + 2 * index as HitId + 1);
        let seen = self.seen.get(&item.id).cloned().unwrap_or_default();
        let chosen = self.chosen.contains(&item.id);
        let radius = f.px(Radii::concentric(f.theme.radius.card, 2.0, f.theme.radius.small));
        f.fill(rect, radius, if chosen { c.accent_wash } else { c.card });
        f.wash(id, rect, radius, true);
        let inner = rect.inflate(-f.px(6.0));
        let picture = Rect { bottom: inner.top + f.px(PICTURE), ..inner };
        match &seen.picture {
            Some(image) => {
                let (w, h) = (image.width as f32, image.height as f32);
                let fit = (picture.width() / w).min(picture.height() / h).min(1.0);
                let rect = picture.place((w * fit).round(), (h * fit).round(), Align::Center, Align::Center);
                f.push(Op::Image { rect, image: image.clone(), opacity: 1.0, source: None });
            }
            None if seen.there => f.icon(picture, Icon::File, 26.0, c.tertiary),
            None => f.icon(picture, Icon::Warning, 22.0, c.tertiary),
        }
        let name = Rect { top: inner.bottom - f.line(TextRole::Caption), ..inner };
        let (says, ink) = if seen.there { (item.name(), c.label) } else { ("Missing".into(), c.tertiary) };
        f.text_in(name, &says, TextRole::Caption, ink, Align::Center);
        f.focus_ring(id, rect, radius);
        let label = if seen.there { item.name() } else { format!("{}, moved or deleted", item.name()) };
        f.hit(id, rect, Role::Button, &label, true, Some(chosen));
        let d = f.px(20.0);
        let corner = Rect::new(rect.right - d - f.px(3.0), rect.top + f.px(3.0), d, d);
        let near = |hit: HitId| f.input.hover == Some(hit) || f.input.focus == Some(hit);
        if near(id) || near(off) {
            f.fill(corner, d / 2.0, c.elevated);
            f.wash(off, corner, d / 2.0, true);
            f.icon(corner, Icon::Close, 11.0, c.label);
            f.focus_ring(off, corner, d / 2.0);
        }
        f.hit(off, corner, Role::Button, &format!("Take {} off the shelf", item.name()), true, None);
    }
}

impl Panel for Shelf {
    fn width(&self) -> f32 {
        320.0
    }

    fn view(&self, kit: &mut Kit) {
        kit.frame(|f, area| {
            let gap = f.px(8.0);
            let mut column = Stack::column(area, gap);
            let pin = (KEEP, Icon::Pin, "Keep things here after dragging them out", self.keep);
            header(f, &mut column, "Shelf", false, &[pin][..usize::from(!self.items.is_empty())]);
            if self.items.is_empty() {
                let how = "Drop files on the bar or the dock. They wait here until you drag them to where they belong.";
                let height = f.empty(column.rest(), Some(SHELF), "Nothing on the shelf", None);
                column.next(height - gap);
                let style = f.font(TextRole::Footnote);
                let lines = f.text.lines(how, &style, column.rect.width() - f.px(24.0), 4);
                let line = f.line(TextRole::Footnote);
                let mut text = Stack::column(column.next(lines.len() as f32 * line + f.px(8.0)), 0.0);
                for said in lines {
                    f.text_in(text.next(line), &said, TextRole::Footnote, f.theme.color.secondary, Align::Center);
                }
                return area.top + column.used();
            }
            let count = self.items.len();
            let between = f.px(GAP);
            let tile = f.px(PICTURE) + f.px(4.0) + f.line(TextRole::Caption) + 2.0 * f.px(6.0);
            let rows = count.div_ceil(ACROSS) as f32;
            let content = rows * (tile + between) - between;
            let foot = f.px(f.theme.metrics.control) + gap;
            let below = if count > 1 { foot } else { 0.0 }
                + self.said.as_ref().map_or(0.0, |said| note_height(f, &column, said, gap));
            // At most four rows and a bit of the next, which says that there is more.
            let most = (column.rest().height() - below).min(4.4 * (tile + between)).max(tile);
            let viewport = column.next(content.min(most));
            f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
                let width = ((viewport.width() - (ACROSS as f32 - 1.0) * between) / ACROSS as f32).floor();
                for (i, item) in self.items.iter().enumerate() {
                    let (x, y) = ((i % ACROSS) as f32, (i / ACROSS) as f32);
                    let place = Rect::new(at.x + x * (width + between), at.y + y * (tile + between), width, tile);
                    self.tile(f, place, i, item);
                }
                content
            });
            if count > 1 {
                let row = column.next(f.px(f.theme.metrics.control));
                let (width, _) = f.button_size("Clear", false);
                let (clear, all) = row.take_right(width, gap);
                f.button(CLEAR, clear, "Clear", None, ButtonKind::Gray, true);
                let (what, how_many) = if self.chosen.is_empty() { ("Drag all", count) } else { ("Drag these", self.chosen.len()) };
                f.button(ALL, all, &format!("{what} {how_many}"), Some(Icon::Grip), ButtonKind::Gray, true);
            }
            if let Some(said) = &self.said {
                note(f, &mut column, said, f.theme.color.destructive);
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        match id {
            KEEP => {
                let keep = !self.keep;
                self.said = shelf::change(|shelf| {
                    shelf.keep = keep;
                    Ok(())
                })
                .err();
                Effect::Redraw
            }
            CLEAR => {
                let ids: Vec<u64> = self.items.iter().map(|item| item.id).collect();
                self.take_off(&ids)
            }
            ALL => {
                self.chosen = if self.chosen.is_empty() { self.items.iter().map(|item| item.id).collect() } else { vec![] };
                Effect::Redraw
            }
            id => {
                let Some(thing) = self.at(id).map(|item| item.id) else { return Effect::None };
                if (id - TILE) % 2 == 1 {
                    return self.take_off(&[thing]);
                }
                match self.chosen.iter().position(|chosen| *chosen == thing) {
                    Some(at) => {
                        self.chosen.remove(at);
                    }
                    None => self.chosen.push(thing),
                }
                Effect::Redraw
            }
        }
    }

    fn double(&mut self, id: HitId, _: &mut Cx) -> Effect {
        self.open(id)
    }

    fn context(&mut self, id: HitId, _: &mut Cx) -> Effect {
        let Some(item) = self.at(id) else { return Effect::None };
        let thing = item.id;
        let entry = |label: &str, act| Entry::action(label, PanelCommand::Shelf(act, thing));
        self.menu = if self.is_there(item) {
            vec![entry("Open", Act::Open), entry("Show in folder", Act::ShowInFolder), entry("Copy", Act::Copy), Entry::Separator]
        } else {
            vec![]
        };
        self.menu.push(entry("Take off the shelf", Act::TakeOff));
        Effect::Menu
    }

    fn menu(&mut self) -> Vec<Entry<PanelCommand>> {
        std::mem::take(&mut self.menu)
    }

    fn command(&mut self, command: PanelCommand, _: &mut Cx) -> Effect {
        let PanelCommand::Shelf(act, thing) = command else { return Effect::None };
        let Some(at) = self.items.iter().position(|item| item.id == thing) else { return Effect::None };
        let id = TILE + 2 * at as HitId;
        match act {
            Act::Open => self.open(id),
            Act::ShowInFolder => {
                super::launcher::actions::show_in_folder(&self.items[at].path.to_string_lossy());
                Effect::Close
            }
            Act::Copy => {
                let files: Vec<_> = self.dragged(id).into_iter().map(|item| item.path.clone()).collect();
                self.said = glaze_desktop::drag::copy(&files).err().map(|e| format!("{e:#}"));
                if self.said.is_none() { Effect::Close } else { Effect::Redraw }
            }
            Act::TakeOff => self.take_off(&[thing]),
        }
    }

    fn carry(&self, id: HitId) -> Option<(Carry, Option<Arc<Image>>)> {
        let items = self.dragged(id);
        let first = items.first()?;
        let picture = self.seen.get(&first.id).and_then(|seen| seen.picture.clone());
        let carry = Carry { ids: items.iter().map(|item| item.id).collect(), files: items.iter().map(|item| item.path.clone()).collect() };
        Some((carry, picture))
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        self.follow(cx)
    }

    fn reply(&mut self, reply: &Reply, _: &mut Cx) -> bool {
        let Reply::Shelf { id, there, picture } = reply else { return false };
        self.seen.insert(*id, Seen { there: *there, picture: picture.clone() });
        true
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;
        if key != VK_DELETE.0 || self.chosen.is_empty() {
            return None;
        }
        let chosen = std::mem::take(&mut self.chosen);
        Some(self.take_off(&chosen))
    }

    fn scrolls(&mut self) -> Option<&mut Scroll> {
        Some(&mut self.scroll)
    }

    fn wheel(&mut self, _: Option<HitId>, delta: i16, cx: &mut Cx) -> Effect {
        if self.scroll.wheel(delta, cx.scale, Instant::now()) { Effect::Redraw } else { Effect::None }
    }

    fn tick(&mut self, now: Instant, _: &mut Cx) -> (bool, Option<Instant>) {
        self.scroll.tick(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_thing_is_dragged_with_the_others_and_never_one_that_is_gone() {
        let item = |id: u64, name: &str| Item { id, path: Path::new(r"C:\Work").join(name) };
        let items = vec![item(4, "a.png"), item(5, "b.pdf"), item(6, "c.txt"), item(7, "gone.zip")];
        let shelf = |chosen| Shelf::with(items.clone(), false, chosen, &[7], &[]);
        let ids = |shelf: &Shelf, hit| shelf.carry(hit).map(|(carry, _)| carry.ids);
        let none = shelf(vec![]);
        assert_eq!(ids(&none, TILE + 2), Some(vec![5]));
        assert_eq!(ids(&none, ALL), Some(vec![4, 5, 6]));
        assert_eq!(ids(&none, TILE + 6), None, "a file that is gone");
        assert_eq!(ids(&none, CLEAR), None);
        let two = shelf(vec![4, 6]);
        assert_eq!(ids(&two, TILE), Some(vec![4, 6]));
        assert_eq!(ids(&two, TILE + 2), Some(vec![5]), "not one of the chosen");
        assert_eq!(ids(&two, ALL), Some(vec![4, 6]));
    }
}
