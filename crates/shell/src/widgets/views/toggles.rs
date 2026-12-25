//! Quick toggles: Control Center's tiles in a **grid** (the column count that makes them
//! largest), a **bar** of round buttons, or a **list** of rows. They switch what Control
//! Center's do and show the state Windows reports; Display and Battery open their flyout, and so
//! does a tile with nothing to switch on this PC, or the Settings page where there is none.
use super::super::model::Model;
use super::super::switches::Switch;
use super::{Ctx, ITEM, TOGGLES};
use crate::flyouts::Kind;
use glaze_ui::icons::Icon;
use glaze_ui::{Accessory, Align, Lead, ListRow, Rect, Rgba, Role, TextRole, Tile};
use glaze_widgets::stats::{LinkKind, Network};

struct Toggle {
    id: u32,
    icon: Icon,
    title: &'static str,
    /// The title where that is cut off.
    short: &'static str,
    status: String,
    on: bool,
    /// Whether a click switches it; else it opens its flyout or page.
    switch: bool,
    /// False while Windows is still switching it.
    enabled: bool,
}

impl Toggle {
    fn role(&self) -> (Role, Option<bool>) {
        if self.switch { (Role::Switch, Some(self.on)) } else { (Role::Button, None) }
    }
}

/// The network a PC on a cable or Wi-Fi is on.
fn network(m: &Model) -> Option<&Network> {
    m.stats.as_ref()?.network.as_ref()
}

/// The switch behind tile `key`, and whether it is on. `None` where the tile opens something: on
/// a cable, with nothing to switch, or before the state is known.
pub fn switch(m: &Model, key: &str) -> Option<(Switch, bool)> {
    if key == "wifi" && network(m).is_some_and(|n| n.kind == LinkKind::Ethernet) {
        return None;
    }
    let switch = Switch::of(key)?;
    Some((switch, m.switches.as_ref()?.on(switch)?))
}

/// What a tile that doesn't switch opens.
pub fn flyout(key: &str) -> Option<Kind> {
    Some(match key {
        "wifi" => Kind::Wifi,
        "bluetooth" => Kind::Bluetooth,
        "sound" => Kind::Mixer,
        "display" => Kind::Quick,
        "battery" => Kind::Energy,
        _ => return None,
    })
}

fn toggles(c: &Ctx) -> Vec<Toggle> {
    TOGGLES
        .iter()
        .enumerate()
        .filter(|(_, (key, ..))| {
            // A PC without Bluetooth, any radio or a battery has no use for their tiles.
            let missing = match *key {
                "bluetooth" | "airplane" => c.m.switches.is_some() && switch(c.m, key).is_none(),
                "battery" => c.m.stats.as_ref().is_some_and(|s| s.battery.is_none()),
                _ => false,
            };
            c.m.flag(key, true) && !missing
        })
        .map(|(i, (key, title, _))| {
            let state = switch(c.m, key).map(|(_, on)| on);
            let on_off = || match state {
                Some(true) => "On".to_owned(),
                Some(false) => "Off".into(),
                None if c.m.switches.is_none() => "…".into(),
                None => "Settings".into(),
            };
            let (mut title, short) = match *key {
                "focus" => (*title, "Focus"),
                "airplane" => (*title, "Airplane"),
                _ => (*title, *title),
            };
            let (icon, status, on) = match *key {
                "wifi" => match (state, network(c.m)) {
                    (_, Some(n)) if n.kind == LinkKind::Ethernet => {
                        title = "Ethernet";
                        (Icon::Ethernet, "Connected".into(), true)
                    }
                    (Some(false), _) => (Icon::Wifi(3), "Off".into(), false),
                    (_, Some(n)) if n.kind == LinkKind::Wifi => (
                        Icon::Wifi((n.signal.unwrap_or(0) / 26).min(3)),
                        n.name.clone().unwrap_or_else(|| "Connected".into()),
                        true,
                    ),
                    (Some(true), _) => (Icon::Wifi(3), "Not connected".into(), true),
                    (None, Some(_)) => (Icon::Offline, "Not connected".into(), false),
                    (None, None) => (Icon::Wifi(3), on_off(), false),
                },
                "bluetooth" => (Icon::Bluetooth, on_off(), state == Some(true)),
                "focus" => (Icon::Moon, on_off(), state == Some(true)),
                "airplane" => (Icon::Airplane, on_off(), state == Some(true)),
                "nightlight" => (Icon::NightLight, on_off(), state == Some(true)),
                "sound" if state == Some(false) => (Icon::Mute, "Muted".into(), false),
                "sound" => (Icon::Volume(3), on_off(), state == Some(true)),
                "display" => (Icon::Brightness, "Brightness".into(), false),
                _ => match c.m.stats.as_ref().and_then(|s| s.battery) {
                    Some(b) => (
                        if b.charging { Icon::Charging } else { Icon::Battery(b.percent / 10) },
                        format!("{}%{}", b.percent, if b.charging { " · Charging" } else { "" }),
                        b.charging,
                    ),
                    None => (Icon::Plug, "Mains power".into(), false),
                },
            };
            let id = ITEM + i as u32;
            Toggle {
                id,
                icon,
                title,
                short: if title == "Ethernet" { title } else { short },
                status,
                on,
                switch: state.is_some(),
                enabled: c.m.switching != Some(id),
            }
        })
        .collect()
}

pub fn draw(c: &mut Ctx, r: Rect) {
    let items = toggles(c);
    if items.is_empty() {
        return c.empty(r, Some(Icon::Controls), "No toggles", Some("Choose some in Settings"));
    }
    match c.m.str("variant", "grid").as_str() {
        "row" => bar(c, r, &items),
        "list" => list(c, r, &items),
        _ => grid(c, r, &items),
    }
}

fn grid(c: &mut Ctx, r: Rect, items: &[Toggle]) {
    let gap = c.px(8.0);
    let n = items.len();
    // The column count that makes tiles largest (by their smaller side, wide tiles preferred).
    let (cols, _) = (1..=n)
        .map(|cols| {
            let rows = n.div_ceil(cols);
            let w = (r.width() - gap * (cols - 1) as f32) / cols as f32;
            let h = (r.height() - gap * (rows - 1) as f32) / rows as f32;
            let score = w.min(h * 2.6).min(c.px(200.0)) * h.min(w).min(c.px(90.0));
            (cols, score)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((1, 0.0));
    let rows = n.div_ceil(cols);
    let width = |cols: usize| ((r.width() - gap * (cols - 1) as f32) / cols as f32).floor();
    let h = ((r.height() - gap * (rows - 1) as f32) / rows as f32).floor();
    let wide = width(cols) >= c.px(132.0) && h >= c.px(46.0);
    // Every row is full: with five tiles, three over two wider ones.
    let mut rest = items;
    for row in 0..rows {
        let (tiles, after) = rest.split_at(rest.len().div_ceil(rows - row));
        rest = after;
        let w = width(tiles.len());
        for (i, t) in tiles.iter().enumerate() {
            tile(c, Rect::new(r.left + i as f32 * (w + gap), r.top + row as f32 * (h + gap), w, h), t, wide);
        }
    }
}

/// One tile: Control Center's wide tile when every tile has room for it, else a compact one (the
/// icon in its circle over the name), or the icon alone.
fn tile(c: &mut Ctx, rect: Rect, t: &Toggle, wide: bool) {
    let color = c.color();
    if wide {
        c.f.tile(
            &Tile {
                id: t.id,
                icon: t.icon,
                title: t.title,
                subtitle: &t.status,
                on: t.on,
                enabled: t.enabled,
                more: None,
            },
            rect,
        );
        return;
    }
    let radius = c.inner_radius().min(c.px(15.0)).min(rect.height() / 2.0);
    c.f.fill(rect, radius, color.card);
    button(c, t, rect, radius);
    let (fill, glyph, ink) = inks(c, t);
    let side = rect.width().min(rect.height());
    if rect.height() <= c.px(44.0) || rect.width() <= c.px(56.0) {
        // The icon in its circle, alone (with the name beside it when the tile is wide).
        let d = (side - c.px(10.0)).clamp(c.px(20.0), c.px(32.0));
        let room = rect.width() - d - c.px(16.0);
        let label = room >= c.px(44.0);
        let disc = if label {
            Rect::new(rect.left + c.px(6.0), rect.top + ((rect.height() - d) / 2.0).round(), d, d)
        } else {
            rect.place(d, d, Align::Center, Align::Center)
        };
        c.f.fill(disc, d / 2.0, fill);
        c.icon(disc, t.icon, (d / c.s() * 0.5).round(), glyph);
        if label {
            let text = Rect { left: disc.right + c.px(8.0), right: rect.right - c.px(6.0), ..rect };
            let name = title(c, t, text.width());
            c.text(text, name, TextRole::Subheadline, ink, Align::Start);
        }
        return;
    }
    let inner = rect.inset(glaze_ui::Insets::all((side * 0.13).clamp(c.px(8.0), c.px(14.0)).round()));
    let d = (side * 0.4).clamp(c.px(24.0), c.px(40.0)).round();
    let disc = Rect::new(inner.left, inner.top, d, d);
    c.f.fill(disc, d / 2.0, fill);
    c.icon(disc, t.icon, (d / c.s() * 0.5).round(), glyph);
    let (a, b) = (c.f.line(TextRole::Subheadline), c.f.line(TextRole::Caption));
    let status = inner.height() - d >= a + b;
    let y = inner.bottom - a - if status { b } else { 0.0 };
    let name = title(c, t, inner.width());
    c.text(Rect::new(inner.left, y, inner.width(), a), name, TextRole::Subheadline, ink, Align::Start);
    if status {
        c.text(Rect::new(inner.left, y + a, inner.width(), b), &t.status, TextRole::Caption, color.secondary, Align::Start);
    }
}

/// The fill of a tile's circle, the glyph on it, and the ink of its name.
fn inks(c: &Ctx, t: &Toggle) -> (Rgba, Rgba, Rgba) {
    let color = c.color();
    match (t.enabled, t.on) {
        (false, _) => (color.well, color.quaternary, color.quaternary),
        (true, true) => (color.accent, color.on_accent, color.label),
        (true, false) => (color.fill, color.label, color.label),
    }
}

fn button(c: &mut Ctx, t: &Toggle, rect: Rect, radius: f32) {
    let (role, checked) = t.role();
    c.f.wash(t.id, rect, radius, t.enabled);
    c.f.focus_ring(t.id, rect, radius);
    c.f.hit(t.id, rect, role, t.title, t.enabled, checked);
}

/// The title as `width` has room for it.
fn title(c: &mut Ctx, t: &Toggle, width: f32) -> &'static str {
    if c.measure(t.title, TextRole::Subheadline).0 <= width { t.title } else { t.short }
}

/// A capsule of round buttons.
fn bar(c: &mut Ctx, r: Rect, items: &[Toggle]) {
    let n = items.len() as f32;
    let d = (r.height().min(r.width() / n - c.px(4.0))).clamp(c.px(24.0), c.px(48.0)).floor();
    let step = (r.width() / n).min(d + c.px(12.0));
    let left = r.left + ((r.width() - step * n) / 2.0).round();
    for (i, t) in items.iter().enumerate() {
        let cell = Rect::new(left + i as f32 * step, r.top, step, r.height());
        let disc = cell.place(d, d, Align::Center, Align::Center);
        let (fill, glyph, _) = inks(c, t);
        c.f.fill(disc, d / 2.0, fill);
        button(c, t, disc, d / 2.0);
        c.icon(disc, t.icon, (d / c.s() * 0.5).round(), glyph);
    }
}

/// Rows: the icon in its circle, the name and the status.
fn list(c: &mut Ctx, r: Rect, items: &[Toggle]) {
    let row_h = c.f.row_height(&ListRow {
        id: 0,
        lead: Lead::None,
        title: "",
        subtitle: Some(""),
        accessory: Accessory::None,
        selected: false,
        enabled: true,
    });
    let height = items.len() as f32 * row_h;
    c.scroll(r, height, |c, top| {
        for (i, t) in items.iter().enumerate() {
            let row = ListRow {
                id: t.id,
                lead: Lead::Badge(t.icon, t.on),
                title: t.title,
                subtitle: Some(&t.status),
                accessory: if t.switch { Accessory::Switch(t.on) } else { Accessory::Chevron },
                selected: false,
                enabled: t.enabled,
            };
            c.f.row(&row, Rect::new(r.left, top + i as f32 * row_h, r.width(), row_h));
        }
    });
}
