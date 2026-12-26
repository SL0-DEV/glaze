//! Live interactive workbench canvases for Studio's 3-pane standalone window.
//! Every canvas renders directly over software Direct2D using the shell's own bar/widget
//! renderers and Studio's cached wallpaper/material crops — no GPU device or WebView2 needed.

use glaze_config::look::Style;
use glaze_ui::controls::{Align, Behavior, key};
use glaze_ui::{Rect, Rgba, Role};

use super::controls::{button, display_name, display_order, font, height, icon_button, text};
use super::specimens::{self, MaterialSample};
use super::tokens::{hex, radius, status_ok, status_warn};
use super::{Command, Page};
use crate::actions::{Action, Bar};
use crate::app::App;
use crate::docs::DocId;
use crate::theme::glyph;
use crate::ui::{B, Col};

/// Dispatch the center interactive stage for the active standalone page.
pub fn stage(app: &App, b: &mut B, viewport: Rect, page: Page) -> f32 {
    if crate::builder::stage(app, b, viewport) {
        return viewport.bottom;
    }
    match page {
        Page::Root => home_stage(app, b, viewport),
        Page::Look => look_stage(app, b, viewport),
        Page::Windows => {
            windows_stage(app, b, viewport);
            viewport.bottom
        }
        Page::Widgets | Page::Widget => widgets_stage(app, b, viewport),
        Page::Bars
        | Page::Top
        | Page::Dock
        | Page::BarDesign
        | Page::Module
        | Page::AddModule
        | Page::Panels
        | Page::BarPanel => bars_stage(app, b, viewport, page),
        _ => viewport.bottom,
    }
}

/// Draw a compact pill chip used in stage toolbars (display selectors, section switches).
fn stage_chip(
    b: &mut B,
    r: Rect,
    k: glaze_ui::controls::Key,
    label: &str,
    active: bool,
    dot: Option<Rgba>,
    action: Action,
) {
    let p = *b.p;
    let hot = b.hovered(k);
    let rad = b.px(radius::CONTROL);
    if active {
        b.fill(r, rad, p.selected);
        b.stroke(r, rad, b.px(1.0), p.edge);
    } else if hot {
        b.fill(r, rad, p.hover);
    } else {
        b.fill(r, rad, p.panel);
        b.stroke(r, rad, b.px(1.0), p.line);
    }
    let mut tx = r.left + b.px(10.0);
    if let Some(color) = dot {
        let d = b.px(7.0);
        b.fill(
            Rect::new(tx, r.top + (r.height() - d) / 2.0, d, d),
            d / 2.0,
            color,
        );
        tx += d + b.px(6.0);
    }
    text(
        b,
        Rect::new(tx, r.top, (r.right - tx - b.px(8.0)).max(0.0), r.height()),
        label,
        12.0,
        if active { 600 } else { 500 },
        if active || hot { p.ink1 } else { p.ink2 },
        if dot.is_some() {
            Align::Start
        } else {
            Align::Center
        },
    );
    b.hit_checked(
        k,
        r,
        Role::RadioButton,
        label,
        Some(active),
        action,
        Behavior::Click,
    );
    b.focus_ring(k, r, rad);
}

/// Draw the display picker strip at the left of a stage header; returns its right edge.
fn display_chips(app: &App, b: &mut B, area: Rect, show_counts: bool) -> f32 {
    if app.monitors.len() < 2 { return area.left; }
    let order = display_order(app);
    let mut chips = Vec::new();
    let mut cx = area.left;
    let style = font(b, 12.0, 600);
    let layout = show_counts.then(|| crate::editing::widgets::layout(app));
    let devices: Vec<String> = app.monitors.iter().map(|m| m.device.clone()).collect();
    let primary = app.monitors.iter().position(|m| m.primary).unwrap_or(0);
    for &index in &order {
        let Some(monitor) = app.monitors.get(index) else {
            continue;
        };
        let label = if show_counts {
            let count = layout.as_ref().map_or(0, |l| {
                l.instances
                    .iter()
                    .filter(|i| {
                        glaze_widgets::layout::show_on(&i.monitor, &devices, primary)
                            == Some(monitor.device.as_str())
                    })
                    .count()
            });
            format!("{} ({count})", display_name(app, index))
        } else {
            format!(
                "{} · {}×{}",
                display_name(app, index),
                monitor.rect.width,
                monitor.rect.height
            )
        };
        let w = b.measure(&label, &style).0 + b.px(22.0);
        let r = Rect::new(cx, area.top, w, area.height());
        chips.push((index, label, r));
        cx = r.right + b.px(6.0);
    }
    if cx - b.px(6.0) > area.right {
        let selected = display_name(app, app.nav.display);
        let width = super::controls::dropdown(
            b, key("stage-displays"), area.left, area.top, "Display", &selected,
            Action::Choose(crate::actions::Choices {
                edit: crate::actions::Edit::new(DocId::Studio, "/panel/display", "Display"),
                current: Some(serde_json::json!(app.nav.display)),
                options: chips.into_iter().map(|(i, label, _)| (serde_json::json!(i), label)).collect(),
            }),
        );
        return area.left + width;
    }
    for (index, label, r) in chips {
        stage_chip(
            b,
            r,
            key(("stage-display", index)),
            &label,
            app.nav.display == index,
            None,
            Action::Panel(Command::Display(index)),
        );
    }
    cx
}

/// Draw the wallpaper backdrop inside a rounded viewport frame with a crisp border.
fn wallpaper_frame(app: &App, b: &mut B, frame: Rect, rad: f32) {
    b.fill(frame, rad, b.p.well);
    if let Some(image) = specimens::wallpaper(app) {
        crate::stage::image_round(b, frame, &image, 1.0, rad);
    } else {
        b.icon(frame, glyph::WALLPAPERS, 28.0, b.p.ink3);
    }
    b.stroke(frame, rad, b.px(1.0), b.p.line);
}

/// The chosen display's desktop, drawn with the shell's own code: wallpaper, bars and widgets.
/// `wide` is how many pixels of a bar go in the frame's width. `each` hears of every widget as
/// it is drawn, with its name. Returns where the top bar and the dock are.
pub(crate) fn desktop(
    app: &App,
    b: &mut B,
    frame: Rect,
    rad: f32,
    wide: u32,
    mut each: impl FnMut(&mut B, &glaze_widgets::layout::Instance, &str, Rect),
) -> (Option<Rect>, Option<Rect>) {
    wallpaper_frame(app, b, frame, rad);
    let raw_bars = super::editors::preview_bars(app);
    let bars = specimens::live_bars(app, b, frame, &raw_bars, None, wide, false);

    // Live widgets placed at their real grid cells.
    let layout = crate::editing::widgets::layout(app);
    let Some(monitor) = app.display() else { return (bars.top, bars.dock) };
    let grid = crate::stage::grid_for(&layout, monitor);
    let sx = frame.width() / monitor.rect.width.max(1) as f32;
    let sy = frame.height() / monitor.rect.height.max(1) as f32;
    let dpi = monitor.dpi as f32 / 96.0;
    let work_ox = (monitor.work.x - monitor.rect.x) as f32;
    let work_oy = (monitor.work.y - monitor.rect.y) as f32;
    let min_y = bars.top.map_or(frame.top + b.px(6.0), |tr| tr.bottom + b.px(5.0));
    let max_y = bars.dock.map_or(frame.bottom - b.px(6.0), |dr| dr.top - b.px(5.0));
    // If monitor.work does not yet exclude the top bar, shift grid rows below it.
    let natural_row0 = frame.top + (work_oy + grid.rect([0, 0], [1, 1]).y as f32 * dpi) * sy;
    let extra_y = (min_y - natural_row0).max(0.0);
    let widget_bounds = Rect::new(
        frame.left + b.px(6.0),
        min_y,
        (frame.width() - b.px(12.0)).max(0.0),
        (max_y - min_y).max(0.0),
    );
    for instance in &crate::editing::widgets::here(app, &layout) {
        let Some(installed) = app.registry.get(&instance.widget) else {
            continue;
        };
        let cell_rect = grid.rect(instance.cell, instance.size);
        let tile = Rect::new(
            frame.left + (work_ox + cell_rect.x as f32 * dpi) * sx,
            frame.top + extra_y + (work_oy + cell_rect.y as f32 * dpi) * sy,
            (cell_rect.width as f32 * dpi * sx).max(b.px(24.0)),
            (cell_rect.height as f32 * dpi * sy).max(b.px(20.0)),
        )
        .intersect(widget_bounds);
        if tile.width() <= 4.0 || tile.height() <= 4.0 {
            continue;
        }
        super::editors::widgets::face(app, b, instance, &installed.manifest, "", "", tile);
        each(b, instance, &installed.manifest.name, tile);
    }
    (bars.top, bars.dock)
}

/// Home stage: interactive desktop overview (wallpaper + live bars + clickable widgets)
/// above a quick recent-wallpapers strip.
fn home_stage(app: &App, b: &mut B, viewport: Rect) -> f32 {
    let p = *b.p;
    let bar_h = height(b, 30.0);
    let header_y = viewport.top;
    let left_end = display_chips(app, b, Rect::new(viewport.left, header_y, viewport.width() - b.px(12.0), bar_h), false);

    // Quick glance badges on the right of the header: current Look and Bar preset.
    let look_name = super::editors::style_name(
        app.get(DocId::Config, "/look/style")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default(),
    );
    let bar_name = super::editors::bar_design_name(app, None);
    let chip_style = font(b, 12.0, 500);
    let mut rx = viewport.right;
    for (id, label, page) in [
        ("home-bar-chip", format!("Bars · {bar_name}"), Page::Bars),
        ("home-look-chip", format!("Look · {look_name}"), Page::Look),
    ] {
        let w = b.measure(&label, &chip_style).0 + b.px(20.0);
        if rx - w < left_end + b.px(8.0) {
            break;
        }
        rx -= w;
        stage_chip(
            b,
            Rect::new(rx, header_y, w, bar_h),
            key(id),
            &label,
            false,
            None,
            Action::Panel(Command::Open(page)),
        );
        rx -= b.px(6.0);
    }

    let recent = crate::editing::home::recent(app);
    let strip_h = if recent.is_empty() {
        0.0
    } else {
        height(b, 118.0)
    };
    let preview_top = header_y + bar_h + b.px(12.0);
    let preview_avail = Rect::new(
        viewport.left,
        preview_top,
        viewport.width(),
        (viewport.bottom - preview_top - strip_h - if strip_h > 0.0 { b.px(14.0) } else { 0.0 })
            .max(b.px(160.0)),
    );
    let frame = crate::stage::frame(app, preview_avail);
    let rad = b.px(radius::CARD);

    // Clipped interactive desktop composition.
    let start_ops = b.list.ops.len();
    let (top_rect, dock_rect) = desktop(app, b, frame, rad, 1440, |b, instance, name, tile| {
        let k = key(("home-stage-widget", instance.instance.as_str()));
        if b.hovered(k) {
            b.stroke(
                tile.inflate(b.px(1.5)),
                b.px(radius::MEDIUM),
                b.px(1.5),
                hex(0xffffff).with_alpha(0.85),
            );
        }
        b.hit(
            k,
            tile,
            Role::Button,
            &format!("Edit {name} widget"),
            Action::SelectWidget(Some(instance.instance.clone())),
            Behavior::Click,
        );
        b.focus_ring(k, tile, b.px(radius::MEDIUM));
    });
    let ops = b.list.ops.split_off(start_ops);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: frame,
        radius: rad,
        ops: ops.into(),
    });
    b.stroke(frame, rad, b.px(1.0), p.line);

    // Clickable bar hit overlays on top bar and dock.
    if let Some(tr) = top_rect {
        let k = key("home-stage-top");
        if b.hovered(k) {
            b.stroke(
                tr.inflate(-b.px(1.0)),
                b.px(radius::SMALL),
                b.px(1.5),
                hex(0xffffff).with_alpha(0.75),
            );
        }
        b.hit(
            k,
            tr,
            Role::Button,
            "Configure top bar",
            Action::Panel(Command::Open(Page::Top)),
            Behavior::Click,
        );
        b.focus_ring(k, tr, b.px(radius::SMALL));
    }
    if let Some(dr) = dock_rect {
        let k = key("home-stage-dock");
        if b.hovered(k) {
            b.stroke(
                dr.inflate(-b.px(1.0)),
                b.px(radius::SMALL),
                b.px(1.5),
                hex(0xffffff).with_alpha(0.75),
            );
        }
        b.hit(
            k,
            dr,
            Role::Button,
            "Configure dock",
            Action::Panel(Command::Open(Page::Dock)),
            Behavior::Click,
        );
        b.focus_ring(k, dr, b.px(radius::SMALL));
    }

    // Recent wallpapers quick-switch strip at bottom of Home stage.
    if !recent.is_empty() {
        let strip_top = viewport.bottom - strip_h;
        let head_h = height(b, 22.0);
        text(
            b,
            Rect::new(viewport.left, strip_top, viewport.width() - b.px(120.0), head_h),
            "Recent wallpapers",
            12.0,
            600,
            p.ink3,
            Align::Start,
        );
        let all_label = "All wallpapers";
        let all_w = b.measure(all_label, &font(b, 12.0, 500)).0 + b.px(24.0);
        let all_rect = Rect::new(viewport.right - all_w, strip_top - b.px(2.0), all_w, height(b, 24.0));
        let all_key = key("home-stage-all-wallpapers");
        b.wash(all_key, all_rect, b.px(radius::SMALL));
        text(
            b,
            Rect::new(all_rect.left, all_rect.top, all_rect.width() - b.px(14.0), all_rect.height()),
            all_label,
            12.0,
            500,
            if b.hovered(all_key) { p.ink1 } else { p.ink2 },
            Align::End,
        );
        b.icon(
            Rect::new(all_rect.right - b.px(14.0), all_rect.top, b.px(12.0), all_rect.height()),
            glyph::CHEVRON_RIGHT,
            11.0,
            p.ink3,
        );
        b.hit(
            all_key,
            all_rect,
            Role::Button,
            "All wallpapers",
            Action::Panel(Command::Open(Page::Wallpapers)),
            Behavior::Click,
        );
        b.focus_ring(all_key, all_rect, b.px(radius::SMALL));

        let cards_top = strip_top + head_h + b.px(8.0);
        let gap = b.px(10.0);
        let cols = ((viewport.width() + gap) / b.px(138.0))
            .floor()
            .clamp(3.0, 6.0) as usize;
        let count = recent.len().min(cols);
        let card_w = (viewport.width() - gap * (cols as f32 - 1.0)) / cols as f32;
        let pic_h = (card_w * 9.0 / 16.0).min(strip_h - head_h - b.px(30.0));
        for (slot, &idx) in recent.iter().take(count).enumerate() {
            let wp = &app.library.items[idx];
            let x = viewport.left + slot as f32 * (card_w + gap);
            let pic = Rect::new(x, cards_top, card_w, pic_h);
            let k = key(("home-recent-wp", idx));
            super::controls::card_picture(b, pic, b.hovered(k), |b, r| {
                b.fill(r, 0.0, p.fill);
                if let Some(path) = wp.preview.as_ref().or(wp.video.as_ref())
                    && let Some(img) = app
                        .images
                        .borrow_mut()
                        .get(path, (r.width() as u32, r.height() as u32))
                {
                    crate::stage::image_round(b, r, &img, 1.0, 0.0);
                } else {
                    b.icon(r, glyph::WALLPAPERS, 18.0, p.ink3);
                }
            });
            if wp.active {
                super::controls::card_selection(b, pic);
                super::controls::applied_badge(b, pic);
            }
            text(
                b,
                Rect::new(x, pic.bottom + b.px(5.0), card_w, height(b, 16.0)),
                &wp.name,
                11.5,
                if wp.active { 600 } else { 400 },
                if wp.active { p.ink1 } else { p.ink2 },
                Align::Start,
            );
            let hit_rect = Rect::new(x, cards_top, card_w, pic_h + height(b, 22.0));
            b.hit_checked(
                k,
                hit_rect,
                Role::RadioButton,
                &wp.name,
                Some(wp.active),
                Action::UseWallpaper(idx),
                Behavior::Click,
            );
            b.focus_ring(k, pic, b.px(radius::MEDIUM));
        }
    }

    viewport.bottom
}

/// Look stage: Scope + Reset controls above a 1:1 live specimen board showing the active
/// material on a real Top bar, live Glass Weather card, live Controls/Accent card, and Dock.
fn look_stage(app: &App, b: &mut B, viewport: Rect) -> f32 {
    let p = *b.p;
    let bar_h = height(b, 30.0);
    let header_y = viewport.top;
    let wp = super::wallpaper_look::target(app);

    if wp.is_some() {
        let labels = ["Your look", "This wallpaper's"];
        let w = b.segmented_width(&labels).max(b.px(230.0)).min(viewport.width() * 0.55);
        let r = Rect::new(viewport.left, header_y, w, bar_h);
        b.segmented(
            key("stage-look-scope"),
            r,
            &labels,
            Some(usize::from(app.nav.look_theme)),
            "Look scope",
            true,
            |i| Action::Panel(Command::Scope(i == 1)),
        );
        b.stroke(r, b.control_radius(r), b.px(1.0), p.line);
    } else {
        text(
            b,
            Rect::new(viewport.left, header_y, b.px(200.0), bar_h),
            "Live material preview",
            12.0,
            600,
            p.ink3,
            Align::Start,
        );
    }

    let reset_label = if app.nav.look_theme {
        "Reset to defaults"
    } else {
        "Reset to wallpaper"
    };
    let reset_w = b.measure(reset_label, &font(b, 13.0, 500)).0 + b.px(48.0);
    button(
        b,
        Rect::new(viewport.right - reset_w, header_y, reset_w, bar_h),
        reset_label,
        Some(glyph::RESET),
        false,
        !app.nav.look_theme || wp.is_some_and(|w| w.editable()),
        if app.nav.look_theme {
            wp.map_or(Action::None, |wallpaper| {
                super::wallpaper_look::style_action(
                    wallpaper,
                    super::wallpaper_look::selected(&super::saving::theme_value(app, wallpaper))
                        .unwrap_or_default(),
                )
            })
        } else {
            Action::LookReset
        },
    );

    let footer_h = height(b, 26.0);
    let board = Rect::new(
        viewport.left,
        header_y + bar_h + b.px(12.0),
        viewport.width(),
        (viewport.bottom - (header_y + bar_h + b.px(12.0)) - footer_h - b.px(8.0)).max(b.px(220.0)),
    );
    let rad = b.px(radius::CARD);

    // Resolve the live MaterialSample from either User Look or Wallpaper Look.
    let (sample, wp_override) = if app.nav.look_theme
        && let Some(wallpaper) = wp
    {
        let theme = super::saving::theme_value(app, wallpaper);
        (super::wallpaper_look::sample(app, &theme), Some(wallpaper))
    } else {
        let style: Style = app
            .get(DocId::Config, "/look/style")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        (MaterialSample::look(app, style, true), None)
    };

    let start_ops = b.list.ops.len();
    b.fill(board, rad, p.well);
    if let Some(image) = wp_override
        .and_then(|w| specimens::wallpaper_image(app, w))
        .or_else(|| specimens::wallpaper(app))
    {
        crate::stage::image_round(b, board, &image, 1.0, rad);
    }

    // Live Top bar & Dock framed inside the specimen board.
    let raw_bars = super::editors::preview_bars(app);
    let _ = specimens::live_bars(app, b, board, &raw_bars, None, 1180, false);

    // Center 1:1 specimen cards over real optical glass/solid material.
    let pad_x = b.px(24.0);
    let gap = b.px(18.0);
    let inner_w = (board.width() - pad_x * 2.0).max(b.px(200.0));
    let two_up = inner_w >= b.px(480.0);
    let card_w = if two_up {
        ((inner_w - gap) / 2.0).min(b.px(320.0))
    } else {
        inner_w.min(b.px(320.0))
    };
    let card_h = (board.height() * 0.44).clamp(b.px(148.0), b.px(210.0));
    let total_w = if two_up { card_w * 2.0 + gap } else { card_w };
    let cards_x = board.left + (board.width() - total_w) / 2.0;
    let cards_y = board.top + (board.height() - card_h) / 2.0 - b.px(4.0);

    // Card 1: Live Weather widget on the active material.
    let card1 = Rect::new(cards_x, cards_y, card_w, card_h);
    specimens::glass_plate(app, b, board, card1, sample, wp_override, |b, plate| {
        if let Some(widget) = app.registry.get("weather") {
            let instance = glaze_widgets::layout::Instance {
                instance: "look-stage-weather".into(),
                widget: "weather".into(),
                monitor: String::new(),
                cell: [0, 0],
                size: [3, 2],
                settings: Default::default(),
                appearance: glaze_theme::Appearance {
                    surface: Some(glaze_theme::Surface::None),
                    text: Some(if specimens::desktop_dark(app) {
                        glaze_theme::TextTone::Light
                    } else {
                        glaze_theme::TextTone::Dark
                    }),
                    ..Default::default()
                },
            };
            super::editors::widgets::face(
                app,
                b,
                &instance,
                &widget.manifest,
                "",
                "",
                plate.inflate(-b.px(6.0)),
            );
        }
    });

    // Card 2: Live Accent, Controls & Typography specimen on the same material.
    if two_up {
        let card2 = Rect::new(card1.right + gap, cards_y, card_w, card_h);
        let dark_desktop = specimens::desktop_dark(app);
        let accent = specimens::highlight_color(app, specimens::surface_color(app, sample));
        let on_accent = glaze_ui::theme::on(accent);
        let ink1 = if dark_desktop {
            hex(0xf5f7fa)
        } else {
            hex(0x111318)
        };
        let ink2 = ink1.with_alpha(0.78);
        let track_bg = if dark_desktop {
            Rgba::new(1.0, 1.0, 1.0, 0.16)
        } else {
            Rgba::new(0.0, 0.0, 0.0, 0.12)
        };
        specimens::glass_plate(app, b, board, card2, sample, wp_override, |b, plate| {
            let inset = b.px(16.0);
            let x = plate.left + inset;
            let w = plate.width() - inset * 2.0;
            let mut y = plate.top + inset;
            text(
                b,
                Rect::new(x, y, w, height(b, 20.0)),
                super::editors::style_name(sample.style),
                14.0,
                600,
                ink1,
                Align::Start,
            );
            y += height(b, 20.0);
            text(
                b,
                Rect::new(x, y, w, height(b, 16.0)),
                if dark_desktop {
                    "Dark desktop surface"
                } else {
                    "Light desktop surface"
                },
                11.5,
                400,
                ink2,
                Align::Start,
            );
            y += height(b, 26.0);

            // Accent chip + live toggle switch.
            let chip = Rect::new(x, y, b.px(88.0), b.px(26.0));
            b.fill(chip, b.px(radius::CONTROL), accent.with_alpha(0.24));
            b.stroke(chip, b.px(radius::CONTROL), b.px(1.0), accent.with_alpha(0.55));
            text(b, chip, "Selected", 12.0, 600, ink1, Align::Center);

            let sw = Rect::new(plate.right - inset - b.px(38.0), y + b.px(3.0), b.px(38.0), b.px(20.0));
            b.fill(sw, b.px(10.0), accent);
            b.fill(
                Rect::new(sw.right - b.px(18.0), sw.top + b.px(2.0), b.px(16.0), b.px(16.0)),
                b.px(8.0),
                on_accent,
            );
            y += b.px(38.0);

            // Live accent slider / progress track.
            let track = Rect::new(x, y + b.px(6.0), w, b.px(6.0));
            b.fill(track, b.px(3.0), track_bg);
            let fill_w = w * 0.68;
            b.fill(Rect::new(track.left, track.top, fill_w, track.height()), b.px(3.0), accent);
            let knob = Rect::new(track.left + fill_w - b.px(7.0), track.top - b.px(4.0), b.px(14.0), b.px(14.0));
            b.fill(knob, b.px(7.0), accent);
            b.fill(knob.inflate(-b.px(3.0)), b.px(4.0), on_accent);
            y += b.px(24.0);

            // Secondary quiet metadata line.
            if y + height(b, 16.0) <= plate.bottom - b.px(8.0) {
                text(
                    b,
                    Rect::new(x, y, w, height(b, 16.0)),
                    &format!(
                        "Clarity {:.0}% · Blur {:.0}px · Corners {:.0}px",
                        sample.clarity * 100.0,
                        sample.blur,
                        sample.radius
                    ),
                    11.0,
                    400,
                    ink2,
                    Align::Start,
                );
            }
        });
    }

    let ops = b.list.ops.split_off(start_ops);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: board,
        radius: rad,
        ops: ops.into(),
    });
    b.stroke(board, rad, b.px(1.0), p.line);

    // Footer status summary below the specimen board.
    let summary = format!(
        "{} · {} · Clarity {:.0}% · Blur {:.0}px · Corners {:.0}px",
        super::editors::style_name(sample.style),
        if specimens::desktop_dark(app) {
            "Dark"
        } else {
            "Light"
        },
        sample.clarity * 100.0,
        sample.blur,
        sample.radius
    );
    text(
        b,
        Rect::new(viewport.left, board.bottom + b.px(8.0), viewport.width(), footer_h),
        &summary,
        12.0,
        400,
        p.ink3,
        Align::Start,
    );
    viewport.bottom
}

/// Windows look preview stage (wraps existing `specimens::window_stage` in a clean bordered mat).
fn windows_stage(app: &App, b: &mut B, viewport: Rect) {
    let rad = b.px(radius::CARD);
    let start = b.list.ops.len();
    specimens::window_stage(app, b, viewport);
    let ops = b.list.ops.split_off(start);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: viewport,
        radius: rad,
        ops: ops.into(),
    });
    b.stroke(viewport, rad, b.px(1.0), b.p.line);
    b.hit(
        key("window-look-preview"),
        viewport,
        Role::Image,
        "Windows look preview",
        Action::None,
        Behavior::Click,
    );
}

/// Widgets stage: multi-monitor display map with faint snap grid, clickable live widgets,
/// selection outline, and quick nudge/duplicate/remove toolbar for the selected widget.
fn widgets_stage(app: &App, b: &mut B, viewport: Rect) -> f32 {
    let p = *b.p;
    let bar_h = height(b, 30.0);
    let header_y = viewport.top;

    let add_label = "Add widget";
    let add_w = b.measure(add_label, &font(b, 13.0, 500)).0 + b.px(48.0);
    display_chips(app, b, Rect::new(viewport.left, header_y, viewport.width() - add_w - b.px(12.0), bar_h), true);
    button(
        b,
        Rect::new(viewport.right - add_w, header_y, add_w, bar_h),
        add_label,
        Some(glyph::ADD),
        true,
        true,
        Action::Panel(Command::Open(Page::AddWidget)),
    );

    let footer_h = height(b, 38.0);
    let map_top = header_y + bar_h + b.px(12.0);
    let map_avail = Rect::new(
        viewport.left,
        map_top,
        viewport.width(),
        (viewport.bottom - map_top - footer_h - b.px(10.0)).max(b.px(160.0)),
    );
    let frame = crate::stage::frame(app, map_avail);
    let rad = b.px(radius::CARD);

    let layout = crate::editing::widgets::layout(app);
    let items = crate::editing::widgets::here(app, &layout);
    let selected_id = app.nav.widget.as_deref();

    let start_ops = b.list.ops.len();
    wallpaper_frame(app, b, frame, rad);

    // Subtle desktop grid lines showing snap columns and rows.
    if let Some(monitor) = app.display() {
        let inner = frame.inflate(-b.px(8.0));
        let grid = crate::stage::grid_for(&layout, monitor);
        let mon_w = monitor.rect.width.max(1) as f32;
        let mon_h = monitor.rect.height.max(1) as f32;
        let sx = inner.width() / mon_w;
        let sy = inner.height() / mon_h;
        let dpi = monitor.dpi as f32 / 96.0;
        let work_ox = (monitor.work.x - monitor.rect.x) as f32;
        let work_oy = (monitor.work.y - monitor.rect.y) as f32;
        let grid_ink = Rgba::new(1.0, 1.0, 1.0, 0.07);
        for col in 0..=grid.cols {
            let gx = if col < grid.cols {
                grid.rect([col, 0], [1, 1]).x
            } else {
                let last = grid.rect([col.saturating_sub(1), 0], [1, 1]);
                last.x + last.width
            };
            let x = inner.left + (work_ox + gx as f32 * dpi) * sx;
            if x > inner.left + 2.0 && x < inner.right - 2.0 {
                b.vline(x, inner.top + b.px(2.0), inner.bottom - b.px(2.0), grid_ink);
            }
        }
        for row in 0..=grid.rows {
            let gy = if row < grid.rows {
                grid.rect([0, row], [1, 1]).y
            } else {
                let last = grid.rect([0, row.saturating_sub(1)], [1, 1]);
                last.y + last.height
            };
            let y = inner.top + (work_oy + gy as f32 * dpi) * sy;
            if y > inner.top + 2.0 && y < inner.bottom - 2.0 {
                b.hline(inner.left + b.px(2.0), inner.right - b.px(2.0), y, grid_ink);
            }
        }

        // Empty canvas click deselects back to the Widgets list.
        b.hit(
            key("widgets-stage-bg"),
            frame,
            Role::Pane,
            "Desktop grid",
            Action::SelectWidget(None),
            Behavior::Click,
        );

        for instance in &items {
            let Some(installed) = app.registry.get(&instance.widget) else {
                continue;
            };
            let cell_rect = grid.rect(instance.cell, instance.size);
            let tile = Rect::new(
                inner.left + (work_ox + cell_rect.x as f32 * dpi) * sx,
                inner.top + (work_oy + cell_rect.y as f32 * dpi) * sy,
                (cell_rect.width as f32 * dpi * sx).max(b.px(28.0)),
                (cell_rect.height as f32 * dpi * sy).max(b.px(24.0)),
            )
            .intersect(inner);
            if tile.width() <= 4.0 || tile.height() <= 4.0 {
                continue;
            }
            let is_selected = selected_id == Some(instance.instance.as_str());
            let k = key(("widgets-stage-item", instance.instance.as_str()));
            super::editors::widgets::face(app, b, instance, &installed.manifest, "", "", tile);
            if is_selected {
                b.stroke(
                    tile.inflate(b.px(2.0)),
                    b.px(radius::MEDIUM + 2.0),
                    b.px(2.0),
                    hex(0xffffff),
                );
                // Corner bracket dots on the selected widget.
                let dot = b.px(6.0);
                for (cx, cy) in [
                    (tile.left - b.px(2.0), tile.top - b.px(2.0)),
                    (tile.right + b.px(2.0), tile.top - b.px(2.0)),
                    (tile.left - b.px(2.0), tile.bottom + b.px(2.0)),
                    (tile.right + b.px(2.0), tile.bottom + b.px(2.0)),
                ] {
                    b.fill(
                        Rect::new(cx - dot / 2.0, cy - dot / 2.0, dot, dot),
                        dot / 2.0,
                        hex(0xffffff),
                    );
                }
            } else if b.hovered(k) {
                b.stroke(
                    tile.inflate(b.px(1.5)),
                    b.px(radius::MEDIUM + 1.5),
                    b.px(1.5),
                    hex(0xffffff).with_alpha(0.75),
                );
            }
            b.hit_checked(
                k,
                tile,
                Role::RadioButton,
                &format!(
                    "{} ({}×{})",
                    installed.manifest.name, instance.size[0], instance.size[1]
                ),
                Some(is_selected),
                Action::SelectWidget(Some(instance.instance.clone())),
                Behavior::Click,
            );
            b.focus_ring(k, tile, b.px(radius::MEDIUM));
        }
    }

    if items.is_empty() {
        let pill = Rect::new(
            frame.left + (frame.width() - b.px(220.0)) / 2.0,
            frame.top + (frame.height() - height(b, 32.0)) / 2.0,
            b.px(220.0),
            height(b, 32.0),
        );
        b.fill(pill, b.px(radius::CONTROL), p.panel.with_alpha(0.9));
        b.stroke(pill, b.px(radius::CONTROL), b.px(1.0), p.line);
        text(b, pill, "No widgets on this display", 12.0, 500, p.ink2, Align::Center);
    }

    let ops = b.list.ops.split_off(start_ops);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: frame,
        radius: rad,
        ops: ops.into(),
    });
    b.stroke(frame, rad, b.px(1.0), p.line);

    // Bottom quick-action bar: nudge/duplicate/remove when a widget is selected.
    let footer = Rect::new(viewport.left, viewport.bottom - footer_h, viewport.width(), footer_h);
    if let Some(instance) = selected_id.and_then(|id| layout.get(id)) {
        let name = app
            .registry
            .get(&instance.widget)
            .map_or(instance.widget.as_str(), |w| w.manifest.name.as_str());
        let info = format!(
            "{name} · Col {}, Row {} · {}×{}",
            instance.cell[0] + 1,
            instance.cell[1] + 1,
            instance.size[0],
            instance.size[1]
        );
        b.fill(footer, b.px(radius::CONTROL), p.panel);
        b.stroke(footer, b.px(radius::CONTROL), b.px(1.0), p.line);
        let btn_s = b.px(26.0);
        let by = footer.top + (footer.height() - btn_s) / 2.0;
        let mut rx = footer.right - b.px(8.0);
        for (icon, label, action) in [
            (glyph::DELETE, "Remove widget", Action::RemoveWidget),
            (glyph::COPY, "Duplicate widget", Action::DuplicateWidget),
            (glyph::CHEVRON_RIGHT, "Move right", Action::Panel(Command::MoveWidget(1, 0))),
            (glyph::CHEVRON_DOWN, "Move down", Action::Panel(Command::MoveWidget(0, 1))),
            (glaze_ui::icons::Icon::ChevronUp.into(), "Move up", Action::Panel(Command::MoveWidget(0, -1))),
            (glyph::CHEVRON_LEFT, "Move left", Action::Panel(Command::MoveWidget(-1, 0))),
        ] {
            rx -= btn_s;
            icon_button(b, Rect::new(rx, by, btn_s, btn_s), icon, label, true, action);
            rx -= b.px(2.0);
        }
        text(
            b,
            Rect::new(footer.left + b.px(12.0), footer.top, (rx - footer.left - b.px(16.0)).max(0.0), footer.height()),
            &info,
            12.0,
            500,
            p.ink2,
            Align::Start,
        );
    } else {
        text(
            b,
            footer,
            "Click a widget on the map to configure it, or use Arrange on desktop to drag freely.",
            12.0,
            400,
            p.ink3,
            Align::Start,
        );
    }
    viewport.bottom
}

/// Bars stage: bar section tabs + display scope chips, "Folded Desktop" 1:1 live preview
/// (with clickable Top bar, Dock, and individual rendered modules), and a live Preset strip.
fn bars_stage(app: &App, b: &mut B, viewport: Rect, page: Page) -> f32 {
    let p = *b.p;
    let bar_h = height(b, 30.0);
    // Selection and keyboard rings extend outside the cards. Keep them inside
    // the scroll clip and clear of the scrollbar's 11 DIP pointer target.
    let inset = b.px(6.0);
    let left = viewport.left + inset;
    let content_right = viewport.right - inset - b.px(12.0);
    let content_w = (content_right - left).max(1.0);
    let mut header_y = viewport.top + inset;

    // Left: quick bar section tabs (Overview | Top bar | Dock | Panels | Designs).
    let active_tab = match page {
        Page::Top | Page::Module | Page::AddModule if app.nav.bar != Some(Bar::Dock) => Page::Top,
        Page::Dock | Page::Module | Page::AddModule => Page::Dock,
        Page::Panels | Page::BarPanel => Page::Panels,
        Page::BarDesign => Page::BarDesign,
        _ => Page::Bars,
    };
    let mut cx = left;
    let tab_style = font(b, 12.0, 600);
    let gap = b.px(6.0);
    for (tab_page, label) in [
        (Page::Bars, "Overview"),
        (Page::Top, "Top bar"),
        (Page::Dock, "Dock"),
        (Page::Panels, "Panels"),
        (Page::BarDesign, "Designs"),
    ] {
        let w = b.measure(label, &tab_style).0.ceil() + b.px(20.0);
        if cx > left && cx + w > content_right {
            cx = left;
            header_y += bar_h + gap;
        }
        let r = Rect::new(cx, header_y, w, bar_h);
        stage_chip(
            b,
            r,
            key(("bars-stage-tab", tab_page)),
            label,
            active_tab == tab_page,
            None,
            if tab_page == Page::BarDesign {
                Action::Panel(Command::Design(None))
            } else {
                Action::Panel(Command::Open(tab_page))
            },
        );
        cx = r.right + gap;
    }

    // Right: Display scope chips (All displays | Left | Right) when multiple monitors exist.
    if app.monitors.len() > 1 && !matches!(page, Page::Panels | Page::BarPanel) {
        let split = app.docs.split_bars();
        let scopes: Vec<_> = std::iter::once(None)
            .chain(display_order(app).into_iter().map(Some))
            .map(|index| {
                let label = index.map_or_else(|| "All displays".to_owned(), |i| display_name(app, i));
                let width = b.measure(&label, &tab_style).0.ceil() + b.px(20.0);
                (index, label, width)
            })
            .collect();
        let width = scopes.iter().map(|(_, _, w)| w + gap).sum::<f32>() - gap;
        if content_right - width >= cx + gap {
            cx = content_right - width;
        } else {
            cx = left;
            header_y += bar_h + b.px(10.0);
        }
        for (index, label, w) in scopes {
            if cx > left && cx + w > content_right + 0.5 {
                cx = left;
                header_y += bar_h + gap;
            }
            stage_chip(
                b,
                Rect::new(cx, header_y, w, bar_h),
                index.map_or_else(|| key("bars-scope-all"), |i| key(("bars-scope-display", i))),
                &label,
                index == split.then_some(app.nav.display),
                None,
                Action::Panel(Command::BarScope(index)),
            );
            cx += w + gap;
        }
    }

    // "Folded Desktop" 1:1 live preview viewport.
    let fold_top = header_y + bar_h + b.px(12.0);
    let show_presets = page != Page::BarDesign && viewport.bottom - fold_top >= b.px(360.0);
    let hint_h = height(b, 20.0);
    let fold_h = if show_presets {
        ((viewport.bottom - fold_top) * 0.48).clamp(b.px(180.0), b.px(260.0))
    } else {
        (viewport.bottom - fold_top - hint_h - b.px(20.0)).max(b.px(180.0))
    };
    let fold = Rect::new(left, fold_top, content_w, fold_h);
    let rad = b.px(radius::CARD);

    let start_ops = b.list.ops.len();
    wallpaper_frame(app, b, fold, rad);

    let raw_bars = super::editors::preview_bars(app);
    let bars = specimens::live_bars(app, b, fold, &raw_bars, None, 1120, false);
    let (top_rect, dock_rect, module_hits) = (bars.top, bars.dock, bars.modules);

    // Calm middle status pills inside the folded desktop band.
    let top_on = top_rect.is_some();
    let dock_on = dock_rect.is_some();
    let mid_y = fold.top + (fold.height() - height(b, 26.0)) / 2.0;
    let pill_gap = b.px(10.0);
    let pill_w = height(b, 110.0).min((fold.width() - pill_gap - b.px(16.0)) / 2.0);
    let pills_x = fold.left + (fold.width() - pill_w * 2.0 - pill_gap) / 2.0;
    for (idx, (label, on, target_page)) in [
        (if top_on { "Top bar · On" } else { "Top bar · Off" }, top_on, Page::Top),
        (if dock_on { "Dock · On" } else { "Dock · Off" }, dock_on, Page::Dock),
    ]
    .into_iter()
    .enumerate()
    {
        let r = Rect::new(pills_x + idx as f32 * (pill_w + pill_gap), mid_y, pill_w, height(b, 26.0));
        let k = key(("bars-fold-pill", idx));
        let active = active_tab == target_page;
        let hot = active || b.hovered(k);
        b.fill(r, b.px(radius::CONTROL), p.panel.with_alpha(if hot { 0.96 } else { 0.82 }));
        b.stroke(r, b.px(radius::CONTROL), b.px(1.0), if hot { p.ink1 } else { p.line });
        let dot = b.px(6.0);
        b.fill(
            Rect::new(r.left + b.px(10.0), r.top + (r.height() - dot) / 2.0, dot, dot),
            dot / 2.0,
            if on { status_ok(p.dark) } else { status_warn(p.dark) },
        );
        text(
            b,
            Rect::new(r.left + b.px(22.0), r.top, r.width() - b.px(28.0), r.height()),
            label,
            11.5,
            if active { 600 } else { 500 },
            p.ink1,
            Align::Start,
        );
        b.hit(k, r, Role::Button, label, Action::Panel(Command::Open(target_page)), Behavior::Click);
        b.focus_ring(k, r, b.px(radius::CONTROL));
    }

    // Active highlight ring around whichever bar is open.
    if let Some(tr) = top_rect {
        let k = key("bars-stage-top-hit");
        if active_tab == Page::Top || b.hovered(k) {
            b.stroke(
                tr.inflate(-b.px(1.0)),
                b.px(radius::SMALL),
                b.px(1.5),
                hex(0xffffff).with_alpha(if active_tab == Page::Top { 0.85 } else { 0.5 }),
            );
        }
        b.hit(k, tr, Role::Button, "Edit top bar", Action::Panel(Command::Open(Page::Top)), Behavior::Click);
    }
    if let Some(dr) = dock_rect {
        let k = key("bars-stage-dock-hit");
        if active_tab == Page::Dock || b.hovered(k) {
            b.stroke(
                dr.inflate(-b.px(1.0)),
                b.px(radius::SMALL),
                b.px(1.5),
                hex(0xffffff).with_alpha(if active_tab == Page::Dock { 0.85 } else { 0.5 }),
            );
        }
        b.hit(k, dr, Role::Button, "Edit dock", Action::Panel(Command::Open(Page::Dock)), Behavior::Click);
    }

    // Clickable individual rendered modules overlaid on top of the bar regions.
    for (idx, (mr, label, slot)) in module_hits.into_iter().enumerate() {
        let mr = mr.intersect(fold);
        if mr.width() < 6.0 || mr.height() < 6.0 {
            continue;
        }
        let k = key(("bars-stage-mod", slot.bar, slot.list, slot.index, idx));
        let selected = app.nav.module.as_ref() == Some(&slot);
        if selected || b.hovered(k) {
            b.stroke(
                mr.inflate(-b.px(1.0)),
                b.px(radius::SMALL),
                b.px(1.5),
                hex(0xffffff).with_alpha(if selected { 0.95 } else { 0.7 }),
            );
        }
        b.hit_checked(
            k,
            mr,
            Role::Button,
            &format!("Edit {label} module"),
            Some(selected),
            Action::SelectModule(Some(slot)),
            Behavior::Click,
        );
    }

    let ops = b.list.ops.split_off(start_ops);
    b.list.ops.push(glaze_ui::Op::RoundedClipped {
        rect: fold,
        radius: rad,
        ops: ops.into(),
    });
    b.stroke(fold, rad, b.px(1.0), p.line);

    let mut y = fold.bottom + b.px(14.0);
    if !show_presets {
        text(
            b,
            Rect::new(left, y, content_w, hint_h),
            "Select a bar or module to edit it.",
            12.0,
            400,
            p.ink3,
            Align::Start,
        );
        return (y + hint_h + inset).max(viewport.bottom);
    }

    // Visual Bar Preset Strip directly below the Folded Desktop.
    let target_bar = match active_tab {
        Page::Top => Some(Bar::Top),
        Page::Dock => Some(Bar::Dock),
        _ => None,
    };
    let heading = match target_bar {
        Some(Bar::Top) => "Top bar designs",
        Some(Bar::Dock) => "Dock designs",
        None => "Bar presets",
    };
    let head_h = height(b, 20.0);
    let head = Rect::new(left, y, content_w, head_h);
    if target_bar.is_none() {
        crate::ui::anchor(app, "preset", key("window-stage"), y);
    }
    text(b, head, heading, 13.0, 600, p.ink1, Align::Start);
    let hint = "Hover to preview · Click to apply";
    if b.measure(heading, &font(b, 13.0, 600)).0 + b.measure(hint, &font(b, 12.0, 400)).0 + b.px(16.0) <= content_w {
        text(b, head, hint, 12.0, 400, p.ink3, Align::End);
    }
    y += head_h + b.px(8.0);

    let mut col = Col {
        x: left,
        y,
        w: content_w,
        view: key("window-stage"),
        mark: 0.0,
    };
    super::editors::design_gallery(app, b, &mut col, target_bar, "stage-bar-designs");
    col.y.max(viewport.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_picker_reserves_space_for_add_and_only_shows_real_choices() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1000, 700));
        let mut monitor = app.monitors[0].clone();
        app.run(Action::Panel(Command::Open(Page::Widgets)));
        app.monitors.clear();
        for count in 0..=6 {
            if count > 0 {
                monitor.device = format!("Display {count}");
                monitor.primary = count == 1;
                monitor.rect.x = (count - 1) * 1920;
                app.monitors.push(monitor.clone());
            }
            let built = crate::view::build(&app, &mut ui);
            let stage = key("window-stage");
            let add = built.targets.iter().find(|t| t.scroll == Some(stage)
                && t.action == Action::Panel(Command::Open(Page::AddWidget))).unwrap();
            let mut choices = 0;
            for target in built.targets.iter().filter(|t| t.scroll == Some(stage)) {
                choices += match &target.action {
                    Action::Panel(Command::Display(_)) => 1,
                    Action::Choose(menu) if menu.edit.path.as_ref() == "/panel/display" => menu.options.len(),
                    _ => continue,
                };
                assert!(target.rect.right < add.rect.left);
            }
            assert_eq!(choices, if count < 2 { 0 } else { count as usize });
        }
    }

    #[test]
    fn bar_scopes_and_outer_card_rings_fit_beside_the_scrollbar() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (size, text_scale) in [((960, 640), 1.5), ((1280, 800), 1.0)] {
            let mut app = crate::goldens::window_app(true, &ui, size);
            app.theme.ty.text_scale = text_scale;
            app.run(Action::Panel(Command::Open(Page::Bars)));
            let built = crate::view::build(&app, &mut ui);
            let stage = crate::view::regions(&app).stage.unwrap();
            for scope in [None, Some(0), Some(1)] {
                let action = Action::Panel(Command::BarScope(scope));
                let target = built.targets.iter().find(|target| target.action == action).unwrap();
                assert_eq!(target.visible, Some(target.rect));
            }
            let cards: Vec<_> = built.targets.iter().filter(|target| {
                target.scroll == Some(key("window-stage")) && matches!(target.action, Action::Preset(_))
            }).collect();
            assert!(!cards.is_empty());
            for card in cards {
                let ring = card.rect.inflate(app.px(5.0));
                assert!(ring.left >= stage.left && ring.right <= stage.right - app.px(11.0));
            }
        }
    }
}
