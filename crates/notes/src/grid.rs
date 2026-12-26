//! Tables as a grid: sort by a column, filter, choose cells and copy them, with their sum in
//! sight. A workbook has its sheets along the bottom.
use crate::{
    app::App,
    block::{self, Block, Side, Span, Table},
    open::Paper,
    sheet::{Sheet, number},
};
use glaze_app::{
    glaze_ui::{
        Role, TextRole,
        el::{self, Align, Axis, El, PointerPhase, TextAlign, col, icon, row, text, token},
        icons::Icon,
    },
    parts,
};
use std::cmp::Ordering;

const ROW: f32 = 30.0;
/// The numbers down the side.
const SIDE: f32 = 56.0;
/// Columns shown; wider tables say how many there are.
const COLUMNS: usize = 80;

type View = El<App>;
/// A row in sight and a column.
type Cell = (usize, usize);

pub struct Grid {
    pub sheets: Vec<Sheet>,
    pub at: usize,
    /// The rows shown, in their order.
    pub shown: Vec<u32>,
    /// Whether the first row names the columns.
    head: bool,
    widths: Vec<f32>,
    numeric: Vec<bool>,
    sort: Option<(usize, bool)>,
    filter: String,
    pub selection: Option<(Cell, Cell)>,
}
impl Grid {
    pub fn new(sheets: Vec<Sheet>) -> Self {
        let mut grid = Self {
            sheets,
            at: 0,
            shown: Vec::new(),
            head: false,
            widths: Vec::new(),
            numeric: Vec::new(),
            sort: None,
            filter: String::new(),
            selection: None,
        };
        grid.go(0);
        grid
    }
    /// The table as it is shown, for printing.
    pub fn paper(&self) -> Paper {
        let sheet = self.sheet();
        let span = |text: &str| vec![Span { text: text.into(), ..Span::default() }];
        let row = |row: usize| sheet.row(row).map(span).collect::<Vec<_>>();
        let sides = self.numeric.iter().map(|n| if *n { Side::End } else { Side::Start }).collect();
        let head = self.head.then(|| row(0));
        let rows = head.into_iter().chain(self.shown.iter().map(|r| row(*r as usize))).collect();
        let table = Block::new(block::Kind::Table(Table { head: self.head, sides, rows }));
        let name = (!sheet.name.is_empty()).then(|| Block::new(block::Kind::Heading(2, span(&sheet.name))));
        Paper { blocks: name.into_iter().chain([table]).collect(), ..Paper::default() }
    }
    pub fn sheet(&self) -> &Sheet {
        &self.sheets[self.at]
    }
    pub fn go(&mut self, at: usize) {
        self.at = at.min(self.sheets.len() - 1);
        let sheet = &self.sheets[self.at];
        let columns = sheet.columns.min(COLUMNS);
        let sample = sheet.len().min(200);
        // Names over numbers, or at least a name in every column, make a heading.
        let named = |c: usize| !sheet.cell(0, c).is_empty() && number(sheet.cell(0, c)).is_none();
        self.head = sheet.len() > 1 && (0..columns).all(named);
        let first = usize::from(self.head);
        self.widths = (0..columns)
            .map(|c| {
                let widest = (0..sample).map(|r| sheet.cell(r, c).chars().count()).max().unwrap_or(0);
                (widest as f32 * 7.6 + 30.0).clamp(64.0, 320.0)
            })
            .collect();
        self.numeric = (0..columns)
            .map(|c| {
                let mut filled = (first..sample).map(|r| sheet.cell(r, c)).filter(|c| !c.is_empty()).peekable();
                filled.peek().is_some() && filled.all(|c| number(c).is_some())
            })
            .collect();
        self.sort = None;
        self.selection = None;
        self.arrange();
    }
    /// Shows the rows that hold `query`.
    pub fn search(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if query != self.filter {
            self.filter = query;
            self.arrange();
        }
    }
    fn arrange(&mut self) {
        let sheet = &self.sheets[self.at];
        let holds = |r: &usize| self.filter.is_empty() || sheet.row(*r).any(|c| c.to_lowercase().contains(&self.filter));
        self.shown = (usize::from(self.head)..sheet.len()).filter(holds).map(|r| r as u32).collect();
        self.selection = None;
        if let Some((column, down)) = self.sort {
            let cell = |r: &u32| sheet.cell(*r as usize, column);
            self.shown.sort_by(|a, b| {
                let (a, b) = (cell(a), cell(b));
                // Empty cells stay last either way.
                match (a.is_empty(), b.is_empty()) {
                    (true, true) => return Ordering::Equal,
                    (true, false) => return Ordering::Greater,
                    (false, true) => return Ordering::Less,
                    _ => {}
                }
                let order = match (number(a), number(b)) {
                    (Some(a), Some(b)) => a.total_cmp(&b),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    _ => a.to_lowercase().cmp(&b.to_lowercase()),
                };
                if down { order.reverse() } else { order }
            });
        }
    }
    /// Up, then down, then as in the file.
    fn sort(&mut self, column: usize) {
        self.sort = match self.sort {
            Some((c, false)) if c == column => Some((column, true)),
            Some((c, true)) if c == column => None,
            _ => Some((column, false)),
        };
        self.arrange();
    }
    /// The chosen rows and columns, from the first to the last.
    fn chosen(&self) -> Option<(Cell, Cell)> {
        let (a, b) = self.selection?;
        Some(((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))))
    }
    fn cells(&self) -> impl Iterator<Item = Vec<&str>> {
        let ((top, left), (bottom, right)) = self.chosen().unwrap_or(((1, 0), (0, 0)));
        let sheet = self.sheet();
        (top..=bottom).filter_map(move |r| {
            let row = *self.shown.get(r)? as usize;
            Some((left..=right).map(|c| sheet.cell(row, c)).collect())
        })
    }
    pub fn text(&self) -> String {
        self.cells().map(|r| r.join("\t")).collect::<Vec<_>>().join("\n")
    }
    pub fn all(&mut self) {
        if let (Some(row), Some(column)) = (self.shown.len().checked_sub(1), self.widths.len().checked_sub(1)) {
            self.selection = Some(((0, 0), (row, column)));
        }
    }
    /// What the status line says: the sum and the average of chosen numbers, or the size.
    pub fn status(&self) -> String {
        let sheet = self.sheet();
        let numbers: Vec<f64> = if self.selection.is_some_and(|(a, b)| a != b) {
            self.cells().flatten().filter_map(number).collect()
        } else {
            Vec::new()
        };
        if numbers.len() > 1 {
            let sum: f64 = numbers.iter().sum();
            return format!("Sum {}    Average {}    {} numbers", short(sum), short(sum / numbers.len() as f64), numbers.len());
        }
        let total = sheet.len() - usize::from(self.head);
        let rows = if self.shown.len() == total { glaze_app::parts::counted(total, "row", "rows") } else { format!("{} of {total} rows", self.shown.len()) };
        if sheet.columns > COLUMNS {
            format!("{rows}    {COLUMNS} of {} columns", sheet.columns)
        } else {
            format!("{rows}    {}", glaze_app::parts::counted(sheet.columns, "column", "columns"))
        }
    }
    fn column_at(&self, x: f32) -> usize {
        let mut at = SIDE;
        for (c, w) in self.widths.iter().enumerate() {
            at += w;
            if x < at {
                return c;
            }
        }
        self.widths.len().saturating_sub(1)
    }
}
/// A number without the noise of binary fractions.
fn short(value: f64) -> String {
    let text = format!("{value:.4}");
    text.trim_end_matches('0').trim_end_matches('.').into()
}
/// `A`, `B` … `Z`, `AA`.
fn letters(mut n: usize) -> String {
    let mut out = String::new();
    loop {
        out.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            return out;
        }
        n = n / 26 - 1;
    }
}

fn grid(m: &mut App) -> Option<&mut Grid> {
    m.current().grid()
}

pub fn view(g: &Grid) -> View {
    let wide = SIDE + g.widths.iter().sum::<f32>();
    let sheet = g.sheet();
    // A table narrower than the window still has rows as wide as it.
    let across = |v: View| v.w_full().min_w(wide);
    let mut head = across(row()).h(34.0).fill(parts::SIDE).align(Align::Center).child(el::el().w(SIDE));
    for (c, w) in g.widths.iter().enumerate() {
        let name = if g.head { sheet.cell(0, c).to_owned() } else { letters(c) };
        let mark = match g.sort {
            Some((s, down)) if s == c => Some(if down { Icon::ChevronDown } else { Icon::ChevronUp }),
            _ => None,
        };
        head = head.child(
            row()
                .key(format!("column/{c}"))
                .w(*w)
                .h(34.0)
                .pad_x(10.0)
                .gap(4.0)
                .align(Align::Center)
                .role(Role::ColumnHeader)
                .label(name.clone())
                .on_press(move |m: &mut App| {
                    if let Some(g) = grid(m) {
                        g.sort(c);
                    }
                })
                .child(
                    text(name)
                        .font(TextRole::Callout)
                        .weight(650)
                        .color(token::LABEL)
                        .min_w(0.0)
                        .grow(1.0)
                        .text_align(if g.numeric[c] { TextAlign::End } else { TextAlign::Start }),
                )
                .children(mark.map(|i| icon(i).size(13.0).color(token::ACCENT))),
        );
    }
    let chosen = g.chosen();
    let list = el::virtual_list(format!("grid/{}", g.at), g.shown.len(), ROW, |range| {
        range
            .map(|r| {
                let source = g.shown[r] as usize;
                let mut line = across(row())
                    .key(format!("row/{r}"))
                    .h(ROW)
                    .align(Align::Center)
                    .role(Role::Row)
                    .child(
                        text((source + 1).to_string())
                            .w(SIDE)
                            .pad_x(12.0)
                            .font(TextRole::Footnote)
                            .text_align(TextAlign::End)
                            .color(token::TERTIARY),
                    );
                if r % 2 == 1 {
                    line = line.fill(parts::HOVER);
                }
                for (c, w) in g.widths.iter().enumerate() {
                    let value = sheet.cell(source, c);
                    let mut cell = row().w(*w).h(ROW).pad_x(10.0).align(Align::Center);
                    if chosen.is_some_and(|(a, b)| (a.0..=b.0).contains(&r) && (a.1..=b.1).contains(&c)) {
                        cell = cell.fill(parts::CHOSEN);
                    }
                    if !value.is_empty() {
                        let mut words = text(value.replace('\n', " ")).font(TextRole::Callout).color(token::LABEL).w_full();
                        if g.numeric[c] {
                            words = words.text_align(TextAlign::End);
                        }
                        cell = cell.child(words);
                    }
                    line = line.child(cell);
                }
                line.on_pointer(move |m: &mut App, e, tx| {
                    let Some(g) = grid(m) else { return false };
                    // The row holds the pointer, so other rows are a whole number of rows away.
                    let below = r as isize + (e.local.y / ROW).floor() as isize;
                    let at = (below.clamp(0, g.shown.len() as isize - 1) as usize, g.column_at(e.local.x));
                    let old = g.selection;
                    match e.phase {
                        PointerPhase::Down => {
                            tx.focus("grid");
                            let from = if e.mods.shift { old.map_or(at, |s| s.0) } else { at };
                            g.selection = Some((from, at));
                        }
                        PointerPhase::Move => g.selection = old.map(|s| (s.0, at)),
                        _ => {}
                    }
                    g.selection != old
                })
            })
            .collect()
    });
    let body = across(col()).h_full().child(head).child(list.h(0.0).grow(1.0));
    let mut out = col().key("grid").focusable().focus_ring(false).fill(token::SURFACE).child(row().w_full().h(0.0).grow(1.0).scroll(Axis::Horizontal).child(body));
    if g.sheets.len() > 1 {
        let names = g.sheets.iter().enumerate().map(|(i, s)| {
            parts::chosen(
                row()
                    .key(format!("sheet/{i}"))
                    .h(28.0)
                    .pad_x(12.0)
                    .radius(7.0)
                    .align(Align::Center)
                    .role(Role::Tab)
                    .label(s.name.clone())
                    .on_press(move |m: &mut App| {
                        if let Some(g) = grid(m) {
                            g.go(i);
                        }
                    })
                    .child(text(s.name.clone()).font(TextRole::Callout)),
                i == g.at,
            )
        });
        out = out.child(row().w_full().h(40.0).pad_x(10.0).gap(4.0).align(Align::Center).fill(parts::SIDE).scroll(Axis::Horizontal).children(names));
    }
    if g.shown.is_empty() {
        return parts::empty(Icon::Search, "Nothing here", if g.filter.is_empty() { "This table is empty." } else { "No row has these words." }, None);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::csv;
    #[test]
    fn rows_sort_filter_and_add_up() {
        let mut g = Grid::new(vec![csv("name,cost\nb,10\na,9\nc,\nab,\"1,000\"\n", false).unwrap()]);
        assert!(g.head && g.numeric == [false, true]);
        g.sort(1);
        assert_eq!(g.shown, [2, 1, 4, 3]);
        g.sort(1);
        assert_eq!(g.shown, [4, 1, 2, 3], "the empty cell stays last");
        g.search("a");
        assert_eq!(g.shown, [4, 2]);
        g.all();
        assert_eq!(g.text(), "ab\t1,000\na\t9");
        assert_eq!(g.status(), "Sum 1009    Average 504.5    2 numbers");
        assert_eq!([letters(0), letters(25), letters(26), letters(701)], ["A", "Z", "AA", "ZZ"]);
    }
}
