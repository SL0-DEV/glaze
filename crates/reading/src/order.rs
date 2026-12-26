//! From lines in any order to words as one reads them, without what is no text.
use crate::{
    Word,
    find::Line,
    words::{Said, sure},
};

/// Lines read less surely than this are pictures that look like letters.
const SURE: f32 = 0.6;

struct Row {
    line: Line,
    said: Said,
    bounds: [f32; 4],
}

impl Row {
    fn high(&self) -> f32 {
        self.line.h
    }
    fn letters(&self) -> usize {
        self.said.parts.iter().map(|part| part.text.chars().count()).sum()
    }
}

/// How much of the smaller one of two spans both have.
fn shared((a0, a1): (f32, f32), (b0, b1): (f32, f32)) -> f32 {
    (a1.min(b1) - a0.max(b0)) / (a1 - a0).min(b1 - b0).max(1.0)
}
fn across(row: &Row) -> (f32, f32) {
    (row.bounds[0], row.bounds[2])
}
fn down(row: &Row) -> (f32, f32) {
    (row.bounds[1], row.bounds[3])
}

fn chinese(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// Buttons, swatches and logos are found too, and read as a letter or a sign: only what stands
/// like text is kept.
fn clean(rows: &mut Vec<Row>) {
    let count = |rows: &[Row], is: fn(char) -> bool| -> usize {
        rows.iter().flat_map(|row| &row.said.parts).flat_map(|part| part.text.chars()).filter(|c| is(*c)).count()
    };
    // Three letters say less about being text than a sentence does.
    rows.retain(|row| sure(&row.said.parts) >= if row.letters() > 3 { SURE } else { 0.85 });
    // A few Chinese signs among Latin text are drawings: 日 is a sheet, 三 a menu.
    let foreign = count(rows, chinese) * 12 < count(rows, char::is_alphanumeric);
    for row in rows.iter_mut() {
        row.said.parts.retain(|part| part.text.chars().any(char::is_alphanumeric) || part.text.chars().count() > 1 && row.line.w > 2.0 * row.line.h);
        if foreign {
            row.said.parts.retain(|part| !part.text.chars().all(|c| chinese(c) || !c.is_alphanumeric()));
        }
        // An arrow or a dot before or after a label is its icon.
        let sign = |part: Option<&crate::words::Part>| part.is_some_and(|p| !p.text.chars().any(|c| c.is_alphanumeric() || c.is_ascii_punctuation()));
        if sign(row.said.parts.first()) {
            row.said.parts.remove(0);
        }
        if sign(row.said.parts.last()) {
            row.said.parts.pop();
        }
    }
    rows.retain(|row| !row.said.parts.is_empty());
    // A letter all alone is an icon, unless words stand beside it as in a list or a row of keys.
    let alone: Vec<bool> = rows
        .iter()
        .map(|row| {
            row.letters() == 1 && {
                let near = 3.0 * row.high();
                !rows.iter().any(|other| {
                    other.letters() > 1
                        && shared(down(row), down(other)) > 0.5
                        && other.bounds[0] - row.bounds[2] < near
                        && row.bounds[0] - other.bounds[2] < near
                })
            }
        })
        .collect();
    let mut alone = alone.into_iter();
    rows.retain(|_| !alone.next().unwrap_or(false));
}

/// Joins what `together` says belongs together, as lists of places in `rows`.
fn groups(rows: &[Row], together: impl Fn(&Row, &Row) -> bool) -> Vec<Vec<usize>> {
    let mut group: Vec<usize> = (0..rows.len()).collect();
    for a in 0..rows.len() {
        for b in a + 1..rows.len() {
            if group[a] != group[b] && together(&rows[a], &rows[b]) {
                let (to, from) = (group[a], group[b]);
                group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
            }
        }
    }
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
    for (at, group) in group.into_iter().enumerate() {
        out[group].push(at);
    }
    out.retain(|group| !group.is_empty());
    out
}

pub fn words(lines: Vec<(Line, Said)>) -> Vec<Word> {
    let mut rows: Vec<Row> =
        lines.into_iter().map(|(line, said)| Row { bounds: line.part(0.0, line.w), line, said }).collect();
    clean(&mut rows);
    // Lines of one size below each other are a text; texts beside each other are read one by one.
    let alike = |a: &Row, b: &Row| a.high().max(b.high()) < 1.5 * a.high().min(b.high());
    let mut texts = groups(&rows, |a, b| {
        let apart = (b.bounds[1] - a.bounds[3]).max(a.bounds[1] - b.bounds[3]);
        let beside = (b.bounds[0] - a.bounds[2]).max(a.bounds[0] - b.bounds[2]);
        let high = a.high().min(b.high());
        alike(a, b)
            && (shared(across(a), across(b)) > 0.3 && apart < 0.8 * high
                || shared(down(a), down(b)) > 0.6 && beside < 1.2 * high)
    });
    let top = |text: &[usize]| text.iter().map(|n| rows[*n].bounds[1]).fold(f32::MAX, f32::min);
    let left = |text: &[usize]| text.iter().map(|n| rows[*n].bounds[0]).fold(f32::MAX, f32::min);
    texts.sort_by(|a, b| {
        // Those that begin at one height are side by side.
        let high = rows[a[0]].high().min(rows[b[0]].high());
        let (ta, tb) = (top(a), top(b));
        if (ta - tb).abs() < 0.6 * high { left(a).total_cmp(&left(b)) } else { ta.total_cmp(&tb) }
    });
    let mut out = Vec::new();
    let mut line = 0;
    for mut text in texts {
        text.sort_by(|a, b| rows[*a].line.y.total_cmp(&rows[*b].line.y));
        // Pieces of one line, found apart, are one line again.
        for pieces in text.chunk_by_mut(|a, b| shared(down(&rows[*a]), down(&rows[*b])) > 0.6) {
            pieces.sort_by(|a, b| rows[*a].bounds[0].total_cmp(&rows[*b].bounds[0]));
            if pieces.iter().any(|n| rows[*n].said.right_to_left()) {
                pieces.reverse();
            }
            for row in pieces.iter().map(|n| &rows[*n]) {
                out.extend(row.said.parts.iter().map(|part| Word {
                    line,
                    text: part.text.clone(),
                    bounds: row.line.part(part.from * row.line.w, part.to * row.line.w),
                }));
            }
            line += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::Part;

    /// A line 20 high at a place, with its words spread over it.
    fn line(x: f32, y: f32, w: f32, text: &str, sure: f32) -> (Line, Said) {
        let n = text.split(' ').count() as f32;
        let parts = text.split(' ').enumerate();
        let parts = parts.map(|(i, t)| Part { text: t.into(), from: i as f32 / n, to: (i + 1) as f32 / n, sure }).collect();
        (Line { x: x + w / 2.0, y: y + 10.0, w, h: 20.0, angle: 0.0 }, Said { parts })
    }
    fn text(words: &[Word]) -> Vec<String> {
        words.chunk_by(|a, b| a.line == b.line).map(|l| l.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect()
    }

    #[test]
    fn columns_are_read_one_after_the_other_and_pieces_of_a_line_together() {
        let words = words(vec![
            line(300.0, 40.0, 100.0, "right two", 1.0),
            line(10.0, 42.0, 40.0, "and", 1.0),
            line(300.0, 10.0, 100.0, "right one", 1.0),
            line(10.0, 11.0, 180.0, "left one here", 1.0),
            line(60.0, 41.0, 120.0, "turned them", 1.0),
        ]);
        assert_eq!(text(&words), ["left one here", "and turned them", "right one", "right two"]);
        assert_eq!(words[1].bounds, [70.0, 11.0, 130.0, 31.0]);
    }

    #[test]
    fn drawings_read_as_letters_are_left_out() {
        let words = words(vec![
            line(10.0, 10.0, 200.0, "Font family and size", 0.99),
            line(10.0, 60.0, 24.0, "日", 0.98),
            line(60.0, 60.0, 24.0, "K", 1.0),
            line(10.0, 100.0, 24.0, "S", 0.99),
            line(50.0, 100.0, 40.0, "XL", 0.99),
            line(10.0, 160.0, 90.0, "↓ Scroll", 0.94),
            line(10.0, 200.0, 90.0, "wTCA jk", 0.4),
        ]);
        assert_eq!(text(&words), ["Font family and size", "S XL", "Scroll"]);
    }
}
