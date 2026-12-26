use super::{Command, active, edit, raw};
use crate::{
    actions::{Action, FieldId, MenuItem, menu_icon},
    app::App,
    panel::{
        Page,
        controls::{self, button, group, notice, text, title},
        editors,
    },
    theme::glyph,
    ui::{B, Col},
};
use glaze_ui::controls::{Align, Behavior, Glyph, Key, key};
use glaze_ui::{Rect, Role, TextStyle};
use serde_json::{Value, json};

pub fn action(command: Command) -> Action {
    Action::Panel(crate::panel::Command::Builder(command))
}
fn line(b: &mut B, c: &mut Col, label: &str, detail: &str, action: Action) {
    controls::row(b, c, None, label, detail, "", None, action);
}
fn text_field(app: &App, b: &mut B, c: &mut Col, path: String, label: &str, value: &str) {
    editors::field(
        app,
        b,
        c,
        FieldId::Text(active(app).unwrap().doc, path.into()),
        label,
        "",
        value,
    );
}
/// A setting's slider: beside its label when both fit, under it otherwise, as on every page.
fn slider(
    app: &App,
    b: &mut B,
    c: &mut Col,
    path: String,
    label: &str,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
) {
    let style = controls::font(b, 13.0, 400);
    let label_w = controls::label_width(b, c);
    let stacked = c.w < b.px(260.0) || b.t.text_scale > 1.0 || b.measure(label, &style).0 + b.px(8.0) > label_w;
    let control = if stacked {
        c.y += b.paragraph(c.x, c.y, c.w - b.px(32.0), label, &style, controls::height(b, 26.0), b.p.ink1);
        Rect::new(c.x, c.y, c.w, controls::height(b, 32.0))
    } else {
        let h = controls::row_height(b, "");
        b.text_in(Rect::new(c.x, c.y, label_w, h), label, &style, b.p.ink1, Align::Start);
        Rect::new(c.x + label_w + b.px(8.0), c.y, c.w - label_w - b.px(8.0), h)
    };
    let shown = if path.ends_with("/angle") {
        format!("{value:.0}\u{b0}")
    } else if min >= 0.0 && max <= 1.0 {
        format!("{:.0}%", value * 100.0)
    } else if step >= 1.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    };
    b.slider(
        key(("builder-slider", &path)),
        control,
        value,
        (min, max, step),
        &shown,
        controls::height(b, 46.0),
        label,
        Action::Slider(edit(app, path, label)),
    );
    c.y = control.bottom + if stacked { b.px(4.0) } else { 0.0 };
}
fn options(
    app: &App,
    b: &mut B,
    c: &mut Col,
    path: String,
    label: &str,
    value: Value,
    values: &[&str],
) {
    editors::select(
        b,
        c,
        label,
        value,
        edit(app, path, label),
        values.iter().map(|v| (json!(v), v.to_string())).collect(),
    );
}
fn color(app: &App, b: &mut B, c: &mut Col, path: String, label: &str, value: &Value) {
    let hex = value.as_str().unwrap_or("#ffffff");
    let r = Rect::new(c.x, c.y, c.w, b.px(38.0));
    text(
        b,
        Rect::new(r.left, r.top, r.width() - b.px(40.0), r.height()),
        label,
        13.0,
        500,
        b.p.ink1,
        Align::Start,
    );
    let swatch = Rect::new(
        r.right - b.px(30.0),
        r.top + b.px(6.0),
        b.px(26.0),
        b.px(26.0),
    );
    let fill = glaze_config::Color::parse(hex)
        .map(|v| glaze_ui::Rgba::rgb8(v.0, 1.0))
        .unwrap_or(b.p.ink1);
    b.fill(swatch, b.px(8.0), fill);
    b.stroke(swatch, b.px(8.0), b.px(1.0), b.p.edge);
    crate::panel::color_card::anchor(app, &edit(app, path.clone(), label), r, hex);
    b.hit(
        key(("builder-color", &path)),
        r,
        Role::Button,
        &format!("{label} {hex}"),
        Action::Panel(crate::panel::Command::PickColor(edit(app, path, label))),
        Behavior::Click,
    );
    c.y = r.bottom;
}
fn pair(b: &mut B, c: &mut Col, left: (&str, Action), right: (&str, Action)) {
    let gap = b.px(8.0);
    let w = (c.w - gap) / 2.0;
    let h = b.px(34.0);
    button(
        b,
        Rect::new(c.x, c.y, w, h),
        left.0,
        None,
        false,
        true,
        left.1,
    );
    button(
        b,
        Rect::new(c.x + w + gap, c.y, w, h),
        right.0,
        None,
        false,
        true,
        right.1,
    );
    c.y += h + b.px(10.0);
}

/// The gallery card's hit key; the editor's tick compares it with the hovered key.
pub fn effect_key(id: &str) -> glaze_ui::controls::Key {
    key(("builder-effect", id))
}

const CATEGORIES: [(&str, &str); 6] = [
    ("weather", "Weather"),
    ("camera", "Camera"),
    ("light", "Light"),
    ("color", "Color"),
    ("motion", "Motion"),
    ("stylize", "Stylize"),
];

/// The pictures the editor's lists and the canvas ask for, in pixels. One size, so a picture is
/// decoded once.
pub(super) const THUMB: (u32, u32) = (96, 96);
pub(super) const CANVAS_RADIUS: f32 = 12.0;

/// The editor's one panel: what it is called and used for, the layers, the selected one's
/// settings, and how smoothly it moves. The effect gallery replaces it; the shader page edits
/// code. A new wallpaper has only the choices to start from.
pub fn page(app: &App, b: &mut B, c: &mut Col, page: Page) {
    let Some(editor) = active(app) else {
        title(b, c, "Create wallpaper", "");
        line(b, c, "Start creating", "", action(Command::New));
        return;
    };
    let value = raw(app);
    if page == Page::Effects {
        gallery(app, b, c);
        return;
    }
    if page == Page::Shader {
        shader_panel(app, b, c, &value);
        return;
    }
    if editor.fresh {
        start(app, b, c);
        return;
    }
    header(app, b, c, &value);
    crate::describe::field(app, b, c, crate::describe::Target::Wallpaper, "Describe a change", "Describe a change", "Change");
    layers(app, b, c, &value);
    match editor.selected.and_then(|i| Some((i, value["wallpaper"]["layers"].get(i)?))) {
        Some((i, layer)) => layer_settings(app, b, c, i, layer),
        None => background(app, b, c, &value["wallpaper"]["base"]),
    }
    motion(app, b, c, &value["wallpaper"]);
}

fn small_text(b: &mut B, r: Rect, label: &str, ink: glaze_ui::Rgba) {
    text(b, r, label, 12.0, 400, ink, Align::Start);
}

/// A 28 DIP icon button with a hover plate.
fn icon_button(b: &mut B, r: Rect, k: Key, glyph: Glyph, ink: glaze_ui::Rgba, label: &str, act: Action) {
    if b.hovered(k) {
        b.fill(r, b.px(8.0), b.p.hover);
    }
    b.icon(r, glyph, 14.0, ink);
    b.hit(k, r, Role::Button, label, act, Behavior::Click);
    b.focus_ring(k, r, b.px(8.0));
}

fn more_glyph() -> Glyph {
    glaze_ui::icons::Icon::More.into()
}

/// The name, edited in place, over what to do with it. The page bar says what isn't saved.
fn header(app: &App, b: &mut B, c: &mut Col, value: &Value) {
    let editor = active(app).unwrap();
    let r = Rect::new(c.x, c.y, c.w, b.px(36.0));
    crate::ui::text_field(
        app,
        b,
        r,
        FieldId::Text(editor.doc, "/name".into()),
        None,
        "Untitled wallpaper",
        value["name"].as_str().unwrap_or(""),
        "Wallpaper name",
    );
    c.y = r.bottom + b.px(8.0);
    let (h, gap) = (b.px(34.0), b.px(8.0));
    let more = Rect::new(c.right() - h, c.y, h, h);
    let save = Rect::new(more.left - gap - b.px(84.0), c.y, b.px(84.0), h);
    let apply = Rect::new(c.x, c.y, save.left - gap - c.x, h);
    button(b, apply, "Use wallpaper", None, true, true, action(Command::Save(true)));
    button(b, save, "Save", None, false, super::unsaved(app), action(Command::Save(false)));
    let mk = key("builder-more");
    b.fill(more, b.control_radius(more), if b.hovered(mk) { b.p.hover } else { b.p.fill });
    b.icon(more, more_glyph(), 15.0, b.p.ink1);
    let menu = vec![
        MenuItem::new("Save as a copy", action(Command::SaveCopy)).icon(menu_icon::COPY),
        MenuItem::new("Undo every change", action(Command::Revert)).icon(menu_icon::UNDO).enabled(editor.initial != *value),
        MenuItem::new("Credits for imported files", action(Command::Credits)).icon(menu_icon::INFO),
        MenuItem::Separator,
        MenuItem::new("Close without saving", action(Command::Discard)).icon(menu_icon::DELETE),
    ];
    b.hit(mk, more, Role::Button, "More actions", Action::Menu(menu), Behavior::Click);
    b.focus_ring(mk, more, b.control_radius(more));
    c.y = more.bottom + b.px(4.0);
}

/// A new wallpaper: what to start from, across the whole page.
fn start(app: &App, b: &mut B, c: &mut Col) {
    let mut inner = Col { y: c.y + b.px(32.0), ..*c };
    let c2 = &mut inner;
    text(b, Rect::new(c2.x, c2.y, c2.w, b.px(32.0)), "What should it start with?", 24.0, 700, b.p.ink1, Align::Start);
    c2.y += b.px(36.0);
    text(b, Rect::new(c2.x, c2.y, c2.w, b.px(22.0)), "Drop a picture or a video anywhere here, or pick one. You can change it later.", 13.0, 400, b.p.ink3, Align::Start);
    c2.y += b.px(42.0);
    let tiles = [
        (glyph::IMAGE, "Photo", action(Command::Pick("photo"))),
        (glyph::VIDEO, "Video", action(Command::Pick("video"))),
        (glyph::COLOR, "Color", action(Command::Base("color"))),
        (glyph::LOOK, "Gradient", action(Command::Base("gradient"))),
        (glyph::SCENE, "3D scene", action(Command::Pick("scene"))),
        (glyph::SHADER, "Shader", action(Command::Base("shader"))),
    ];
    let gap = b.px(12.0);
    let width = ((c2.w - gap * (tiles.len() - 1) as f32) / tiles.len() as f32).min(b.px(176.0));
    let h = b.px(104.0);
    for (i, (icon, label, act)) in tiles.into_iter().enumerate() {
        let r = Rect::new(c2.x + i as f32 * (width + gap), c2.y, width, h);
        let k = key(("builder-start", i));
        b.fill(r, b.px(b.kit.radius.card), if b.hovered(k) { b.p.fill } else { b.p.panel });
        b.icon(Rect::new(r.left, r.top + b.px(20.0), width, b.px(32.0)), icon, 24.0, b.p.ink1);
        text(b, Rect::new(r.left, r.bottom - b.px(38.0), width, b.px(22.0)), label, 13.0, 600, b.p.ink1, Align::Center);
        b.hit(k, r, Role::Button, &format!("Start with {label}"), act, Behavior::Click);
        b.focus_ring(k, r, b.px(b.kit.radius.card));
    }
    c2.y += h + b.px(24.0);
    let mut line = Col { w: c2.w.min(b.px(860.0)), ..*c2 };
    crate::describe::field(app, b, &mut line, crate::describe::Target::Wallpaper, "Describe a wallpaper",
        "Or describe it: a foggy pine forest at dusk, slow rain on glass", "Create");
    c2.y = line.y + b.px(8.0);
    let choices = super::base_choices(app);
    if !choices.is_empty() {
        text(b, Rect::new(c2.x, c2.y, c2.w, b.px(24.0)), "Or with a wallpaper you have", 15.0, 600, b.p.ink1, Align::Start);
        c2.y += b.px(36.0);
        let columns = ((c2.w + gap) / b.px(232.0)).floor().max(2.0) as usize;
        let width = (c2.w - gap * (columns - 1) as f32) / columns as f32;
        let picture = (width * 9.0 / 16.0).round();
        let row = picture + b.px(44.0);
        for (n, &index) in choices.iter().enumerate() {
            let wallpaper = &app.library.items[index];
            let r = Rect::new(c2.x + (n % columns) as f32 * (width + gap), c2.y + (n / columns) as f32 * row, width, picture);
            let k = key(("builder-base", index));
            let image = visible(b, r).then(|| wallpaper.preview.as_ref().or(wallpaper.video.as_ref())).flatten()
                .and_then(|p| app.images.borrow_mut().get(p, (r.width() as u32, r.height() as u32)));
            controls::card_picture(b, r, b.hovered(k), |b, r| match image {
                Some(image) => crate::stage::image_round(b, r, &image, 1.0, 0.0),
                None => b.icon(r, glyph::WALLPAPERS, 20.0, b.p.ink3),
            });
            text(b, Rect::new(r.left, r.bottom + b.px(8.0), width, b.px(20.0)), &wallpaper.name, 13.0, 500, b.p.ink1, Align::Start);
            let hit = Rect::new(r.left, r.top, width, row - b.px(12.0));
            b.hit(k, hit, Role::Button, &format!("Start with {}", wallpaper.name), action(Command::BaseTheme(index)), Behavior::Click);
            b.focus_ring(k, hit, b.px(b.kit.radius.card));
        }
        c2.y += choices.len().div_ceil(columns) as f32 * row;
    }
    c.y = c2.y + b.px(16.0);
}

/// Off-screen cards ask for no pictures: the decoded cache stays a screenful.
fn visible(b: &B, r: Rect) -> bool {
    b.clip_rect().is_none_or(|clip| r.bottom >= clip.top && r.top <= clip.bottom)
}

/// What the base is, in words a person uses.
fn base_label(app: &App, base: &Value) -> (Glyph, String, String) {
    let file = base["source"].as_str().and_then(|s| s.rsplit('/').next()).unwrap_or("").to_owned();
    match base["kind"].as_str().unwrap_or("color") {
        "image" => (glyph::IMAGE, "Photo".into(), file),
        "video" => (glyph::VIDEO, "Video".into(), file),
        "gradient" => (crate::theme::glyph::LOOK, "Gradient".into(), String::new()),
        "shader" => (glyph::SHADER, "Shader".into(), file),
        "glsl" => (glyph::SHADER, "Shader".into(), "Shadertoy".into()),
        "scene" => (glyph::SCENE, "3D scene".into(), file),
        "theme" => {
            let wallpaper = theme_item(app, base);
            (
                glyph::WALLPAPERS,
                wallpaper.map_or_else(|| base["theme"].as_str().unwrap_or("Wallpaper").to_owned(), |w| w.name.clone()),
                wallpaper.and_then(|w| w.kind).map_or("Wallpaper", crate::library::Kind::label).to_owned(),
            )
        }
        _ => (glyph::COLOR, "Color".into(), base["color"].as_str().unwrap_or("").to_uppercase()),
    }
}

/// The library entry a `theme` base names.
fn theme_item<'a>(app: &'a App, base: &Value) -> Option<&'a crate::library::Wallpaper> {
    let id = base["theme"].as_str()?;
    app.library.items.iter().find(|w| w.apply_as == id || w.id == id)
}

/// The base's picture: its image, its video's still, or the wallpaper's preview.
fn base_picture(app: &App, base: &Value) -> Option<std::path::PathBuf> {
    let editor = active(app)?;
    match base["kind"].as_str()? {
        "image" | "video" => Some(editor.dir.join(base["source"].as_str()?)),
        "theme" => theme_item(app, base).and_then(|w| w.preview.clone().or(w.video.clone())),
        _ => None,
    }
}

fn swatch(base: &Value, fallback: glaze_ui::Rgba) -> glaze_ui::Rgba {
    base["color"]
        .as_str()
        .or_else(|| base["stops"][0]["color"].as_str())
        .and_then(glaze_config::Color::parse)
        .map(|v| glaze_ui::Rgba::rgb8(v.0, 1.0))
        .unwrap_or(fallback)
}

/// The background's settings: what it is, then only what that kind can change.
fn background(app: &App, b: &mut B, c: &mut Col, base: &Value) {
    let kind = base["kind"].as_str().unwrap_or("color").to_owned();
    group(b, c, "Background", |b, c| {
        let (_, label, detail) = base_label(app, base);
        controls::row(b, c, None, "Shows", &label, &detail, None, Action::Menu(base_menu(app)));
        match kind.as_str() {
            "image" | "video" => {
                fit(b, c, base["fit"].as_str().unwrap_or("cover"));
                if kind == "image" && matches!(base["fit"].as_str(), None | Some("cover")) {
                    anchor(b, c, &base["focus"]);
                }
            }
            "color" => color(app, b, c, "/wallpaper/base/color".into(), "Color", &base["color"]),
            "gradient" => gradient(app, b, c, base),
            "shader" | "glsl" => {
                let source = active(app).unwrap().dir.join(base["source"].as_str().unwrap_or(""));
                if let Ok(source) = std::fs::read_to_string(source) {
                    params(app, b, c, &raw(app), "/wallpaper/base/params", &super::shader_params(&source));
                }
                line(b, c, "Edit shader code", "", action(Command::Shader));
            }
            "scene" => scene(app, b, c, base),
            _ => {}
        }
    });
}

/// What a background can be: new sources, then wallpapers you have.
fn base_menu(app: &App) -> Vec<MenuItem> {
    vec![
        MenuItem::new("Photo…", action(Command::Pick("photo"))).icon(menu_icon::PHOTO),
        MenuItem::new("Video…", action(Command::Pick("video"))).icon(menu_icon::VIDEO),
        MenuItem::new("Color", action(Command::Base("color"))).icon(menu_icon::COLOR),
        MenuItem::new("Gradient", action(Command::Base("gradient"))).icon(menu_icon::COLOR),
        MenuItem::new("Shader", action(Command::Base("shader"))).icon(menu_icon::SHADER),
        MenuItem::new("3D scene…", action(Command::Pick("scene"))).icon(menu_icon::SCENE),
        MenuItem::Separator,
        MenuItem::Submenu { label: "A wallpaper you have".into(), items: wallpaper_items(app) },
    ]
}

/// Wallpapers that can be a base, as menu rows.
fn wallpaper_items(app: &App) -> Vec<MenuItem> {
    super::base_choices(app)
        .into_iter()
        .map(|index| {
            let w = &app.library.items[index];
            let label = match w.kind {
                Some(kind) => format!("{} · {}", w.name, kind.label()),
                None => w.name.clone(),
            };
            MenuItem::new(label, action(Command::BaseTheme(index)))
        })
        .collect()
}

/// How a photo or video covers the screen, as a dropdown.
fn fit(b: &mut B, c: &mut Col, current: &str) {
    let values = [("cover", "Fill"), ("contain", "Fit"), ("stretch", "Stretch"), ("center", "Center")];
    let shown = values.iter().find(|(v, _)| *v == current).map_or("Fill", |(_, l)| l);
    let menu = values.iter().map(|(v, l)| MenuItem::choice(*l, *v == current, action(Command::Fit(v)))).collect();
    controls::row(b, c, None, "Fit", shown, "", None, Action::Menu(menu));
}

/// Which part of the photo stays in view when it's cropped, as a dropdown of nine places.
fn anchor(b: &mut B, c: &mut Col, focus: &Value) {
    const PLACES: [[&str; 3]; 3] = [["Top left", "Top", "Top right"], ["Left", "Center", "Right"], ["Bottom left", "Bottom", "Bottom right"]];
    let at = |v: &Value| (v.as_f64().unwrap_or(0.5) * 2.0).round().clamp(0.0, 2.0) as u8;
    let (fx, fy) = (at(&focus[0]), at(&focus[1]));
    let mut menu = Vec::new();
    for (y, row) in PLACES.iter().enumerate() {
        if y > 0 {
            menu.push(MenuItem::Separator);
        }
        for (x, label) in row.iter().enumerate() {
            let (x, y) = (x as u8, y as u8);
            menu.push(MenuItem::choice(*label, (x, y) == (fx, fy), action(Command::Focus(x, y))));
        }
    }
    controls::row(b, c, None, "Keep in view", PLACES[usize::from(fy)][usize::from(fx)], "The part that stays when it's cropped", None, Action::Menu(menu));
}

fn gradient(app: &App, b: &mut B, c: &mut Col, base: &Value) {
    let shape = usize::from(base["type"] == "radial");
    let r = Rect::new(c.x, c.y, c.w, b.px(30.0));
    b.segmented(key("builder-gradient-shape"), r, &["Linear", "Radial"], Some(shape), "Shape", true, |i| {
        Action::Set(edit(app, "/wallpaper/base/type", "Shape"), json!(if i == 0 { "linear" } else { "radial" }))
    });
    c.y = r.bottom + b.px(12.0);
    if let Some(stops) = base["stops"].as_array() {
        for (i, stop) in stops.iter().enumerate() {
            color(app, b, c, format!("/wallpaper/base/stops/{i}/color"), &format!("Color {}", i + 1), &stop["color"]);
            slider(app, b, c, format!("/wallpaper/base/stops/{i}/at"), "Where it sits", stop["at"].as_f64().unwrap_or(0.0), 0.0, 1.0, 0.01);
        }
    }
    if base["type"] != "radial" {
        slider(app, b, c, "/wallpaper/base/angle".into(), "Angle", base["angle"].as_f64().unwrap_or(120.0), 0.0, 360.0, 1.0);
    }
    pair(b, c, ("Add color", action(Command::GradientStop(true))), ("Remove color", action(Command::GradientStop(false))));
}

fn scene(app: &App, b: &mut B, c: &mut Col, base: &Value) {
    let on = base["interactive"].as_bool().unwrap_or(false);
    editors::toggle(b, c, "Follow the mouse", "", on, Action::Toggle(edit(app, "/wallpaper/base/interactive", "Follow the mouse"), on));
    slider(app, b, c, "/wallpaper/base/orbit".into(), "Camera turn speed", base["orbit"].as_f64().unwrap_or(0.0), 0.0, 30.0, 0.1);
    slider(app, b, c, "/wallpaper/base/parallax".into(), "Depth with the mouse", base["parallax"].as_f64().unwrap_or(0.3), 0.0, 1.0, 0.01);
    slider(app, b, c, "/wallpaper/base/exposure".into(), "Brightness", base["exposure"].as_f64().unwrap_or(1.0), 0.0, 5.0, 0.05);
    options(app, b, c, "/wallpaper/base/environment".into(), "Backdrop", base["environment"].clone(), &["sky", "color", "transparent"]);
}

fn effect_of<'a>(app: &'a App, layer: &Value) -> Option<&'a super::Effect> {
    active(app)?.effects.iter().find(|e| layer["effect"].as_str() == Some(&e.id))
}

/// Everything the wallpaper is made of, the top layer first and the background last. A click
/// selects a row and shows its settings below; a drag moves a layer up or down.
fn layers(app: &App, b: &mut B, c: &mut Col, value: &Value) {
    let editor = active(app).unwrap();
    c.y += b.px(14.0);
    let head = Rect::new(c.x, c.y, c.w, b.px(28.0));
    text(b, head, "Layers", 12.0, 600, b.p.ink3, Align::Start);
    let add = Rect::new(head.right - b.px(72.0), head.top, b.px(72.0), head.height());
    b.button(key("builder-add-layer"), add, "Add", Some(glyph::ADD), glaze_ui::controls::ButtonKind::Secondary, true, action(Command::Gallery));
    c.y = head.bottom + b.px(8.0);
    let list = super::layers(app);
    let (pad, h) = (b.px(6.0), b.px(ROW));
    let rows = Rect::new(c.x + pad, c.y + pad, c.w - 2.0 * pad, h * (list.len() + 1) as f32);
    let card = Rect::new(c.x, c.y, c.w, rows.height() + 2.0 * pad);
    b.fill(card, b.px(b.kit.radius.card), b.p.panel);
    editor.rows.set(Some((rows.top, h)));
    // The dragged row follows the pointer; the others already stand where they will be.
    let dragged = editor.drag.as_ref().filter(|d| d.moved).zip(app.input.pointer);
    let mut order: Vec<usize> = (0..list.len()).rev().collect();
    if let Some((drag, at)) = dragged {
        order.retain(|&i| i != drag.from);
        order.insert(list.len() - 1 - editor.drop_at(at.y, list.len()).unwrap_or(drag.from), drag.from);
    }
    let mut lifted = None;
    for (slot, &i) in order.iter().enumerate() {
        let r = Rect::new(rows.left, rows.top + slot as f32 * h, rows.width(), h);
        match dragged {
            Some((drag, at)) if drag.from == i => {
                let top = (at.y - h / 2.0).clamp(rows.top, rows.bottom - 2.0 * h);
                lifted = Some((i, Rect::new(r.left, top, r.width(), h)));
            }
            _ => layer_row(app, b, r, i, &list[i], editor.selected == Some(i)),
        }
    }
    background_row(app, b, Rect::new(rows.left, rows.bottom - h, rows.width(), h), &value["wallpaper"]["base"], editor.selected.is_none());
    if let Some((i, r)) = lifted {
        b.fill(r, b.px(8.0), b.p.panel);
        b.stroke(r, b.px(8.0), b.px(1.0), b.p.edge);
        layer_row(app, b, r, i, &list[i], true);
    }
    c.y = card.bottom;
}

/// A row of the layer list, in DIPs.
const ROW: f32 = 40.0;

/// A row's plate, its picture (or a mark), and its name; returns where the name may end.
fn list_row(app: &App, b: &mut B, r: Rect, k: Key, selected: bool, picture: Option<std::path::PathBuf>, fill: glaze_ui::Rgba, mark: Option<Glyph>, faded: bool) -> f32 {
    if selected {
        b.fill(r, b.px(8.0), b.p.fill);
    } else {
        b.wash(k, r, b.px(8.0));
    }
    let side = b.px(28.0);
    let thumb = Rect::new(r.left + b.px(18.0), r.top + (r.height() - side) / 2.0, side, side);
    b.fill(thumb, b.px(6.0), fill);
    match picture.filter(|_| visible(b, thumb)).and_then(|p| app.images.borrow_mut().get(&p, THUMB)) {
        Some(image) => crate::stage::image_round(b, thumb, &image, if faded { 0.4 } else { 1.0 }, b.px(6.0)),
        None => if let Some(mark) = mark { b.icon(thumb, mark, 14.0, b.p.ink2) },
    }
    thumb.right + b.px(10.0)
}

fn layer_row(app: &App, b: &mut B, r: Rect, i: usize, layer: &Value, selected: bool) {
    let k = key(("builder-layer", i));
    let on = layer["enabled"].as_bool().unwrap_or(true);
    let effect = effect_of(app, layer);
    let picture = match layer["kind"].as_str() {
        Some("effect") => effect.map(|e| e.dir.join("preview.jpg")),
        Some("image") => layer["source"].as_str().map(|s| active(app).unwrap().dir.join(s)),
        _ => None,
    };
    let mark = if layer["kind"] == "model" { glyph::SCENE } else { glyph::LAYERS };
    let x = list_row(app, b, r, k, selected, picture, b.p.well, Some(mark), !on);
    if b.hovered(k) {
        b.icon(Rect::new(r.left + b.px(2.0), r.top, b.px(14.0), r.height()), glyph::GRIP, 11.0, b.p.ink3);
    }
    let side = b.px(28.0);
    let top = r.top + (r.height() - side) / 2.0;
    let menu_rect = Rect::new(r.right - side - b.px(4.0), top, side, side);
    let eye = Rect::new(menu_rect.left - side, top, side, side);
    let name = layer_name(app, layer);
    let missing = layer["kind"] == "effect" && effect.is_none();
    let shown = if missing { format!("{name} (missing)") } else { name.clone() };
    text(b, Rect::new(x, r.top, eye.left - x - b.px(4.0), r.height()), &shown, 13.0, 500, if on { b.p.ink1 } else { b.p.ink3 }, Align::Start);
    b.hit_checked(k, Rect::new(r.left, r.top, eye.left - r.left, r.height()), Role::RadioButton, &name, Some(selected), action(Command::Select(Some(i))), Behavior::Click);
    b.focus_ring(k, r, b.px(8.0));
    let what = if on { "Hide layer" } else { "Show layer" };
    icon_button(b, eye, key(("builder-eye", i)), glyph::EYE, if on { b.p.ink2 } else { b.p.ink3 }, what,
        Action::Toggle(edit(app, format!("/wallpaper/layers/{i}/enabled"), what), on));
    if !on {
        b.fill(Rect::new(eye.left + b.px(7.0), eye.top + b.px(13.5), b.px(14.0), b.px(1.5)), 0.0, b.p.ink3);
    }
    let last = super::layers(app).len().saturating_sub(1);
    // The panel lists the top layer first, so "up" moves a layer later in the stack.
    let mut menu = vec![
        MenuItem::new("Duplicate", action(Command::DuplicateAt(i))).icon(menu_icon::COPY),
        MenuItem::new("Move up", action(Command::MoveAt(i, 1))).icon(menu_icon::UP).enabled(i < last),
        MenuItem::new("Move down", action(Command::MoveAt(i, -1))).icon(menu_icon::DOWN).enabled(i > 0),
    ];
    if layer["kind"] == "effect" {
        menu.push(MenuItem::new("Edit effect code", action(Command::ShaderAt(i))).icon(menu_icon::CODE));
    }
    menu.extend([MenuItem::Separator, MenuItem::new("Remove", action(Command::RemoveAt(i))).icon(menu_icon::DELETE)]);
    icon_button(b, menu_rect, key(("builder-layer-menu", i)), more_glyph(), b.p.ink2, "Layer actions", Action::Menu(menu));
}

/// The last row: what lies under every layer.
fn background_row(app: &App, b: &mut B, r: Rect, base: &Value, selected: bool) {
    let k = key("builder-background");
    let (icon, label, _) = base_label(app, base);
    let mark = (!matches!(base["kind"].as_str(), Some("color" | "gradient"))).then_some(icon);
    let x = list_row(app, b, r, k, selected, base_picture(app, base), swatch(base, b.p.well), mark, false);
    let kind_w = (b.measure(&label, &controls::font(b, 12.0, 400)).0 + b.px(12.0)).min(r.width() * 0.45);
    text(b, Rect::new(x, r.top, r.right - kind_w - x, r.height()), "Background", 13.0, 500, b.p.ink1, Align::Start);
    text(b, Rect::new(r.right - kind_w, r.top, kind_w - b.px(10.0), r.height()), &label, 12.0, 400, b.p.ink3, Align::End);
    b.hit_checked(k, r, Role::RadioButton, &format!("Background, {label}"), Some(selected), action(Command::Select(None)), Behavior::Click);
    b.focus_ring(k, r, b.px(8.0));
}

/// The selected layer's settings, in plain words, in their own card under the list.
fn layer_settings(app: &App, b: &mut B, c: &mut Col, i: usize, layer: &Value) {
    let prefix = format!("/wallpaper/layers/{i}");
    let effect = effect_of(app, layer);
    group(b, c, &layer_name(app, layer), |b, c| {
        if let Some(effect) = effect {
            if !effect.description.is_empty() {
                notice(b, c, &effect.description);
            }
            params(app, b, c, &raw(app), &format!("{prefix}/params"), &effect.schemas());
        } else if layer["kind"] == "effect" {
            notice(b, c, "This effect isn't installed. The layer is kept as it is.");
        } else {
            if let Some((shown, menu)) = super::canvas::places(app, i) {
                controls::row(b, c, None, "Position", shown, "", None, Action::Menu(menu));
            }
            if layer["kind"] == "model" {
                slider(app, b, c, format!("{prefix}/orbit"), "Turn speed", layer["orbit"].as_f64().unwrap_or(0.0), 0.0, 30.0, 0.1);
            }
        }
        slider(app, b, c, format!("{prefix}/mix"), "Strength", layer["mix"].as_f64().unwrap_or(1.0), 0.0, 1.0, 0.01);
        editors::select(b, c, "Blend", layer.get("blend").cloned().unwrap_or(json!("normal")), edit(app, format!("{prefix}/blend"), "Blend"),
            [("normal", "Normal"), ("add", "Add (brighter)"), ("screen", "Screen (lighter)"), ("multiply", "Multiply (darker)")].iter().map(|(v, l)| (json!(v), (*l).to_owned())).collect());
        text_field(app, b, c, format!("{prefix}/id"), "Name", layer["id"].as_str().unwrap_or(""));
    });
}

/// How smoothly a moving wallpaper runs, with what it costs. A still one has nothing to choose.
fn motion(app: &App, b: &mut B, c: &mut Col, wallpaper: &Value) {
    let cost = super::cost_line(app);
    let fps = wallpaper["fps"].as_f64().unwrap_or(30.0);
    let scale = wallpaper["scale"].as_f64().unwrap_or(1.0);
    group(b, c, "Motion", |b, c| {
        if super::moves(app) {
            let near = |(_, f, s): &(&str, f64, f64)| (f - fps).abs() < 0.01 && (s - scale).abs() < 1e-6;
            const LEVELS: [(&str, f64, f64); 3] = [("Lighter", 24.0, 0.5), ("Balanced", 30.0, 1.0), ("Smoother", 60.0, 1.0)];
            let shown = LEVELS.iter().find(|l| near(l)).map_or_else(|| format!("{fps:.0} fps"), |(name, ..)| (*name).to_owned());
            let mut menu: Vec<_> = LEVELS.iter()
                .map(|l| MenuItem::choice(l.0, near(l), action(Command::Motion(l.1 as u32, (l.2 * 100.0) as u8)))).collect();
            menu.push(MenuItem::Separator);
            menu.push(MenuItem::Submenu { label: "Frames a second".into(), items: [15.0, 24.0, 30.0, 60.0, 120.0].iter().map(|n: &f64| {
                MenuItem::choice(format!("{n:.0}"), (n - fps).abs() < 0.01, Action::Set(edit(app, "/wallpaper/fps", "Frames a second"), json!(*n as u32)))
            }).collect() });
            menu.push(MenuItem::Submenu { label: "Sharpness".into(), items: [(1.0, "Full"), (0.75, "Three quarters"), (0.5, "Half"), (0.25, "A quarter")].iter().map(|(v, l)| {
                MenuItem::choice(*l, (v - scale).abs() < 1e-6, Action::Set(edit(app, "/wallpaper/scale", "Sharpness"), json!(v)))
            }).collect() });
            controls::row(b, c, None, "Smoothness", &shown, "", None, Action::Menu(menu));
        }
        notice(b, c, &cost);
    });
}

/// The effect gallery: a sheet over the panel. Hovering a card previews it on the canvas.
fn gallery(app: &App, b: &mut B, c: &mut Col) {
    let editor = active(app).unwrap();
    let head = Rect::new(c.x, c.y, c.w, b.px(36.0));
    text(b, head, "Add a layer", 20.0, 700, b.p.ink1, Align::Start);
    icon_button(b, Rect::new(head.right - b.px(32.0), head.top + b.px(4.0), b.px(28.0), b.px(28.0)), key("builder-gallery-close"), glyph::CLOSE, b.p.ink1, "Close (Esc)", action(Command::CloseGallery));
    c.y = head.bottom;
    small_text(b, Rect::new(c.x, c.y, c.w, b.px(20.0)), "Point at one to try it on your wallpaper.", b.p.ink3);
    c.y += b.px(30.0);
    let own = Rect::new(c.x, c.y, c.w, b.px(34.0));
    button(b, own, "Your own picture or 3D model\u{2026}", Some(glyph::IMAGE), false, true, action(Command::Import(true)));
    c.y = own.bottom + b.px(10.0);
    let search = Rect::new(c.x, c.y, c.w, b.px(32.0));
    crate::ui::text_field(app, b, search, FieldId::EffectSearch, Some(glyph::SEARCH), "Search effects", "", "Search effects");
    c.y = search.bottom + b.px(10.0);
    let mut chips = vec![("All".to_owned(), editor.category.is_none(), action(Command::Category(None)))];
    chips.extend(CATEGORIES.iter().map(|(id, label)| {
        ((*label).to_owned(), editor.category.as_deref() == Some(id), action(Command::Category(Some((*id).to_owned()))))
    }));
    controls::chips(b, c, "builder-effect-kind", chips);
    let query = app.text(&FieldId::EffectSearch).to_lowercase();
    let shown: Vec<_> = editor
        .effects
        .iter()
        .filter(|e| editor.category.as_deref().is_none_or(|cat| e.category() == cat))
        .filter(|e| query.is_empty() || format!("{} {} {}", e.name, e.category(), e.description).to_lowercase().contains(&query))
        .collect();
    let gap = b.px(10.0);
    let w = (c.w - gap) / 2.0;
    let pic_h = (w * 0.62).round();
    let card_h = pic_h + b.px(52.0);
    for (n, effect) in shown.iter().enumerate() {
        let r = Rect::new(c.x + (n % 2) as f32 * (w + gap), c.y + (n / 2) as f32 * (card_h + gap), w, card_h);
        let k = effect_key(&effect.id);
        let previewing = editor.hover.as_deref() == Some(effect.id.as_str());
        let visible = visible(b, r);
        let pic = Rect::new(r.left, r.top, w, pic_h);
        controls::card_picture(b, pic, b.hovered(k), |b, pic| {
            match visible.then(|| app.images.borrow_mut().get(&effect.dir.join("preview.jpg"), (pic.width() as u32, pic.height() as u32))).flatten() {
                Some(image) => crate::stage::image_round(b, pic, &image, 1.0, 0.0),
                None => b.icon(pic, glyph::LAYERS, 20.0, b.p.ink3),
            }
        });
        text(b, Rect::new(r.left, pic.bottom + b.px(8.0), w, b.px(20.0)), &effect.name, 13.0, 600, b.p.ink1, Align::Start);
        small_text(b, Rect::new(r.left, pic.bottom + b.px(28.0), w, b.px(18.0)), if effect.animated { "Moving" } else { "Still" }, b.p.ink3);
        b.hit(k, r, Role::Button, &format!("Add {}", effect.name), action(Command::AddEffect(effect.id.clone())), Behavior::Click);
        b.focus_ring(k, r, b.px(12.0));
        if previewing {
            controls::card_selection(b, pic);
        }
    }
    c.y += shown.len().div_ceil(2) as f32 * (card_h + gap);
    if shown.is_empty() {
        notice(b, c, "No effect matches. Try another word, or All.");
    }
    line(b, c, "Write your own effect", "WGSL", action(Command::CustomEffect));
}

fn shader_panel(app: &App, b: &mut B, c: &mut Col, value: &Value) {
    let editor = active(app).unwrap();
    title(b, c, "Shader", "Changes appear as you type.");
    let filename = editor.shader.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    group(b, c, "Source", |b, c| {
        notice(b, c, &filename);
        line(b, c, "Edit in external editor", "Open", action(Command::External));
        line(b, c, "Back to the wallpaper", "Esc", action(Command::CloseGallery));
    });
    group(b, c, "Problems", |b, c| {
        if editor.diagnostics.is_empty() {
            notice(b, c, "No problems found");
        }
        for error in &editor.diagnostics {
            notice(b, c, &format!("Line {} · {}", error.line, error.message));
        }
    });
    let schemas = super::shader_params(&editor.source);
    if !schemas.is_empty() {
        group(b, c, "Settings", |b, c| {
            let prefix = param_prefix(editor.selected);
            params(app, b, c, value, &prefix, &schemas);
        });
    }
    if value["wallpaper"]["base"]["kind"] == "glsl" && editor.selected.is_none() {
        group(b, c, "Shader credits", |b, c| {
            for (id, label) in [("author", "Author"), ("license", "License"), ("url", "Source URL")] {
                text_field(app, b, c, format!("/wallpaper/base/{id}"), label, value["wallpaper"]["base"][id].as_str().unwrap_or(""));
            }
        });
    }
}
fn param_prefix(index: Option<usize>) -> String {
    index
        .map(|i| format!("/wallpaper/layers/{i}/params"))
        .unwrap_or_else(|| "/wallpaper/base/params".into())
}
fn layer_name(app: &App, layer: &Value) -> String {
    // The contract's id is also the editable layer label; no extra name field is written.
    layer["id"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            active(app)?
                .effects
                .iter()
                .find(|e| layer["effect"].as_str() == Some(&e.id))
                .map(|e| e.name.clone())
        })
        .unwrap_or_else(|| layer["id"].as_str().unwrap_or("Layer").to_owned())
}
fn params(app: &App, b: &mut B, c: &mut Col, value: &Value, prefix: &str, schemas: &[Value]) {
    for schema in schemas {
        let Some(id) = schema["id"].as_str() else {
            continue;
        };
        let label = schema["label"].as_str().unwrap_or(id);
        let path = format!("{prefix}/{}", id.replace('~', "~0").replace('/', "~1"));
        let own = value.pointer(&path);
        let current = own.unwrap_or(&schema["default"]);
        let top = c.y;
        let reset = (own.is_some() && !super::same_param(current, &schema["default"]))
            .then(|| Action::Unset(edit(app, path.clone(), &format!("Reset {}", label.to_lowercase()))));
        match schema["type"].as_str().unwrap_or("float") {
            "color" => color(app, b, c, path, label, current),
            "bool" => editors::toggle(
                b,
                c,
                label,
                "",
                current.as_bool().unwrap_or(false),
                Action::Toggle(edit(app, path, label), current.as_bool().unwrap_or(false)),
            ),
            "enum" => {
                let options: Vec<_> = schema["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                options_fn(app, b, c, path, label, current.clone(), &options);
            }
            _ => slider(
                app,
                b,
                c,
                path,
                label,
                current.as_f64().unwrap_or(0.0),
                schema["min"].as_f64().unwrap_or(0.0),
                schema["max"].as_f64().unwrap_or(1.0),
                schema["step"].as_f64().unwrap_or(0.01),
            ),
        }
        if let Some(reset) = reset {
            controls::reset_mark(b, c, top, 17.5, label, reset);
        }
    }
}
// A separate name avoids shadowing the generated enum options.
fn options_fn(
    app: &App,
    b: &mut B,
    c: &mut Col,
    path: String,
    label: &str,
    value: Value,
    values: &[&str],
) {
    options(app, b, c, path, label, value, values);
}

/// The canvas: the engine's live frame at the desktop's own shape, as large as the stage allows.
pub fn stage(app: &App, b: &mut B, area: Rect) -> bool {
    let page = crate::panel::current_page(app);
    if !super::is_page(page) {
        return false;
    }
    let Some(editor) = active(app) else {
        return true;
    };
    if page == Page::Shader {
        shader(app, b, area);
        return true;
    }
    let value = raw(app);
    let canvas = super::canvas::geometry(app, area);
    let radius = b.px(CANVAS_RADIUS);
    let base = &value["wallpaper"]["base"];
    let snapshot = editor.dir.join("preview.jpg");
    // The poller keeps the engine's last picture; tests read one from the draft's folder.
    let engine_frame = editor.live.is_some() || (app.fixture && snapshot.is_file());
    // Until the engine's first frame: the base's own picture, then its colour.
    let poster = || match base["kind"].as_str() {
        Some("image" | "video") => base["source"].as_str().map(|p| editor.dir.join(p)),
        Some("theme") => theme_item(app, base).and_then(|w| w.preview.clone().or(w.video.clone())),
        _ => None,
    };
    let size = (canvas.width() as u32, canvas.height() as u32);
    if app.fixture && engine_frame && let Some(image) = app.images.borrow_mut().get(&snapshot, size) {
        editor.canvas_frame.replace(Some(image));
    }
    let image = editor.canvas_frame.borrow().clone()
        .or_else(|| poster().and_then(|p| app.images.borrow_mut().get(&p, size)));
    b.fill(canvas, radius, swatch(base, b.p.well));
    if let Some(image) = image {
        crate::stage::image_round(b, canvas, &image, 1.0, radius);
    }
    b.stroke(canvas, radius, b.px(1.0), b.p.edge);
    super::canvas::overlay(app, b, canvas);
    let trying = editor
        .hover
        .as_ref()
        .and_then(|id| editor.effects.iter().find(|e| &e.id == id))
        .map(|e| format!("Trying {}. Click to add it.", e.name));
    let hint = if let Some(trying) = trying {
        trying
    } else if !editor.diagnostics.is_empty() {
        "The preview is paused: the shader has a problem.".into()
    } else if editor.preview.error.is_some() {
        "No preview. Updating Glaze should bring it back.".into()
    } else if !app.fixture && !engine_frame {
        "Starting the preview\u{2026}".into()
    } else {
        super::canvas::hint(app, canvas).into()
    };
    let r = Rect::new(canvas.left, canvas.bottom + b.px(12.0), canvas.width(), b.px(22.0));
    text(b, r, &hint, 12.0, 400, b.p.ink3, Align::Center);
    true
}

fn shader(app: &App, b: &mut B, area: Rect) {
    let editor = active(app).unwrap();
    let r = Rect::new(
        area.left + b.px(8.0),
        area.top + b.px(12.0),
        area.width() - b.px(16.0),
        area.height() - b.px(24.0),
    );
    b.fill(r, b.px(20.0), b.p.panel);
    let filename = editor
        .shader
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|p| p.to_string_lossy())
        .unwrap_or_default();
    text(
        b,
        Rect::new(
            r.left + b.px(20.0),
            r.top + b.px(12.0),
            r.width() - b.px(40.0),
            b.px(30.0),
        ),
        &filename,
        13.0,
        600,
        b.p.ink1,
        Align::Start,
    );
    b.hline(
        r.left + b.px(16.0),
        r.right - b.px(16.0),
        r.top + b.px(52.0),
        b.p.line,
    );
    let code = Rect::new(
        r.left + b.px(58.0),
        r.top + b.px(69.0),
        r.width() - b.px(78.0),
        r.height() - b.px(92.0),
    );
    let mono = TextStyle::new("Cascadia Mono", b.px(12.0));
    let row = b.px(22.0);
    let max = (code.height() / row) as usize;
    for (i, source) in editor.source.lines().take(max).enumerate() {
        let y = code.top + i as f32 * row;
        let error = editor.diagnostics.iter().any(|e| e.line == i + 1);
        let number = Rect::new(r.left + b.px(12.0), y, b.px(32.0), row);
        b.text_in(
            number,
            &(i + 1).to_string(),
            &mono,
            if error { b.p.ink1 } else { b.p.ink3 },
            Align::End,
        );
        if error {
            b.fill(
                Rect::new(r.left + b.px(5.0), y + b.px(6.0), b.px(3.0), b.px(10.0)),
                b.px(1.5),
                b.p.ink1,
            );
        }
        if app
            .field
            .as_ref()
            .is_none_or(|f| f.id != FieldId::ShaderCode)
        {
            b.text_in(
                Rect::new(code.left, y, code.width(), row),
                source,
                &mono,
                if source.trim().starts_with("//") {
                    b.p.ink3
                } else {
                    b.p.ink1
                },
                Align::Start,
            );
            if error {
                b.hline(code.left, code.right, y + row - b.px(2.0), b.p.ink2);
            }
        }
    }
    let k = crate::app::field_key(&FieldId::ShaderCode);
    b.hit(
        k,
        code,
        Role::TextInput,
        "Shader source",
        Action::Field(FieldId::ShaderCode),
        Behavior::Click,
    );
    if let Some(field) = app.field.as_ref().filter(|f| f.id == FieldId::ShaderCode) {
        field.field.set_rect(code);
        field.field.set_style(&mono, b.p.ink1);
        b.list.ops.push(glaze_ui::Op::TextField {
            rect: code,
            field: field.field.clone(),
            revision: field.field.revision(),
        });
    }
}
