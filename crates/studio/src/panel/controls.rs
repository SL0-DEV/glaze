//! Panel row anatomy on the existing kit's drawing, focus, accessibility and hit machinery.

use crate::panel::tokens::radius;
use glaze_ui::controls::{Align, Behavior, Font, Glyph, key};
use glaze_ui::{Point, Rect, Rgba, Role, TextStyle};

use crate::actions::{Action, Edit, FieldId};
use crate::app::{App, field_key};
use crate::settings::{Kind, Setting};
use crate::theme::glyph;
use crate::ui::{B, Col};

pub fn font(b: &B, size: f32, weight: u16) -> TextStyle {
    let mut style = b.font(Font::Body);
    style.size *= size / 14.0;
    style.weight = weight;
    style.optical = style.size / b.s * 0.75;
    style
}

pub fn text(b: &mut B, r: Rect, label: &str, size: f32, weight: u16, ink: Rgba, align: Align) {
    let style = font(b, size, weight);
    b.text_in(r, label, &style, ink, align);
}

pub fn height(b: &B, base: f32) -> f32 {
    b.px(base * b.t.text_scale)
}

pub fn row_height(b: &B, caption: &str) -> f32 {
    height(
        b,
        b.kit.metrics.row + if caption.is_empty() { 0.0 } else { 12.0 },
    )
}

pub use glaze_ui::controls::format_value as unit;

/// Where a picture card's label starts: flush with the picture, just below it.
pub fn card_label_top(b: &B, picture: Rect) -> f32 {
    picture.bottom + b.px(8.0)
}

/// A 2 DIP ring around a card's picture, with a 2 DIP clear gap and a concentric centerline.
pub fn card_selection(b: &mut B, picture: Rect) {
    b.stroke(
        picture.inflate(b.px(3.0)),
        b.px(radius::MEDIUM + 3.0),
        b.px(2.0),
        b.p.ink1,
    );
}

/// The one mark of what's applied: a filled check in the picture's top-right corner.
pub fn applied_badge(b: &mut B, picture: Rect) {
    let size = b.px(18.0);
    let check = Rect::new(picture.right - size - b.px(8.0), picture.top + b.px(8.0), size, size);
    b.fill(check, size / 2.0, b.p.solid);
    b.icon(check, crate::theme::glyph::CHECK, 11.0, b.p.on_solid);
}

/// A card is its picture, rounded on its own, with the label under it: no plate behind either.
/// Hovering washes the picture; selection is [`card_selection`] around it.
pub fn card_picture(b: &mut B, picture: Rect, hot: bool, draw: impl FnOnce(&mut B, Rect)) {
    let start = b.list.ops.len();
    b.fill(picture, 0.0, b.p.well);
    draw(b, picture);
    if hot {
        let wash = if b.p.dark { Rgba::new(1.0, 1.0, 1.0, 0.10) } else { Rgba::new(0.0, 0.0, 0.0, 0.08) };
        b.fill(picture, 0.0, wash);
    }
    let mut ops = b.list.ops.split_off(start);
    fn square_canvas(ops: &mut [glaze_ui::Op], picture: Rect) {
        for op in ops {
            match op {
                glaze_ui::Op::RoundedImage { rect, radius, .. }
                | glaze_ui::Op::Fill { rect, radius, .. }
                    if (rect.left - picture.left).abs() < 1.0
                        && (rect.top - picture.top).abs() < 1.0
                        && (rect.right - picture.right).abs() < 1.0
                        && (rect.bottom - picture.bottom).abs() < 1.0 =>
                {
                    *radius = 0.0
                }
                glaze_ui::Op::Clipped { ops, .. } => {
                    square_canvas(std::sync::Arc::make_mut(ops), picture)
                }
                _ => {}
            }
        }
    }
    square_canvas(&mut ops, picture);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: picture,
        radius: b.px(radius::MEDIUM),
        ops: vec![glaze_ui::Op::Clipped {
            rect: picture,
            ops: ops.into(),
        }]
        .into(),
    });
}

/// Distance between two boundaries, used for a flexible gap rather than a separator.
pub fn spacing_glyph(b: &mut B, rect: Rect) {
    let x = rect.left + (rect.width() - b.px(16.0)) / 2.0;
    let y = rect.top + rect.height() / 2.0;
    let scale = b.s;
    let point = |dx, dy| Point::new(x + dx * scale, y + dy * scale);
    let ink = b.p.ink2;
    let lines = [
        ((1.0, -5.0), (1.0, 5.0)),
        ((15.0, -5.0), (15.0, 5.0)),
        ((4.0, 0.0), (12.0, 0.0)),
        ((4.0, 0.0), (6.0, -2.0)),
        ((4.0, 0.0), (6.0, 2.0)),
        ((12.0, 0.0), (10.0, -2.0)),
        ((12.0, 0.0), (10.0, 2.0)),
    ];
    for (from, to) in lines {
        b.line(point(from.0, from.1), point(to.0, to.1), b.px(1.0), ink);
    }
}

/// All inline sliders reserve the kit's common label column.
pub fn label_width(b: &B, c: &Col) -> f32 {
    b.label_width(c.w)
}

pub fn displays(app: &App, b: &mut B, c: &mut Col) {
    // In the standalone frame the display picker belongs to its stage.
    if app.panel.as_ref().is_some_and(|state| state.windowed)
        && crate::view::has_stage(super::current_page(app))
    {
        return;
    }
    if app.monitors.len() < 2 {
        return;
    }
    let order = display_order(app);
    let labels: Vec<_> = order.iter().map(|&i| display_name(app, i)).collect();
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let caption = font(b, 13.0, 500);
    let label_w = b.measure("Display", &caption).0 + b.px(12.0);
    if labels.len() > 4 || b.segmented_width(&labels) > c.w - label_w {
        group(b, c, "", |b, c| {
            super::editors::select(
                b,
                c,
                "Display",
                serde_json::json!(app.nav.display),
                Edit::new(crate::docs::DocId::Studio, "/panel/display", "Display"),
                labels
                    .iter()
                    .zip(&order)
                    .map(|(label, index)| (serde_json::json!(index), (*label).to_owned()))
                    .collect(),
            )
        });
        return;
    }
    // "Display" says what Left and Right mean; the switch is as wide as its labels.
    let row = Rect::new(c.x, c.y + b.px(6.0), c.w, height(b, 30.0));
    text(b, Rect::new(row.left, row.top, label_w, row.height()), "Display", 13.0, 500, b.p.ink2, Align::Start);
    let w = b.segmented_width(&labels).max(b.px(200.0)).min(c.w - label_w);
    let r = Rect::new(row.left + label_w, row.top, w, row.height());
    b.segmented(
        key(("panel-displays", c.view)),
        r,
        &labels,
        order.iter().position(|&i| i == app.nav.display),
        "Display",
        true,
        |i| Action::Panel(super::Command::Display(order[i])),
    );
    b.stroke(r, b.control_radius(r), b.px(1.0), b.p.line);
    c.y = r.bottom + b.px(4.0);
}

pub fn display_order(app: &App) -> Vec<usize> {
    let mut order: Vec<_> = (0..app.monitors.len()).collect();
    order.sort_by_key(|&i| (app.monitors[i].rect.x, app.monitors[i].rect.y));
    order
}

/// A display named for prose: "Right display", or "This display" on a single-monitor PC.
pub fn display_label(app: &App, index: usize) -> String {
    if app.monitors.len() < 2 { "This display".into() } else { format!("{} display", display_name(app, index)) }
}

/// Place names remain stable when Windows enumerates the monitors in another order.
pub fn display_name(app: &App, index: usize) -> String {
    let order = display_order(app);
    let rank = order.iter().position(|&i| i == index).unwrap_or(0);
    if order.len() < 2 {
        return "Main".into();
    }
    if order.len() == 2 {
        return if rank == 0 { "Left" } else { "Right" }.into();
    }
    if app.monitors.get(index).is_some_and(|m| m.primary) {
        return "Main".into();
    }
    let main = order
        .iter()
        .position(|&i| app.monitors[i].primary)
        .unwrap_or(0);
    if rank < main {
        format!("Left {}", main - rank)
    } else {
        format!("Right {}", rank - main)
    }
}

pub fn flash_hovered_display(app: &App, b: &B) {
    let hovered = app.input.pointer.and_then(|point| {
        b.targets.iter().rev().find_map(|target| {
            if !target.visible.is_some_and(|rect| rect.contains(point)) {
                return None;
            }
            match &target.action {
                Action::Panel(super::Command::Display(index)) => Some(*index),
                _ => None,
            }
        })
    });
    super::pick_client::flash_display(app, hovered);
}

/// Hints stay until dismissed; only that explicit action writes Studio's own settings.
pub fn first_use_hint(app: &App, b: &mut B, c: &mut Col, page: super::Page) {
    if app.panel.as_ref().is_some_and(|state| state.windowed) {
        return;
    }
    use super::Page;
    let (id, message) = match page {
        Page::Root => ("home", "Click anything on your desktop to edit it"),
        Page::Widget => (
            "widget",
            "Drag to move \u{b7} Drag the corner brackets to resize",
        ),
        Page::Top | Page::Dock | Page::Module => {
            ("bar", "Drag modules by their names to move them")
        }
        _ => return,
    };
    let path = format!("/panel_hints/{id}");
    if app
        .get(crate::docs::DocId::Studio, &path)
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return;
    }
    let top = c.y + b.px(4.0);
    let w = c.w - b.px(32.0);
    let style = font(b, 12.0, 400);
    let h = b
        .paragraph(c.x, top, w, message, &style, height(b, 18.0), b.p.ink2)
        .max(b.px(24.0));
    icon_button(
        b,
        Rect::new(c.right() - b.px(24.0), top, b.px(24.0), b.px(24.0)),
        glaze_ui::icons::Icon::Close.into(),
        &format!("Dismiss {id} hint"),
        true,
        Action::Set(
            Edit::new(crate::docs::DocId::Studio, path, "Dismiss hint"),
            serde_json::json!(true),
        ),
    );
    c.y = top + h + b.px(8.0);
}

#[cfg(test)]
mod display_hint_tests {
    use super::*;

    #[test]
    fn place_names_and_display_actions_follow_physical_order() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        app.monitors[0].rect.x = 1920;
        app.monitors[1].rect.x = 0;
        assert_eq!(display_order(&app), [1, 0]);
        assert_eq!(display_name(&app, 1), "Left");
        assert_eq!(display_name(&app, 0), "Right");
        let built = super::super::build(&app, &mut ui.text);
        let actions: Vec<_> = built
            .targets
            .iter()
            .filter_map(|target| match target.action {
                Action::Panel(super::super::Command::Display(index)) => Some(index),
                _ => None,
            })
            .collect();
        assert_eq!(actions, [1, 0]);
    }

    #[test]
    fn dismissing_one_hint_changes_only_studio_settings_and_survives_a_rebuild() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(super::super::State::default());
        let before = [
            crate::docs::DocId::Config,
            crate::docs::DocId::Bars,
            crate::docs::DocId::Widgets,
        ]
        .map(|id| app.docs.doc(id).raw.clone());
        let built = super::super::build(&app, &mut ui.text);
        let dismiss = built
            .targets
            .iter()
            .find(|target| {
                matches!(&target.action,
            Action::Set(edit,_) if edit.path.as_ref() == "/panel_hints/home")
            })
            .unwrap()
            .action
            .clone();
        app.run(dismiss);
        let built = super::super::build(&app, &mut ui.text);
        assert!(
            !built
                .list
                .hits
                .iter()
                .any(|hit| hit.label.as_ref() == "Dismiss home hint")
        );
        assert_eq!(
            app.get(crate::docs::DocId::Studio, "/panel_hints/home"),
            Some(&serde_json::json!(true))
        );
        for (id, before) in [
            crate::docs::DocId::Config,
            crate::docs::DocId::Bars,
            crate::docs::DocId::Widgets,
        ]
        .into_iter()
        .zip(before)
        {
            assert_eq!(app.docs.doc(id).raw, before);
        }
        assert_eq!(app.docs.undo_count(), 0);
    }
}

/// Read failures stay beside their editors; write failures remain visible on every page.
pub fn relevant_docs(page: super::Page) -> &'static [crate::docs::DocId] {
    use super::Page;
    use crate::docs::DocId;
    match page {
        Page::Widgets | Page::Widget | Page::AddWidget => &[DocId::Widgets],
        Page::Bars
        | Page::BarDesign
        | Page::Top
        | Page::Dock
        | Page::Module
        | Page::AddModule
        | Page::Panels
        | Page::BarPanel => &[DocId::Bars],
        Page::Connections | Page::Connection => &[
            DocId::Integrations,
            DocId::Plugins,
            DocId::Bars,
            DocId::Widgets,
        ],
        Page::History => &[DocId::Config, DocId::Bars, DocId::Widgets],
        Page::FirstRun => &[DocId::Config, DocId::Bars, DocId::Widgets, DocId::Studio],
        Page::General | Page::Backup => &[DocId::Studio, DocId::Config],
        Page::Root
        | Page::Themes
        | Page::Look
        | Page::Windows
        | Page::Time
        | Page::Extras
        | Page::Files
        | Page::Replace
        | Page::Capture
        | Page::Assistant
        | Page::Privacy
        | Page::Performance
        | Page::DesktopMenu
        | Page::Arrange
        | Page::Wallpapers
        | Page::Wallpaper
        | Page::AddWallpaper => &[DocId::Config],
        _ => &[],
    }
}

pub fn save_banner(app: &App, b: &mut B, c: &mut Col, page: super::Page) {
    super::saving::banner(app, b, c, page);
    use crate::docs::ReadIssue;
    for &doc in relevant_docs(page) {
        let issue = app.docs.doc(doc).issue;
        if issue.is_none() {
            continue;
        }
        let message = app.docs.error(doc).unwrap_or("Couldn't save");
        let mut actions = vec![];
        match issue {
            Some(ReadIssue::Newer) => actions.push(("Show file", Action::ShowFile(doc))),
            Some(ReadIssue::Malformed { .. }) => {
                actions.push(("Show file", Action::ShowFile(doc)));
                actions.push(("Start over", Action::StartOver(doc)));
            }
            Some(ReadIssue::Unavailable) | None => {
                actions.push(("Retry", Action::Panel(super::Command::RetryDoc(doc))));
                actions.push((
                    "Show folder",
                    Action::Panel(super::Command::ShowFolder(doc)),
                ));
            }
        }
        feedback(b, c, message, actions);
    }
}

/// A compact alert sentence with correctly sized recovery actions.
pub fn feedback(b: &mut B, c: &mut Col, message: &str, actions: Vec<(&str, Action)>) {
    let first_op = b.list.ops.len();
    let mut right = c.right();
    for (label, action) in actions.into_iter().rev() {
        let width = b.measure(label, &font(b, 13.0, 500)).0 + b.px(16.0);
        right -= width;
        button(
            b,
            Rect::new(right, c.y + b.px(4.0), width, b.px(28.0)),
            label,
            None,
            false,
            true,
            action,
        );
        right -= b.px(4.0);
    }
    b.icon(
        Rect::new(c.x, c.y + b.px(9.0), b.px(16.0), b.px(16.0)),
        glaze_ui::icons::Icon::Warning,
        14.0,
        b.p.ink2,
    );
    let style = font(b, 11.0, 400);
    let style = glaze_ui::TextStyle {
        size: style.size * 12.0 / 11.0,
        ..style
    };
    let lines = b
        .text
        .lines(message, &style, (right - c.x - b.px(21.0)).max(1.0), 2);
    let line = b.px(15.0) * b.t.text_scale;
    let h = (lines.len() as f32 * line + b.px(8.0)).max(b.px(36.0));
    for (i, label) in lines.iter().enumerate() {
        b.text_at(
            c.x + b.px(21.0),
            c.y + (h - lines.len() as f32 * line) / 2.0 + i as f32 * line,
            label,
            &style,
            b.p.ink2,
        );
    }
    c.y += h;
    super::saving::emphasize_feedback(b, first_op);
}

pub fn title(b: &mut B, c: &mut Col, title: &str, subtitle: &str) {
    c.y += b.paragraph(c.x, c.y, c.w, title, &font(b, 20.0, 700), height(b, 28.0), b.p.ink1);
    if !subtitle.is_empty() {
        c.y += b.paragraph(c.x, c.y, c.w, subtitle, &font(b, 12.0, 400), height(b, 18.0), b.p.ink3);
    }
    c.y += b.px(10.0);
}

/// Keep a sub-page's return action beside its actual heading in the editor column.
pub fn page_title(app: &App, b: &mut B, c: &mut Col, heading: &str, subtitle: &str) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let page = crate::panel::current_page(app);
    // A tab or the sidebar already names the page, so start with the content.
    if windowed && (crate::view::tabbed(page) || crate::view::is_settings(page)) {
        return;
    }
    // Staged pages sit in a focused right inspector whose breadcrumb already names the page.
    if windowed && crate::view::has_stage(page) {
        c.y += b.paragraph(c.x, c.y, c.w, heading, &font(b, 15.0, 600), height(b, 22.0), b.p.ink1);
        if !subtitle.is_empty() {
            c.y += b.paragraph(c.x, c.y, c.w, subtitle, &font(b, 12.0, 400), height(b, 17.0), b.p.ink3);
        }
        c.y += b.px(8.0);
        return;
    }
    // The window's back button sits before its breadcrumbs; the docked panel has its header's.
    title(b, c, heading, subtitle);
}

pub fn group(b: &mut B, c: &mut Col, heading: &str, content: impl FnOnce(&mut B, &mut Col)) {
    group_heading(b, c, heading, None, content);
}

/// A section's heading with no plate under it, for picture cards that sit on the page.
pub fn section(b: &mut B, c: &mut Col, heading: &str) {
    c.y += b.px(14.0);
    c.y += b.paragraph(c.x, c.y, c.w, heading, &font(b, 12.0, 600), height(b, 18.0), b.p.ink3) + b.px(8.0);
}

/// One choice that narrows a list, as round chips: (label, chosen, action) each. They sit closer
/// together where that keeps them on one line, and wrap where it doesn't.
pub fn chips(b: &mut B, c: &mut Col, id: &'static str, choices: Vec<(String, bool, Action)>) {
    let (h, gap) = (height(b, 28.0), b.px(4.0));
    let (mut x, mut y) = (c.x, c.y);
    let widths: Vec<f32> = choices.iter().map(|(label, ..)| b.measure(label, &font(b, 13.0, 500)).0).collect();
    let words = widths.iter().sum::<f32>() + gap * widths.len().saturating_sub(1) as f32;
    let pad = ((c.w - words) / widths.len().max(1) as f32).floor();
    let pad = if pad >= b.px(14.0) { pad.min(b.px(24.0)) } else { b.px(24.0) };
    b.group(key(id), |b| {
        for ((label, on, action), width) in choices.into_iter().zip(widths) {
            let w = width + pad;
            if x > c.x && x + w > c.right() {
                x = c.x;
                y += h + gap;
            }
            let r = Rect::new(x, y, w, h);
            let k = key((id, &label));
            if on {
                b.fill(r, h / 2.0, b.p.fill);
            } else {
                b.wash(k, r, h / 2.0);
            }
            text(b, r, &label, 13.0, 500, if on { b.p.ink1 } else { b.p.ink2 }, Align::Center);
            b.hit_checked(k, r, Role::RadioButton, &label, Some(on), action, Behavior::Click);
            b.focus_ring(k, r, h / 2.0);
            x += w + gap;
        }
    });
    c.y = y + h + b.px(14.0);
}

/// Picture cards under a heading, straight on the page: cards bring no plate of their own.
pub fn cards_section(b: &mut B, c: &mut Col, heading: &str, content: impl FnOnce(&mut B, &mut Col)) {
    section(b, c, heading);
    content(b, c);
}

fn group_heading(b: &mut B, c: &mut Col, heading: &str, icon: Option<Glyph>, content: impl FnOnce(&mut B, &mut Col)) {
    if !heading.is_empty() {
        c.y += b.px(14.0);
        let h = height(b, 18.0);
        let inset = if let Some(icon) = icon {
            b.icon(Rect::new(c.x, c.y, b.px(16.0), h), icon, 14.0, b.p.ink3);
            b.px(22.0)
        } else { 0.0 };
        c.y += b.paragraph(c.x + inset, c.y, c.w - inset, heading, &font(b, 12.0, 600), h, b.p.ink3);
    }
    c.y += b.px(6.0);
    let start = c.y;
    let at = b.list.ops.len();
    let pad_y = b.px(6.0);
    let mut inner = Col {
        x: c.x + b.px(b.kit.metrics.pad),
        y: start + pad_y,
        w: c.w - b.px(b.kit.metrics.pad * 2.0),
        ..*c
    };
    b.group(key(("panel-group", c.view, heading, start as i32)), |b| {
        content(b, &mut inner)
    });
    let card = Rect::new(c.x, start, c.w, inner.y - start + pad_y);
    // The plate and subtle hairline border sit under its contents after height is known.
    b.list.ops.insert(
        at,
        glaze_ui::Op::Fill {
            rect: card,
            radius: b.px(b.kit.radius.card),
            color: b.p.panel,
        },
    );
    b.list.ops.insert(
        at + 1,
        glaze_ui::Op::Stroke {
            rect: card,
            radius: b.px(b.kit.radius.card),
            width: b.px(1.0),
            color: b.p.line,
        },
    );
    b.fill(
        Rect::new(inner.x, inner.y - 1.0, inner.w, 1.0),
        0.0,
        b.p.panel,
    );
    c.y = card.bottom;
}

pub fn button(
    b: &mut B,
    r: Rect,
    label: &str,
    icon: Option<Glyph>,
    primary: bool,
    enabled: bool,
    action: Action,
) {
    // A disabled primary stays recognisably primary, only faded.
    let k = match &action {
        Action::Panel(super::Command::Chooser(id, _)) => key(("chooser-button", *id)),
        _ => key(("panel-button", label)),
    };
    let hot = b.hovered(k) || b.pressed(k);
    b.fill(
        r,
        b.control_radius(r),
        if primary {
            if enabled { b.p.solid } else { b.p.solid.with_alpha(0.4) }
        } else if hot && enabled {
            b.p.hover
        } else {
            b.p.fill
        },
    );
    if !primary {
        b.stroke(r, b.control_radius(r), b.px(1.0), b.p.line);
    }
    let ink = if primary {
        b.p.on_solid
    } else if !enabled {
        b.p.ink3
    } else {
        b.p.ink1
    };
    // An icon sits right before its label, the two centred together.
    let (inner, align) = if let Some(g) = icon {
        let lead = b.px(20.0);
        let label_w = b.measure(label, &font(b, 13.0, 500)).0;
        let left = r.left + ((r.width() - lead - label_w) / 2.0).max(b.px(9.0)).round();
        b.icon(Rect::new(left, r.top, b.px(14.0), r.height()), g, 13.0, ink);
        (Rect::new(left + lead, r.top, r.right - b.px(6.0) - left - lead, r.height()), Align::Start)
    } else {
        (r, Align::Center)
    };
    text(b, inner, label, 13.0, 500, ink, align);
    if enabled {
        b.hit(k, r, Role::Button, label, action, Behavior::Click);
        b.focus_ring(k, r, b.control_radius(r));
    } else {
        // Keep deferred actions discoverable to screen readers without making them focus stops.
        b.list.hits.push(glaze_ui::Hit::new(u32::MAX - b.list.hits.len() as u32, r, Role::Button, label, false, None));
    }
}

pub fn icon_button(b: &mut B, r: Rect, icon: Glyph, label: &str, enabled: bool, action: Action) {
    let k = key(("panel-icon", label));
    if enabled {
        b.wash(k, r, b.control_radius(r));
    }
    b.icon(
        r,
        icon,
        16.0,
        if enabled {
            if b.hovered(k) { b.p.ink1 } else { b.p.ink3 }
        } else {
            b.p.ink3.with_alpha(0.6)
        },
    );
    if enabled {
        b.hit(k, r, Role::Button, label, action, Behavior::Click);
        b.focus_ring(k, r, b.control_radius(r));
    } else {
        b.list.hits.push(glaze_ui::Hit::new(u32::MAX - b.list.hits.len() as u32, r, Role::Button, label, false, None));
    }
}

/// A compact dropdown for toolbars: the current value and a chevron in a filled box. `action`
/// opens its menu (`Action::Menu` or `Action::Choose`). Returns the width it took.
pub fn dropdown(b: &mut B, k: glaze_ui::controls::Key, x: f32, y: f32, label: &str, value: &str, action: Action) -> f32 {
    let style = font(b, 13.0, 500);
    let w = b.measure(value, &style).0 + b.px(42.0);
    let r = Rect::new(x, y, w, height(b, 32.0));
    b.fill(r, b.control_radius(r), if b.hovered(k) { b.p.hover } else { b.p.fill });
    text(b, Rect::new(r.left + b.px(14.0), r.top, w - b.px(38.0), r.height()), value, 13.0, 500, b.p.ink1, Align::Start);
    b.icon(Rect::new(r.right - b.px(26.0), r.top, b.px(16.0), r.height()), glyph::CHEVRON_DOWN, 14.0, b.p.ink3);
    b.hit(k, r, Role::ComboBox, &format!("{label} {value}"), action, Behavior::Click);
    b.focus_ring(k, r, b.control_radius(r));
    w
}

/// A slider on one line, between its label and its value. A label too long for the shared
/// column stands above it.
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    b: &mut B, c: &mut Col, id: glaze_ui::controls::Key, label: &str, value: f64, range: (f64, f64, f64), shown: &str, action: Action,
) {
    let style = font(b, 13.0, 400);
    let column = label_width(b, c);
    let h = height(b, 36.0);
    let mut left = c.x;
    if b.t.text_scale > 1.0 || b.measure(label, &style).0 + c.mark > column {
        c.y += b.paragraph(c.x, c.y + b.px(4.0), c.w - c.mark, label, &style, height(b, 22.0), b.p.ink1) + b.px(4.0);
    } else {
        b.text_in(Rect::new(c.x, c.y, column, h), label, &style, b.p.ink1, Align::Start);
        left += column + b.px(8.0);
    }
    b.slider(id, Rect::new(left, c.y, c.right() - left, h), value, range, shown, height(b, 50.0), label, action);
    c.y += h;
    b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
}

/// Measure both lines before placing the switch or trailing value. The returned height
/// includes every wrapped line, even when Windows enlarges text independently of DPI.
fn line_height(b: &mut B, text: &str, style: &TextStyle, width: f32, line: f32) -> f32 {
    if text.is_empty() { return 0.0; }
    line * b.text.lines(text, style, width.max(1.0), usize::MAX).len() as f32
}

pub fn switch_row(
    b: &mut B, c: &mut Col, label: &str, caption: &str, on: bool, action: Option<Action>,
) {
    let width = c.w - b.px(50.0) - c.mark;
    let title = font(b, 13.0, 400);
    let hint = font(b, 12.0, 400);
    let title_line = height(b, 20.0);
    let hint_line = height(b, 16.0);
    let title_h = line_height(b, label, &title, width, title_line);
    let content = title_h + line_height(b, caption, &hint, width, hint_line);
    let h = row_height(b, caption).max(content + b.px(12.0));
    let y = c.y + (h - content) / 2.0;
    let ink = if action.is_some() { b.p.ink1 } else { b.p.ink3 };
    b.paragraph(c.x, y, width, label, &title, title_line, ink);
    if !caption.is_empty() {
        b.paragraph(c.x, y + title_h, width, caption, &hint, hint_line, b.p.ink3);
    }
    let at = Point::new(c.right() - b.px(36.0), c.y + (h - b.px(20.0)) / 2.0);
    if let Some(action) = action {
        let k = match &action {
            Action::Toggle(edit, _) => key(("panel-toggle", c.view, edit.doc, edit.path.as_ref())),
            _ => key(("panel-toggle", c.view, label)),
        };
        b.switch(k, at, on, label, action);
    } else {
        let track = Rect::new(at.x, at.y, b.px(36.0), b.px(20.0));
        b.fill(track, b.px(10.0), b.p.fill);
        let knob = Rect::new(at.x + b.px(if on { 19.0 } else { 3.0 }), at.y + b.px(3.0), b.px(14.0), b.px(14.0));
        b.fill(knob, b.px(7.0), b.p.ink3);
        b.list.hits.push(glaze_ui::Hit::new(u32::MAX - b.list.hits.len() as u32,
            track, Role::Switch, label, false, Some(on)));
    }
    c.y += h;
    b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
}

/// What can be done, and its one button at the end of the row.
pub fn action_row(b: &mut B, c: &mut Col, label: &str, caption: &str, button_label: &str, enabled: bool, action: Action) {
    let button_w = b.measure(button_label, &font(b, 13.0, 500)).0 + b.px(28.0);
    let width = c.w - button_w - b.px(16.0) - c.mark;
    let title = font(b, 13.0, 400);
    let hint = font(b, 12.0, 400);
    let title_line = height(b, 20.0);
    let hint_line = height(b, 16.0);
    let title_h = line_height(b, label, &title, width, title_line);
    let content = title_h + line_height(b, caption, &hint, width, hint_line);
    let h = (row_height(b, caption).max(content + b.px(12.0))).max(height(b, 44.0));
    let y = c.y + (h - content) / 2.0;
    b.paragraph(c.x, y, width, label, &title, title_line, b.p.ink1);
    if !caption.is_empty() {
        b.paragraph(c.x, y + title_h, width, caption, &hint, hint_line, b.p.ink3);
    }
    let button_h = height(b, 30.0);
    button(b, Rect::new(c.right() - button_w, c.y + (h - button_h) / 2.0, button_w, button_h), button_label, None, false, enabled, action);
    c.y += h;
    b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
}

/// Something to know, not to press.
pub fn info_row(b: &mut B, c: &mut Col, icon: Glyph, label: &str, caption: &str) {
    let lead = b.px(28.0);
    let (title, hint) = (font(b, 13.0, 500), font(b, 12.0, 400));
    let (title_line, hint_line) = (height(b, 20.0), height(b, 16.0));
    let top = c.y + b.px(6.0);
    b.icon(Rect::new(c.x, top, b.px(16.0), title_line), icon, 15.0, b.p.ink3);
    c.y = top + b.paragraph(c.x + lead, top, c.w - lead, label, &title, title_line, b.p.ink1);
    c.y += b.paragraph(c.x + lead, c.y, c.w - lead, caption, &hint, hint_line, b.p.ink3) + b.px(6.0);
}

/// Navigation, radio and select rows.
pub fn row(
    b: &mut B,
    c: &mut Col,
    icon: Option<Glyph>,
    label: &str,
    value: &str,
    caption: &str,
    checked: Option<bool>,
    action: Action,
) {
    row_content(b, c, icon, None, false, None, label, value, caption, checked, action);
}

/// A row that opens a menu, with the color its value stands for before it.
pub fn color_row(b: &mut B, c: &mut Col, label: &str, value: &str, color: Option<Rgba>, menu: Vec<crate::actions::MenuItem>) {
    row_content(b, c, None, None, false, color, label, value, "", None, Action::Menu(menu));
}

/// Master-detail connection row: app icon, optional colored status dot, selection highlight.
#[allow(clippy::too_many_arguments)]
pub fn connection_row(
    b: &mut B,
    c: &mut Col,
    icon: Glyph,
    image: Option<&std::sync::Arc<glaze_ui::Image>>,
    dot: Option<Rgba>,
    label: &str,
    value: &str,
    caption: &str,
    selected: Option<bool>,
    action: Action,
) {
    row_content(b, c, Some(icon), image, true, dot, label, value, caption, selected, action);
}

#[allow(clippy::too_many_arguments)]
fn row_content(
    b: &mut B, c: &mut Col, icon: Option<Glyph>, image: Option<&std::sync::Arc<glaze_ui::Image>>,
    boxed: bool, dot: Option<Rgba>, label: &str, value: &str, caption: &str, checked: Option<bool>, action: Action,
) {
    let choice = matches!(&action, Action::Choose(_) | Action::Menu(_));
    let dropdown = choice && checked.is_none() && !value.is_empty();
    let on = checked == Some(true);
    let title = font(b, 13.0, if on { 600 } else { 500 });
    let hint = font(b, 12.0, 400);
    let value_style = font(b, 13.0, 400);
    let tail_w = height(b, 16.0);
    let leading = if icon.is_none() { 0.0 } else { b.px(if boxed { 44.0 } else { 28.0 }) };
    let end = c.right() - tail_w - b.px(if dropdown { 18.0 } else { 8.0 });
    let space = end - c.x - leading - if dot.is_some() { b.px(13.0) } else { 0.0 };
    let value_w = if value.is_empty() { 0.0 } else { b.measure(value, &value_style).0 };
    let gap = if value.is_empty() { 0.0 } else if dropdown { b.px(20.0) } else { b.px(12.0) };
    let stack = !value.is_empty() && !dropdown && b.measure(label, &title).0 + gap + value_w > space;
    let width = if stack { space } else { space - gap - value_w };
    let title_line = height(b, 20.0);
    let hint_line = height(b, 16.0);
    let title_h = line_height(b, label, &title, width, title_line);
    let hint_h = line_height(b, caption, &hint, width, hint_line);
    let value_h = if stack { line_height(b, value, &value_style, space, title_line) } else { 0.0 };
    let content = title_h + hint_h + value_h;
    let h = row_height(b, caption).max(content + b.px(12.0));
    let r = Rect::new(c.x, c.y, c.w, h);
    // The same label can occur in several groups. Keep focus attached to
    // the edited field even when the row stacks at a larger text scale.
    let k = match &action {
        Action::Choose(choices) => key(("panel-select", c.view, choices.edit.doc, choices.edit.path.as_ref())),
        _ => key(("panel-row", c.view, label, caption)),
    };
    let area = b.list_row_area(r);
    if on {
        b.fill(area, b.px(radius::CONTROL), b.p.selected);
    } else {
        b.wash(k, area, b.px(radius::CONTROL));
    }
    let mut x = r.left;
    if let Some(g) = icon {
        let gw = b.px(if boxed { 32.0 } else { 18.0 });
        let tile = Rect::new(x, c.y + (h - gw) / 2.0, gw, gw);
        if let Some(image) = image {
            crate::stage::image_round(b, tile.inflate(-b.px(2.0)), image, 1.0, b.px(7.0));
        } else {
            if boxed { b.fill(tile, b.px(8.0), b.p.well); }
            b.icon(
                tile,
                g,
                16.0,
                if on || b.hovered(k) { b.p.ink1 } else { b.p.ink3 },
            );
        }
        x += gw + b.px(if boxed { 12.0 } else { 10.0 });
    }
    let mut tail = Rect::new(r.right - tail_w, r.top, tail_w, h);
    // A select's value and chevron sit in a dropdown box at the row's end.
    if dropdown {
        tail = Rect::new(r.right - tail_w - b.px(10.0), r.top, tail_w, h);
        let left = end - value_w - b.px(12.0);
        let boxed = Rect::new(left, r.top + (h - height(b, 32.0)) / 2.0, r.right - left, height(b, 32.0));
        b.fill(boxed, b.px(radius::CONTROL), b.p.fill);
    }
    if let Some(checked) = checked {
        if checked {
            b.icon(tail, glyph::CHECK, 16.0, b.p.ink1);
        }
    } else {
        b.icon(
            tail,
            if choice {
                glyph::CHEVRON_DOWN
            } else {
                glyph::CHEVRON_RIGHT
            },
            15.0,
            b.p.ink3,
        );
    }
    let y = c.y + (h - content) / 2.0;
    b.paragraph(x, y, width, label, &title, title_line, b.p.ink1);
    if !caption.is_empty() {
        b.paragraph(x, y + title_h, width, caption, &hint, hint_line, if on { b.p.ink2 } else { b.p.ink3 });
    }
    if stack {
        b.paragraph(x, y + title_h + hint_h, space, value, &value_style, title_line, b.p.ink2);
    }
    if let Some(color) = dot {
        let size = b.px(7.0);
        let dx = if value_w > 0.0 && !stack {
            end - value_w - size - b.px(6.0)
        } else {
            end - size
        };
        b.fill(
            Rect::new(dx, c.y + (h - size) / 2.0, size, size),
            size / 2.0,
            color,
        );
    }
    if value_w > 0.0 && !stack {
        text(
            b,
            Rect::new(end - value_w, c.y, value_w, h),
            value,
            13.0,
            400,
            b.p.ink2,
            Align::End,
        );
    }
    let label = format!("{label} {value} {caption}");
    b.hit_checked(
        k,
        area,
        if checked.is_some() {
            Role::RadioButton
        } else if choice {
            Role::ComboBox
        } else {
            Role::Button
        },
        &label,
        checked,
        action,
        Behavior::Click,
    );
    b.focus_ring(k, area, b.px(radius::CONTROL));
    b.hline(c.x, c.right(), r.bottom - 1.0, b.p.line.with_alpha(0.45));
    c.y += h;
}

/// Whether `own` (a value stored for a setting) differs from the setting's default.
pub fn differs(kind: Kind, own: Option<&serde_json::Value>) -> bool {
    let Some(own) = own.filter(|v| !v.is_null()) else { return false };
    match kind {
        Kind::Switch { default } => own.as_bool() != Some(default),
        Kind::Choice { default, .. } | Kind::Select { default, .. } => {
            serde_json::from_str::<serde_json::Value>(default).ok().as_ref() != Some(own)
        }
        Kind::Slider { default, .. } => own.as_f64().is_none_or(|v| (v - default).abs() > f64::EPSILON),
        Kind::Text { .. } | Kind::Color => own.as_str().is_some_and(|t| !t.is_empty()),
        Kind::Custom => false,
    }
}

/// Draws a setting's row and, when it has a value of its own, a reset button right after its
/// label. The control keeps its place, so switches and dropdowns stay in one column and a
/// slider's track doesn't move during a drag.
pub fn with_reset(
    b: &mut B, c: &mut Col, label: &str, kind: Kind, reset: Option<Edit>,
    draw: impl FnOnce(&mut B, &mut Col),
) {
    let Some(edit) = reset else { return draw(b, c) };
    let top = c.y;
    c.mark = b.px(28.0);
    draw(b, c);
    c.mark = 0.0;
    let line = match kind {
        Kind::Switch { .. } | Kind::Select { .. } | Kind::Color => 17.5,
        Kind::Choice { options, .. } if options.len() > 2 => 17.5,
        _ => 13.0,
    };
    // A label too long for its line ends where the switch's column starts.
    let column = Col { w: c.w - if matches!(kind, Kind::Switch { .. }) { b.px(50.0) } else { 0.0 }, ..*c };
    reset_mark(b, &column, top, line, label, Action::Unset(edit));
}

/// The reset button after the label of the row that started at `top`. `line` is the centre of
/// the label's line in a row taller than one line. Call it after the row, so it sits over the
/// row's own hit area.
pub fn reset_mark(b: &mut B, c: &Col, top: f32, line: f32, label: &str, reset: Action) {
    let one = row_height(b, "");
    let center = top + if c.y - top > one + b.px(2.0) { height(b, line) } else { (c.y - top) / 2.0 };
    let x = (c.x + b.measure(label, &font(b, 13.0, 500)).0 + b.px(4.0)).min(c.right() - b.px(24.0));
    let size = b.px(24.0);
    let name = format!("Reset {}", label.to_lowercase());
    let k = match &reset {
        Action::Unset(edit) | Action::Set(edit, _) => key(("panel-reset", c.view, edit.doc, edit.path.as_ref())),
        _ => key(("panel-reset", c.view, label)),
    };
    let r = Rect::new(x, center - size / 2.0, size, size);
    b.wash(k, r, b.control_radius(r));
    b.icon(r, glyph::RESET, 13.0, if b.hovered(k) { b.p.ink1 } else { b.p.ink3 });
    b.hit(k, r, Role::Button, &name, reset, Behavior::Click);
    b.focus_ring(k, r, b.control_radius(r));
}

/// An outline, for a moment, around the row that was looked for by name. It runs from `top` to
/// where the page goes on.
pub fn found(app: &App, b: &mut B, c: &Col, id: &str, top: f32) {
    if app.flash.is_some_and(|(shown, _)| shown == id) {
        let side = b.px(8.0);
        let r = Rect::new(c.x - side, top + b.px(1.0), c.w + 2.0 * side, c.y - top - b.px(3.0));
        b.stroke(r, b.px(radius::CONTROL), b.px(2.0), b.p.ink2);
    }
}

pub fn setting(app: &App, b: &mut B, c: &mut Col, id: &'static str, label: &str, caption: &str) {
    let s = Setting::get(id).expect("panel uses known settings");
    crate::ui::anchor(app, id, c.view, c.y);
    let top = c.y;
    // The stored key, not the Studio-side alias Windows' fields edit through. The first run and
    // What's new only offer things, so there is nothing to put back there.
    let offers = matches!(app.overlay, Some(crate::app::Overlay::FirstRun { .. }));
    let own = (!offers && !s.path.starts_with("/privacy/") && differs(s.kind, app.docs.doc(s.doc).raw.pointer(s.path))).then(|| Edit::new(s.doc, s.path, format!("Reset {}", label.to_lowercase())));
    let value = app.value(s);
    if id == "font" {
        crate::panel::pickers::font(
            app,
            b,
            c,
            Edit::new(s.doc, s.path, s.label),
            value.as_str().unwrap_or(""),
        );
        found(app, b, c, id, top);
        return;
    }

    let edit = if let Some(field) = s.path.strip_prefix("/look/windows/") {
        Edit::new(
            crate::docs::DocId::Studio,
            format!("/panel/windows/{field}"),
            s.label,
        )
    } else {
        Edit::new(s.doc, s.path, s.label)
    };
    with_reset(b, c, label, s.kind, own, |b, c| match s.kind {
        Kind::Switch { .. } => {
            let on = value.as_bool().unwrap_or(false);
            switch_row(b, c, label, caption, on, Some(Action::Toggle(edit, on)));
        }
        Kind::Select { options, .. } => {
            super::editors::select(
                b,
                c,
                label,
                value,
                edit,
                options
                    .iter()
                    .map(|(value, label)| {
                        (
                            serde_json::from_str(value).expect("setting value"),
                            (*label).to_owned(),
                        )
                    })
                    .collect(),
            );
        }
        Kind::Choice { options, .. } => {
            let mut options: Vec<_> = options.iter().collect();
            options.sort_by_key(|(_, label)| *label != "As is");
            super::editors::segments(
                b,
                c,
                label,
                value,
                edit,
                options
                    .into_iter()
                    .map(|(value, label)| {
                        (
                            serde_json::from_str(value).expect("setting value"),
                            (*label).to_owned(),
                        )
                    })
                    .collect(),
            );
        }
        Kind::Slider {
            min,
            max,
            step,
            unit,
            factor,
            default,
        } => {
            let value = value.as_f64().unwrap_or(default);
            let shown = self::unit(value * factor, unit);
            slider_row(b, c, key(("panel-setting", id)), label, value, (min, max, step), &shown, Action::Slider(edit));
        }
        Kind::Text { placeholder } => {
            c.y += b.paragraph(c.x, c.y, c.w - c.mark, label, &font(b, 13.0, 400), height(b, 28.0), b.p.ink1);
            let control = Rect::new(c.x, c.y, c.w, height(b, 32.0));
            crate::ui::text_field(
                app,
                b,
                control,
                FieldId::Text(s.doc, s.path.into()),
                None,
                placeholder,
                value.as_str().unwrap_or(""),
                label,
            );
            b.stroke(control, b.control_radius(control), b.px(1.0), b.p.edge);
            c.y = control.bottom + b.px(8.0);
        }
        // Only bars have colors of this kind, and their page draws them.
        Kind::Color | Kind::Custom => {}
    });
    if matches!(s.kind, Kind::Text { .. }) {
        b.hline(c.x, c.right(), c.y - 1.0, b.p.line.with_alpha(0.45));
    }
    found(app, b, c, id, top);
}

pub fn search(app: &App, b: &mut B, c: &mut Col) {
    let id = FieldId::Palette;
    let k = field_key(&id);
    let r = Rect::new(c.x, c.y, c.w, height(b, 32.0));
    b.fill(r, b.control_radius(r), b.p.fill);
    b.stroke(r, b.control_radius(r), b.px(1.0), b.p.line);
    b.icon(
        Rect::new(r.left + b.px(10.0), r.top, b.px(16.0), r.height()),
        glyph::SEARCH,
        15.0,
        b.p.ink3,
    );
    // As tall as a line, so what is typed stands where the placeholder stood.
    let inner = Rect::new(
        r.left + b.px(34.0),
        r.top + ((r.height() - b.px(20.0)) / 2.0).round(),
        r.width() - b.px(96.0),
        b.px(20.0),
    );
    if let Some(f) = app.field.as_ref().filter(|f| f.id == id) {
        f.field.set_rect(inner);
        b.list.ops.push(glaze_ui::Op::TextField {
            rect: inner,
            field: f.field.clone(),
            revision: f.field.revision(),
        });
    } else {
        let value = app.text(&id);
        text(
            b,
            inner,
            if value.is_empty() {
                if crate::describe::who(app).is_some() { "Search, or say what to change" } else { "Search everything" }
            } else {
                value
            },
            13.0,
            400,
            b.p.ink3,
            Align::Start,
        );
    }
    text(
        b,
        Rect::new(r.right - b.px(58.0), r.top, b.px(48.0), r.height()),
        "Ctrl K",
        11.0,
        500,
        b.p.ink3,
        Align::End,
    );
    b.hit(
        k,
        r,
        Role::TextInput,
        "Search everything",
        Action::Field(id.clone()),
        Behavior::Field,
    );
    let value = app
        .field
        .as_ref()
        .filter(|field| field.id == id)
        .and_then(|field| field.field.text().ok())
        .unwrap_or_else(|| app.text(&id).to_owned());
    b.semantics(k, glaze_ui::Semantics::Text(value.into()));
    b.focus_ring(k, r, b.px(radius::CONTROL));
    c.y += r.height();
}

pub fn notice(b: &mut B, c: &mut Col, message: &str) {
    let style = font(b, 12.0, 400);
    c.y += b.paragraph(c.x, c.y, c.w, message, &style, height(b, 18.0), b.p.ink3) + b.px(12.0);
}

/// Give fields and toggles the panel's visible boundary; sliders and segments own their fills.
/// Run inside the body's scroll clip, after its controls have registered their geometry.
pub fn boundaries(b: &mut B) {
    // Surfaces drawn over the page (a chooser's popover) hide the controls registered before
    // them, so those get no outline on top of the popover.
    let over: Vec<(usize, Rect)> = b
        .list
        .hits
        .iter()
        .filter(|hit| hit.role == Role::Dialog && (hit.id as usize) <= b.targets.len())
        .map(|hit| (hit.id as usize - 1, hit.rect))
        .collect();
    for (index, target) in b.targets.clone().into_iter().enumerate() {
        if over.iter().any(|(at, rect)| *at > index && rect.intersects(&target.rect)) {
            continue;
        }
        match target.behavior {
            Behavior::Toggle => b.stroke(
                target.rect.inflate(-b.px(4.0)),
                b.px(radius::MEDIUM),
                b.px(1.0),
                b.p.edge.with_alpha(0.65),
            ),
            Behavior::Field => b.stroke(
                target.rect,
                b.control_radius(target.rect),
                b.px(1.0),
                b.p.edge.with_alpha(0.85),
            ),
            _ => match target.action {
                Action::Choose(_) if target.rect.height() < b.px(36.0) => b.stroke(
                    target.rect,
                    b.control_radius(target.rect),
                    b.px(1.0),
                    b.p.edge.with_alpha(0.85),
                ),
                _ => {}
            },
        }
    }
}
