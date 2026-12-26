//! How the launcher looks: the field, the tabs under it, the results in sections, the chosen
//! file or clip beside them, what lies over them, and the footer that says what the keys do.
//! Lengths here are design px unless a function takes the scale `s`.

use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use glaze_ui::icons::Icon;
use glaze_ui::layout::Align;
use glaze_ui::{ButtonKind, Frame, HitId, Op, Rect, Rgba, Role, Scheme, TextRole, TextStyle};

use super::actions::Action;
use super::details::Details;
use super::item::{Art, Item, Run};
use super::{ACTION, ACTIONS, APART, BESIDE, CANCEL, CLEAR, HOLD, LEAVE, Launcher, Over, POWER, PRIMARY, Prompt, SETTINGS, SURE, Scope, TAB};
use crate::flyouts::{LIST, folder};
use crate::flyouts::kit::{Kit, header_button};

/// The search text's size (Spotlight's large field).
pub const FIELD_TEXT: f32 = 20.0;
pub const ROW: f32 = 40.0;
/// Emoji in one row at full width.
pub const EMOJI: usize = 12;
/// And how large, in design px.
pub const EMOJI_SIZE: f32 = 26.0;
/// The most a picture in the pane is decoded to.
pub const PICTURE: f32 = 380.0;
const HEIGHT: f32 = 520.0;
/// From the panel's edge to everything in it.
const EDGE: f32 = 12.0;
const FIELD: f32 = 40.0;
const TABS: f32 = 26.0;
const FOOTER: f32 = 32.0;
const HEADER: f32 = 26.0;
/// A row's icon.
pub const ART: f32 = 26.0;

/// The field's row, and in it the rectangle of its text, at scale `s`.
pub fn field_rects(s: f32, width: f32) -> (Rect, Rect) {
    let px = |v: f32| (v * s).round();
    let well = Rect::new(px(EDGE), px(EDGE - 2.0), px(width) - 2.0 * px(EDGE), px(FIELD));
    let line = (FIELD_TEXT * s * 1.33).ceil().min(well.height());
    let top = (well.top + (well.height() - line) / 2.0).round();
    (well, Rect { left: well.left + px(40.0), right: well.right - px(40.0), top, bottom: top + line })
}

/// How wide the list is in a launcher `width` wide, beside the pane or alone.
pub fn list_width(width: f32, pane: bool) -> f32 {
    let room = width - 2.0 * EDGE;
    if pane { (room * 0.46).round() } else { room }
}

// ---- The list ----------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cells {
    /// One answer: what was asked on the left, what it comes to on the right.
    Answer,
    Rows,
    Tiles,
    /// A theme in its own colors.
    Themes,
    Emoji,
}

impl Cells {
    fn columns(self, width: f32, s: f32) -> usize {
        let least = match self {
            Self::Answer | Self::Rows => return 1,
            Self::Tiles => 112.0,
            Self::Themes => 180.0,
            Self::Emoji => 62.0,
        };
        ((width / (least * s)) as usize).max(1)
    }

    fn height(self) -> f32 {
        match self {
            Self::Answer => 104.0,
            Self::Rows => ROW,
            Self::Tiles => 80.0,
            Self::Themes => 84.0,
            Self::Emoji => 52.0,
        }
    }
}

struct Section {
    title: String,
    cells: Cells,
    /// Its place among [`List::items`].
    first: usize,
    count: usize,
}

impl Section {
    fn row(&self, s: f32) -> f32 {
        (self.cells.height() * s).round()
    }

    fn height(&self, width: f32, s: f32) -> f32 {
        (HEADER * s).round() + self.count.div_ceil(self.cells.columns(width, s)) as f32 * self.row(s)
    }

    /// Item `n` of this section, from the section's top left.
    fn cell(&self, n: usize, width: f32, s: f32) -> Rect {
        let columns = self.cells.columns(width, s);
        let wide = width / columns as f32;
        let (column, row) = ((n % columns) as f32, (n / columns) as f32);
        let (left, right) = ((column * wide).round(), ((column + 1.0) * wide).round());
        Rect::new(left, (HEADER * s).round() + row * self.row(s), right - left, self.row(s))
    }
}

/// The results in sections, with where each one is. Heights come from the kind of cell alone, so
/// thousands of rows cost nothing until they are on screen.
#[derive(Default)]
pub struct List {
    pub items: Vec<Rc<Item>>,
    sections: Vec<Section>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
}

impl List {
    /// Adds a section, unless nothing is in it.
    pub fn add(&mut self, title: &str, cells: Cells, items: impl IntoIterator<Item = Rc<Item>>) {
        let first = self.items.len();
        self.items.extend(items);
        let count = self.items.len() - first;
        if count > 0 {
            self.sections.push(Section { title: title.into(), cells, first, count });
        }
    }

    /// Each section with its top.
    fn placed(&self, width: f32, s: f32) -> impl Iterator<Item = (f32, &Section)> {
        self.sections.iter().scan(0.0, move |y, section| {
            let top = *y;
            *y += section.height(width, s);
            Some((top, section))
        })
    }

    fn height(&self, width: f32, s: f32) -> f32 {
        self.sections.iter().map(|section| section.height(width, s)).sum()
    }

    /// The items between `top` and `bottom` of the list, whole rows of them.
    fn between(&self, top: f32, bottom: f32, width: f32, s: f32) -> Range<usize> {
        let mut range: Option<Range<usize>> = None;
        for (y, section) in self.placed(width, s) {
            let (cells, row) = (y + (HEADER * s).round(), section.row(s));
            let columns = section.cells.columns(width, s);
            let first = (((top - cells) / row).floor().max(0.0) as usize * columns).min(section.count);
            let last = (((bottom - cells) / row).ceil().max(0.0) as usize * columns).min(section.count);
            if first < last {
                let start = range.as_ref().map_or(section.first + first, |r| r.start);
                range = Some(start..section.first + last);
            }
        }
        range.unwrap_or(0..0)
    }

    /// The items on screen when scrolled to `offset`, and about a screen more to either side.
    pub fn on_screen(&self, width: f32, s: f32, offset: f32) -> Range<usize> {
        let screen = HEIGHT * s;
        self.between(offset - screen / 2.0, offset + screen * 1.5, width, s)
    }

    /// The section of item `index` with its top, and the item's rectangle in the list.
    fn at(&self, index: usize, width: f32, s: f32) -> Option<(&Section, Rect)> {
        let (top, section) = self.placed(width, s).find(|(_, section)| index < section.first + section.count)?;
        Some((section, section.cell(index - section.first, width, s).offset(0.0, top)))
    }

    /// Item `index`'s top and bottom; a section's first row brings its title along.
    pub fn reach(&self, index: usize, width: f32, s: f32) -> Option<(f32, f32)> {
        let (section, cell) = self.at(index, width, s)?;
        let first = index - section.first < section.cells.columns(width, s);
        Some((cell.top - if first { (HEADER * s).round() } else { 0.0 }, cell.bottom))
    }

    pub fn in_grid(&self, index: usize) -> bool {
        let section = self.sections.iter().find(|section| index < section.first + section.count);
        section.is_some_and(|section| matches!(section.cells, Cells::Tiles | Cells::Themes | Cells::Emoji))
    }

    /// The item reached from `index`: up and down keep the column, and go around at the ends.
    pub fn step(&self, index: usize, step: Step, width: f32, s: f32) -> usize {
        let last = self.items.len().saturating_sub(1);
        let index = index.min(last);
        match step {
            Step::Left => index.saturating_sub(1),
            Step::Right => (index + 1).min(last),
            Step::Down => self.row_from(index, true, width, s).unwrap_or(0),
            Step::Up => self.row_from(index, false, width, s).unwrap_or(last),
            Step::PageDown | Step::PageUp => {
                let down = step == Step::PageDown;
                (0..8).try_fold(index, |at, _| self.row_from(at, down, width, s).ok_or(at)).unwrap_or_else(|end| end)
            }
        }
    }

    /// The item under (or over) `index`, in the next section when its own ends there.
    fn row_from(&self, index: usize, down: bool, width: f32, s: f32) -> Option<usize> {
        let at = self.sections.iter().position(|section| index < section.first + section.count)?;
        let section = &self.sections[at];
        let (n, columns) = (index - section.first, section.cells.columns(width, s));
        let (row, rows) = (n / columns, section.count.div_ceil(columns));
        if down && row + 1 < rows {
            return Some(section.first + (n + columns).min(section.count - 1));
        }
        if !down && row > 0 {
            return Some(index - columns);
        }
        let next = self.sections.get(if down { at + 1 } else { at.checked_sub(1)? })?;
        let across = (n % columns) as f32 / columns as f32;
        let columns = next.cells.columns(width, s);
        let column = (across * columns as f32) as usize;
        let row = if down { 0 } else { next.count.div_ceil(columns) - 1 };
        Some(next.first + (row * columns + column).min(next.count - 1))
    }
}

// ---- Drawing -----------------------------------------------------------------------------------

impl Launcher {
    pub(super) fn draw(&self, kit: &mut Kit) {
        colors(kit);
        let s = kit.s;
        let height = kit.limit.min(kit.px(HEIGHT) - kit.pad());
        let panel = Rect::new(kit.px(EDGE), 0.0, kit.px(self.width) - 2.0 * kit.px(EDGE), height + kit.pad());
        kit.frame(|f, _| {
            let (well, text) = field_rects(s, self.width);
            self.draw_field(f, well, text);
            let (tabs, rest) = Rect { top: well.bottom + f.px(4.0), bottom: panel.bottom - f.px(8.0), ..panel }.take_top(f.px(TABS), f.px(8.0));
            self.draw_tabs(f, tabs);
            let (footer, body) = rest.take_bottom(f.px(FOOTER), f.px(8.0));
            self.draw_body(f, body);
            self.draw_footer(f, footer);
            height
        });
    }

    fn draw_field(&self, f: &mut Frame, well: Rect, text: Rect) {
        let c = f.theme.color;
        let button = Rect { right: well.left + f.px(32.0), ..well };
        if self.over.is_some() {
            header_button(f, LEAVE, button, Icon::ChevronLeft, 28.0, "Back", false, true);
        } else {
            f.icon(button, if self.scope == Scope::Clipboard { Icon::Clipboard } else { Icon::Search }, 18.0, c.secondary);
        }
        let style = TextStyle::new(&f.theme.font.family, Self::field_text(f.s));
        let plain = |f: &mut Frame, words: &str, color: Rgba| {
            let (_, h) = f.text.measure("Ag", &style);
            f.label_styled(text.left + f.px(2.0), well.top + (well.height() - h) / 2.0, words, &style, color, text.width());
        };
        if self.query.is_empty() {
            let words = match &self.over {
                None if self.scope == Scope::All && self.provider.is_some() => "Search, calculate, or ask with a ?…",
                None => self.scope.placeholder(),
                Some(Over::Actions { .. }) => "Search actions…",
                Some(Over::Confirm { .. }) => "Enter for yes, Escape for no",
                Some(Over::Prompt(Prompt::ShortName(_))) => "A short name, such as “ps”…",
                Some(Over::Prompt(Prompt::Snippet(_))) => "The snippet's name…",
                Some(Over::Prompt(Prompt::Short(_))) => "What to type, such as “;addr”…",
                Some(Over::Prompt(Prompt::Address)) => "The address; {} stands for what you search…",
                Some(Over::Prompt(Prompt::LinkName(_))) => "The link's name…",
                Some(Over::Prompt(Prompt::Layout)) => "The layout's name, such as “Work”…",
            };
            plain(f, words, c.tertiary);
        } else if self.over.is_none() {
            let clear = Rect { left: well.right - f.px(32.0), ..well };
            header_button(f, CLEAR, clear, Icon::Close, 24.0, "Clear search", false, true);
        }
        match &self.field {
            Some(field) => {
                field.set_rect(text);
                field.set_style(&style, c.label);
                f.push(Op::TextField { rect: text, field: field.clone(), revision: field.revision() });
            }
            None => plain(f, &self.query, c.label),
        }
    }

    fn draw_tabs(&self, f: &mut Frame, row: Rect) {
        let c = f.theme.color;
        let enabled = self.over.is_none();
        let mut left = row.left;
        for (i, tab) in self.tabs().enumerate() {
            let active = tab == self.scope;
            let style = f.font(TextRole::Subheadline);
            let width = (f.text.measure(tab.label(), &style).0 + f.px(20.0)).ceil();
            let rect = Rect::new(left, row.top, width, row.height());
            if rect.right > row.right {
                break;
            }
            let radius = f.control_radius(rect.height());
            if active {
                f.fill(rect, radius, c.fill);
            }
            f.wash(TAB + i as HitId, rect, radius, enabled && !active);
            f.text_in(rect, tab.label(), TextRole::Subheadline, if active { c.label } else { c.secondary }, Align::Center);
            f.hit(TAB + i as HitId, rect, Role::Button, tab.label(), enabled, Some(active));
            left = rect.right + f.px(2.0);
        }
    }

    fn draw_body(&self, f: &mut Frame, body: Rect) {
        if let Some(asked) = &self.asked {
            let area = Rect { top: body.top + f.px(6.0), bottom: body.bottom - f.px(8.0), ..body };
            let room = area.height() - f.px(30.0);
            asked.view(f, &mut glaze_ui::layout::Stack::column(area, f.px(6.0)), room, &self.scroll);
            return;
        }
        if self.list.items.is_empty() {
            self.draw_empty(f, body);
        } else {
            let width = f.px(list_width(self.width, self.pane()));
            self.draw_list(f, Rect { right: body.left + width, ..body });
            if self.pane() {
                let line = body.left + width + f.px(6.0);
                self.draw_pane(f, Rect { left: line + f.px(12.0), top: body.top + f.px(12.0), bottom: body.bottom - f.px(8.0), ..body });
            }
        }
        if self.over.is_some() {
            f.hit(BESIDE, body, Role::Button, "Close", true, None);
        }
        match &self.over {
            Some(Over::Actions { item, chosen, .. }) => self.draw_actions(f, body, item, *chosen),
            Some(Over::Confirm { question, detail, .. }) => draw_dialog(f, body, question, detail, "Yes, go on", ButtonKind::Destructive),
            Some(Over::Prompt(prompt)) => draw_prompt(f, body, prompt),
            None => {}
        }
    }

    /// What keeps a search for files from being complete, in a line for the footer.
    pub(super) fn index_note(&self) -> Option<String> {
        use glaze_index::Progress;
        let (scope, query) = self.asked_for();
        if !self.config.files || query.is_empty() || !matches!(scope, Scope::All | Scope::Files) {
            return None;
        }
        Some(match self.index.as_ref()? {
            Progress::Ready => return None,
            Progress::Starting | Progress::Loading { .. } => "Getting the list of files ready…".into(),
            Progress::Reading { drive, files, .. } => {
                format!("Reading drive {drive} · {} files so far", glaze_calc::grouped(&files.to_string()))
            }
            Progress::Updating => "Catching up with new files…".into(),
            Progress::Off => "Searching all drives is off".into(),
            Progress::NoRoom => "The disk is too full to list its files".into(),
            Progress::Failed => "The list of files could not be read".into(),
        })
    }

    fn draw_empty(&self, f: &mut Frame, body: Rect) {
        let nothing = "Nothing fits";
        let reading = self.index.as_ref().is_some_and(|p| p.busy()).then(|| self.index_note()).flatten();
        let (icon, title, detail) = match self.scope {
            Scope::Clipboard => match &self.clips {
                None => (Icon::Clipboard, "Reading the clipboard history…", ""),
                Some(clips) if !clips.enabled => (Icon::Clipboard, "Clipboard history is off", "Turn it on in Windows Settings; the gear below opens them."),
                Some(clips) if clips.entries.is_empty() => (Icon::Clipboard, "Nothing copied yet", "Text, links and pictures you copy show up here."),
                Some(_) => (Icon::Search, nothing, "No copied text has these letters in it."),
            },
            Scope::Files if !self.searched => (Icon::Search, "Searching files…", ""),
            Scope::Files if self.query.is_empty() => (Icon::File, "No recent files", "Type a name to search every drive."),
            Scope::Files | Scope::All if reading.is_some() => (Icon::Search, "Nothing yet", "Results come in while the drives are read."),
            Scope::Files => (Icon::Search, nothing, "Try fewer letters, or a part of the folder's name."),
            Scope::Windows if self.query.is_empty() => (Icon::Window, "No open windows", ""),
            _ if self.loading => (Icon::Apps, "Finding apps…", ""),
            Scope::All if !self.searched => (Icon::Search, "Searching files…", ""),
            Scope::All => (Icon::Search, nothing, "Try another word, a sum, or “12 usd to eur”."),
            _ => (Icon::Search, nothing, "Press Escape to clear the search."),
        };
        let top = body.top + (body.height() - f.px(120.0)) / 2.0;
        f.empty(Rect { top, ..body }, Some(icon), title, (!detail.is_empty()).then_some(detail));
    }

    fn draw_list(&self, f: &mut Frame, viewport: Rect) {
        let (width, s) = (viewport.width(), f.s);
        let enabled = self.over.is_none();
        let bottom_gap = f.px(6.0);
        f.scroll(viewport, &self.scroll, Instant::now(), |f, at| {
            let (top, bottom) = (viewport.top - at.y, viewport.bottom - at.y);
            let visible = self.list.between(top, bottom, width, s);
            for (y, section) in self.list.placed(width, s) {
                if y >= bottom {
                    break;
                }
                if y + section.height(width, s) <= top {
                    continue;
                }
                let head = Rect::new(at.x + f.px(10.0), at.y + y + f.px(4.0), width - f.px(20.0), f.px(HEADER - 4.0));
                f.text_in(head, &section.title, TextRole::Subheadline, f.theme.color.tertiary, Align::Start);
                let shown = visible.start.max(section.first)..visible.end.min(section.first + section.count);
                for i in shown {
                    let (item, id) = (&self.list.items[i], LIST + i as HitId);
                    let cell = section.cell(i - section.first, width, s).offset(at.x, at.y + y);
                    let chosen = i == self.chosen;
                    let radius = f.px(match section.cells {
                        Cells::Answer => f.theme.radius.card,
                        _ => f.theme.radius.control.unwrap_or(8.0).min(8.0),
                    });
                    let place = match section.cells {
                        Cells::Rows => cell,
                        _ => cell.inflate(-f.px(2.0)),
                    };
                    match (chosen, section.cells) {
                        // A theme is its own card.
                        (_, Cells::Themes) => {}
                        (true, _) => f.fill(place, radius, f.theme.color.accent_wash),
                        (false, Cells::Answer | Cells::Tiles) => f.fill(place, radius, f.theme.color.card),
                        (false, _) => {}
                    }
                    if section.cells != Cells::Themes {
                        f.wash(id, place, radius, enabled && !chosen);
                    }
                    match section.cells {
                        Cells::Answer => self.draw_answer(f, place),
                        Cells::Rows => self.draw_row(f, item, place),
                        Cells::Tiles => {
                            let art = f.px(34.0);
                            let (picture, name) = Rect { top: place.top + f.px(9.0), bottom: place.bottom - f.px(6.0), ..place }.take_top(art, f.px(4.0));
                            self.draw_art(f, item, picture.place(art, art, Align::Center, Align::Center));
                            f.text_in(name.inflate(-f.px(4.0)), &item.name, TextRole::Footnote, f.theme.color.label, Align::Center);
                        }
                        Cells::Themes => draw_theme(f, item, place, chosen),
                        Cells::Emoji => match (&self.faces, &item.run) {
                            (Some(faces), Run::Emoji(emoji)) => {
                                if let Some(image) = faces.get(emoji) {
                                    let at = place.place(image.width as f32, image.height as f32, Align::Center, Align::Center);
                                    let rect = Rect::new(at.left.round(), at.top.round(), at.width(), at.height());
                                    f.push(Op::Image { rect, image: image.clone(), opacity: 1.0, source: None });
                                }
                            }
                            _ => draw_emoji(f, item, place, EMOJI_SIZE),
                        },
                    }
                    let said = if item.detail.is_empty() { item.name.clone() } else { format!("{}, {}", item.name, item.detail) };
                    // What is covered cannot be reached, by a screen reader either.
                    if enabled {
                        f.hit(id, place, Role::Button, &said, true, Some(chosen));
                    }
                }
            }
            self.list.height(width, s) + bottom_gap
        });
    }

    fn draw_row(&self, f: &mut Frame, item: &Item, row: Rect) {
        let c = f.theme.color;
        let art = f.px(ART);
        let inner = Rect { left: row.left + f.px(8.0), right: row.right - f.px(12.0), ..row };
        let (picture, mut rest) = inner.take_left(art, f.px(11.0));
        self.draw_art(f, item, picture.place(art, art, Align::Center, Align::Center));
        let small = f.font(TextRole::Footnote);
        // A tab holds one kind of thing, which it already says.
        if self.scope == Scope::All && row.width() >= f.px(480.0) {
            let kind = item.kind();
            let width = f.text.measure(kind, &small).0.ceil();
            let (place, left) = rest.take_right(width, f.px(10.0));
            f.text_in(place, kind, TextRole::Footnote, c.tertiary, Align::End);
            rest = left;
        }
        let alias = self.history.aliases.iter().find(|a| a.id == item.id).map(|a| &a.name);
        // What a snippet unfolds from.
        let short = matches!(item.run, Run::Snippet(_))
            .then(|| self.config.snippets.iter().find(|s| item.id.strip_prefix("text:") == Some(&s.name)))
            .flatten()
            .map(|s| &s.short);
        for name in [alias, short].into_iter().flatten().filter(|name| !name.is_empty()) {
            let width = (f.text.measure(name, &small).0 + f.px(12.0)).ceil();
            let (place, left) = rest.take_right(width, f.px(10.0));
            key(f, place, name);
            rest = left;
        }
        if let Some(place) = self.marks.iter().position(|mark| item.run == Run::Clip(*mark)) {
            let side = f.px(18.0);
            let (badge, left) = rest.take_right(side, f.px(10.0));
            let badge = badge.place(side, side, Align::Center, Align::Center);
            f.fill(badge, side / 2.0, c.accent);
            f.text_in(badge, &(place + 1).to_string(), TextRole::Caption, c.on_accent, Align::Center);
            rest = left;
        }
        // Files say where they are on the row, so the name gets at most two thirds of it.
        let most = if item.detail.is_empty() { rest.width() } else { rest.width() * 0.68 };
        let (width, _) = f.text_in(Rect { right: rest.left + most, ..rest }, &item.name, TextRole::Body, c.label, Align::Start);
        let detail = Rect { left: rest.left + width + f.px(9.0), ..rest };
        if !item.detail.is_empty() && detail.width() > f.px(30.0) {
            f.text_in(detail, &item.detail, TextRole::Callout, c.secondary, Align::Start);
        }
    }

    /// An item's picture in the square `at`.
    fn draw_art(&self, f: &mut Frame, item: &Item, at: Rect) {
        let c = f.theme.color;
        let side = at.height();
        let radius = (side * 0.24).round();
        let glyph = |f: &mut Frame, icon: Icon| {
            f.fill(at, radius, c.fill);
            f.icon(at, icon, (side / f.s * 0.58).round(), c.label);
        };
        let seen = item.unseen().and_then(|path| self.files_seen.get(Path::new(path))?.clone());
        match &item.art {
            Art::Icon(icon) => match seen {
                Some(image) => folder::whole(f, at, image),
                None => glyph(f, *icon),
            },
            Art::Picture(path) => match path.as_ref().and_then(|p| self.icons.get(p)).and_then(Option::as_ref) {
                Some(image) => f.push(Op::Image { rect: at, image: image.clone(), opacity: 1.0, source: None }),
                None if matches!(item.run, Run::File { .. }) => glyph(f, Icon::File),
                None if matches!(item.run, Run::Window(_)) => glyph(f, Icon::Window),
                None => {
                    f.fill(at, radius, c.fill);
                    let first = item.name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?');
                    f.text_in(at, &first.to_uppercase().to_string(), TextRole::Headline, c.secondary, Align::Center);
                }
            },
            Art::Theme(theme) => {
                let dots = [theme.accent, theme.more[0], theme.more[2]];
                f.fill(at, radius, paint(theme.surface));
                f.push(Op::Stroke { rect: at.inflate(-0.5), radius: radius - 0.5, width: 1.0, color: c.separator });
                let (dot, gap) = (f.px(5.0), f.px(2.0));
                let mut x = at.left + (side - 3.0 * dot - 2.0 * gap) / 2.0;
                for color in dots {
                    f.fill(Rect::new(x, at.top + (side - dot) / 2.0, dot, dot), dot / 2.0, paint(color));
                    x += dot + gap;
                }
            }
            Art::Place([x, y, w, h]) => {
                let screen = at.place(side, (side * 0.7).round(), Align::Center, Align::Center);
                f.fill(screen, f.px(4.0), c.fill);
                let inside = screen.inflate(-f.px(2.0));
                let window = Rect::new(inside.left + x * inside.width(), inside.top + y * inside.height(), w * inside.width(), h * inside.height());
                f.fill(window, f.px(2.0), c.secondary);
            }
            Art::Emoji => draw_emoji(f, item, at, side / f.s * 0.8),
        }
    }

    fn draw_answer(&self, f: &mut Frame, card: Rect) {
        let Some(answer) = &self.answer else { return };
        let c = f.theme.color;
        let middle = card.left + (card.width() / 2.0).round();
        let arrow = f.px(28.0);
        let half = |left: f32, right: f32| Rect { left, right, ..card }.inflate(-f.px(12.0));
        let sides = [
            (half(card.left, middle - arrow / 2.0), &answer.from, &answer.from_note, c.secondary, None),
            (half(middle + arrow / 2.0, card.right), &answer.value, &answer.note, c.label, answer.color),
        ];
        for (side, text, note, ink, color) in sides {
            // The largest size it fits in, so a long sum stays whole.
            let role = [TextRole::Title1, TextRole::Title3, TextRole::Callout]
                .into_iter()
                .find(|role| f.text.measure(text, &f.font(*role)).0 <= side.width())
                .unwrap_or(TextRole::Footnote);
            let (line, small) = (f.line(role), f.line(TextRole::Footnote));
            let swatch = if color.is_some() { f.px(24.0) } else { 0.0 };
            let noted = if note.is_empty() { 0.0 } else { small + f.px(4.0) };
            let mut y = side.top + (side.height() - swatch - line - noted) / 2.0;
            if let Some(rgb) = color {
                let at = Rect::new(side.left, y - f.px(4.0), side.width(), swatch).place(f.px(44.0), f.px(22.0), Align::Center, Align::Center);
                f.fill(at, f.px(6.0), Rgba::rgb8(rgb, 1.0));
                f.push(Op::Stroke { rect: at.inflate(-0.5), radius: f.px(6.0) - 0.5, width: 1.0, color: c.separator });
                y += swatch;
            }
            f.text_in(Rect::new(side.left, y, side.width(), line), text, role, ink, Align::Center);
            if !note.is_empty() {
                f.text_in(Rect::new(side.left, y + line + f.px(4.0), side.width(), small), note, TextRole::Footnote, c.tertiary, Align::Center);
            }
        }
        f.icon(Rect::new(middle - arrow / 2.0, card.top, arrow, card.height()), Icon::ChevronRight, 16.0, c.tertiary);
    }

    fn draw_pane(&self, f: &mut Frame, pane: Rect) {
        let c = f.theme.color;
        let (Some(item), Some((_, details))) = (self.list.items.get(self.chosen), &self.details) else { return };
        let Details { picture, text, facts, .. } = match details {
            Some(details) => details,
            None => &Details::default(),
        };
        // On a card, apart from the list.
        let pane = f.card(pane);
        let line = f.px(24.0);
        let (facts_at, body) = pane.take_bottom(facts.len() as f32 * line, f.px(8.0));
        let mut y = facts_at.top;
        for (name, value) in facts {
            let row = Rect::new(pane.left, y, pane.width(), line);
            let (name_at, value_at) = row.take_left(f.px(64.0), f.px(8.0));
            f.text_in(name_at, name, TextRole::Footnote, c.tertiary, Align::Start);
            f.text_in(value_at, value, TextRole::Footnote, c.secondary, Align::End);
            y += line;
        }
        let body = if matches!(item.run, Run::File { .. }) {
            let (title, body) = body.take_top(f.line(TextRole::Headline), f.px(8.0));
            f.text_in(title, &item.name, TextRole::Headline, c.label, Align::Start);
            body
        } else {
            body
        };
        if let Some(image) = picture {
            let fit = (body.width() / image.width as f32).min(body.height() / image.height as f32).min(f.s.max(1.0));
            let at = body.place((image.width as f32 * fit).round(), (image.height as f32 * fit).round(), Align::Center, Align::Center);
            f.push(Op::RoundedImage { rect: at, image: image.clone(), opacity: 1.0, source: None, radius: f.px(6.0) });
        } else if let Some(text) = text {
            let role = TextRole::Callout;
            let lines = (body.height() / f.line(role)) as usize;
            let mut y = body.top;
            // Its own line breaks stay, or code and lists run together.
            let mut left = lines;
            for paragraph in text.lines() {
                if left == 0 {
                    break;
                }
                let used = if paragraph.trim().is_empty() { f.line(role) / 2.0 } else { f.paragraph(body.left, y, body.width(), paragraph, role, c.secondary, left) };
                y += used;
                left = ((body.bottom - y) / f.line(role)).max(0.0) as usize;
            }
        }
    }

    /// What can be done with `item`, over the list's lower right like a menu.
    fn draw_actions(&self, f: &mut Frame, body: Rect, item: &Item, chosen: usize) {
        let c = f.theme.color;
        let shown = self.shown_actions();
        let row = f.px(34.0);
        let head = f.px(30.0);
        // The most rows there is room for, around the chosen one.
        let room = ((body.height() - head - f.px(24.0)) / row).max(1.0) as usize;
        let first = (chosen + 1).saturating_sub(room);
        let count = shown.len().clamp(1, room);
        let size = (f.px(340.0).min(body.width()), head + count as f32 * row + f.px(12.0));
        let card = floating(f, Rect::new(body.right - size.0, body.bottom - f.px(8.0) - size.1, size.0, size.1), &item.name);
        let title = Rect { bottom: card.top + head, ..card }.inflate(-f.px(6.0));
        f.text_in(Rect { left: title.left + f.px(6.0), ..title }, &item.name, TextRole::Subheadline, c.tertiary, Align::Start);
        let rows = Rect { left: card.left + f.px(6.0), right: card.right - f.px(6.0), top: card.top + head, bottom: card.bottom - f.px(6.0) };
        if shown.is_empty() {
            f.text_in(Rect { left: rows.left + f.px(6.0), ..rows }, "No such action", TextRole::Body, c.secondary, Align::Start);
            return;
        }
        for (i, action) in shown.iter().enumerate().skip(first).take(room) {
            let at = Rect::new(rows.left, rows.top + (i - first) as f32 * row, rows.width(), row);
            draw_action(f, action, at, i, i == chosen);
        }
    }

    fn draw_footer(&self, f: &mut Frame, bar: Rect) {
        let c = f.theme.color;
        let mut rest = bar;
        let settings = if self.scope == Scope::Clipboard { "Clipboard settings" } else { "Settings" };
        for (id, icon, label) in [(SETTINGS, Icon::Settings, settings), (POWER, Icon::Power, "Power")] {
            let (button, left) = rest.take_left(f.px(30.0), f.px(2.0));
            header_button(f, id, button, icon, 28.0, label, false, self.over.is_none());
            rest = left;
        }
        rest.left += f.px(8.0);
        let item = self.list.items.get(self.chosen).filter(|_| self.asked.is_none());
        if self.over.is_none() && !self.marks.is_empty() {
            let verb = if self.config.paste { "Paste" } else { "Copy" };
            let several = self.marks.len() > 1;
            if self.joins() || !several {
                rest = hint(f, PRIMARY, rest, &format!("{verb} {}", self.marks.len()), &["Enter"], true);
            }
            if several {
                rest = hint(f, APART, rest, "One per Ctrl+V", if self.joins() { &["Shift", "Enter"] } else { &["Enter"] }, false);
            }
        } else if self.over.is_none() {
            let verb = match (&self.asked, item) {
                (Some(asked), _) => asked.text().map(|_| "Copy answer"),
                (None, Some(item)) => Some(match item.verb() {
                    "Paste" if !self.config.paste => "Copy",
                    verb => verb,
                }),
                (None, None) => None,
            };
            if let Some(verb) = verb {
                rest = hint(f, PRIMARY, rest, verb, &["Enter"], true);
                if item.is_some() {
                    rest = hint(f, ACTIONS, rest, "Actions", &["Ctrl", "K"], false);
                }
            }
        }
        // An emoji's name has no room in its cell.
        let named = item.filter(|item| matches!(item.run, Run::Emoji(_))).map(|item| item.name.as_str());
        let index = self.index_note();
        if let Some(text) = self.notice.as_deref().or(named).or(index.as_deref()) {
            f.text_in(rest, text, TextRole::Callout, if self.notice.is_some() { c.label } else { c.secondary }, Align::Start);
        }
    }
}

/// The launcher's own surface: the look's color, nearly solid so results read over any window,
/// and a neutral wash for the chosen row, so icons and theme colors stay what they are.
fn colors(kit: &mut Kit) {
    let dark = kit.theme.scheme == Scheme::Dark;
    let glass = kit.look.glass.map(|glass| kit.look.panel_material(glass, 1.0).tint);
    let c = &mut kit.theme.color;
    let base = c.surface.with_alpha(1.0);
    c.surface = match glass {
        Some(tint) => glaze_ui::theme::over(tint, base).with_alpha(0.95),
        None => base,
    };
    c.accent_wash = Rgba::rgb8(if dark { [255; 3] } else { [0; 3] }, if dark { 0.12 } else { 0.075 });
}

/// A card floating over the results; a click on it stays there.
fn floating(f: &mut Frame, card: Rect, name: &str) -> Rect {
    let c = f.theme.color;
    let radius = f.px(f.theme.radius.card.clamp(8.0, 14.0));
    f.push(Op::SoftShadow { rect: card, radius, blur: f.px(30.0), offset: (0.0, f.px(8.0)), spread: 0.0, color: Rgba::rgb8([0; 3], 0.4) });
    f.fill(card, radius, c.elevated.with_alpha(1.0));
    f.push(Op::Stroke { rect: card.inflate(-0.5), radius: radius - 0.5, width: 1.0, color: c.separator });
    f.hit(HOLD, card, Role::Dialog, name, true, None);
    card
}

fn draw_action(f: &mut Frame, action: &Action, at: Rect, i: usize, chosen: bool) {
    let c = f.theme.color;
    let id = ACTION + i as HitId;
    let radius = f.px(6.0);
    if chosen {
        f.fill(at, radius, c.accent_wash);
    }
    f.wash(id, at, radius, !chosen);
    let (icon, mut rest) = Rect { left: at.left + f.px(6.0), right: at.right - f.px(6.0), ..at }.take_left(f.px(20.0), f.px(10.0));
    let ink = if matches!(action.icon, Icon::Delete | Icon::Power) { c.destructive } else { c.label };
    f.icon(icon, action.icon, 15.0, ink);
    let keys: Vec<_> = action.keys.split_whitespace().collect();
    rest = keycaps(f, rest, &keys);
    f.text_in(rest, &action.name, TextRole::Body, ink, Align::Start);
    f.hit(id, at, Role::Button, &action.name, true, Some(chosen));
}

/// Asks for a yes: `title`, what it means, and two buttons.
fn draw_dialog(f: &mut Frame, body: Rect, title: &str, detail: &str, yes: &str, kind: ButtonKind) {
    let c = f.theme.color;
    // What is behind it steps back.
    f.fill(Rect { left: 0.0, right: body.right + body.left, ..body }, 0.0, c.surface.with_alpha(0.6));
    let width = f.px(420.0).min(body.width());
    let inner = width - f.px(36.0);
    let lines = f.line_count(detail, TextRole::Callout, inner, 3) as f32;
    let control = f.px(f.theme.metrics.control);
    let height = f.px(36.0) + f.line(TextRole::Title3) + f.px(6.0) + lines * f.line(TextRole::Callout) + f.px(16.0) + control;
    let card = floating(f, body.place(width, height, Align::Center, Align::Center), title).inflate(-f.px(18.0));
    let (head, rest) = card.take_top(f.line(TextRole::Title3), f.px(6.0));
    f.text_in(head, title, TextRole::Title3, c.label, Align::Start);
    f.paragraph(rest.left, rest.top, inner, detail, TextRole::Callout, c.secondary, 3);
    let (buttons, _) = card.take_bottom(control, 0.0);
    let half = ((buttons.width() - f.px(8.0)) / 2.0).round();
    let (no, sure) = buttons.take_left(half, f.px(8.0));
    f.button(CANCEL, no, "Cancel", None, ButtonKind::Gray, true);
    f.button(SURE, sure, yes, None, kind, true);
}

fn draw_prompt(f: &mut Frame, body: Rect, prompt: &Prompt) {
    let (title, detail) = match prompt {
        Prompt::ShortName(item) => (format!("Short name for {}", item.name), "Typing it brings this up first. Leave it empty for none.".to_owned()),
        Prompt::Snippet(text) => ("Name this snippet".into(), super::item::one_line(text)),
        Prompt::Short(name) => (
            format!("What turns into {name}?"),
            "Type it in any program, such as ;addr, and the snippet takes its place. One that starts with a letter waits for the space after it. Leave it empty for none.".into(),
        ),
        Prompt::Address => ("Where does the link go?".into(), "Paste a web address. Put {} where the words you search for belong.".into()),
        Prompt::Layout => ("Name this window layout".into(), "It keeps which windows are where, and opens them there again later. A name that is taken is replaced.".into()),
        Prompt::LinkName(address) => ("What is the link called?".into(), format!("{address}. Its first word becomes the keyword.")),
    };
    draw_dialog(f, body, &title, &detail, if matches!(prompt, Prompt::Address) { "Next" } else { "Save" }, ButtonKind::Filled);
}

fn paint(rgb: u32) -> Rgba {
    Rgba::rgb8(glaze_config::themes::color(rgb).0, 1.0)
}

/// A theme as a small desktop: its bar with its colors on it, its name in its own text color.
fn draw_theme(f: &mut Frame, item: &Item, at: Rect, chosen: bool) {
    let Art::Theme(theme) = item.art else { return };
    let c = f.theme.color;
    let card = at.inflate(-f.px(2.0));
    let radius = f.px(theme.corners.clamp(4.0, 14.0));
    f.fill(card, radius, paint(theme.surface));
    let edge = f.px(if chosen { 2.0 } else { 1.0 });
    let ring = if chosen { c.label } else { c.separator };
    f.push(Op::Stroke { rect: card.inflate(-edge / 2.0), radius: radius - edge / 2.0, width: edge, color: ring });
    let (bar, rest) = card.inflate(-f.px(10.0)).take_top(f.px(18.0), f.px(8.0));
    f.fill(bar, f.px(6.0).min(radius), paint(theme.title));
    let dot = f.px(6.0);
    let mut x = bar.left + f.px(7.0);
    for color in theme.more {
        f.fill(Rect::new(x, bar.top + (bar.height() - dot) / 2.0, dot, dot), dot / 2.0, paint(color));
        x += dot + f.px(4.0);
    }
    let (pill, _) = Rect { right: bar.right - f.px(6.0), ..bar }.take_right(f.px(22.0), 0.0);
    let pill = pill.place(pill.width(), f.px(8.0), Align::Center, Align::Center);
    f.fill(pill, pill.height() / 2.0, paint(theme.accent));
    f.text_in(rest, &item.name, TextRole::Headline, paint(theme.text), Align::Start);
}

fn draw_emoji(f: &mut Frame, item: &Item, at: Rect, size: f32) {
    let Run::Emoji(emoji) = item.run else { return };
    let style = TextStyle::new("Segoe UI Emoji", size * f.s);
    let (w, h) = f.text.measure(emoji, &style);
    let place = at.place(w, h, Align::Center, Align::Center);
    f.label_styled(place.left, place.top, emoji, &style, f.theme.color.label, w + 1.0);
}

/// One key on its cap.
fn key(f: &mut Frame, at: Rect, name: &str) {
    let c = f.theme.color;
    let h = f.px(18.0);
    let cap = at.place(at.width(), h, Align::Center, Align::Center);
    f.fill(cap, f.px(4.0), c.fill);
    f.text_in(cap, name, TextRole::Caption, c.secondary, Align::Center);
}

/// `keys` at the right of `row`; what is left of it.
fn keycaps(f: &mut Frame, row: Rect, keys: &[&str]) -> Rect {
    let mut rest = row;
    let style = f.font(TextRole::Caption);
    for name in keys.iter().rev() {
        let width = (f.text.measure(name, &style).0 + f.px(10.0)).max(f.px(18.0)).ceil();
        let (cap, left) = rest.take_right(width, f.px(3.0));
        key(f, cap, name);
        rest = left;
    }
    Rect { right: rest.right - f.px(5.0), ..rest }
}

/// A footer button at the right of `bar` that says its keys; what is left of the bar.
fn hint(f: &mut Frame, id: HitId, bar: Rect, label: &str, keys: &[&str], main: bool) -> Rect {
    let c = f.theme.color;
    let (role, small) = (TextRole::Subheadline, f.font(TextRole::Caption));
    let style = f.font(role);
    let text = f.text.measure(label, &style).0;
    let caps: f32 = keys.iter().map(|k| (f.text.measure(k, &small).0 + f.px(10.0)).max(f.px(18.0)).ceil() + f.px(3.0)).sum();
    let (button, rest) = bar.take_right((text + caps + f.px(22.0)).ceil(), f.px(6.0));
    let button = button.place(button.width(), f.px(28.0), Align::Center, Align::Center);
    let radius = f.control_radius(button.height());
    f.wash(id, button, radius, true);
    let left = keycaps(f, Rect { left: button.left + f.px(8.0), right: button.right - f.px(6.0), ..button }, keys);
    f.text_in(left, label, role, if main { c.label } else { c.secondary }, Align::Start);
    f.focus_ring(id, button, radius);
    f.hit(id, button, Role::Button, label, true, None);
    rest
}
