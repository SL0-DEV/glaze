//! Studio's one-time T3 prompt. Only the masked presentation reaches the display list.
//! Keep the code out of generic text fields, actions, history and accessibility values.
use super::{Machine, action};
use crate::actions::Action;
use crate::app::{App, Overlay};
use crate::docs::DocId;
use crate::panel::tokens::{radius, status_err};
use crate::theme::glyph;
use crate::ui::B;
use glaze_ui::controls::{Align, Behavior, ButtonKind, Font, key};
use glaze_ui::{Rect, Role};
use serde_json::Value;
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

const ENTER: Duration = Duration::from_millis(160);

pub struct Dialog {
    peer: Machine,
    input: Zeroizing<String>,
    selected: bool,
    error: Option<String>,
    entering: Option<Instant>,
}

impl Dialog {
    pub fn submit(&mut self) -> Option<(Machine, Zeroizing<String>)> {
        if self.input.is_empty() {
            return None;
        }
        self.selected = false;
        self.error = None;
        Some((self.peer.clone(), std::mem::take(&mut self.input)))
    }
}

pub fn open(app: &mut App, peer: Machine) {
    app.blur_field();
    let animate = !app.fixture
        && app.get(DocId::Bars, "/animation/reduceMotion").and_then(Value::as_str)
            != Some("always");
    app.plugins.dialog = Some(Dialog {
        peer,
        input: Zeroizing::default(),
        selected: false,
        error: None,
        entering: animate.then(Instant::now),
    });
    app.overlay = Some(Overlay::T3Pair);
    app.input.focus = Some(key("pair-code"));
    app.input.hover = None;
    app.dirty = true;
}

pub fn deadline(app: &App) -> Option<Instant> {
    let start = app.plugins.dialog.as_ref()?.entering?;
    Some((Instant::now() + Duration::from_millis(16)).min(start + ENTER))
}

pub fn tick(app: &mut App) {
    if let Some(dialog) = &mut app.plugins.dialog
        && let Some(start) = dialog.entering
    {
        if start.elapsed() >= ENTER {
            dialog.entering = None;
        }
        app.dirty = true;
    }
}

pub fn failed(app: &mut App, message: String) {
    if let Some(dialog) = &mut app.plugins.dialog {
        dialog.error = Some(message);
        app.input.focus = Some(key("pair-code"));
        app.dirty = true;
    } else {
        app.alert(message);
    }
}

pub fn paste(app: &mut App) {
    if app.plugins.pairing.is_some() {
        return;
    }
    let Some(dialog) = &mut app.plugins.dialog else { return };
    let text = Zeroizing::new(crate::editing::integrations::clipboard_text().unwrap_or_default());
    let text = text.trim();
    dialog.input.zeroize();
    dialog.selected = false;
    dialog.error = if text.is_empty() || text.len() > 8192 {
        Some("Copy a pairing code or link in T3 Code, then paste it here.".into())
    } else {
        dialog.input.push_str(text);
        None
    };
    app.input.focus = Some(key("pair-code"));
    app.dirty = true;
}

pub fn key_down(app: &mut App, vk: u16, ctrl: bool, shift: bool) {
    if app.plugins.pairing.is_some() {
        return;
    }
    if (ctrl && vk == 0x56) || (shift && vk == 0x2D) {
        return paste(app);
    }
    if app.input.focus != Some(key("pair-code")) {
        return;
    }
    let Some(d) = &mut app.plugins.dialog else { return };
    match vk {
        0x41 if ctrl => d.selected = !d.input.is_empty(),
        0x08 | 0x2E => {
            if ctrl || d.selected || vk == 0x2E {
                d.input.zeroize();
            } else {
                d.input.pop();
            }
            d.selected = false;
            d.error = None;
        }
        _ => {}
    }
}

// WM_CHAR carries keyboard-layout-aware input. T3 codes and encoded links use ASCII.
pub fn character(app: &mut App, ch: usize) {
    if app.input.focus != Some(key("pair-code"))
        || app.plugins.pairing.is_some()
        || !(33..=126).contains(&ch)
    {
        return;
    }
    let Some(d) = &mut app.plugins.dialog else { return };
    if d.selected {
        d.input.zeroize();
        d.selected = false;
    }
    if d.input.len() < 8192 {
        d.input.push(ch as u8 as char);
    }
    d.error = None;
    app.dirty = true;
}

pub fn draw(app: &App, b: &mut B) {
    let Some(d) = &app.plugins.dialog else { return };
    // The page remains painted underneath, but only the dialog can receive input.
    b.targets.clear();
    b.scrolls.clear();
    b.list.hits.clear();
    b.list.focus = None;
    b.semantics.clear();
    let busy = app.plugins.pairing.is_some();
    let px = |v| app.px(v);
    let p = *b.p;
    let full = Rect::new(0., 0., app.size.0 as f32, app.size.1 as f32);
    let width = px(456.).min(full.width() - px(20.));
    let pad = if width < px(390.) { px(16.) } else { px(24.) };
    let w = width - 2. * pad;
    let title = b.font(Font::Title2);
    let heading = b.font(Font::Heading);
    let body = b.font(Font::Body);
    let small = b.font(Font::Caption);
    let guide = "In T3 Code, open Settings → Sharing & access. Select this machine and copy a new pairing code or link.";
    let access = "Glaze can read threads, usage and limits.";
    let note = d.error.as_deref().unwrap_or(access);
    let line = px(20.).max(body.size + px(4.));
    let machine_w = w - px(52.);
    let label_h = b.text.lines(&d.peer.label, &heading, machine_w, usize::MAX).len() as f32 * line;
    let address_h = b.text.lines(&d.peer.url, &small, machine_w, usize::MAX).len() as f32 * line;
    let guide_y = px(76.) + label_h + address_h;
    let guide_h = b.text.lines(guide, &body, w, usize::MAX).len() as f32 * line;
    let note_h = b.text.lines(note, &small, w, usize::MAX).len() as f32 * line;
    let height = px(146.) + guide_y + guide_h + note_h;
    let t = d.entering.map_or(1., |at| {
        1. - (1. - (at.elapsed().as_secs_f32() / ENTER.as_secs_f32()).min(1.)).powi(3)
    });
    b.fill(full, 0., p.scrim.with_alpha(p.scrim.a * t));
    b.hit(key("pair-scrim"), full, Role::Pane, "", Action::Dismiss, Behavior::Click);
    let rect = Rect::new(
        ((full.width() - width) * 0.5).round(),
        ((full.height() - height) * 0.5 + px(12.) * (1. - t)).round(),
        width,
        height,
    );
    b.elevated(rect, px(radius::CARD));
    b.stroke(rect, px(radius::CARD), px(1.), p.edge);
    b.hit(key("pair-body"), rect, Role::Dialog, "Pair with T3 Code", Action::None, Behavior::Click);
    let x = rect.left + pad;
    let y = rect.top;
    let right = x + w;
    b.text_in(
        Rect::new(x, y + px(16.), w - px(36.), px(28.)),
        "Pair with T3 Code",
        &title,
        p.ink1,
        Align::Start,
    );
    b.icon_button(
        key("pair-close"),
        Rect::new(right - px(28.), y + px(16.), px(28.), px(28.)),
        glyph::CLOSE,
        "Close",
        false,
        true,
        Action::Dismiss,
    );

    let tag = "Read only";
    let tag_w = b.measure(tag, &small).0 + px(18.);
    let tag_x = x + b.measure("Pair with T3 Code", &title).0 + px(12.);
    if tag_x + tag_w < right - px(32.) {
        let badge = Rect::new(tag_x, y + px(19.), tag_w, px(22.));
        b.fill(badge, px(radius::CONTROL), p.fill);
        b.text_in(badge, tag, &small, p.ink2, Align::Center);
    }
    let icon = Rect::new(x, y + px(60.), px(40.), px(40.));
    b.fill(icon, px(radius::MEDIUM), p.fill);
    b.icon(icon, glyph::MONITOR, 21., p.ink1);
    let label_x = icon.right + px(12.);
    b.paragraph(label_x, icon.top, machine_w, &d.peer.label, &heading, line, p.ink1);
    b.paragraph(label_x, icon.top + label_h, machine_w, &d.peer.url, &small, line, p.ink2);
    b.paragraph(x, y + guide_y, w, guide, &body, line, p.ink2);
    let input_y = y + guide_y + px(17.) + guide_h;
    let paste_w = b.button_width("Paste", false, false);
    let field = Rect::new(x, input_y, w - paste_w - px(12.), px(36.));
    let focus = !busy && app.input.focus == Some(key("pair-code"));
    let submit = || action("/plugins/connect", Value::Null);
    b.field(key("pair-code"), field, None, "", false, focus, "Pairing code or link", submit());
    let inner = b.field_inner(field, false);
    if d.selected && focus {
        b.fill(inner, px(3.), p.selected);
    }
    let masked = "•".repeat(d.input.len().min(16));
    let (value, color) = if busy {
        ("Checking connection…", p.ink2)
    } else if masked.is_empty() {
        ("Pairing code or link", p.hint())
    } else {
        (masked.as_str(), p.ink1)
    };
    b.text_in(inner, value, &body, color, Align::Start);
    if focus && !d.selected {
        let caret = inner.left + b.measure(&masked, &body).0.min(inner.width());
        b.vline(caret, inner.top + px(2.), inner.bottom - px(2.), p.ink1);
    }
    b.button(
        key("pair-paste"),
        Rect::new(right - paste_w, input_y, paste_w, field.height()),
        "Paste",
        None,
        ButtonKind::Secondary,
        !busy,
        action("/plugins/paste-code", Value::Null),
    );
    b.paragraph(
        x,
        field.bottom + px(10.),
        w,
        note,
        &small,
        line,
        if d.error.is_some() { status_err(p.dark) } else { p.ink2 },
    );
    let row = rect.bottom - px(54.);
    let confirm = if busy { "Connecting…" } else { "Connect" };
    let cancel = if busy { "Hide" } else { "Cancel" };
    let ok = b.button_width(confirm, false, false).max(px(92.));
    let back = b.button_width(cancel, false, false);
    b.button(
        key("pair-cancel"),
        Rect::new(right - ok - back - px(10.), row, back, px(34.)),
        cancel,
        None,
        ButtonKind::Ghost,
        true,
        action("/plugins/cancel-pair", Value::Null),
    );
    b.button(
        key("pair-submit"),
        Rect::new(right - ok, row, ok, px(34.)),
        confirm,
        None,
        ButtonKind::Primary,
        !busy && !d.input.is_empty(),
        submit(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::Page;
    use glaze_ui::{Ui, golden, render};

    #[test]
    fn t3_pairing_hides_input_and_limits_focus_to_the_dialog() {
        let mut ui = Ui::new().unwrap();
        for (name, size, dark, windowed) in
            [("window", (1000, 660), true, true), ("panel", (360, 540), false, false)]
        {
            let mut app = crate::goldens::window_app(dark, &ui, size);
            let state = app.panel.as_mut().unwrap();
            state.windowed = windowed;
            state.page = Page::Connections;
            app.plugins.linked = Some(vec![Machine {
                id: "dev".into(),
                label: "Studio laptop".into(),
                url: "https://studio-laptop-a-very-long-address.t3.example.com".into(),
            }]);
            let version = app.docs.version;
            app.run(action("/plugins/pair", Value::from(0)));
            assert_eq!(app.overlay, Some(Overlay::T3Pair));
            for stage in ["empty", "ready", "pending", "error"] {
                if stage == "ready" {
                    for ch in "one-time-test-input".bytes() {
                        character(&mut app, ch as usize);
                    }
                    assert_eq!(app.plugins.dialog.as_ref().unwrap().input.len(), 19);
                }
                if stage == "pending" {
                    let (peer, code) = app.plugins.dialog.as_mut().unwrap().submit().unwrap();
                    assert_eq!(peer.id, "dev");
                    assert_eq!(code.as_str(), "one-time-test-input");
                    app.plugins.pairing = Some("Connecting…".into());
                } else if stage == "error" {
                    super::super::machines_done(&mut app,Err("This link uses a different address. Select the matching machine or copy only its code.".into()));
                }
                let built = if windowed {
                    crate::view::build(&app, &mut ui)
                } else {
                    crate::panel::build(&app, &mut ui.text)
                };
                let image = render(&mut ui, &built.list, size.0, size.1).unwrap();
                if let Some(dir) = std::env::var_os("GLAZE_PAIRING_SHOTS") {
                    golden::write(
                        &image,
                        &std::path::PathBuf::from(dir).join(format!("{name}-{stage}.png")),
                    )
                    .unwrap();
                }
                assert!(built.list.hits.iter().all(|h| !h.label.contains("one-time-test-input")));
                assert!(built.semantics.is_empty());
                assert!(built.targets.iter().all(|t| t.rect.top >= 0.
                    && t.rect.bottom <= size.1 as f32
                    && t.rect.left >= 0.
                    && t.rect.right <= size.0 as f32));
                app.frame.overlay_from = built.overlay_from;
                app.frame.targets = built.targets;
            }
            app.key_with(0x09, (false, false, false));
            assert_eq!(app.input.focus, Some(key("pair-paste")));
            app.key_with(0x1B, (false, false, false));
            assert!(app.plugins.dialog.is_none() && app.overlay.is_none());
            assert_eq!(app.docs.version, version);
            assert!(app.texts.values().all(|s| !s.contains("one-time-test-input")));
        }
    }
}
