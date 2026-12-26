//! PDF pages, drawn by Windows' own PDF component. The words on them are read by Windows' text
//! recognition, a page at a time and only when asked for, so scans can be searched and copied too.
use crate::app::{App, Message};
use anyhow::Result;
use glaze_app::{
    Handle, Pool,
    glaze_ui::{
        Cursor, Image, Rect, Rgba, Role, ShadowLevel,
        el::{self, Axis, El, Justify, Paint, PointerPhase, VirtualRows, row},
    },
    ocr::{self, Word},
    parts,
    pdf::READ_AT,
};
pub use glaze_app::pdf::{Loaded, load, start};
use std::{cell::RefCell, collections::HashMap, ops::RangeInclusive, sync::Arc};

/// Pictures of pages kept, in bytes. A page at full width of a 4K display is about 30 MB.
const KEPT: usize = 72 << 20;
/// Between pages.
pub const GAP: f32 = 18.0;

pub enum Job {
    /// A page, how wide, and whether light on dark.
    Draw(usize, u32, bool),
    Read(usize),
}

/// How wide a page's picture is, and whether it is light on dark.
pub type Shape = (u32, bool);

/// Where a word is: its page and its place in the reading order.
pub type Place = (usize, usize);

/// An open document. Dropping it ends its worker.
pub struct Pdf {
    /// The size of each page, in design pixels at 100 %.
    pub sizes: Vec<(f32, f32)>,
    pub document: Arc<Loaded>,
    pool: Pool<Job>,
    drawn: HashMap<usize, (Shape, Arc<Image>, u64)>,
    asked: HashMap<usize, Shape>,
    words: HashMap<usize, Vec<Word>>,
    reading: Vec<usize>,
    clock: u64,
    pub rows: VirtualRows,
    /// How wide pages are laid out.
    wide: f32,
    pub selection: Option<(Place, Place)>,
    /// Where a drag over words began: its page, and the point in parts of the page's size.
    held: Option<(usize, f32, f32)>,
    pub find: Find,
}
#[derive(Default)]
pub struct Find {
    query: String,
    pub hits: Vec<(usize, RangeInclusive<usize>)>,
    pub at: usize,
    /// The pages looked at so far, from `from` on and around.
    looked: usize,
    from: usize,
}

/// Light words on a dark page: upside down in brightness, a little softer than black and white.
fn darken(image: &mut Image) {
    for p in image.pixels.chunks_exact_mut(4) {
        for v in &mut p[..3] {
            *v = (28 + (255 - u32::from(*v)) * 204 / 255) as u8;
        }
    }
}

impl Pdf {
    pub fn new(tab: u64, document: Loaded, handle: &Handle<Message>) -> Self {
        let document = Arc::new(document);
        let shared = document.clone();
        let pool = Pool::new(handle, "pdf", 1, move |job, h| {
            start();
            let document = &shared;
            match job {
                Job::Draw(page, width, dark) => match document.draw(page, width) {
                    Ok(mut image) => {
                        if dark {
                            darken(&mut image);
                        }
                        h.send(Message::PdfPage(tab, page, (width, dark), Arc::new(image)));
                    }
                    Err(error) => log::warn!("drawing a page: {error:#}"),
                },
                Job::Read(page) => {
                    let words = document.draw(page, READ_AT).and_then(|image| {
                        let (w, h) = (image.width as f32, image.height as f32);
                        let mut words = ocr::recognize(&image)?;
                        for word in &mut words {
                            let b = word.bounds;
                            word.bounds = Rect::new(b.left / w, b.top / h, b.width() / w, b.height() / h);
                        }
                        Ok(words)
                    });
                    h.send(Message::PdfWords(tab, page, words));
                }
            }
        });
        Self {
            sizes: document.sizes.clone(),
            document,
            pool,
            drawn: HashMap::new(),
            asked: HashMap::new(),
            words: HashMap::new(),
            reading: Vec::new(),
            clock: 0,
            rows: VirtualRows::new(900.0),
            wide: 0.0,
            selection: None,
            held: None,
            find: Find::default(),
        }
    }
    /// Lays the pages out this wide, with the page in sight kept there.
    pub fn lay_out(&mut self, wide: f32) {
        if self.wide != wide {
            let top = if self.wide == 0.0 { 0 } else { self.rows.top() };
            self.wide = wide;
            self.rows = VirtualRows::new(self.height(0) + GAP);
            self.rows.set_keys((0..self.sizes.len()).map(|p| format!("page/{p}")));
            if top > 0 {
                self.show(top);
            }
        }
    }
    pub fn show(&self, page: usize) {
        self.rows.reveal(format!("page/{page}"));
    }
    pub fn height(&self, page: usize) -> f32 {
        let (w, h) = self.sizes[page];
        (self.wide * h / w).round()
    }
    /// The page's picture as it was last drawn, while the one asked for is on its way.
    pub fn page(&mut self, page: usize, shape: Shape) -> Option<Arc<Image>> {
        self.clock += 1;
        let clock = self.clock;
        let have = self.drawn.get_mut(&page).map(|d| {
            d.2 = clock;
            (d.0, d.1.clone())
        });
        if have.as_ref().is_none_or(|d| d.0 != shape) && self.asked.get(&page) != Some(&shape) {
            self.asked.insert(page, shape);
            self.pool.push(Job::Draw(page, shape.0, shape.1));
            for old in self.pool.keep(6) {
                match old {
                    Job::Draw(page, ..) => _ = self.asked.remove(&page),
                    Job::Read(page) => self.reading.retain(|p| *p != page),
                }
            }
        }
        have.map(|d| d.1)
    }
    pub fn drawn(&mut self, page: usize, shape: Shape, image: Arc<Image>) {
        if self.asked.get(&page) == Some(&shape) {
            self.asked.remove(&page);
        }
        self.clock += 1;
        self.drawn.insert(page, (shape, image, self.clock));
        while self.drawn.len() > 2 && self.drawn.values().map(|d| d.1.pixels.len()).sum::<usize>() > KEPT {
            let oldest = self.drawn.iter().min_by_key(|(_, d)| d.2).map(|(page, _)| *page);
            self.drawn.remove(&oldest.unwrap_or_default());
        }
    }
    pub fn words(&self, page: usize) -> &[Word] {
        self.words.get(&page).map_or(&[], |w| w)
    }
    /// Reads a page's words, if they aren't known yet.
    pub fn read(&mut self, page: usize) {
        if page < self.sizes.len() && !self.words.contains_key(&page) && !self.reading.contains(&page) {
            self.reading.push(page);
            self.pool.push(Job::Read(page));
        }
    }
    pub fn known(&mut self, page: usize, words: Vec<Word>) {
        self.reading.retain(|p| *p != page);
        self.words.insert(page, words);
        self.look();
    }

    /// The word nearest to a point on a page, both in parts of the page's size.
    pub fn word_at(&self, (page, x, y): (usize, f32, f32)) -> Option<Place> {
        let away = |w: &Word| {
            let b = w.bounds;
            let dx = (b.left - x).max(x - b.right).max(0.0);
            let dy = (b.top - y).max(y - b.bottom).max(0.0);
            // A point between two lines belongs to the nearer line, wherever its words are.
            dy * 20.0 + dx
        };
        let words = self.words(page).iter().enumerate();
        words.min_by(|a, b| away(a.1).total_cmp(&away(b.1))).map(|(i, _)| (page, i))
    }
    /// The chosen words of a page.
    pub fn chosen(&self, page: usize) -> Option<RangeInclusive<usize>> {
        let (a, b) = self.selection.map(|(a, b)| (a.min(b), a.max(b)))?;
        if !(a.0..=b.0).contains(&page) {
            return None;
        }
        let last = self.words(page).len().checked_sub(1)?;
        let from = if page == a.0 { a.1 } else { 0 };
        Some(from.min(last)..=if page == b.0 { b.1.min(last) } else { last })
    }
    pub fn text(&self) -> String {
        let Some((a, b)) = self.selection.map(|(a, b)| (a.min(b), a.max(b))) else { return String::new() };
        let page = |p| self.chosen(p).map(|words| ocr::text(&self.words(p)[words]));
        (a.0..=b.0).filter_map(page).collect::<Vec<_>>().join("\n")
    }

    /// Looks for words from the page in sight on. Pages are read as the search gets to them.
    pub fn search(&mut self, query: &str, page: usize) {
        let query = query.trim().to_lowercase();
        if query != self.find.query {
            self.find = Find { query, from: page, ..Find::default() };
        }
        self.look();
    }
    /// How far a search has come, while it still runs.
    pub fn progress(&self) -> Option<usize> {
        (!self.find.query.is_empty() && self.find.looked < self.sizes.len()).then_some(self.find.looked)
    }
    fn look(&mut self) {
        let count = self.sizes.len();
        while !self.find.query.is_empty() && self.find.looked < count {
            let page = (self.find.from + self.find.looked) % count;
            let Some(words) = self.words.get(&page) else {
                self.read(page);
                return;
            };
            for hit in matches(words, &self.find.query) {
                self.find.hits.push((page, hit));
            }
            self.find.looked += 1;
        }
    }
    /// Goes to the next or the previous hit, and says which page it is on.
    pub fn step(&mut self, forward: bool) -> Option<usize> {
        let count = self.find.hits.len();
        if count == 0 {
            return None;
        }
        self.find.at = (self.find.at + if forward { 1 } else { count - 1 }) % count;
        self.find.hits.get(self.find.at).map(|h| h.0)
    }
}

/// The runs of words that hold `query`, which may be part of a word or several.
fn matches(words: &[Word], query: &str) -> Vec<RangeInclusive<usize>> {
    let mut text = String::new();
    let mut starts = Vec::with_capacity(words.len());
    for word in words {
        starts.push(text.len());
        text.push_str(&word.text.to_lowercase());
        text.push(' ');
    }
    let word = |at: usize| starts.partition_point(|s| *s <= at).saturating_sub(1);
    text.match_indices(query).map(|(at, _)| word(at)..=word(at + query.len() - 1)).collect()
}

/// The pages, one under the other. Dragging over words chooses them.
pub fn view(m: &App, pdf: &RefCell<Pdf>) -> El<App> {
    let zoom = m.zoom as f32 / 100.0;
    let room = m.room();
    let wide = ((room - 48.0).min(860.0) * zoom).round().max(120.0);
    let shape = ((wide * m.window.scale()).round().min(4000.0) as u32, m.dark_pages);
    pdf.borrow_mut().lay_out(wide);
    let rows = pdf.borrow().rows.clone();
    let list = el::variable_list("pages", &rows, |page| {
        let mut p = pdf.borrow_mut();
        let high = p.height(page);
        let mut sheet = el::el()
            .key(format!("sheet/{page}"))
            .w(wide)
            .h(high)
            .radius(3.0)
            .fill(if shape.1 { Rgba::new(0.11, 0.11, 0.11, 1.0) } else { Rgba::new(1.0, 1.0, 1.0, 1.0) })
            .shadow_level(ShadowLevel::Card)
            .role(Role::Image)
            .label(format!("Page {}", page + 1))
            .cursor(Cursor::Text)
            .children(p.page(page, shape).map(|image| el::image(image).absolute(0.0, 0.0).w(wide).h(high)));
        let words = p.words(page);
        let boxes = |range: RangeInclusive<usize>, fill: Paint| {
            lines(words.get(range).unwrap_or_default()).into_iter().map(move |r| {
                let r = Rect::new(r.left * wide - 1.0, r.top * high - 1.0, r.width() * wide + 2.0, r.height() * high + 2.0);
                el::el().absolute(r.left, r.top).w(r.width()).h(r.height()).radius(2.0).fill(fill)
            })
        };
        for (i, (_, hit)) in p.find.hits.iter().enumerate().filter(|(_, h)| h.0 == page) {
            sheet = sheet.children(boxes(hit.clone(), if i == p.find.at { HIT } else { FOUND }));
        }
        if let Some(range) = p.chosen(page) {
            sheet = sheet.children(boxes(range, CHOSEN));
        }
        let sheet = sheet.on_pointer(move |m: &mut App, e, tx| {
            let Some(p) = m.current().pdf() else { return false };
            let (sizes, mut page) = (p.sizes.len(), page);
            // The page holds the pointer: find the one it is over now.
            let mut y = e.local.y;
            while y > p.height(page) + GAP && page + 1 < sizes {
                y -= p.height(page) + GAP;
                page += 1;
            }
            while y < 0.0 && page > 0 {
                page -= 1;
                y += p.height(page) + GAP;
            }
            p.read(page);
            let old = p.selection;
            let here = (page, e.local.x / e.size.0, y / p.height(page));
            let at = p.word_at(here);
            match e.phase {
                PointerPhase::Down => {
                    tx.focus("pages");
                    p.selection = None;
                    p.held = Some(here);
                    if e.clicks == 2 {
                        p.selection = at.map(|a| (a, a));
                    }
                }
                PointerPhase::Move => {
                    if let (Some(from), Some(at)) = (p.held.and_then(|h| p.word_at(h)), at) {
                        p.selection = Some((from, at));
                    }
                }
                _ => {}
            }
            p.selection != old
        });
        row().w_full().justify(Justify::Center).pad_y(GAP / 2.0).child(sheet)
    });
    let list = list.focusable().focus_ring(false).w((wide + 48.0).max(room)).h_full();
    row().w(0.0).grow(1.0).h_full().fill(parts::STAGE).scroll(Axis::Horizontal).child(list)
}
const FOUND: Paint = Paint::Rgba(Rgba::new(1.0, 0.8, 0.2, 0.38));
const HIT: Paint = Paint::Rgba(Rgba::new(1.0, 0.5, 0.0, 0.5));
const CHOSEN: Paint = Paint::Theme(|t| t.color.accent.with_alpha(0.3));

/// One box for the words of each line.
fn lines(words: &[Word]) -> Vec<Rect> {
    let mut out: Vec<(usize, Rect)> = Vec::new();
    for w in words {
        match out.last_mut() {
            Some((line, all)) if *line == w.line => {
                let (b, a) = (w.bounds, *all);
                let (left, top) = (a.left.min(b.left), a.top.min(b.top));
                *all = Rect::new(left, top, a.right.max(b.right) - left, a.bottom.max(b.bottom) - top);
            }
            _ => out.push((w.line, w.bounds)),
        }
    }
    out.into_iter().map(|l| l.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    #[test]
    fn a_phrase_is_found_across_words() {
        let word = |text: &str| Word { line: 0, text: text.into(), bounds: Rect::default() };
        let words = ["The", "Quick", "brown", "fox,", "quickly"].map(word);
        assert_eq!(matches(&words, "quick brown"), [1..=2]);
        assert_eq!(matches(&words, "quick"), [1..=1, 4..=4]);
        assert_eq!(matches(&words, "fox"), [3..=3]);
    }
    /// Draws and reads a small document made here, with Windows' real components.
    #[test]
    fn windows_draws_a_page_and_its_words_are_read() -> Result<()> {
        let path = std::env::temp_dir().join(format!("glaze-notes-{}.pdf", std::process::id()));
        std::fs::write(&path, sample("Glaze reads this page"))?;
        let loaded = load(&path, None)?.context("no password was set")?;
        assert_eq!(loaded.sizes.len(), 1);
        let image = loaded.draw(0, 800)?;
        assert_eq!(image.width, 800);
        assert_eq!(image.pixel(2, 2), [255, 255, 255, 255]);
        assert!(image.pixels.chunks_exact(4).any(|p| p[0] < 60), "nothing was drawn");
        if let Ok(words) = ocr::recognize(&loaded.draw(0, READ_AT)?) {
            assert!(ocr::text(&words).contains("Glaze reads"), "{:?}", ocr::text(&words));
        }
        // Whoever made the document can write it again while it is open here.
        std::fs::write(&path, sample("Another page"))?;
        std::fs::remove_file(path)?;
        Ok(())
    }
    pub(crate) fn sample(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 28 Tf 60 700 Td ({text}) Tj ET");
        let objects = [
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<</Font<</F1 5 0 R>>>>/Contents 4 0 R>>".into(),
            format!("<</Length {}>>stream\n{stream}\nendstream", stream.len()),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut places = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            places.push(out.len());
            out.extend(format!("{} 0 obj{object}endobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for place in places {
            out.extend(format!("{place:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF", objects.len() + 1).bytes());
        out
    }
}
