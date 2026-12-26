//! Every emoji with its name and search words, from Unicode's emoji-test 15.1 and CLDR 46
//! (THIRD-PARTY-NOTICES.md). One line each, under a `#` line per group.

use std::collections::HashMap;
use std::sync::Arc;

use glaze_ui::{DisplayList, Image, Op, Rect, Rgba, TextStyle, Ui};

use super::item::{self, Item};

const LIST: &str = include_str!("emoji.txt");

/// Each emoji with its group, in Unicode's order.
pub fn all() -> impl Iterator<Item = (&'static str, Item)> {
    let mut group = "";
    LIST.lines().filter_map(move |line| {
        if let Some(name) = line.strip_prefix('#').filter(|_| !line.contains('\t')) {
            group = name;
            return None;
        }
        let mut parts = line.split('\t');
        Some((group, item::emoji(parts.next()?, parts.next()?, parts.next().unwrap_or_default())))
    })
}

/// Emoji as the grid shows them, drawn on a lane and kept while the shell runs. Each is dozens
/// of filled gradients: half a millisecond every time it is drawn, and several the first.
#[derive(Default)]
pub struct Pictures {
    size: f32,
    drawn: HashMap<&'static str, Option<Arc<Image>>>,
    bytes: usize,
}

/// Room for them: some pages on a screen at 200 %.
const MOST: usize = 4 << 20;
/// How much of it stays while the launcher is closed: the first page at 100 %, so it opens whole.
const KEPT: usize = 1 << 20;
/// How many are drawn at a time: a row, so a page fills from its top and a long scroll leaves
/// nothing to catch up with.
const ROW: usize = super::view::EMOJI;

impl Pictures {
    /// Those of `wanted` that are drawn, and the next ones to draw.
    pub fn look(&mut self, wanted: &[&'static str], size: f32) -> (HashMap<&'static str, Arc<Image>>, Vec<&'static str>) {
        if size != self.size {
            *self = Self { size, ..Default::default() };
        }
        if self.bytes > MOST {
            self.drawn.retain(|emoji, _| wanted.contains(emoji));
            self.bytes = self.drawn.values().flatten().map(|image| image.pixels.len()).sum();
        }
        let ready = wanted.iter().filter_map(|emoji| Some((*emoji, self.drawn.get(emoji)?.clone()?))).collect();
        (ready, wanted.iter().filter(|emoji| !self.drawn.contains_key(*emoji)).take(ROW).copied().collect())
    }

    /// The launcher closed a while ago.
    pub fn rest(&mut self) {
        if self.bytes > KEPT {
            *self = Self::default();
        }
    }

    pub fn add(&mut self, size: f32, row: &[(&'static str, Option<Arc<Image>>)]) {
        if size == self.size {
            self.bytes += row.iter().filter_map(|(_, image)| image.as_ref()).map(|image| image.pixels.len()).sum::<usize>();
            self.drawn.extend(row.iter().cloned());
        }
    }
}

/// The picture of `emoji`, `size` device px, in the middle of a little room.
pub fn draw(ui: &mut Ui, emoji: &'static str, size: f32) -> Option<Arc<Image>> {
    let style = TextStyle::new("Segoe UI Emoji", size);
    let (width, height) = ui.text.measure(emoji, &style);
    // They reach a little out of their line.
    let pad = (size / 4.0).ceil();
    let rect = Rect::new(pad, pad, width, height);
    let list = DisplayList { ops: vec![Op::Text { rect, text: emoji.into(), style, color: Rgba::new(0.0, 0.0, 0.0, 1.0) }], ..Default::default() };
    let side = |length: f32| (length + pad * 2.0).ceil() as u32;
    glaze_ui::render(ui, &list, side(width), side(height)).ok().map(Arc::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_drawn_a_row_at_a_time_and_the_oldest_make_room() {
        let list: Vec<&str> = LIST.lines().filter_map(|line| line.split_once('\t')).map(|(emoji, _)| emoji).take(400).collect();
        let picture = |side: u32| Some(Arc::new(Image { width: side, height: side, pixels: vec![0; (side * side * 4) as usize] }));
        let mut pictures = Pictures::default();
        let (ready, next) = pictures.look(&list[..30], 26.0);
        assert!(ready.is_empty() && next == list[..ROW]);
        pictures.add(26.0, &next.iter().map(|e| (*e, picture(64))).collect::<Vec<_>>());
        let (ready, next) = pictures.look(&list[..30], 26.0);
        assert!(ready.len() == ROW && next == list[ROW..ROW * 2]);
        pictures.add(26.0, &list[ROW..].iter().map(|e| (*e, picture(64))).collect::<Vec<_>>());
        assert_eq!(pictures.look(&list[300..330], 26.0).0.len(), 30);
        assert_eq!(pictures.drawn.len(), 30);
        // Another screen's scale starts anew, and what comes late for the last one is dropped.
        assert_eq!(pictures.look(&list[..3], 39.0), (HashMap::new(), list[..3].to_vec()));
        pictures.add(26.0, &[(list[0], picture(64))]);
        assert!(pictures.drawn.is_empty());
    }

    #[test]
    fn an_emoji_is_drawn_whole_and_in_color() {
        let image = draw(&mut Ui::new().unwrap(), "😀", 26.0).unwrap();
        let at = |x, y| image.pixel(x, y);
        assert!(at(image.width / 2, image.height / 2)[3] == 255);
        assert!((0..image.width).all(|x| at(x, 0)[3] == 0 && at(x, image.height - 1)[3] == 0));
        assert!((0..image.height).all(|y| at(0, y)[3] == 0 && at(image.width - 1, y)[3] == 0));
    }

    #[test]
    fn every_line_is_an_emoji_with_a_name_in_a_group() {
        let all: Vec<_> = all().collect();
        assert!(all.len() > 1800);
        assert!(all.iter().all(|(group, item)| !group.is_empty() && !item.name.is_empty()));
        assert_eq!(all[0].1.id, "emoji:😀");
    }
}
