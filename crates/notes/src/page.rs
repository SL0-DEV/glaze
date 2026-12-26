//! A document as a page to read. Only the blocks near the view are built, so a book opens as
//! fast as a note.
use crate::{
    app::{App, Message},
    block::{self, Block, Kind, Mark, Side, Span, TAG, Table},
    open::{Paper, Pictures},
};
use glaze_app::{
    Handle, Pool,
    glaze_ui::{
        Image, Rgba, Role, TextRole,
        el::{self, Align, El, Justify, Paint, Run, TextAlign, VirtualRows, col, icon, row, text, token},
        icons::Icon,
    },
    parts,
};
use glaze_writing::{
    code::{self, Tone},
    style,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
};

/// How wide lines get before they are hard to follow, at 100 %.
pub const MEASURE: f32 = 720.0;
/// Pictures kept, in bytes.
const KEPT: usize = 96 << 20;
/// Lines of code, and rows of a table, in one row of the list.
const CODE: usize = 300;

/// Who shows a page's blocks: the window, or a sheet of paper, where nothing can be pressed.
pub trait Reader: Sized + 'static {
    const LIVE: bool = true;
    fn follow(&mut self, _link: &str) {}
    fn copy(&mut self, _text: &str) {}
    fn tick(&mut self, _at: usize, _done: bool) {}
    /// Opens a picture, now or on a thread that sends it later.
    fn fetch(&self, wanted: Wanted) -> Picture;
    /// How high a picture may be.
    fn tallest(&self) -> f32 {
        f32::INFINITY
    }
}

pub struct Page {
    pub paper: Paper,
    pub outline: Vec<(usize, u8, String)>,
    pub rows: VirtualRows,
    pub point: Rc<Cell<Option<glaze_app::glaze_ui::Point>>>,
    insertion: Rc<Cell<Option<usize>>>,
    lines: Vec<Line>,
    /// How a table shares its width, by its block.
    shares: HashMap<usize, Vec<f32>>,
    pictures: RefCell<HashMap<String, Picture>>,
    laid: Cell<(f32, usize)>,
    /// The rows that hold what is searched for, and which of them is shown.
    pub hits: Vec<usize>,
    pub hit: usize,
    query: String,
}
#[derive(Clone, PartialEq)]
enum Line {
    /// A part of a block: some lines of its code, or one row of its table.
    Block(usize, Range<usize>),
    /// The notes that link here, and room to scroll past the end.
    End,
}
pub enum Picture {
    Asked,
    Missing,
    Here(Arc<Image>, usize),
}
pub struct Wanted {
    pub tab: u64,
    pub name: String,
    pub from: Pictures,
}
/// The thread that opens pictures.
pub fn pictures(handle: &Handle<Message>) -> Pool<Wanted> {
    Pool::new(handle, "note-pictures", 1, |job: Wanted, h| {
        let image = fetch(&job);
        h.send(Message::Picture(job.tab, job.name, image));
    })
}
pub fn fetch(job: &Wanted) -> Option<Arc<Image>> {
    let image = job.from.load(&job.name);
    if let Err(error) = &image {
        log::info!("a picture was left out: {error:#}");
    }
    image.ok().map(Arc::new)
}

impl Page {
    pub fn new(paper: Paper) -> Self {
        let mut page = Self {
            outline: block::outline(&paper.blocks),
            rows: VirtualRows::new(34.0),
            point: Rc::default(),
            insertion: Rc::default(),
            lines: Vec::new(),
            shares: HashMap::new(),
            pictures: RefCell::default(),
            laid: Cell::default(),
            hits: Vec::new(),
            hit: 0,
            query: String::new(),
            paper,
        };
        for (i, b) in page.paper.blocks.iter().enumerate() {
            match &b.kind {
                Kind::Code { text, .. } => {
                    let count = text.lines().count().max(1);
                    page.lines.extend((0..count).step_by(CODE).map(|at| Line::Block(i, at..(at + CODE).min(count))));
                }
                Kind::Table(t) => {
                    page.shares.insert(i, shares(t));
                    page.lines.extend((0..t.rows.len()).map(|at| Line::Block(i, at..at + 1)));
                }
                _ => page.lines.push(Line::Block(i, 0..1)),
            }
        }
        page.lines.push(Line::End);
        page.rows.set_keys((0..page.lines.len()).map(key));
        page
    }
    /// The same page after its text changed, still at the same place and with its pictures.
    pub fn after(mut self, old: Self) -> Self {
        let top = old.rows.top();
        self.pictures = old.pictures;
        // Rows are named by their number, so the heights of those that changed are measured again.
        self.rows = old.rows;
        self.rows.set_keys((0..self.lines.len()).map(key));
        self.laid = old.laid;
        self.show(top.min(self.lines.len() - 1));
        self.search(&old.query);
        self
    }
    /// How many lines it has, with the one after its end left out.
    pub fn count(&self) -> usize {
        self.lines.len() - 1
    }
    /// Whether a line belongs with the one after it: a heading, or the names over a table.
    pub fn leads(&self, line: usize) -> bool {
        let Line::Block(b, _) = self.lines[line] else { return false };
        matches!(self.paper.blocks[b].kind, Kind::Heading(..)) || self.names(line + 1) == Some(line)
    }
    /// The line with the names over a table's columns, for a row under it.
    pub fn names(&self, line: usize) -> Option<usize> {
        let Some(Line::Block(b, part)) = self.lines.get(line) else { return None };
        matches!(&self.paper.blocks[*b].kind, Kind::Table(t) if t.head && part.start > 0).then(|| line - part.start)
    }
    /// Sets how wide lines are, at 100 %.
    pub fn lay_out(&self, wide: f32) {
        self.laid.set((wide, 100));
    }
    pub fn forget_pictures(&self) {
        self.pictures.borrow_mut().clear();
    }
    pub fn show(&self, line: usize) {
        self.rows.reveal(key(line));
    }
    pub fn show_block(&self, block: usize) {
        if let Some(line) = self.lines.iter().position(|l| matches!(l, Line::Block(b, _) if *b >= block)) {
            self.show(line);
        }
    }
    /// The block at the top of the view.
    pub fn top(&self) -> usize {
        match self.lines.get(self.rows.top()) {
            Some(Line::Block(block, _)) => *block,
            _ => self.paper.blocks.len().saturating_sub(1),
        }
    }
    /// Where typing resumes, or the first visible block after scrolling.
    pub fn source(&self) -> usize {
        self.insertion.get().unwrap_or_else(|| self.paper.blocks.get(self.top()).map_or(0, |b| b.source.start))
    }
    pub fn show_source(&self, at: usize) {
        self.insertion.set(Some(at));
        let block = self.paper.blocks.iter().rposition(|b| b.source.start <= at && b.source.end > 0);
        if let Some(block) = block.filter(|b| *b > 0) {
            self.show_block(block);
        }
    }
    pub fn picture(&mut self, name: String, image: Option<Arc<Image>>) {
        let pictures = self.pictures.get_mut();
        let turn = pictures.len();
        pictures.insert(name, image.map_or(Picture::Missing, |i| Picture::Here(i, turn)));
        let size = |p: &Picture| if let Picture::Here(i, _) = p { i.pixels.len() } else { 0 };
        while pictures.values().map(size).sum::<usize>() > KEPT {
            let here = pictures.iter().filter_map(|(n, p)| if let Picture::Here(_, turn) = p { Some((*turn, n)) } else { None });
            let count = here.clone().count();
            let Some(oldest) = here.min().map(|(_, n)| n.clone()).filter(|_| count > 1) else { break };
            pictures.remove(&oldest);
        }
    }
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if query == self.query {
            return;
        }
        self.hit = 0;
        let found = |line: &Line| match line {
            Line::Block(b, part) if !query.is_empty() => part_text(&self.paper.blocks[*b], part).to_lowercase().contains(&query),
            _ => false,
        };
        self.hits = self.lines.iter().enumerate().filter(|(_, l)| found(l)).map(|(i, _)| i).collect();
        self.query = query;
    }
    pub fn step(&mut self, forward: bool) {
        let count = self.hits.len();
        if count > 0 {
            self.hit = (self.hit + if forward { 1 } else { count - 1 }) % count;
            self.show(self.hits[self.hit]);
        }
    }
}
pub fn key(line: usize) -> String {
    format!("line/{line}")
}
fn part_text(block: &Block, part: &Range<usize>) -> String {
    match &block.kind {
        Kind::Table(t) => t.rows[part.start].iter().map(|c| block::words(c)).collect::<Vec<_>>().join("\t"),
        Kind::Code { text, .. } => text.lines().skip(part.start).take(part.len()).collect::<Vec<_>>().join("\n"),
        _ => block.text(),
    }
}
/// Each column's part of a table's width, by the longest words and the most text in it.
fn shares(table: &Table) -> Vec<f32> {
    let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |c: usize| {
        let cells = table.rows.iter().take(200).filter_map(|r| r.get(c));
        cells.map(|s| s.iter().map(|s| s.text.chars().count()).sum::<usize>()).max().unwrap_or(0)
    };
    (0..columns).map(|c| (widest(c) as f32).clamp(4.0, 48.0).sqrt()).collect()
}

/// The direction of the first letter that has one.
fn rtl(text: &str) -> bool {
    let first = text.chars().find(|c| c.is_alphabetic());
    first.is_some_and(|c| matches!(c, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}'))
}

const MARKER: Paint = Paint::Theme(style::marker_ink);
const FOUND: Paint = Paint::Theme(|t| if t.dark() { Rgba::new(1.0, 0.6, 0.1, 0.55) } else { Rgba::new(1.0, 0.65, 0.1, 0.55) });

fn paint(tone: Tone) -> Paint {
    match tone {
        Tone::Comment => Paint::Theme(|t| style::ink(Tone::Comment, t)),
        Tone::Text => Paint::Theme(|t| style::ink(Tone::Text, t)),
        Tone::Number => Paint::Theme(|t| style::ink(Tone::Number, t)),
        Tone::Word => Paint::Theme(|t| style::ink(Tone::Word, t)),
        Tone::Name => Paint::Theme(|t| style::ink(Tone::Name, t)),
    }
}

/// A run, cut where the words searched for are.
fn found(runs: Vec<Run>, query: &str) -> Vec<Run> {
    if query.is_empty() {
        return runs;
    }
    let mut out = Vec::new();
    for run in runs {
        let lower = run.text.to_lowercase();
        // Rarely, lower case has another length; then nothing is marked.
        if lower.len() != run.text.len() || !lower.contains(query) {
            out.push(run);
            continue;
        }
        let part = |range: Range<usize>| {
            let mut part = run.clone();
            part.text = run.text.get(range).unwrap_or_default().into();
            part
        };
        let mut from = 0;
        for (at, hit) in lower.match_indices(query) {
            if at > from {
                out.push(part(from..at));
            }
            out.push(part(at..at + hit.len()).marker(FOUND));
            from = at + hit.len();
        }
        if from < run.text.len() {
            out.push(part(from..run.text.len()));
        }
    }
    out
}
fn runs(spans: &[Span], size: f32) -> Vec<Run> {
    let run = |s: &Span| {
        let mut run = Run::new(s.text.clone());
        let style = &s.style;
        if style.bold {
            run = run.weight(650);
        }
        if style.italic {
            run = run.italic();
        }
        if style.strike {
            run = run.strike();
        }
        if style.under {
            run = run.underline();
        }
        if style.code {
            run = run.code().size(size * 0.9);
        }
        if style.marked {
            run = run.marker(MARKER);
        }
        if let Some(link) = &style.link {
            run = run.link(link.clone());
            if link.starts_with(TAG) {
                run = run.color(token::ACCENT);
            }
        }
        run
    };
    spans.iter().map(run).collect()
}

pub fn view(m: &App, tab: u64, page: &Page) -> El<App> {
    let zoom = m.zoom as f32 / 100.0;
    let room = m.room();
    let wide = (room - 32.0).min(MEASURE * zoom).max(160.0);
    if page.laid.replace((wide, m.zoom)) != (wide, m.zoom) {
        page.rows.invalidate();
    }
    let list = el::variable_list("page", &page.rows, |i| {
        let body = if i == page.count() { end(m, zoom) } else { line(m, tab, page, i, wide, zoom) };
        let first = if i == 0 { 16.0 } else { 0.0 };
        let mut content = col().w(wide).child(el::el().h(first)).child(body);
        // Measure on the click only. An on_pointer ancestor would disable links and selection.
        if let Some(point) = page.point.get() {
            let insertion = page.insertion.clone();
            let target = page.point.clone();
            let doc = m.tab().doc.text.clone();
            let block = match &page.lines[i] {
                Line::Block(at, _) => Some(page.paper.blocks[*at].clone()),
                Line::End => None,
            };
            let measure = el::paint(move |frame, rect, _| {
                if !rect.contains(point) || target.take().is_none() {
                    return;
                }
                let Some(b) = &block else {
                    insertion.set(Some(doc.len()));
                    return;
                };
                let Some(source) = doc.get(b.source.clone()) else { return };
                let words = b.text();
                let mut style = frame.theme.font.style(TextRole::Body, frame.s);
                let heading = matches!(b.kind, Kind::Heading(..));
                let scale = zoom * frame.s;
                style.size = match b.kind {
                    Kind::Heading(1, _) => 30.0,
                    Kind::Heading(2, _) => 23.0,
                    Kind::Heading(3, _) => 19.0,
                    _ => 16.0,
                } * scale;
                if heading {
                    style.weight = 680;
                }
                let indent = f32::from(b.depth) * 26.0 * scale;
                let lines = frame.text.lines(&words, &style, rect.width() - indent, 2048);
                let y = point.y - rect.top - first * frame.s;
                let row = (y / (style.size * if heading { 1.3 } else { 1.6 })) as usize;
                let x = if rtl(&words) { rect.right - point.x } else { point.x - rect.left } - indent;
                let mut offset = 0;
                for (index, line) in lines.iter().enumerate() {
                    let Some(start) = words[offset..].find(line.as_ref()) else { break };
                    offset += start;
                    if index == row {
                        let edges: Vec<_> = line.char_indices().map(|(i, _)| i).collect();
                        let at = edges.partition_point(|&end| frame.text.measure(&line[..end], &style).0 < x);
                        offset += edges.get(at).copied().unwrap_or(line.len());
                        break;
                    }
                    offset += line.len();
                }
                insertion.set(Some(b.source.start + source_offset(source, &words, offset)));
            });
            content = content.child(measure.absolute(0.0, 0.0).w_full().h_full());
        }
        row().w_full().justify(Justify::Center).child(content)
    });
    list.focusable().focus_ring(false).w(0.0).grow(1.0).h_full().fill(parts::PAPER)
        .on_char(|m: &mut App, c, _| {
            if m.tab().kind.reads() && m.panel.is_none() && m.menu.is_none() {
                m.start_writing(c);
                el::Handled::Yes
            } else {
                el::Handled::No
            }
        })
}

/// Follow the displayed characters past Markdown delimiters without splitting UTF-8.
fn source_offset(source: &str, words: &str, offset: usize) -> usize {
    if let Some(at) = source.find(words) {
        return at + offset;
    }
    let mut at = 0;
    for (i, c) in words.char_indices() {
        if let Some(skip) = source[at..].find(c) {
            at += skip;
            if i == offset {
                break;
            }
            at += c.len_utf8();
        }
    }
    at
}

#[test]
fn insertion_tracks_marked_words_in_the_source() {
    let source = "A **short** 🚀 flight\n";
    let words = "A short 🚀 flight";
    for target in ["short", "🚀", "flight"] {
        let at = source_offset(source, words, words.find(target).unwrap());
        assert!(source[at..].starts_with(target));
    }
}

/// One line of the page, for whoever shows it.
pub fn line<R: Reader>(m: &R, tab: u64, page: &Page, line: usize, wide: f32, zoom: f32) -> El<R> {
    let Line::Block(at, part) = &page.lines[line] else { return el::el() };
    let at = *at;
    let b = &page.paper.blocks[at];
    let size = 16.0 * zoom;
    let words = |spans: &[Span], size: f32| -> El<R> {
        el::rich_text(found(runs(spans, size), &page.query))
            .text_size(size)
            .leading(1.6)
            .color(token::LABEL)
            .w_full()
            .selectable()
            .on_link(|m: &mut R, link| m.follow(link))
    };
    // Space under a block; items of a list sit closer together.
    let next = page.paper.blocks.get(at + 1);
    let close = b.depth > 0 && next.is_some_and(|n| n.depth > 0);
    let under = if close { 5.0 } else { 14.0 } * zoom;
    let mut body = match &b.kind {
        Kind::Heading(level, spans) => {
            let (big, weight, over) = match level {
                1 => (30.0, 700, 18.0),
                2 => (23.0, 680, 20.0),
                3 => (19.0, 650, 14.0),
                4 => (17.0, 650, 10.0),
                _ => (15.5, 650, 8.0),
            };
            let over = if at == 0 { 0.0 } else { over * zoom };
            let line = words(spans, big * zoom).weight(weight).leading(1.3).role(Role::Heading).level((*level).into());
            col().w_full().child(el::el().h(over)).child(line)
        }
        Kind::Text(spans) => {
            let quiet = b.quote > 0 || matches!(b.mark, Mark::Check(true, _));
            words(spans, size).color(if quiet { token::SECONDARY } else { token::LABEL })
        }
        Kind::Code { lang, .. } => return code_block(page, b, lang, part, under, zoom),
        Kind::Table(table) => return table_row(page, at, table, part.start, under, words),
        Kind::Picture { name, words } => picture(m, tab, page, name, words, wide - f32::from(b.depth) * 26.0),
        Kind::Rule => el::el().h(1.0).w_full().fill(token::SEPARATOR),
    };
    if matches!(b.kind, Kind::Rule) {
        body = col().w_full().pad_y(10.0 * zoom).child(body);
    }
    if b.depth > 0 {
        body = item(b, body, size, zoom);
    }
    if b.quote > 0 {
        let more = next.is_some_and(|n| n.quote > 0);
        let bar = el::el().w(3.0).h_full().radius(1.5).fill(token::SEPARATOR);
        let body = col().w(0.0).grow(1.0).child(body).child(el::el().h(if more { under } else { 0.0 }));
        let quote = sided(&b.text(), [bar, body]).gap(14.0);
        return col().w_full().child(quote).child(el::el().h(if more { 0.0 } else { under }));
    }
    col().w_full().child(body).child(el::el().h(under))
}

/// `parts` side by side in the order `text` is read: from the right, if that is its way.
fn sided<R: Reader, const N: usize>(text: &str, parts: [El<R>; N]) -> El<R> {
    if rtl(text) { row().w_full().children(parts.into_iter().rev()) } else { row().w_full().children(parts) }
}

/// An item's mark before its words.
fn item<R: Reader>(b: &Block, body: El<R>, size: f32, zoom: f32) -> El<R> {
    let line = size * 1.6;
    let gutter = 26.0 * zoom;
    let from_right = rtl(&b.text());
    // The side of the gutter away from the words.
    let far = if from_right { Justify::End } else { Justify::Start };
    let mark = row().w(gutter).h(line).align(Align::Center).justify(far);
    let mark = match b.mark {
        Mark::Bullet => {
            let dot = el::el().size(5.0 * zoom).radius(2.5 * zoom);
            let dot = if b.depth % 2 == 1 { dot.fill(token::SECONDARY) } else { dot.border(1.0, token::SECONDARY) };
            mark.justify(Justify::Center).child(dot)
        }
        Mark::Number(n) => {
            let number = text(format!("{n}.")).text_size(size * 0.94).color(token::SECONDARY);
            let space = el::el().w(7.0 * zoom);
            let mark = mark.justify(if from_right { Justify::Start } else { Justify::End });
            if from_right { mark.child(space).child(number) } else { mark.child(number).child(space) }
        }
        Mark::Check(done, source) => mark.child(check(done, source, zoom)),
        Mark::None | Mark::More => mark,
    };
    let indent = el::el().w(gutter * f32::from(b.depth - 1));
    let body = col().w(0.0).grow(1.0).child(body);
    sided(&b.text(), [indent, mark, body])
}

fn check<R: Reader>(done: bool, source: Option<usize>, zoom: f32) -> El<R> {
    let mut mark = row()
        .size(17.0 * zoom)
        .radius(5.0 * zoom)
        .align(Align::Center)
        .justify(Justify::Center)
        .role(Role::CheckBox)
        .label(if done { "Done" } else { "To do" })
        .checked(done);
    mark = if done {
        mark.fill(token::ACCENT).child(icon(Icon::Check).size(13.0 * zoom).color(token::ON_ACCENT))
    } else {
        mark.border(1.5, token::TERTIARY)
    };
    match source {
        Some(at) => mark.key(format!("check/{at}")).on_press(move |m: &mut R| m.tick(at, !done)),
        None => mark,
    }
}

fn code_block<R: Reader>(page: &Page, b: &Block, lang: &str, part: &Range<usize>, under: f32, zoom: f32) -> El<R> {
    let whole = part.start == 0 && part.len() < CODE;
    let source = part_text(b, part);
    let mut runs = Vec::new();
    let mut from = 0;
    for (range, tone) in code::rules(lang).map(|r| code::tones(r, &source)).unwrap_or_default() {
        if range.start > from {
            runs.push(Run::new(&source[from..range.start]));
        }
        from = range.end;
        runs.push(Run::new(&source[range]).color(paint(tone)));
    }
    if from < source.len() {
        runs.push(Run::new(&source[from..]));
    }
    let size = 13.5 * zoom;
    let lines = el::rich_text(found(runs, &page.query).into_iter().map(Run::mono))
        .text_size(size)
        .leading(1.5)
        .color(token::LABEL)
        .w_full()
        .selectable();
    let copied = source.clone();
    let name = if lang.is_empty() { "Copy".into() } else { format!("Copy {lang}") };
    let copy = parts::tool(Icon::Copy, name, move |m: &mut R| m.copy(&copied))
        .key(format!("copy/{}/{}", b.source.start, part.start))
        .size(28.0)
        .color(token::SECONDARY);
    let block = row()
        .w_full()
        .fill(parts::SIDE)
        .radius(if whole { 10.0 } else { 0.0 })
        .child(col().w(0.0).grow(1.0).pad_x(16.0 * zoom).pad_y(12.0 * zoom).child(lines))
        .children(R::LIVE.then(|| col().pad(6.0).child(copy)));
    col().w_full().child(block).child(el::el().h(if part.len() < CODE { under } else { 0.0 }))
}

fn table_row<R: Reader>(page: &Page, at: usize, table: &Table, line: usize, under: f32, words: impl Fn(&[Span], f32) -> El<R>) -> El<R> {
    let head = table.head && line == 0;
    let size = 14.5 * page.laid.get().1 as f32 / 100.0;
    let shares = &page.shares[&at];
    let empty = Vec::new();
    // The first column is on the side its heading is read from.
    let from_right = table.rows[0].iter().map(|c| block::words(c)).find(|w| !w.trim().is_empty()).is_some_and(|w| rtl(&w));
    let cell = |(c, share): (usize, &f32)| {
        let spans = table.rows[line].get(c).unwrap_or(&empty);
        let mut cell = words(spans, size).leading(1.45);
        if head {
            cell = cell.weight(650);
        }
        cell = match table.sides.get(c) {
            Some(Side::Center) => cell.text_align(TextAlign::Center),
            // The right side is where words read from the right start.
            side if side == Some(&Side::End) || from_right => {
                cell.text_align(if rtl(&block::words(spans)) { TextAlign::Start } else { TextAlign::End })
            }
            _ => cell,
        };
        col().w(0.0).grow(*share).min_w(0.0).pad_x(10.0).pad_y(7.0).child(cell)
    };
    let mut cells: Vec<_> = shares.iter().enumerate().map(cell).collect();
    if from_right {
        cells.reverse();
    }
    let body = row().w_full().role(Role::Row).children(cells);
    let body = if head { body.fill(parts::SIDE).radius(8.0) } else { body };
    let last = line + 1 == table.rows.len();
    col()
        .w_full()
        .child(body)
        .children((!last && !head).then(|| el::el().h(1.0).w_full().fill(token::SEPARATOR)))
        .children(last.then(|| el::el().h(under)))
}

fn picture<R: Reader>(m: &R, tab: u64, page: &Page, name: &str, words: &str, wide: f32) -> El<R> {
    let away = name.starts_with("http://") || name.starts_with("https://");
    let label = if words.is_empty() { "Picture" } else { words };
    let quiet = |glyph, note: String| {
        row()
            .w_full()
            .h(44.0)
            .gap(10.0)
            .pad_x(14.0)
            .radius(10.0)
            .align(Align::Center)
            .fill(parts::SIDE)
            .child(icon(glyph).size(18.0).color(token::SECONDARY))
            .child(text(note).font(TextRole::Callout).color(token::SECONDARY).min_w(0.0).grow(1.0))
    };
    if away {
        // A page that fetches pictures tells its author that it is being read.
        let link = name.to_owned();
        return quiet(Icon::Globe, format!("{label}  ·  on the web"))
            .key(format!("picture/{name}"))
            .role(Role::Link)
            .label(format!("Open {label} in the browser"))
            .on_press(move |m: &mut R| m.follow(&link));
    }
    let mut pictures = page.pictures.borrow_mut();
    let fetch = || m.fetch(Wanted { tab, name: name.into(), from: page.paper.pictures.clone() });
    match pictures.entry(name.into()).or_insert_with(fetch) {
        Picture::Here(image, _) => {
            let shrink = (wide / image.width as f32).min(m.tallest() / image.height as f32).min(1.0);
            // Drawn at its own size on a dense display when there is room.
            let shown = image.width as f32 * shrink;
            let name = name.to_owned();
            el::image(image.clone())
                .key(format!("picture/{name}"))
                .w(shown)
                .h(image.height as f32 * shrink)
                .radius(8.0)
                .role(Role::Image)
                .label(label.to_owned())
                .on_press(move |m: &mut R| m.follow(&name))
        }
        Picture::Missing => quiet(Icon::Photo, format!("{label}  ·  not found")),
        Picture::Asked => quiet(Icon::Photo, label.to_owned()),
    }
}

/// Under the last block: the notes that link to this one.
fn end(m: &App, zoom: f32) -> El<App> {
    let from = m.linked();
    let mut out = col().w_full().gap(2.0);
    if !from.is_empty() {
        out = out
            .child(el::el().h(1.0).w_full().fill(token::SEPARATOR))
            .child(el::el().h(14.0))
            .child(text("Linked from").font(TextRole::Subheadline).color(token::SECONDARY).pad_y(4.0));
        for note in from {
            let path = note.path.clone();
            out = out.child(
                row()
                    .key(format!("linked/{}", note.path.display()))
                    .h(34.0)
                    .pad_x(10.0)
                    .gap(10.0)
                    .radius(8.0)
                    .align(Align::Center)
                    .role(Role::Link)
                    .label(note.name.clone())
                    .on_press(move |m: &mut App| m.open(vec![path.clone()]))
                    .child(icon(Icon::Notes).size(16.0).color(token::SECONDARY))
                    .child(text(note.name.clone()).color(token::ACCENT).min_w(0.0).grow(1.0)),
            );
        }
    }
    out.child(el::el().h(90.0 * zoom))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_code_and_tables_are_cut_and_search_finds_their_part() {
        let mut code = "let a = 1;\n".repeat(700);
        code.push_str("needle");
        let row = |s: &str| vec![vec![Span { text: s.into(), ..Span::default() }]];
        let table = Table { head: true, sides: vec![Side::Start], rows: ["a", "b", "Needle"].map(row).into() };
        let blocks = vec![
            Block::new(Kind::Rule),
            Block::new(Kind::Code { lang: "rs".into(), text: code }),
            Block::new(Kind::Table(table)),
        ];
        let mut page = Page::new(Paper { blocks, ..Paper::default() });
        assert_eq!(page.lines.len(), 1 + 3 + 3 + 1);
        page.search("needle");
        assert_eq!(page.hits, [3, 6]);
        page.step(true);
        assert_eq!(page.hit, 1);
    }
}
