//! Tray overflow: the notification-area icons the bar doesn't show, in a tidy grid directly on
//! the flyout surface (no inner card), with a compact title header that shows the hovered or
//! focused icon's name and a quiet pin toggle for choosing which icons stay on the bar. Typing finds
//! an icon by its name or its program's, on the bar or not; Enter clicks the first one found.
//! Clicks go to each icon's app exactly as from the bar (the tray host's versioned callbacks,
//! with the icon's screen rectangle as the anchor), so its own menus and windows open.

use std::sync::Arc;

use glaze_bars::tray::OVERFLOW;
use glaze_bars::tray_data::{TrayItem, is_pinned};
use glaze_ui::icons::Icon;
use glaze_ui::layout::{self, Align, Stack};
use glaze_ui::{Button, HitId, Image, Op, Rect, Role, TextRole};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

use super::filter::TypeFilter;
use super::kit::{Kit, header_button};
use super::{Cx, Effect, LIST, Panel};

const COLUMNS: usize = 4;
/// A cell, design px.
const CELL: f32 = 44.0;
const CELL_GAP: f32 = 4.0;
/// Header pin-mode toggle button hit id (below `LIST`).
const PIN_MODE: HitId = 1;
const CLEAR_FILTER: HitId = 2;

pub struct Overflow {
    items: Vec<TrayItem>,
    icons: Vec<Option<Arc<Image>>>,
    /// Per-item pinned state, aligned with `items` (non-false entries appear in pin mode).
    pinned: Vec<bool>,
    /// Whether any non-overflow tray icon exists (so pin mode can unpin even when all are pinned).
    has_any: bool,
    /// When true, the grid shows all tray icons and clicking toggles `tray.pinned`.
    pinning: bool,
    filter: TypeFilter,
}

impl Overflow {
    pub fn new(cx: &mut Cx) -> Self {
        let mut overflow = Self {
            items: Vec::new(),
            icons: Vec::new(),
            pinned: Vec::new(),
            has_any: false,
            pinning: false,
            filter: TypeFilter::default(),
        };
        overflow.refresh(cx);
        overflow
    }

    /// The overflowing icons: unpinned ones, without the chevron itself.
    pub fn of(tray: &[TrayItem], pinned: &[String]) -> Vec<TrayItem> {
        tray.iter()
            .filter(|i| i.id != OVERFLOW && !is_pinned(i, pinned))
            .cloned()
            .collect()
    }

    /// All non-overflow icons (pinned and hidden), shown while choosing which icons stay on the bar,
    /// for a search, and where none is hidden.
    fn all(tray: &[TrayItem]) -> Vec<TrayItem> {
        tray.iter()
            .filter(|i| i.id != OVERFLOW)
            .cloned()
            .collect()
    }

    #[cfg(test)]
    pub fn with(items: Vec<TrayItem>) -> Self {
        let len = items.len();
        Self {
            icons: vec![None; len],
            pinned: vec![false; len],
            has_any: len > 0,
            pinning: false,
            filter: TypeFilter::default(),
            items,
        }
    }

    fn sync(&mut self, cx: &mut Cx) -> bool {
        let tray = cx.bars.tray();
        let pin_list = cx.bars.config().tray.pinned.clone();
        let has_any = tray.iter().any(|i| i.id != OVERFLOW);
        let hidden = Self::of(tray, &pin_list);
        let mut items = if self.pinning || self.filter.active() || hidden.is_empty() {
            Self::all(tray)
        } else {
            hidden
        };
        let named = |i: &TrayItem, how: fn(&TypeFilter, &str) -> bool| {
            how(&self.filter, &i.name) || i.exe_name().is_some_and(|exe| how(&self.filter, exe))
        };
        items.retain(|i| named(i, TypeFilter::matches));
        if self.filter.active() {
            items.sort_by_key(|i| !named(i, TypeFilter::begins));
        }
        let pinned: Vec<bool> = items.iter().map(|i| is_pinned(i, &pin_list)).collect();
        if items == self.items && pinned == self.pinned && has_any == self.has_any {
            return false;
        }
        self.icons = items.iter().map(|i| cx.image(i.icon.as_deref())).collect();
        self.items = items;
        self.pinned = pinned;
        self.has_any = has_any;
        true
    }

    fn click(&mut self, id: HitId, button: Button, cx: &mut Cx) -> Effect {
        let Some(item) = id
            .checked_sub(LIST)
            .and_then(|i| self.items.get(i as usize))
            .cloned()
        else {
            return Effect::None;
        };
        if self.pinning || (button == Button::Left && crate::bars::shift_held()) {
            if button == Button::Left {
                cx.bars.toggle_tray_pin(&item);
                self.sync(cx);
                return Effect::Redraw;
            }
            return Effect::None;
        }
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
        // Four cells + gaps + Liquid panel pad (12 px each side) directly on the flyout surface.
        COLUMNS as f32 * CELL + (COLUMNS - 1) as f32 * CELL_GAP + 2.0 * 12.0
    }

    fn view(&self, kit: &mut Kit) {
        let first = self.first().filter(|_| kit.focus.is_none());
        let active_name = kit
            .hover
            .or(kit.focus)
            .or(first)
            .and_then(|id| id.checked_sub(LIST))
            .and_then(|i| self.items.get(i as usize))
            .map(|item| item.name.as_str());
        kit.frame(|f, area| {
            let c = f.theme.color;
            let mut column = Stack::column(area, f.px(6.0));
            // Compact title row directly on the flyout: hovered/focused icon's name at left,
            // quiet pin toggle at right.
            let title_row = column.next(f.px(24.0));
            let title_rect = if self.has_any {
                let (pin_rect, left) = title_row.take_right(f.px(24.0), f.px(4.0));
                let pin_label = if self.pinning {
                    "Done pinning icons"
                } else {
                    "Keep icons on bar"
                };
                header_button(f, PIN_MODE, pin_rect, Icon::Pin, 24.0, pin_label, self.pinning, true);
                left
            } else {
                title_row
            };
            let (label, color) = match active_name {
                Some(name) if !name.is_empty() => (name, c.label),
                _ if self.pinning => ("Keep on bar", c.accent),
                _ => ("Hidden icons", c.secondary),
            };
            f.text_in(title_rect, label, TextRole::Subheadline, color, Align::Start);
            self.filter.view(f, &mut column, CLEAR_FILTER);
            if self.items.is_empty() {
                let empty_text = if self.has_any { "No such icon" } else { "No icons" };
                let h = f.empty(column.rest(), Some(Icon::Apps), empty_text, None);
                column.next(h);
                return area.top + column.used();
            }
            let cell = f.px(CELL);
            let gap = f.px(CELL_GAP);
            let bitmap_size = f.px(20.0);
            let radius = if f.theme.radius.small > 0.0 {
                f.px(f.theme.radius.small + 2.0)
            } else {
                0.0
            };
            let rows = self.items.len().div_ceil(COLUMNS);
            let grid_h = rows as f32 * cell + rows.saturating_sub(1) as f32 * gap;
            let grid_rect = column.next(grid_h);
            let dot = f.px(4.0);
            let dot_inset = f.px(5.0);
            for (i, item) in self.items.iter().enumerate() {
                let rect = layout::grid(grid_rect, COLUMNS, gap, cell, i);
                let id = LIST + i as HitId;
                let is_item_pinned = self.pinning && self.pinned.get(i).copied().unwrap_or(false);
                if is_item_pinned {
                    f.fill(rect, radius, c.accent_wash);
                } else if first == Some(id) {
                    f.fill(rect, radius, c.fill);
                }
                f.wash(id, rect, radius, true);
                let bitmap = self.icons.get(i).cloned().flatten();
                if let Some(themed) = crate::bars::tray_icons::resolve(item, bitmap.as_deref()) {
                    let tint = crate::bars::tray_icons::color(themed.state, f.theme, c.label);
                    f.icon(rect, themed.icon, 18.0, tint);
                } else if let Some(image) = bitmap {
                    f.push(Op::Image {
                        rect: rect.place(bitmap_size, bitmap_size, Align::Center, Align::Center),
                        image,
                        opacity: 1.0,
                        source: None,
                    });
                } else {
                    f.icon(rect, Icon::Apps, 16.0, c.secondary);
                }
                if is_item_pinned {
                    let mark = Rect::new(
                        rect.right - dot - dot_inset,
                        rect.top + dot_inset,
                        dot,
                        dot,
                    );
                    f.fill(mark, dot / 2.0, c.accent);
                }
                f.focus_ring(id, rect, radius);
                let hit_label = if self.pinning {
                    if is_item_pinned {
                        format!("{}: pinned to bar", item.name)
                    } else {
                        format!("{}: hidden", item.name)
                    }
                } else {
                    item.name.clone()
                };
                f.hit(
                    id,
                    rect,
                    Role::Button,
                    &hit_label,
                    true,
                    self.pinning.then_some(is_item_pinned),
                );
            }
            area.top + column.used()
        });
    }

    fn activate(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if id == PIN_MODE {
            self.pinning = !self.pinning;
            self.sync(cx);
            return Effect::Redraw;
        }
        if id == CLEAR_FILTER {
            self.filter.clear();
            self.sync(cx);
            return Effect::Redraw;
        }
        self.click(id, Button::Left, cx)
    }

    /// The app's own menu opens over the overflow, which stays open behind it (as Windows'
    /// does). The controller arms its menu watch before forwarding this callback.
    fn context(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if id == PIN_MODE || self.pinning {
            return Effect::None;
        }
        self.click(id, Button::Right, cx)
    }

    fn context_owner(&self, id: HitId) -> Option<u32> {
        if id == PIN_MODE || self.pinning {
            return None;
        }
        let item = self.items.get(id.checked_sub(LIST)? as usize)?;
        glaze_bars::tray_host::icon_owner(&item.id)
    }

    fn middle(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if id == PIN_MODE || self.pinning {
            return Effect::None;
        }
        self.click(id, Button::Middle, cx)
    }

    fn double(&mut self, id: HitId, cx: &mut Cx) -> Effect {
        if id == PIN_MODE || self.pinning {
            return Effect::None;
        }
        if let Some(item) = id
            .checked_sub(LIST)
            .and_then(|i| self.items.get(i as usize))
        {
            cx.bars
                .double_click_tray(&item.id, (cx.hit.left as i32, cx.hit.top as i32));
        }
        Effect::None
    }

    fn first(&self) -> Option<HitId> {
        (self.filter.active() && !self.items.is_empty()).then_some(LIST)
    }

    fn key(&mut self, key: u16, cx: &mut Cx) -> Option<Effect> {
        if self.filter.on_key(key) {
            self.sync(cx);
            return Some(Effect::Redraw);
        }
        if key == VK_ESCAPE.0 && self.pinning {
            self.pinning = false;
            self.sync(cx);
            return Some(Effect::Redraw);
        }
        None
    }

    fn refresh(&mut self, cx: &mut Cx) -> bool {
        self.sync(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flyouts::build;
    use crate::flyouts::look::Look;
    use glaze_ui::{Ui, render};

    fn solid_badge(base: [u8; 3], badge: Option<[u8; 3]>) -> Arc<Image> {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 2..14 {
            for x in 2..14 {
                let rgb = if let Some(b) = badge
                    && x >= 9
                    && y >= 9
                {
                    b
                } else {
                    base
                };
                let i = (y * 16 + x) * 4;
                pixels[i] = rgb[2];
                pixels[i + 1] = rgb[1];
                pixels[i + 2] = rgb[0];
                pixels[i + 3] = 255;
            }
        }
        Arc::new(Image {
            width: 16,
            height: 16,
            pixels,
        })
    }

    #[test]
    fn overflow_draws_single_surface_with_themed_system_icons_and_hover_label() {
        let mut ui = Ui::new().unwrap();
        let look = Look::default();
        let theme = look.theme();
        let panel = Overflow {
            items: vec![
                TrayItem {
                    id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
                    name: "Bluetooth Devices".into(),
                    guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
                    ..Default::default()
                },
                TrayItem {
                    id: "gba82e2dcf40547adb032cf0faa0e3933".into(),
                    name: "Windows Security".into(),
                    guid: Some(0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933),
                    ..Default::default()
                },
                TrayItem {
                    id: "g7820ae7823e3422982c1e41cb67d5b9c".into(),
                    name: "Safely Remove Hardware".into(),
                    guid: Some(0x7820_ae78_23e3_4229_82c1_e41c_b67d_5b9c),
                    ..Default::default()
                },
                TrayItem {
                    id: "10:1".into(),
                    name: "OneDrive".into(),
                    exe: Some(r"C:\Program Files\Microsoft OneDrive\OneDrive.exe".into()),
                    ..Default::default()
                },
                TrayItem {
                    id: "99:1".into(),
                    name: "Custom App".into(),
                    exe: Some(r"C:\Apps\Custom\custom.exe".into()),
                    ..Default::default()
                },
            ],
            icons: vec![
                Some(solid_badge([0, 120, 255], None)),
                Some(solid_badge([40, 140, 240], Some([255, 185, 0]))),
                Some(solid_badge([120, 120, 120], None)),
                Some(solid_badge([0, 120, 212], None)),
                Some(solid_badge([130, 80, 230], None)),
            ],
            pinned: vec![false; 5],
            has_any: true,
            pinning: false,
            filter: TypeFilter::default(),
        };
        let (list, _) = build(&panel, &mut ui.text, &look, 1.0, 600.0, (Some(LIST), None, None), false);
        // Must NOT draw a nested card inside the flyout surface.
        assert!(
            !list
                .ops
                .iter()
                .any(|op| matches!(op, Op::Fill { color, .. } if *color == theme.color.card)),
            "tray overflow must be a single surface with no inner card fill"
        );
        // Hovering cell 0 shows "Bluetooth Devices" in primary label ink.
        assert!(
            list.ops
                .iter()
                .any(|op| matches!(op, Op::Text { text, color, .. } if text.as_ref() == "Bluetooth Devices" && *color == theme.color.label)),
            "hovered icon name must appear in the header"
        );
        // System icons draw as monochrome/state-tinted kit Op::Icons; only the unknown app draws Op::Image.
        assert!(list.ops.iter().any(|op| matches!(
            op,
            Op::Icon { icon: Icon::Bluetooth, color, .. } if *color == theme.color.label
        )));
        assert!(list.ops.iter().any(|op| matches!(
            op,
            Op::Icon { icon: Icon::Path(p), color, .. }
                if p.name == "glaze-tray-shield-alert" && *color == theme.color.warning
        )));
        assert!(list.ops.iter().any(|op| matches!(
            op,
            Op::Icon { icon: Icon::Cloud, color, .. } if *color == theme.color.label
        )));
        let images = list
            .ops
            .iter()
            .filter(|op| matches!(op, Op::Image { .. }))
            .count();
        assert_eq!(images, 1, "only the unidentified third-party app should render as Op::Image");
        // Pin toggle button is present.
        assert!(list.hits.iter().any(|h| h.id == PIN_MODE));
    }

    #[test]
    fn pin_mode_highlights_pinned_icons_and_suppresses_app_context_owner() {
        let mut ui = Ui::new().unwrap();
        let look = Look::default();
        let theme = look.theme();
        let panel = Overflow {
            items: vec![
                TrayItem {
                    id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
                    name: "Bluetooth Devices".into(),
                    guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
                    ..Default::default()
                },
                TrayItem {
                    id: "10:1".into(),
                    name: "OneDrive".into(),
                    exe: Some(r"C:\Program Files\Microsoft OneDrive\OneDrive.exe".into()),
                    ..Default::default()
                },
            ],
            icons: vec![None, None],
            pinned: vec![true, false],
            has_any: true,
            pinning: true,
            filter: TypeFilter::default(),
        };
        assert_eq!(panel.context_owner(LIST), None);
        let (list, _) = build(&panel, &mut ui.text, &look, 1.0, 600.0, (None, None, None), false);
        assert!(list.ops.iter().any(|op| matches!(
            op,
            Op::Text { text, color, .. } if text.as_ref() == "Keep on bar" && *color == theme.color.accent
        )));
        assert!(
            list.ops
                .iter()
                .any(|op| matches!(op, Op::Fill { color, .. } if *color == theme.color.accent)),
            "pinned icon in pin mode should show an accent indicator dot"
        );
    }

    #[test]
    fn enter_takes_the_first_icon_found() {
        let mut ui = Ui::new().unwrap();
        let look = Look::default();
        let mut panel = Overflow::with(vec![
            TrayItem { id: "10:1".into(), name: "Everything is up to date".into(), ..Default::default() },
            TrayItem { id: "11:1".into(), name: "Muted".into(), ..Default::default() },
        ]);
        assert_eq!(panel.first(), None, "nothing typed yet");
        assert!(panel.filter.on_key_plain(b'E' as u16));
        assert_eq!(panel.first(), Some(LIST));
        let (list, _) = build(&panel, &mut ui.text, &look, 1.0, 600.0, (None, None, None), false);
        assert!(list.ops.iter().any(|op| matches!(op, Op::Text { text, .. } if text.as_ref() == "Everything is up to date")));
        panel.items.clear();
        assert_eq!(panel.first(), None);
    }

    /// Writes themed single-surface tray overflow renders (normal + pin mode) when
    /// `GLAZE_TRAY_SHOTS=<dir>` is set.
    #[test]
    #[ignore = "writes images: GLAZE_TRAY_SHOTS=<dir>"]
    fn themed_tray_overflow_renders() {
        let Ok(dir) = std::env::var("GLAZE_TRAY_SHOTS") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut ui = Ui::new().unwrap();
        let look = Look::default();
        let items = vec![
            TrayItem {
                id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
                name: "Bluetooth Devices".into(),
                guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
                ..Default::default()
            },
            TrayItem {
                id: "gba82e2dcf40547adb032cf0faa0e3933".into(),
                name: "Windows Security".into(),
                guid: Some(0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933),
                ..Default::default()
            },
            TrayItem {
                id: "g7820ae7823e3422982c1e41cb67d5b9c".into(),
                name: "Safely Remove Hardware".into(),
                guid: Some(0x7820_ae78_23e3_4229_82c1_e41c_b67d_5b9c),
                ..Default::default()
            },
            TrayItem {
                id: "10:1".into(),
                name: "OneDrive".into(),
                exe: Some(r"C:\Program Files\Microsoft OneDrive\OneDrive.exe".into()),
                ..Default::default()
            },
            TrayItem {
                id: "11:1".into(),
                name: "Location in use".into(),
                exe: Some(r"C:\Windows\System32\LocationNotificationWindows.exe".into()),
                ..Default::default()
            },
            TrayItem {
                id: "99:1".into(),
                name: "Custom App".into(),
                exe: Some(r"C:\Apps\Custom\custom.exe".into()),
                ..Default::default()
            },
        ];
        let icons = vec![
            Some(solid_badge([0, 120, 255], None)),
            Some(solid_badge([40, 140, 240], Some([255, 185, 0]))),
            Some(solid_badge([120, 120, 120], None)),
            Some(solid_badge([0, 120, 212], None)),
            Some(solid_badge([100, 100, 100], None)),
            Some(solid_badge([120, 88, 224], None)),
        ];
        for (name, pinning, hover) in [
            ("tray-themed-normal.png", false, Some(LIST + 1)),
            ("tray-themed-pinning.png", true, None),
        ] {
            let panel = Overflow {
                items: items.clone(),
                icons: icons.clone(),
                pinned: vec![true, false, false, false, false, false],
                has_any: true,
                pinning,
                filter: TypeFilter::default(),
            };
            let (list, size) = build(&panel, &mut ui.text, &look, 1.0, 600.0, (hover, None, None), false);
            let image = render(&mut ui, &list, size.0, size.1).unwrap();
            glaze_ui::golden::write(&image, &dir.join(name)).unwrap();
        }
    }
}
