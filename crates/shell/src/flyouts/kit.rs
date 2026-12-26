//! A flyout's display list being built, and the few blocks several flyouts share. Panels draw
//! with the UI kit (`glaze_ui::kit`, docs/ui.md "The kit") through [`Kit::frame`]; this keeps
//! where the next block goes, the room the screen leaves, and the input state the controller
//! passes in. Lengths are device pixels: design pixels times the surface's scale `s`.

use glaze_ui::icons::Icon;
use glaze_ui::interact::Interaction;
use glaze_ui::kit::Frame;
use glaze_ui::layout::{Align, Stack};
use glaze_ui::{DisplayList, HitId, Op, Rect, Rgba, Role, Text, TextRole, Theme};

use super::BACK;
use super::look::Look;

/// One flyout's display list, being built.
pub struct Kit<'a> {
    pub text: &'a mut Text,
    pub look: &'a Look,
    /// The kit's theme for this look (`Look::theme`).
    pub theme: Theme,
    /// Device pixels per design pixel.
    pub s: f32,
    pub list: DisplayList,
    /// The content's edges (inside the panel's padding).
    pub left: f32,
    pub right: f32,
    /// Where the next block goes.
    pub y: f32,
    /// How far down content may go (the screen's height): lists scroll inside what is left.
    pub limit: f32,
    pub hover: Option<HitId>,
    pub pressed: Option<HitId>,
    /// Keyboard focus, drawn as a ring.
    pub focus: Option<HitId>,
    pub motion: Option<&'a glaze_ui::interact::motion::InteractionMotion>,
    /// It is a page of another panel: its [`header`] has the way back.
    pub back: bool,
}

impl<'a> Kit<'a> {
    /// A kit for a panel `width` device pixels wide, its content starting under the padding.
    pub fn new(text: &'a mut Text, look: &'a Look, s: f32, width: f32) -> Self {
        let theme = look.theme();
        let pad = (theme.metrics.pad * s).round();
        Self {
            text,
            look,
            theme,
            s,
            list: DisplayList::default(),
            left: pad,
            right: width - pad,
            y: pad,
            limit: f32::MAX,
            hover: None,
            pressed: None,
            focus: None,
            motion: None,
            back: false,
        }
    }

    /// The panel's padding, device px.
    pub fn pad(&self) -> f32 {
        (self.theme.metrics.pad * self.s).round()
    }

    pub fn px(&self, v: f32) -> f32 {
        (v * self.s).round()
    }

    /// Draws with the kit (docs/ui.md "The kit"): `draw` gets a [`Frame`] in this flyout's theme
    /// and input state, and the room left (from `y` to `limit`, inside the padding). It returns
    /// the bottom of what it drew, where the next block goes.
    pub fn frame(&mut self, draw: impl FnOnce(&mut Frame, Rect) -> f32) {
        let input = Interaction {
            hover: self.hover,
            pressed: self.pressed,
            focus: self.focus,
            focus_visible: self.focus.is_some(),
        };
        let area = Rect::new(
            self.left,
            self.y,
            self.right - self.left,
            (self.limit - self.y).max(0.0),
        );
        let mut f = Frame::new(self.text, &self.theme, self.s, &input);
        if let Some(motion) = self.motion {
            f = f.with_motion(motion);
        }
        let bottom = draw(&mut f, area);
        self.list.ops.append(&mut f.list.ops);
        self.list.hits.append(&mut f.list.hits);
        self.y = bottom.round();
    }

    /// The panel's body, filling the whole window at the theme's surface radius (`radius`,
    /// device px): with glass only an invisible hit fill (the engine draws the glass and its one
    /// rim, `Frame::surface`'s contract); without, the theme's surface and, for Solid, its one
    /// hairline. Goes first, under everything else.
    pub fn body(list: &mut DisplayList, size: (f32, f32), radius: f32, theme: &Theme, glass: bool) {
        let rect = Rect::new(0.0, 0.0, size.0, size.1);
        let mut ops = vec![Op::Fill {
            rect,
            radius,
            color: if glass {
                Rgba::HIT
            } else {
                theme.color.surface
            },
        }];
        if let Some(border) = theme.border {
            ops.push(Op::Stroke {
                rect: rect.inflate(-0.5),
                radius: (radius - 0.5).max(0.0),
                width: 1.0,
                color: border,
            });
        }
        ops.append(&mut list.ops);
        list.ops = ops;
    }
}

/// How wide quick settings and its pages are, design px.
pub const PAGE: f32 = 360.0;

/// Standard panel header height, design px.
pub const HEADER_HEIGHT: f32 = 32.0;

/// Inner inset of a grouped-list card around its rows, design px. Matches the kit's
/// `Radii::concentric_row` offset so row hover washes are concentric with the card.
pub const CARD_INSET: f32 = 4.0;

/// A style-aware icon button for panel headers and card headers: circular in capsule styles
/// (Liquid, One UI) and rounded-rect in cornered styles (Fluent, Solid, Mono). `active` shows
/// an accent wash and accent glyph (e.g. Do Not Disturb on, muted state).
pub fn header_button(
    f: &mut Frame,
    id: HitId,
    rect: Rect,
    icon: Icon,
    size: f32,
    label: &str,
    active: bool,
    enabled: bool,
) {
    let d = f.px(size);
    let r = rect.place(d, d, Align::Center, Align::Center);
    let radius = f.control_radius(d);
    let c = f.theme.color;
    f.fill(
        r,
        radius,
        if active && enabled {
            c.accent_wash
        } else {
            Rgba::TRANSPARENT
        },
    );
    f.wash(id, r, radius, enabled);
    let glyph = (size * 0.54).round().clamp(13.0, 17.0);
    let ink = if !enabled {
        c.quaternary
    } else if active {
        c.accent
    } else {
        c.label
    };
    f.icon(r, icon, glyph, ink);
    f.focus_ring(id, r, radius);
    f.hit(
        id,
        r,
        Role::Button,
        label,
        enabled,
        active.then_some(true),
    );
}

/// Shared panel header: a `Title2` label at the left, after the way back to the panel it is a page
/// of (`back`, [`Kit::back`]), and right-aligned action buttons `(id, icon, accessible label,
/// active)`. The room between title and buttons.
pub fn header(
    f: &mut Frame,
    column: &mut Stack,
    title: &str,
    back: bool,
    actions: &[(HitId, Icon, &str, bool)],
) -> Rect {
    let mut rest = column.next(f.px(HEADER_HEIGHT));
    if back {
        let (button, left) = rest.take_left(f.px(28.0), f.px(6.0));
        header_button(f, BACK, button, Icon::ChevronLeft, 28.0, "Back", false, true);
        rest = left;
    }
    for &(id, icon, label, active) in actions.iter().rev() {
        let (button, left) = rest.take_right(f.px(30.0), f.px(4.0));
        header_button(f, id, button, icon, 28.0, label, active, true);
        rest = left;
    }
    f.text_in(rest, title, TextRole::Title2, f.theme.color.label, Align::Start);
    let style = f.font(TextRole::Title2);
    let (width, _) = f.text.measure(title, &style);
    Rect { left: (rest.left + width).min(rest.right), ..rest }
}

/// A [`level`]'s thickness, design px.
pub const LEVEL: f32 = 38.0;

/// "40%", or "Muted".
pub fn percentage(level: f32, muted: bool) -> String {
    if muted { "Muted".into() } else { format!("{}%", (level * 100.0).round() as u32) }
}

/// Control Center's slider: a bar as thick as `rect`, its icon on the fill and what it stands at
/// (`says`) at the right (`slider`: id, value 0..=1, accessible name, icon). With `title`, its
/// name stands beside the icon. With `button`, a press on the icon is that button's (id,
/// accessible label).
pub fn level(
    f: &mut Frame,
    rect: Rect,
    slider: (HitId, f32, &str, Icon),
    title: Option<&str>,
    says: &str,
    button: Option<(HitId, &str)>,
) {
    let (id, value, name, icon) = slider;
    let value = value.clamp(0.0, 1.0);
    let c = f.theme.color;
    let cap = rect.height();
    let radius = f.control_radius(cap);
    f.fill(rect, radius, c.card);
    // As the kit's own slider: white on dark glass, the accent where white would vanish.
    let (fill, ink) = match (f.theme.monochrome, f.theme.dark()) {
        (true, _) => (c.label, c.surface.with_alpha(1.0)),
        (_, true) => (c.knob, Rgba::new(0.0, 0.0, 0.0, 0.62)),
        (_, false) => (c.accent, c.on_accent),
    };
    let filled = Rect { right: rect.left + cap + (rect.width() - cap) * value, ..rect };
    f.fill(filled, radius, fill);
    let style = f.font(TextRole::Footnote);
    let inner = Rect { left: rect.left + cap, right: rect.right - f.px(12.0), ..rect };
    let (width, height) = f.text.measure(says, &style);
    let mut texts = vec![(inner.place(width, height, Align::End, Align::Center), says.into())];
    if let Some(title) = title {
        let title = f.text.fit(title, &style, (inner.width() - width - f.px(10.0)).max(0.0));
        let (width, height) = f.text.measure(&title, &style);
        texts.push((inner.place(width, height, Align::Start, Align::Center), title));
    }
    // Where the fill's edge runs through a text, each side keeps its own ink.
    for (part, color) in [(filled, ink), (Rect { left: filled.right, ..rect }, c.secondary)] {
        for (at, text) in texts.iter().filter(|(at, _)| part.intersects(at)) {
            let text = Op::Text { rect: *at, text: text.clone(), style: style.clone(), color };
            f.push(Op::Clipped { rect: part, ops: vec![text].into() });
        }
    }
    f.wash(id, rect, radius, true);
    let glyph = Rect { right: rect.left + cap, ..rect };
    f.icon(glyph, icon, 17.0, ink);
    f.focus_ring(id, rect, radius);
    f.hit(id, rect, Role::Slider, &format!("{name} {}%", (value * 100.0).round()), true, None);
    if let Some((id, label)) = button {
        f.wash(id, glyph, radius, true);
        f.focus_ring(id, glyph, radius);
        f.hit(id, glyph, Role::Button, label, true, None);
    }
}

/// A grouped list container drawn as a concentric card with `CARD_INSET` around its rows.
pub fn list_card(
    f: &mut Frame,
    column: &mut Stack,
    content_height: f32,
    draw: impl FnOnce(&mut Frame, Rect),
) {
    let inset = f.px(CARD_INSET);
    let card = column.next(content_height + 2.0 * inset);
    f.fill(card, f.px(f.theme.radius.card), f.theme.color.card);
    draw(f, card.inflate(-inset));
}

/// A hairline divider between rows inside a grouped card, inset to align with row text/icons.
pub fn row_separator(f: &mut Frame, rect: Rect, y: f32) {
    let inset = f.px(10.0);
    f.separator(rect.left + inset, rect.right - inset, y);
}

/// A line or a few of small text under what it is about: what went wrong, or how something works.
pub fn note(f: &mut Frame, column: &mut Stack, text: &str, color: Rgba) {
    let width = column.rect.width();
    let lines = f.line_count(text, TextRole::Footnote, width, 3);
    let at = column.next(lines as f32 * f.line(TextRole::Footnote));
    f.paragraph(at.left, at.top, width, text, TextRole::Footnote, color, 3);
}

/// [`note`]'s height with the `gap` before it, for what has to leave room for it.
pub fn note_height(f: &mut Frame, column: &Stack, text: &str, gap: f32) -> f32 {
    f.line_count(text, TextRole::Footnote, column.rect.width(), 3) as f32 * f.line(TextRole::Footnote) + gap
}

/// A flyout's last row, from `column`: a separator, then `label` with a chevron (it opens
/// Settings or another flyout).
pub fn footer(f: &mut Frame, column: &mut Stack, id: HitId, label: &str) {
    let line = column.next(f.px(9.0));
    f.separator(line.left, line.right, line.top + f.px(4.0));
    link(f, column, id, label);
}

/// A row from `column` with `label` and a chevron: a link to Settings or another flyout.
pub fn link(f: &mut Frame, column: &mut Stack, id: HitId, label: &str) {
    let row = glaze_ui::ListRow {
        id,
        lead: glaze_ui::Lead::None,
        title: label,
        subtitle: None,
        accessory: glaze_ui::Accessory::Chevron,
        selected: false,
        enabled: true,
    };
    let h = f.row_height(&row);
    f.row(&row, column.next(h));
}

/// The volume glyph for `level` (0..=1), or muted.
pub fn volume_icon(level: f32, muted: bool) -> Icon {
    if muted || level == 0.0 {
        Icon::Mute
    } else {
        Icon::Volume(((level * 3.0).ceil() as u8).min(3))
    }
}

/// Chooses headphones or speaker icon from an audio output device's friendly name.
pub fn device_icon(name: &str) -> Icon {
    let lower = name.to_ascii_lowercase();
    if lower.contains("headphone")
        || lower.contains("headset")
        || lower.contains("airpod")
        || lower.contains("earbud")
        || lower.contains("buds")
        || lower.contains("earphone")
        || lower.contains("hands-free")
    {
        Icon::Headphones
    } else {
        Icon::Speaker
    }
}
