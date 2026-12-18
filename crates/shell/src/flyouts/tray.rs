//! Tray overflow: the notification-area icons the bar doesn't show, four to a row inside a
//! concentric card, with a compact title header that shows the hovered or focused icon's name.
//! Clicks go to each icon's app exactly as from the bar (the tray host's versioned callbacks,
//! with the icon's screen rectangle as the anchor), so its own menus and windows open.

use std::sync::Arc;

use glaze_bars::tray::OVERFLOW;
use glaze_bars::tray_data::TrayItem;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{self, Align, Stack};
use glaze_ui::{Button, HitId, Image, Op, Role, TextRole};

use super::kit::{CARD_INSET, Kit, list_card};
use super::{Cx, Effect, LIST, Panel};

const COLUMNS: usize = 4;
/// A cell, design px.
const CELL: f32 = 44.0;
const CELL_GAP: f32 = 4.0;

pub struct Overflow {
    items: Vec<TrayItem>,
    icons: Vec<Option<Arc<Image>>>,
}

impl Overflow {
    pub fn new(cx: &mut Cx) -> Self {
        let mut overflow = Self {
            items: Vec::new(),
            icons: Vec::new(),
        };
        overflow.refresh(cx);
        overflow
    }

    /// The overflowing icons: unpinned ones, without the chevron itself.
    pub fn of(tray: &[TrayItem], pinned: &[String]) -> Vec<TrayItem> {
        tray.iter()
            .filter(|i| i.id != OVERFLOW && !glaze_bars::tray_data::is_pinned(i, pinned))
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub fn with(items: Vec<TrayItem>) -> Self {
        Self {
            icons: vec![None; items.len()],
            items,
        }
    }

    fn click(&mut self, id: HitId, button: Button, cx: &mut Cx) -> Effect {
        let Some(item) = id
            .checked_sub(LIST)
            .and_then(|i| self.items.get(i as usize))
        else {
            return Effect::None;
        };
        let hit = cx.hit;
        let point = (
            (hit.left + hit.width() / 2.0) as i32,
            (hit.top + hit.height() / 2.0) as i32,
        );
        cx.bars.click_tray(&item.id, button, point, hit);
        // Left clicks hand off to the app; the controller holds right clicks for their menu.
        Effect::None
    }
}

impl Panel for Overflow {
    fn width(&self) -> f32 {
        // Four cells + gaps + card inset + Liquid panel pad (12 px each side).
        COLUMNS as f32 * CELL + (COLUMNS - 1) as f32 * CELL_GAP + 2.0 * (CARD_INSET + 12.0)
    }

    fn view(&self, kit: &mut Kit) {
        let active_name = kit
            .hover
            .or(kit.focus)
            .and_then(|id| id.checked_sub(LIST))
            .and_then(|i| self.items.get(i as usize))
            .map(|item| item.name.as_str());
        kit.frame(|f, area| {
            let c = f.theme.color;
            let mut column = Stack::column(area, f.px(6.0));
            // Compact title bar: shows "Tray" at rest, or the hovered/focused app's name.
            let title_row = column.next(f.px(20.0));
            let (label, color) = match active_name {
                Some(name) if !name.is_empty() => (name, c.label),
                _ => ("Hidden icons", c.secondary),
            };
            f.text_in(title_row, label, TextRole::Subheadline, color, Align::Start);
            if self.items.is_empty() {
                let h = f.empty(column.rest(), Some(Icon::Apps), "No hidden icons", None);
                column.next(h);
                return area.top + column.used();
            }
            let cell = f.px(CELL);
            let gap = f.px(CELL_GAP);
            let size = f.px(20.0);
            let radius = f.px(f.theme.radius.small + 2.0);
            let rows = self.items.len().div_ceil(COLUMNS);
            let grid_h = rows as f32 * cell + rows.saturating_sub(1) as f32 * gap;
            list_card(f, &mut column, grid_h, |f, inner| {
                for (i, item) in self.items.iter().enumerate() {
                    let rect = layout::grid(inner, COLUMNS, gap, cell, i);
                    let id = LIST + i as HitId;
                    f.wash(id, rect, radius, true);
                    match self.icons.get(i).cloned().flatten() {
                        Some(image) => f.push(Op::Image {
                            rect: rect.place(size, size, Align::Center, Align::Center),
                            image,
                            opacity: 1.0,
                            source: None,
                        }),
                        None => f.icon(rect, Icon::Apps, 16.0, c.secondary),
                    }
                    f.focus_ring(id, rect, radius);
                    f.hit(id, rect, Role::Button, &item.name, true, None);
                }
            });
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.click(id, Button::Left, cx)
    }

    /// The app's own menu opens over the overflow, which stays open behind it (as Windows'
    /// does). The controller arms its menu watch before forwarding this callback.
    fn context(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.click(id, Button::Right, cx)
    }
    fn context_owner(&self, id: HitId) -> Option<u32> {
        let item = self.items.get(id.checked_sub(LIST)? as usize)?;
        glaze_bars::tray_host::icon_owner(&item.id)
    }
    fn middle(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        self.click(id, Button::Middle, cx)
    }
    fn double(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if let Some(item) = id
            .checked_sub(LIST)
            .and_then(|i| self.items.get(i as usize))
        {
            cx.bars
                .double_click_tray(&item.id, (cx.hit.left as i32, cx.hit.top as i32));
        }
        Effect::None
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        let items = Self::of(cx.bars.tray(), &cx.bars.config().tray.pinned);
        if items == self.items {
            return false;
        }
        self.icons = items.iter().map(|i| cx.image(i.icon.as_deref())).collect();
        self.items = items;
        true
    }
}
