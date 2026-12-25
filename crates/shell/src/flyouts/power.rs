//! Power: lock, sleep, sign out, restart and shut down in a grouped card. Session-ending
//! actions (sign out, restart, shut down) ask for confirmation with a destructive button; Escape
//! cancels the confirmation back to the list before closing the flyout.

use glaze_bars::actions::PowerAction;
use glaze_bars::system;
use glaze_ui::icons::Icon;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{Accessory, ButtonKind, HitId, Lead, ListRow, Rect, TextRole};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

use super::kit::{Kit, header, list_card, row_separator};
use super::{Cx, Effect, LIST, Panel};

const CANCEL: HitId = 1;
const CONFIRM: HitId = 2;

const ACTIONS: [(PowerAction, &str, Icon); 5] = [
    (PowerAction::Lock, "Lock", Icon::Lock),
    (PowerAction::Sleep, "Sleep", Icon::Moon),
    (PowerAction::Signout, "Sign out", Icon::SignOut),
    (PowerAction::Restart, "Restart", Icon::Restart),
    (PowerAction::Shutdown, "Shut down", Icon::Power),
];

#[derive(Default)]
pub struct Power {
    /// The action waiting for its confirmation.
    asking: Option<usize>,
}

impl Power {
    pub fn new(_: &mut Cx) -> Self {
        Self::default()
    }

    /// Whether `action` needs a confirmation (it ends the session or the running apps).
    pub fn confirms(action: PowerAction) -> bool {
        matches!(
            action,
            PowerAction::Signout | PowerAction::Restart | PowerAction::Shutdown
        )
    }

    #[cfg(test)]
    pub fn asking(index: usize) -> Self {
        Self {
            asking: Some(index),
        }
    }
}

impl Panel for Power {
    fn width(&self) -> f32 {
        268.0
    }

    fn view(&self, kit: &mut Kit) {
        let (asking, back) = (self.asking, kit.back);
        kit.frame(|f, area| {
            let c = f.theme.color;
            if let Some(i) = asking {
                // Destructive confirmation: icon badge, question, warning detail, Cancel + Destructive.
                let (_, label, icon) = ACTIONS[i];
                let mut column = Stack::column(area, f.px(10.0));
                let head = column.next(f.px(32.0));
                let (glyph, title) = head.take_left(f.px(32.0), f.px(10.0));
                f.fill(glyph, glyph.height() / 2.0, c.destructive.with_alpha(0.16));
                f.icon(glyph, icon, 16.0, c.destructive);
                f.text_in(
                    title,
                    &format!("{label} now?"),
                    TextRole::Title3,
                    c.label,
                    Align::Start,
                );
                let detail = "Apps that are open may lose unsaved work.";
                let width = column.rect.width();
                let lines = f.line_count(detail, TextRole::Callout, width, 3);
                let at = column.next(lines as f32 * f.line(TextRole::Callout));
                f.paragraph(at.left, at.top, width, detail, TextRole::Callout, c.secondary, 3);
                let row = column.next(f.px(f.theme.metrics.control));
                let gap = f.px(8.0);
                let w = (row.width() - gap) / 2.0;
                f.button(
                    CANCEL,
                    Rect {
                        right: row.left + w,
                        ..row
                    },
                    "Cancel",
                    None,
                    ButtonKind::Gray,
                    true,
                );
                f.button(
                    CONFIRM,
                    Rect {
                        left: row.right - w,
                        ..row
                    },
                    label,
                    None,
                    ButtonKind::Destructive,
                    true,
                );
                return area.top + column.used();
            }
            let mut column = Stack::column(area, f.px(8.0));
            header(f, &mut column, "Power", back, &[]);
            let row_h = f.px(f.theme.metrics.row_single);
            let sep_h = f.px(9.0);
            let content = ACTIONS.len() as f32 * row_h + sep_h;
            list_card(f, &mut column, content, |f, inner| {
                let mut rows = Stack::column(inner, 0.0);
                for (i, (_, label, icon)) in ACTIONS.iter().enumerate() {
                    if i == 2 {
                        // Separate immediate low-risk actions (Lock, Sleep) from session-ending ones.
                        let line = rows.next(sep_h);
                        row_separator(f, inner, line.top + f.px(4.0));
                    }
                    let row = ListRow {
                        id: LIST + i as HitId,
                        lead: Lead::Icon(*icon),
                        title: label,
                        subtitle: None,
                        accessory: if Self::confirms(ACTIONS[i].0) {
                            Accessory::Chevron
                        } else {
                            Accessory::None
                        },
                        selected: false,
                        enabled: true,
                    };
                    f.row(&row, rows.next(row_h));
                }
            });
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, _: &mut Cx) -> Effect {
        match id {
            CANCEL => {
                self.asking = None;
                Effect::Redraw
            }
            CONFIRM => {
                let Some(i) = self.asking.take() else {
                    return Effect::None;
                };
                system::power(ACTIONS[i].0);
                Effect::Close
            }
            id => {
                let Some(i) = id
                    .checked_sub(LIST)
                    .map(|i| i as usize)
                    .filter(|&i| i < ACTIONS.len())
                else {
                    return Effect::None;
                };
                let action = ACTIONS[i].0;
                if Self::confirms(action) {
                    self.asking = Some(i);
                    return Effect::Redraw;
                }
                system::power(action);
                Effect::Close
            }
        }
    }

    fn key(&mut self, key: u16, _: &mut Cx) -> Option<Effect> {
        if key == VK_ESCAPE.0 && self.asking.is_some() {
            self.asking = None;
            return Some(Effect::Redraw);
        }
        None
    }
}
