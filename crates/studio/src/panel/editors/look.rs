use glaze_config::look::Style;
use glaze_ui::controls::Align;
use serde_json::{Value, json};

use super::*;
use crate::panel::controls::setting;
use crate::panel::colors::HIGHLIGHTS as COLORS;

pub(super) const STYLES: [(Style, &str, &str); 5] = [
    (Style::Liquid, "Liquid", "Clear glass, bent light"),
    (Style::Oneui, "One UI", "Soft plates, round corners"),
    (Style::Solid, "Solid", "Opaque, quiet edges"),
    (Style::Fluent, "Fluent", "Fine frost, crisp edges"),
    (Style::Mono, "Mono", "Flat tint, no blur"),
];

pub fn view(app: &App, b: &mut B, c: &mut Col) {
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    let wallpaper = crate::panel::wallpaper_look::target(app);
    let subtitle = if app.nav.look_theme {
        format!(
            "The look {} brings",
            wallpaper.map_or("the wallpaper", |w| w.name.as_str())
        )
    } else {
        "Your look".into()
    };
    // In standalone mode, Scope and Reset live in the Look stage header beside this inspector.
    if !windowed {
        let reset_label = if app.nav.look_theme { "Reset to style defaults" } else { "Reset to wallpaper's look" };
        let reset_w = b.measure(reset_label, &crate::panel::controls::font(b, 13.0, 500)).0 + b.px(48.0);
        let reset_y = if wallpaper.is_some() { c.y + b.px(6.0) } else { c.y };
        crate::panel::controls::button(
            b,
            Rect::new(c.right() - reset_w, reset_y, reset_w, b.px(30.0)),
            reset_label,
            Some(glyph::RESET),
            false,
            !app.nav.look_theme || wallpaper.is_some_and(|wallpaper| wallpaper.editable()),
            if app.nav.look_theme {
                wallpaper.map_or(Action::None, |wallpaper| {
                    crate::panel::wallpaper_look::style_action(
                        wallpaper,
                        crate::panel::wallpaper_look::selected(&crate::panel::saving::theme_value(
                            app, wallpaper,
                        ))
                        .unwrap_or_default(),
                    )
                })
            } else {
                Action::LookReset
            },
        );
        page_title(app, b, c, "Look", &subtitle);
        if wallpaper.is_some() {
            let labels = ["Your look", "This wallpaper's"];
            let w = b.segmented_width(&labels).max(b.px(260.0)).min(c.w);
            let r = Rect::new(c.x, c.y + b.px(6.0), w, b.px(30.0));
            b.segmented(
                key("panel-look-scope"),
                r,
                &labels,
                Some(usize::from(app.nav.look_theme)),
                "Look scope",
                true,
                |i| Action::Panel(Command::Scope(i == 1)),
            );
            b.stroke(r, b.control_radius(r), b.px(1.0), b.p.line);
            c.y = r.bottom + b.px(4.0);
        }
    }
    if app.nav.look_theme {
        if wallpaper.is_none() {
            notice(b, c, "Choose a wallpaper to edit the look it brings.");
            action_button(b, c, "Choose a wallpaper", open(Page::Wallpapers));
            return;
        }
        // Reuses the wallpaper editor's validated theme paths and built-in copy protection.
        wallpaper_scope(app, b, c);
        return;
    }
    let current: Style = app
        .get(DocId::Config, "/look/style")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let mut shown = Some(current);
    crate::describe::field(app, b, c, crate::describe::Target::Look, "Describe a look", "Describe a look: warm, dark and easy to read", "Try it");
    crate::panel::controls::cards_section(b, c, "Style", |b, c| {
        crate::ui::anchor(app, "style", c.view, c.y);
        shown = style_tiles(app, b, c, Some(current), |style| {
            Action::SetStyle(Some(style))
        });
    });
    let preview = shown.filter(|style| *style != current).map(style_name);
    group(
        b,
        c,
        &format!("{} settings", style_name(current)),
        |b, c| {
            crate::panel::material::applied_controls(b, c, preview, |b, c| {
                let sliders: Vec<_> = ["clarity", "blur", "refraction", "highlight"]
                    .into_iter()
                    .zip(crate::look::uses(current))
                    .filter(|(_, uses)| *uses)
                    .map(|(id, _)| {
                        let setting = crate::settings::Setting::get(id).unwrap();
                        crate::ui::anchor(app, id, c.view, c.y);
                        crate::panel::material::Slider {
                            label: setting.label,
                            value: crate::panel::material::look_value(app, current, id),
                            max: if id == "blur" { 32.0 } else { 1.0 },
                            edit: Edit::new(setting.doc, setting.path, setting.label),
                        }
                    })
                    .collect();
                crate::ui::anchor(app, "tint", c.view, c.y);
                crate::panel::material::block(
                    app,
                    b,
                    c,
                    &sliders,
                    Edit::new(DocId::Config, "/look/material/tint", "Glass color"),
                    app.get(DocId::Config, "/look/material/tint"),
                    true,
                );
            });
        },
    );
    group(b, c, "Color", |b, c| {
        crate::panel::material::applied_controls(b, c, preview, |b, c| {
            setting(app, b, c, "appearance", "Appearance", "");
            notice(b, c, "Light or dark bars. Windows and Studio have their own appearance.");
            text(
                b,
                Rect::new(c.x, c.y, c.w, height(b, 28.0)),
                "Highlight color",
                13.0,
                400,
                b.p.ink1,
                Align::Start,
            );
            crate::ui::anchor(app, "accent", c.view, c.y);
            c.y += height(b, 28.0);
            notice(b, c, "Selections, enabled toggles and progress in bars and widgets.");
            let accent = crate::panel::specimens::highlight_color(app, glaze_ui::theme::over(b.p.panel, b.p.bg));
            let on_accent = glaze_ui::theme::on(accent);
            let sample = Rect::new(c.x, c.y + b.px(4.0), c.w, b.px(28.0));
            let chip = Rect::new(sample.left, sample.top, b.px(86.0), sample.height());
            b.fill(chip, b.px(7.0), accent.with_alpha(0.18));
            text(b, chip, "Selected", 12.0, 500, b.p.ink1, Align::Center);
            let toggle = Rect::new(chip.right + b.px(14.0), sample.top + b.px(4.0), b.px(34.0), b.px(20.0));
            b.fill(toggle, b.px(10.0), accent);
            b.fill(Rect::new(toggle.right - b.px(18.0), toggle.top + b.px(2.0), b.px(16.0), b.px(16.0)), b.px(8.0), on_accent);
            let track = Rect::new(toggle.right + b.px(14.0), sample.top + b.px(11.0), (sample.right - toggle.right - b.px(14.0)).max(0.0), b.px(5.0));
            b.fill(track, b.px(3.0), b.p.well);
            b.fill(Rect::new(track.left, track.top, track.width() * 0.65, track.height()), b.px(3.0), accent);
            c.y = sample.bottom + b.px(8.0);
            super::super::colors::swatches(
                app,
                b,
                c,
                &Edit::new(DocId::Config, "/look/accent", "Highlight color"),
                app.get(DocId::Config, "/look/accent"),
                true,
                false,
                &super::super::colors::HIGHLIGHTS,
            );
        });
    });
    {
        group(b, c, "Text and icons", |b, c| {
            for id in [
                "font",
                "text_size",
                "text_shadow",
                "text_tone",
                "icon_style",
            ] {
                let s = crate::settings::Setting::get(id).unwrap();
                setting(app, b, c, id, s.label, "");
            }
        });
        group(b, c, "App icons", |b, c| {
            crate::panel::pickers::icon_pack(app, b, c)
        });
        group(b, c, "Shape", |b, c| {
            setting(app, b, c, "corners", "Corners", "");
            setting(app, b, c, "edge", "Edge line", "");
        });
        crate::ui::anchor(app, "different", c.view, c.y);
        group(b, c, "Different for", |b, c| {
            for (family, name) in [
                ("bars", "Bars"),
                ("widgets", "Widgets"),
                ("menus", "Menus and panels"),
            ] {
                let path = format!("/look/{family}/style");
                let value = app
                    .get(DocId::Config, &path)
                    .cloned()
                    .unwrap_or(Value::Null);
                let mut options = vec![(Value::Null, "From Look".into())];
                options.extend(STYLES.into_iter().map(|(s, n, _)| (json!(s), n.into())));
                select(
                    b,
                    c,
                    name,
                    value,
                    Edit::new(DocId::Config, path, format!("{name} style")),
                    options,
                );
                if family == "widgets" {
                    let mut nested = Col {
                        x: c.x + b.px(16.0),
                        w: c.w - b.px(16.0),
                        ..*c
                    };
                    select(
                        b,
                        &mut nested,
                        "Background",
                        app.get(DocId::Widgets, "/appearance/surface")
                            .cloned()
                            .unwrap_or(Value::Null),
                        Edit::new(DocId::Widgets, "/appearance/surface", "Widgets background"),
                        vec![
                            (Value::Null, "From Look".into()),
                            (json!("none"), "None".into()),
                            (json!("glass"), "Glass".into()),
                            (json!("solid"), "Solid".into()),
                        ],
                    );
                    c.y = nested.y;
                }
            }
        });
    }
}

/// Look and widget overrides share the same five pictured choices.
pub(super) fn style_tiles(
    app: &App,
    b: &mut B,
    c: &mut Col,
    selected: Option<Style>,
    action: impl Fn(Style) -> Action,
) -> Option<Style> {
    let choices: Vec<_> = STYLES
        .iter()
        .map(|(style, name, _)| (*name, selected == Some(*style), action(*style)))
        .collect();
    let captions: Vec<_> = STYLES.iter().map(|(_, _, caption)| *caption).collect();
    let shown = crate::panel::choosers::captioned(
        app,
        b,
        c,
        key(("panel-look-styles", c.view)),
        &choices,
        &captions,
        |b, index, rect| {
            crate::panel::specimens::material(
                app,
                b,
                rect,
                index.map_or(selected.unwrap_or_default(), |index| STYLES[index].0),
            )
        },
    );
    shown.map(|index| STYLES[index].0)
}

pub(crate) fn style_name(style: Style) -> &'static str {
    STYLES
        .iter()
        .find(|(value, _, _)| *value == style)
        .unwrap()
        .1
}

fn wallpaper_scope(app: &App, b: &mut B, c: &mut Col) {
    use crate::panel::{specimens, wallpaper_look as target};
    let Some(wallpaper) = target::target(app) else {
        return;
    };
    if !wallpaper.editable() {
        notice(b, c, "Built in. Make a copy to change the look it brings.");
        if let Some(index) = app
            .library
            .items
            .iter()
            .position(|item| item.dir == wallpaper.dir)
        {
            action_button(b, c, "Make a copy to edit", Action::CopyWallpaper(index));
        }
        return;
    }
    let theme = crate::panel::saving::theme_value(app, wallpaper);
    notice(
        b,
        c,
        "Saved to this wallpaper. Your own look still wins where you set it.",
    );
    let selected = target::selected(&theme);
    let mut shown = None;
    crate::panel::controls::cards_section(b, c, "Style", |b, c| {
        let choices: Vec<_> = STYLES
            .iter()
            .map(|(style, name, _)| {
                (
                    *name,
                    selected == Some(*style),
                    target::style_action(wallpaper, *style),
                )
            })
            .collect();
        let captions: Vec<_> = STYLES.iter().map(|(_, _, caption)| *caption).collect();
        shown = crate::panel::choosers::captioned(
            app,
            b,
            c,
            key(("panel-wallpaper-styles", &wallpaper.id)),
            &choices,
            &captions,
            |b, index, rect| {
                let shown = index.map(|index| target::with_style(app, &theme, STYLES[index].0));
                specimens::material_sample(
                    app,
                    b,
                    rect,
                    target::sample(app, shown.as_ref().unwrap_or(&theme)),
                    Some(wallpaper),
                );
            },
        );
    });
    let preview = shown
        .map(|index| STYLES[index].0)
        .filter(|style| Some(*style) != selected)
        .map(style_name);
    group(b, c, "Material", |b, c| {
        crate::panel::material::applied_controls(b, c, preview, |b, c| {
            {
                notice(
                    b,
                    c,
                    &format!(
                        "This wallpaper's {} settings",
                        selected.map_or("Custom", style_name)
                    ),
                );
            }
            crate::panel::material::wallpaper(app, b, c, wallpaper, &theme);
        });
    });
    let edit = |path: &str, label: &str| target::edit(wallpaper, path, label);
    group(b, c, "Color", |b, c| {
        crate::panel::material::applied_controls(b, c, preview, |b, c| {
            {
                notice(
                    b,
                    c,
                    &format!(
                        "This wallpaper's {} colors",
                        selected.map_or("Custom", style_name)
                    ),
                );
            }
            select(
                b,
                c,
                "Text",
                theme
                    .pointer("/widgets/appearance/text")
                    .cloned()
                    .unwrap_or(Value::Null),
                edit("/@both/appearance/text", "Text tone"),
                vec![
                    (Value::Null, "The style's".into()),
                    (json!("light"), "Light".into()),
                    (json!("dark"), "Dark".into()),
                ],
            );
            text(
                b,
                Rect::new(c.x, c.y, c.w, height(b, 28.0)),
                "Accent",
                13.0,
                400,
                b.p.ink1,
                Align::Start,
            );
            c.y += height(b, 28.0);
            crate::panel::colors::swatches(
                app,
                b,
                c,
                &edit("/@both/appearance/accent", "Accent"),
                theme.pointer("/widgets/appearance/accent"),
                true,
                false,
                &COLORS,
            );
        });
    });
    {
        group(b, c, "Text", |b, c| {
            crate::panel::pickers::font(
                app,
                b,
                c,
                edit("/@both/appearance/font", "Font"),
                theme
                    .pointer("/widgets/appearance/font")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
        });
        group(b, c, "Shape", |b, c| {
            let sample = target::sample(app, &theme);
            crate::panel::material::row(
                b,
                c,
                "Corners",
                sample.radius as f64,
                (0.0, 48.0, 1.0),
                &crate::panel::controls::unit(sample.radius as f64, "px"),
                edit("/@both/appearance/radius", "Corners"),
            );
            toggle(
                b,
                c,
                "Edge line",
                "",
                sample.edge,
                Action::Set(
                    edit("/@both/appearance/border", "Edge line"),
                    json!(!sample.edge),
                ),
            );
        });
    }
}

fn windows_looks() -> [(&'static str, Value); 4] {
    [
        (
            "As is",
            json!({"accent":null,"border":null,"caption":null,"caption_text":null,"corners":null,"backdrop":null,"apps":"as-is","cursors":null}),
        ),
        (
            "Match Glaze",
            json!({"accent":"auto","border":"auto","corners":"round","backdrop":"mica","apps":"match"}),
        ),
        (
            "Glass",
            json!({"accent":"auto","border":null,"corners":"round","backdrop":"acrylic","apps":"match"}),
        ),
        (
            "Sharp",
            json!({"accent":"auto","border":"auto","corners":"square","backdrop":"none","apps":"match"}),
        ),
    ]
}

pub fn windows_summary(app: &App) -> &'static str {
    let layer = app
        .get(DocId::Config, "/look/windows")
        .cloned()
        .unwrap_or(json!({}));
    windows_looks()
        .into_iter()
        .find(|(_, preset)| windows_matches(&layer, preset))
        .map_or("Custom", |(name, _)| name)
}
pub fn windows(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Windows", "Your Windows look");
    let layer = app
        .get(DocId::Config, "/look/windows")
        .cloned()
        .unwrap_or(json!({}));
    let looks = windows_looks();
    let selected = looks
        .iter()
        .position(|(_, preset)| windows_matches(&layer, preset));
    crate::ui::anchor(app, "windows_look", c.view, c.y);
    crate::panel::controls::cards_section(b, c, "Look", |b, c| {
        let choices: Vec<_> = looks
            .iter()
            .enumerate()
            .map(|(i, (name, _))| (*name, selected == Some(i), Action::WindowsLook(i)))
            .collect();
        crate::panel::choosers::captioned(
            app,
            b,
            c,
            key("panel-windows-looks"),
            &choices,
            &[
                "Windows' own look",
                "Your current material",
                "Clear frost, bright edge",
                "Square, opaque edges",
            ],
            |b, index, rect| super::super::specimens::window_choice(app, b, rect, index),
        );
    });
    group(b, c, "", |b, c| {
        for id in ["windows_apps", "windows_corners", "windows_material"] {
            let s = crate::settings::Setting::get(id).unwrap();
            setting(app, b, c, id, s.label, "");
        }
        crate::ui::anchor(app, "windows_accent", c.view, c.y);
        text(
            b,
            Rect::new(c.x, c.y, c.w, height(b, 28.0)),
            "Accent",
            13.0,
            400,
            b.p.ink1,
            Align::Start,
        );
        c.y += height(b, 28.0);
        super::super::colors::swatches(
            app,
            b,
            c,
            &Edit::new(DocId::Config, "/look/windows/accent", "Windows accent"),
            layer.get("accent"),
            true,
            false,
            &COLORS,
        );
    });
    crate::ui::anchor(app, "pointer", c.view, c.y);
    group(b, c, "Pointer", |b, c| {
        let current = layer.get("cursors").and_then(Value::as_str);
        for (id, name) in [
            (None, "As is"),
            (Some("glaze-dark"), "Dark"),
            (Some("glaze-light"), "Light"),
        ] {
            let action = match id {
                Some(id) => Action::Set(
                    Edit::new(DocId::Config, "/look/windows/cursors", "Pointer"),
                    json!(id),
                ),
                None => Action::Set(
                    Edit::new(DocId::Studio, "/windows_null/cursors", "Pointer"),
                    Value::Null,
                ),
            };
            row(b, c, None, name, "", "", Some(current == id), action);
        }
        action_button(
            b,
            c,
            "Choose a pointer folder",
            Action::PickFile("cursors".into(), "/look/windows/cursors".into()),
        );
    });
    {
        group(b, c, "Edges and title bars", |b, c| {
            for (id, key, label) in [
                ("window_edge", "border", "Window edge"),
                ("title_bar", "caption", "Title bar"),
                ("title_text", "caption_text", "Title text"),
            ] {
                crate::ui::anchor(app, id, c.view, c.y);
                let edit = Edit::new(DocId::Config, format!("/look/windows/{key}"), label);
                text(
                    b,
                    Rect::new(c.x, c.y, c.w, b.px(26.0)),
                    label,
                    13.0,
                    400,
                    b.p.ink1,
                    Align::Start,
                );
                c.y += b.px(28.0);
                super::super::colors::swatches(
                    app,
                    b,
                    c,
                    &edit,
                    layer.get(key),
                    false,
                    false,
                    &COLORS,
                );
            }
        });
    }
    notice(
        b,
        c,
        "Windows' own styling comes back when Glaze stops or you restore the Windows desktop.",
    );
}

/// Absent native keys mean As is; extra overrides make a preset Custom.
pub(super) fn windows_matches(layer: &Value, preset: &Value) -> bool {
    [
        "accent",
        "border",
        "caption",
        "caption_text",
        "corners",
        "backdrop",
        "apps",
        "cursors",
        "accent_on_taskbar",
        "accent_on_title_bars",
    ]
    .into_iter()
    .all(|key| {
        let default = if key == "apps" {
            json!("as-is")
        } else {
            Value::Null
        };
        layer.get(key).filter(|v| !v.is_null()).unwrap_or(&default)
            == preset.get(key).filter(|v| !v.is_null()).unwrap_or(&default)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn header_reset_returns_to_the_wallpaper_and_preserves_windows_styling() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State {
            page: Page::Look,
            ..Default::default()
        });
        let original = json!({"style":"solid","material":{"blur":8},"windows":{"apps":"dark","corners":"square"}});
        app.run(Action::Set(
            Edit::new(DocId::Config, "/look", "Your look"),
            original.clone(),
        ));
        app.nav.look_windows = true;
        let checkpoint = app.docs.undo_count();
        app.run(Action::LookReset);
        assert_eq!(
            app.get(DocId::Config, "/look/windows"),
            Some(&original["windows"])
        );
        assert!(app.get(DocId::Config, "/look/style").is_none());
        assert_eq!(app.docs.undo_count(), checkpoint + 1);
        app.run(Action::Undo);
        assert_eq!(app.get(DocId::Config, "/look"), Some(&original));
    }
    #[test]
    fn missing_native_fields_are_as_is_and_extra_changes_are_custom() {
        let as_is = json!({"accent":null,"border":null,"caption":null,"caption_text":null,"corners":null,"backdrop":null,"apps":"as-is","cursors":null});
        assert!(windows_matches(&json!({}), &as_is));
        assert!(windows_matches(
            &json!({"apps":"as-is", "corners":null}),
            &as_is
        ));
        assert!(!windows_matches(&json!({"corners":"round"}), &as_is));
        let sharp = json!({"accent":"auto","border":"auto","corners":"square","backdrop":"none","apps":"match"});
        assert!(windows_matches(&sharp, &sharp));
        let mut custom = sharp.clone();
        custom["caption"] = json!("#123456");
        assert!(!windows_matches(&custom, &sharp));
        let mut custom = sharp.clone();
        custom["accent_on_title_bars"] = json!(true);
        assert!(!windows_matches(&custom, &sharp));
    }
}
