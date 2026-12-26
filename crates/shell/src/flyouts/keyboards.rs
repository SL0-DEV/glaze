//! What Win+Space shows: a key for every keyboard language, the chosen one in the accent, which
//! slides there from the one before.
use glaze_bars::flyouts::language::{Key, Layout, keys};
use glaze_ui::{Align, Frame, HitId, Rect, Role, TextRole};

/// The first key's hit; the others follow.
const FIRST: HitId = 10;
/// More are shown a row at a time.
const MOST: usize = 8;
/// Design px.
const CAP: f32 = 44.0;
const PAD: f32 = 12.0;

/// The row of keys that has the chosen one.
#[derive(Clone, PartialEq)]
pub(super) struct Keys {
    all: Vec<Key>,
    pub at: usize,
    /// Where the accent is, on its way to `at`.
    pub spot: f32,
}

impl Keys {
    /// `at` was chosen after `before`.
    pub fn new(layouts: &[Layout], before: usize, at: usize) -> Self {
        let row = at / MOST;
        let all: Vec<_> = keys(layouts).into_iter().skip(row * MOST).take(MOST).collect();
        let at = at % MOST;
        let before = if before / MOST == row { before % MOST } else { at };
        Self { all, at, spot: before as f32 }
    }

    pub fn same_row(&self, other: &Self) -> bool {
        self.all == other.all
    }

    /// The chosen layout's id.
    pub fn chosen(&self) -> &str {
        &self.all[self.at].id
    }

    /// The key whose hit it is.
    pub fn of(&self, hit: HitId) -> Option<usize> {
        let index = usize::try_from(hit.checked_sub(FIRST)?).ok()?;
        (index < self.all.len()).then_some(index)
    }
}

pub(super) fn size(f: &mut Frame, keys: &Keys) -> (f32, f32) {
    let below = f.line(TextRole::Subheadline);
    (f.px(PAD) * 2.0 + wide(f, keys) * keys.all.len() as f32, f.px(PAD * 2.0 + CAP + 6.0) + below)
}

/// One key's room, the same for all: the longest name's.
fn wide(f: &mut Frame, keys: &Keys) -> f32 {
    let style = f.font(TextRole::Subheadline);
    let longest = keys.all.iter().map(|key| f.text.measure(&key.name, &style).0).fold(0.0, f32::max);
    (longest + f.px(20.0)).clamp(f.px(80.0), f.px(132.0)).round()
}

pub(super) fn view(f: &mut Frame, keys: &Keys, hover: Option<HitId>) {
    let c = f.theme.color;
    let (wide, cap, top) = (wide(f, keys), f.px(CAP), f.px(PAD));
    let left = f.px(PAD);
    let radius = f.control_radius(cap);
    let below = f.line(TextRole::Subheadline);
    let cap_at = |place: f32| Rect::new((left + wide * place + (wide - cap) / 2.0).round(), top, cap, cap);
    for index in 0..keys.all.len() {
        f.fill(cap_at(index as f32), radius, c.fill);
        if hover == Some(FIRST + index as HitId) {
            f.fill(cap_at(index as f32), radius, c.hover);
        }
    }
    f.fill(cap_at(keys.spot), radius, c.accent);
    for (index, key) in keys.all.iter().enumerate() {
        let under = (keys.spot - index as f32).abs() < 0.5;
        let mut style = f.font(TextRole::Title2);
        style.size = f.px(if key.sign.chars().count() == 1 { 22.0 } else { 15.0 });
        let (w, h) = f.text.measure(&key.sign, &style);
        let at = cap_at(index as f32).place(w, h, Align::Center, Align::Center);
        // The Arabic letter hangs below its line.
        let up = if key.sign == "ع" { f.px(3.0) } else { 0.0 };
        f.label_styled(at.left, at.top - up, &key.sign, &style, if under { c.on_accent } else { c.label }, w + 1.0);
        let room = Rect::new(left + wide * index as f32, top, wide, cap + f.px(6.0) + below);
        let name = Rect::new(room.left + f.px(4.0), room.bottom - below, wide - f.px(8.0), below);
        let chosen = index == keys.at;
        f.text_in(name, &key.name, TextRole::Subheadline, if chosen { c.label } else { c.secondary }, Align::Center);
        f.hit(FIRST + index as HitId, room, Role::RadioButton, &key.name, true, Some(chosen));
    }
}
