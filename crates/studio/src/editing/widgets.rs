//! Widget layout transactions and reusable manifest field controls.

use glaze_ui::controls::Glyph;
use glaze_ui::controls::{Align, ButtonKind, Font, key};
use glaze_ui::{Point, Rect};
use glaze_widgets::layout::{Instance, Layout};
use glaze_widgets::manifest::{SelectOption, Setting as WidgetSetting, WidgetManifest};
use serde_json::{Map, Value, json};

use crate::actions::{Action, Choices, Edit, FieldId, Page};
use crate::app::{App, Overlay};
use crate::docs::{DocId, Op, token};
use crate::theme::glyph;
use crate::ui::{B, Col, label, swatches, text_field};

/// The layout as the file says.
pub(crate) fn layout(app: &App) -> Layout {
    let text = serde_json::to_string(&app.docs.doc(DocId::Widgets).raw).unwrap_or_default();
    Layout::parse(&text).unwrap_or_default()
}

fn device(app: &App) -> String {
    app.display().map_or_else(String::new, |m| m.device.clone())
}

/// The instances showing on the stage's display, with offline-display widgets placed on
/// the primary grid without colliding with home widgets.
pub(crate) fn here(app: &App, layout: &Layout) -> Vec<Instance> {
    let devices: Vec<String> = app.monitors.iter().map(|m| m.device.clone()).collect();
    let primary = app.monitors.iter().position(|m| m.primary).unwrap_or(0);
    let device = device(app);
    if device.is_empty() {
        return Vec::new();
    }
    let shown = match app.monitors.get(primary) {
        Some(main) => {
            let grid = crate::stage::grid_for(layout, main);
            glaze_widgets::layout::as_shown(&layout.instances, &devices, primary, &grid, |i| i.size)
        }
        None => layout.instances.clone(),
    };
    let grid = display_grid(app, layout);
    shown
        .into_iter()
        .filter(|i| i.monitor == device)
        .map(|mut i| {
            if let Some(grid) = &grid {
                let (cell, size) = grid.clamp(i.cell, i.size);
                i.cell = cell;
                i.size = size;
            }
            i
        })
        .collect()
}

pub fn count_here(app: &App) -> usize {
    here(app, &layout(app)).len()
}

pub fn glyph_of(id: &str) -> Glyph {
    match id {
        "clock" => glyph::CLOCK,
        "calendar" => glyph::CALENDAR,
        "countdown" => glyph::TIMER,
        "crypto" => glyph::COIN,
        "heatmap" => glyph::HEATMAP,
        "launcher" => glyph::LAUNCH,
        "media-pill" | "now-playing" => glyph::MUSIC,
        "notes" => glyph::NOTES,
        "photo" => glyph::PHOTO,
        "quick-toggles" => glyph::TOGGLES,
        "quote" => glyph::QUOTE,
        "rss" => glyph::RSS,
        "system-monitor" => glyph::CHIP,
        "timer" => glyph::TIMER,
        "todo" => glyph::TODO,
        "weather" => glyph::WEATHER,
        _ => glyph::WIDGETS,
    }
}

/// Creates one editable definition plus the examples, then opens the file in the user's editor.
pub fn new_custom(app: &mut App) {
    let result = (|| -> anyhow::Result<std::path::PathBuf> {
        use std::io::Write;
        let folder = glaze_widgets::custom::install_examples()?;
        for index in 1..=10000 {
            let path = folder.join(format!("widget-{index}.json"));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(mut file) => {
                    let mut definition: Value =
                        serde_json::from_str(glaze_widgets::custom::EXAMPLES[0].1)?;
                    definition["title"] = json!(format!("Custom widget {index}"));
                    file.write_all(&serde_json::to_vec_pretty(&definition)?)?;
                    return Ok(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        anyhow::bail!("Choose a new custom widget filename in your widgets folder")
    })();
    match result {
        Ok(path) => {
            app.registry = glaze_widgets::registry::builtins();
            crate::system::open(&path.to_string_lossy());
            app.toast(
                "Custom widget created. Edit its JSON, then add it from the catalog.",
                None,
            );
        }
        Err(e) => app.toast(e.to_string(), None),
    }
}

pub(crate) fn group_of(s: &WidgetSetting) -> Option<&str> {
    match s {
        WidgetSetting::Boolean { group, .. }
        | WidgetSetting::Number { group, .. }
        | WidgetSetting::Slider { group, .. }
        | WidgetSetting::String { group, .. }
        | WidgetSetting::Select { group, .. }
        | WidgetSetting::Color { group, .. }
        | WidgetSetting::File { group, .. }
        | WidgetSetting::Image { group, .. }
        | WidgetSetting::Font { group, .. }
        | WidgetSetting::List { group, .. }
        | WidgetSetting::Place { group, .. } => group.as_deref(),
    }
}

fn option(o: &SelectOption) -> (String, String) {
    match o {
        SelectOption::Plain(v) => (v.clone(), capitalize(v)),
        SelectOption::Detailed(d) => (
            d.value.clone(),
            d.label.clone().unwrap_or_else(|| capitalize(&d.value)),
        ),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// One manifest setting as a row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn widget_setting(
    app: &App,
    b: &mut B,
    c: &mut Col,
    base: &str,
    resolved: &Map<String, Value>,
    s: &WidgetSetting,
    instance: &Instance,
    manifest: &WidgetManifest,
) {
    let key_of = |k: &str| format!("{base}/settings/{}", token(k));
    match s {
        WidgetSetting::Boolean {
            key: k, label: l, ..
        } => {
            let on = resolved.get(k).and_then(Value::as_bool).unwrap_or(false);
            let row = Rect::new(c.x, c.y, c.w, b.px(36.0));
            label(b, row, l, "", None);
            b.switch(
                key(("ws", k.as_str())),
                Point::new(c.x + c.w - b.px(36.0), c.y + b.px(8.0)),
                on,
                l,
                Action::Toggle(Edit::new(DocId::Widgets, key_of(k), l.as_str()), on),
            );
            c.y += b.px(40.0);
        }
        WidgetSetting::Number {
            key: k,
            label: l,
            min: None,
            ..
        } => {
            let v = resolved.get(k).and_then(Value::as_f64).unwrap_or(0.0);
            let row = Rect::new(c.x, c.y, c.w, b.px(36.0));
            label(b, row, l, "", None);
            let w = b.px(120.0);
            stepper(
                b,
                Rect::new(c.x + c.w - w, c.y + b.px(2.0), w, b.px(32.0)),
                "",
                v as u32,
                Action::Set(
                    Edit::new(DocId::Widgets, key_of(k), l.as_str()),
                    json!(v - 1.0),
                ),
                Action::Set(
                    Edit::new(DocId::Widgets, key_of(k), l.as_str()),
                    json!(v + 1.0),
                ),
            );
            c.y += b.px(40.0);
        }
        WidgetSetting::Number {
            key: k,
            label: l,
            min,
            max,
            step,
            ..
        } => {
            let (min, max) = (min.unwrap_or(0.0), max.unwrap_or(100.0));
            slider(
                b,
                c,
                resolved,
                k,
                l,
                (min, max, step.unwrap_or(1.0)),
                "",
                key_of(k),
            );
        }
        WidgetSetting::Slider {
            key: k,
            label: l,
            min,
            max,
            step,
            unit,
            ..
        } => {
            slider(
                b,
                c,
                resolved,
                k,
                l,
                (*min, *max, step.unwrap_or(1.0)),
                unit.as_deref().unwrap_or(""),
                key_of(k),
            );
        }
        WidgetSetting::Select {
            key: k,
            label: l,
            options,
            ..
        } => {
            let current = resolved
                .get(k)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let opts: Vec<(String, String)> = options.iter().map(option).collect();
            let edit = Edit::new(DocId::Widgets, key_of(k), l.as_str());
            let variant = opts.len() >= 3
                && matches!(
                    k.as_str(),
                    "variant"
                        | "face"
                        | "layout"
                        | "style"
                        | "look"
                        | "shape"
                        | "display"
                        | "frame"
                );
            if variant {
                let items: Vec<(&str, bool, Action)> = opts
                    .iter()
                    .map(|(v, name)| {
                        (
                            name.as_str(),
                            *v == current,
                            Action::Set(edit.clone(), json!(v)),
                        )
                    })
                    .collect();
                crate::ui::tiles(
                    b,
                    c,
                    key(("variants", k.as_str())),
                    3,
                    false,
                    &items,
                    |b, i, pic| variant_tile(b, instance, manifest, k, &opts[i].0, pic),
                );
            } else if opts.len() <= 3 && opts.iter().map(|o| o.1.len()).sum::<usize>() < 26 {
                let labels: Vec<&str> = opts.iter().map(|o| o.1.as_str()).collect();
                let row = Rect::new(c.x, c.y, c.w, b.px(36.0));
                label(b, row, l, "", None);
                let w = b.segmented_width(&labels);
                let at = opts.iter().position(|o| o.0 == current);
                b.segmented(
                    key(("ws", k.as_str())),
                    Rect::new(c.x + c.w - w, c.y + b.px(3.0), w, b.px(30.0)),
                    &labels,
                    at,
                    l,
                    false,
                    |i| Action::Set(edit.clone(), json!(opts[i].0)),
                );
                c.y += b.px(40.0);
            } else {
                let row = Rect::new(c.x, c.y, c.w, b.px(36.0));
                label(b, row, l, "", None);
                let shown = opts
                    .iter()
                    .find(|o| o.0 == current)
                    .map_or(current.clone(), |o| o.1.clone());
                let w = b.select_width(&shown).max(b.px(110.0));
                b.select(
                    key(("ws", k.as_str())),
                    Rect::new(c.x + c.w - w, c.y + b.px(3.0), w, b.px(30.0)),
                    &shown,
                    l,
                    Action::Choose(Choices {
                        edit,
                        options: opts.iter().map(|(v, n)| (json!(v), n.clone())).collect(),
                        current: Some(json!(current)),
                    }),
                );
                c.y += b.px(40.0);
            }
        }
        WidgetSetting::String {
            key: k, label: l, ..
        }
        | WidgetSetting::Font {
            key: k, label: l, ..
        } => {
            let caption = b.font(Font::Body);
            b.text_at(c.x, c.y, l, &caption, b.p.ink1);
            let current = resolved.get(k).and_then(Value::as_str).unwrap_or("");
            text_field(
                app,
                b,
                Rect::new(c.x, c.y + b.px(24.0), c.w, b.px(32.0)),
                FieldId::Text(DocId::Widgets, key_of(k).into()),
                None,
                "",
                current,
                l,
            );
            c.y += b.px(64.0);
        }
        WidgetSetting::Color {
            key: k, label: l, ..
        } => {
            let caption = b.font(Font::Body);
            b.text_at(c.x, c.y, l, &caption, b.p.ink1);
            c.y += b.px(28.0);
            let edit = Edit::new(DocId::Widgets, key_of(k), l.as_str());
            swatches(
                app,
                b,
                c,
                &edit,
                resolved.get(k),
                None,
                &[
                    [0xff, 0xff, 0xff],
                    [0x5b, 0x8d, 0xef],
                    [0x7f, 0xae, 0x8e],
                    [0xc8, 0x8d, 0x3c],
                    [0xc9, 0x6b, 0x73],
                ],
            );
        }
        WidgetSetting::File {
            key: k, label: l, ..
        }
        | WidgetSetting::Image {
            key: k, label: l, ..
        } => {
            let row = Rect::new(c.x, c.y, c.w, b.px(36.0));
            let current = resolved.get(k).and_then(Value::as_str).unwrap_or("");
            let shown = if current.is_empty() {
                "None"
            } else {
                current.rsplit(['/', '\\']).next().unwrap_or(current)
            };
            label(
                b,
                Rect::new(c.x, c.y, c.w - b.px(120.0), b.px(36.0)),
                l,
                shown,
                None,
            );
            let w = b.button_width("Choose", false, true);
            b.button(
                key(("pick", k.as_str())),
                Rect::new(row.right - w, c.y + b.px(4.0), w, b.px(28.0)),
                "Choose",
                None,
                ButtonKind::Secondary,
                true,
                Action::PickFile("image".into(), key_of(k)),
            );
            c.y += b.px(44.0);
        }
        WidgetSetting::List {
            key: k,
            label: l,
            fields,
            max_items,
            ..
        } => {
            let caption = b.font(Font::Body);
            b.text_at(c.x, c.y, l, &caption, b.p.ink1);
            c.y += b.px(26.0);
            let items = resolved
                .get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let first = fields.first().map(list_key).unwrap_or_default();
            let list = Rect::new(c.x, c.y, c.w, items.len() as f32 * b.px(36.0));
            b.fill(list, b.px(10.0), b.p.well);
            for (n, item) in items.iter().enumerate() {
                let text = item
                    .get(&first)
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                    .unwrap_or_default();
                let r = Rect::new(c.x, c.y + n as f32 * b.px(36.0), c.w, b.px(36.0));
                crate::ui::list_row(
                    b,
                    r,
                    key(("list", k.as_str(), n)),
                    None,
                    &text,
                    Action::None,
                    Some(Action::ListRemove(key_of(k), n)),
                    n + 1 == items.len(),
                );
            }
            c.y = list.bottom + b.px(8.0);
            let full = max_items.is_some_and(|m| items.len() >= m);
            let field_w = c.w - b.px(80.0);
            text_field(
                app,
                b,
                Rect::new(c.x, c.y, field_w, b.px(32.0)),
                FieldId::Text(DocId::Studio, format!("/list_new{}", key_of(k)).into()),
                None,
                &format!(
                    "Add {}",
                    fields
                        .first()
                        .map_or("an item".into(), |f| list_label(f).to_lowercase())
                ),
                "",
                "New item",
            );
            b.button(
                key(("list-add", k.as_str())),
                Rect::new(c.x + field_w + b.px(8.0), c.y, b.px(72.0), b.px(32.0)),
                "Add",
                None,
                ButtonKind::Secondary,
                !full,
                Action::ListAdd(key_of(k)),
            );
            c.y += b.px(40.0);
        }
        WidgetSetting::Place { key: k, .. } => place(app, b, c, resolved.get(k), &key_of(k)),
    }
}

#[allow(clippy::too_many_arguments)]
fn slider(
    b: &mut B,
    c: &mut Col,
    resolved: &Map<String, Value>,
    k: &str,
    l: &str,
    range: (f64, f64, f64),
    unit: &str,
    path: String,
) {
    let v = resolved.get(k).and_then(Value::as_f64).unwrap_or(range.0);
    let lw = b.px(100.0);
    label(b, Rect::new(c.x, c.y, lw, b.px(40.0)), l, "", None);
    let text = format!(
        "{}{}{unit}",
        trim(v),
        if unit.is_empty() { "" } else { " " }
    );
    b.slider(
        key(("ws", k)),
        Rect::new(c.x + lw, c.y, c.w - lw, b.px(40.0)),
        v,
        range,
        &text,
        b.px(52.0),
        l,
        Action::Slider(Edit::new(DocId::Widgets, path, l)),
    );
    c.y += b.px(40.0);
}

fn trim(v: f64) -> String {
    if v.fract().abs() < 1e-6 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// A − value + stepper.
pub(crate) fn stepper(b: &mut B, rect: Rect, name: &str, value: u32, minus: Action, plus: Action) {
    let p = *b.p;
    b.fill(rect, b.px(8.0), p.well);
    let caption = b.font(Font::Caption);
    let strong = b.font(Font::Strong);
    let mut x = rect.left + b.px(10.0);
    if !name.is_empty() {
        let (w, _) = b.measure(name, &caption);
        b.text_in(
            Rect::new(x, rect.top, w + b.px(2.0), rect.height()),
            name,
            &caption,
            p.ink3,
            Align::Start,
        );
        x += w + b.px(10.0);
    }
    b.text_in(
        Rect::new(x, rect.top, b.px(30.0), rect.height()),
        &value.to_string(),
        &strong,
        p.ink1,
        Align::Start,
    );
    let s = b.px(26.0);
    b.icon_button(
        key(("minus", name, rect.left as i32)),
        Rect::new(
            rect.right - s * 2.0 - b.px(4.0),
            rect.top + (rect.height() - s) / 2.0,
            s,
            s,
        ),
        '\u{E738}',
        &format!("Less {name}"),
        false,
        true,
        minus,
    );
    b.icon_button(
        key(("plus", name, rect.left as i32)),
        Rect::new(
            rect.right - s - b.px(2.0),
            rect.top + (rect.height() - s) / 2.0,
            s,
            s,
        ),
        glyph::ADD,
        &format!("More {name}"),
        false,
        true,
        plus,
    );
}

/// The place setting: automatic or a town, with search.
fn place(app: &App, b: &mut B, c: &mut Col, value: Option<&Value>, path: &str) {
    let p = *b.p;
    let town = value.and_then(|v| v.get("name")).and_then(Value::as_str);
    b.segmented(
        key(("place-mode", path)),
        Rect::new(c.x, c.y, c.w, b.px(32.0)),
        &["Automatic", "A town"],
        Some(usize::from(town.is_some())),
        "Location",
        true,
        |i| {
            if i == 0 {
                Action::PlaceAuto
            } else {
                Action::Field(FieldId::PlaceSearch)
            }
        },
    );
    c.y += b.px(40.0);
    if let Some(name) = town {
        let card = Rect::new(c.x, c.y, c.w, b.px(50.0));
        b.fill(card, b.px(10.0), p.well);
        b.icon(
            Rect::new(card.left + b.px(10.0), card.top, b.px(18.0), card.height()),
            glyph::PLACE,
            14.0,
            p.ink2,
        );
        let strong = b.font(Font::Strong);
        let caption = b.font(Font::Caption);
        b.text_at(
            card.left + b.px(38.0),
            card.top + b.px(8.0),
            name,
            &strong,
            p.ink1,
        );
        let region = [
            value.and_then(|v| v.get("region")),
            value.and_then(|v| v.get("country")),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(", ");
        b.text_at(
            card.left + b.px(38.0),
            card.top + b.px(27.0),
            &region,
            &caption,
            p.ink3,
        );
        c.y += b.px(58.0);
    }
    text_field(
        app,
        b,
        Rect::new(c.x, c.y, c.w, b.px(32.0)),
        FieldId::PlaceSearch,
        Some(glyph::SEARCH),
        if town.is_some() {
            "Find another town"
        } else {
            "Find a town"
        },
        "",
        "Find a town",
    );
    c.y += b.px(38.0);
    for (i, found) in app.places.iter().take(5).enumerate() {
        let name = found.get("name").and_then(Value::as_str).unwrap_or("");
        let detail = [found.get("admin1"), found.get("country")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        crate::ui::nav_row(b, c, glyph::PLACE, name, &detail, Action::PlacePick(i));
    }
    if !app.text(&FieldId::PlaceSearch).is_empty() && app.places.is_empty() {
        let caption = b.font(Font::Caption);
        b.text_at(c.x, c.y, "No towns found yet.", &caption, p.ink3);
        c.y += b.px(22.0);
    }
}

/// A variant tile: the widget's own view with that variant, at tile size.
fn variant_tile(
    b: &mut B,
    instance: &Instance,
    manifest: &WidgetManifest,
    setting: &str,
    value: &str,
    pic: Rect,
) {
    b.fill(
        pic,
        b.px(8.0),
        glaze_ui::Rgba::rgb8([0x2a, 0x30, 0x4a], 1.0),
    );
    let mut settings = instance.settings.clone();
    settings.insert(setting.to_owned(), json!(value));
    let placed = glaze_widgets::layout::Placed {
        instance: format!("{}-tile", instance.instance),
        widget: instance.widget.clone(),
        cell: [0, 0],
        size: instance.size,
        settings: manifest.resolve_settings(&settings),
        appearance: glaze_widgets::look::json_of(&glaze_widgets::look::defaults()),
        own: Map::new(),
    };
    let mut storage =
        glaze_widgets::storage::Storage::new(std::env::temp_dir().join("glaze-studio-tiles"));
    let now = glaze_shell::preview::widgets::Stamp::now();
    let Ok(model) = glaze_shell::preview::widgets::Model::new(placed.clone(), &mut storage, now)
    else {
        return;
    };
    let tokens = glaze_shell::preview::widgets::tokens(&placed.appearance);
    let inner = pic.inflate(-b.px(6.0));
    let aspect = instance.size[0] as f32 / instance.size[1].max(1) as f32;
    let (w, h) = if inner.width() / inner.height() > aspect {
        (inner.height() * aspect, inner.height())
    } else {
        (inner.width(), inner.width() / aspect)
    };
    let scale = w / (instance.size[0] as f32 * 100.0);
    let list = glaze_shell::preview::widgets::view(
        &model,
        &tokens,
        glaze_shell::preview::widgets::Frame {
            size: (w.max(1.0) as u32, h.max(1.0) as u32),
            scale,
            now,
            instant: std::time::Instant::now(),
            editing: false,
        },
        b.text,
    );
    let (x, y) = (
        inner.left + (inner.width() - w) / 2.0,
        inner.top + (inner.height() - h) / 2.0,
    );
    b.fill(
        Rect::new(x, y, w, h),
        22.0 * scale,
        glaze_ui::Rgba::rgb8([0x34, 0x3a, 0x42], 0.6),
    );
    b.list
        .ops
        .extend(crate::stage::offset(&list.ops, x.round(), y.round()));
}

/// The instance's index in the raw JSON `instances` array (which may differ from the parsed
/// layout if the file contains skipped invalid entries).
fn raw_index_of(app: &App, instance: &str) -> Option<usize> {
    app.docs
        .doc(DocId::Widgets)
        .raw
        .get("instances")?
        .as_array()?
        .iter()
        .position(|i| i.get("instance").and_then(Value::as_str) == Some(instance))
}

/// Appends an instance to `widgets.json`, creating the `instances` array when the file is empty.
fn append_instance_op(raw: &Value, value: Value) -> Op {
    match raw.get("instances").and_then(Value::as_array) {
        Some(items) => Op {
            doc: DocId::Widgets,
            path: format!("/instances/{}", items.len()),
            value: Some(value),
        },
        None => Op {
            doc: DocId::Widgets,
            path: "/instances".into(),
            value: Some(Value::Array(vec![value])),
        },
    }
}

fn instance_at<'a>(app: &App, layout: &'a Layout, index: usize) -> Option<&'a Instance> {
    app.docs
        .doc(DocId::Widgets)
        .raw
        .get("instances")
        .and_then(Value::as_array)
        .and_then(|items| items.get(index))
        .and_then(|item| item.get("instance"))
        .and_then(Value::as_str)
        .and_then(|id| layout.get(id))
        .or_else(|| layout.instances.get(index))
}

/// This display's widget grid, as the shell computes it.
fn display_grid(app: &App, layout: &Layout) -> Option<glaze_widgets::layout::Grid> {
    app.display().map(|monitor| crate::stage::grid_for(layout, monitor))
}

/// Whether `cell`+`size` fits in `grid` without overlapping `occupied` (apart from `except`).
fn spot_free(
    grid: Option<&glaze_widgets::layout::Grid>,
    occupied: &[Instance],
    cell: [u32; 2],
    size: [u32; 2],
    except: &str,
) -> bool {
    if size[0] == 0 || size[1] == 0 {
        return false;
    }
    if let Some(g) = grid
        && (cell[0].saturating_add(size[0]) > g.cols || cell[1].saturating_add(size[1]) > g.rows)
    {
        return false;
    }
    occupied.iter().filter(|i| i.instance != except).all(|i| {
        cell[0].saturating_add(size[0]) <= i.cell[0]
            || i.cell[0].saturating_add(i.size[0]) <= cell[0]
            || cell[1].saturating_add(size[1]) <= i.cell[1]
            || i.cell[1].saturating_add(i.size[1]) <= cell[1]
    })
}

/// The first free cell for `size` on this display, row by row.
fn first_free(app: &App, layout: &Layout, size: [u32; 2]) -> Option<[u32; 2]> {
    let grid = display_grid(app, layout);
    let (cols, rows) = grid.as_ref().map_or((24, 12), |g| (g.cols, g.rows));
    if size[0] == 0 || size[1] == 0 || size[0] > cols || size[1] > rows {
        return None;
    }
    let occupied = here(app, layout);
    (0..=rows - size[1])
        .flat_map(|r| (0..=cols - size[0]).map(move |c| [c, r]))
        .find(|&cell| spot_free(grid.as_ref(), &occupied, cell, size, ""))
}

pub fn run(app: &mut App, action: Action) {
    match action {
        Action::SelectWidget(id) => {
            app.go(Page::Widgets);
            app.nav.widget = id;
        }
        Action::AddWidgetSheet => {
            app.registry = glaze_widgets::registry::builtins();
            app.go(Page::Widgets);
            app.texts.remove(&FieldId::WidgetSearch);
            app.overlay = Some(Overlay::AddWidget);
        }
        Action::AddWidget(id) => add(app, &id),
        Action::DuplicateWidget => {
            let Some(id) = app.nav.widget.clone() else {
                return;
            };
            let l = layout(app);
            let Some(i) = l.get(&id).cloned() else { return };
            let occupied = here(app, &l);
            let total = l.instances.iter().filter(|other| other.widget == i.widget).count();
            let here_count = occupied.iter().filter(|other| other.widget == i.widget).count();
            if app
                .registry
                .get(&i.widget)
                .is_some_and(|widget| !widget.manifest.instances.allows(total, here_count))
            {
                app.alert("This widget has reached its instance limit");
                return;
            }
            let shown_size = occupied
                .iter()
                .find(|other| other.instance == id)
                .map_or(i.size, |other| other.size);
            let target_device = device(app);
            match first_free(app, &l, shown_size) {
                Some(cell) => {
                    let duplicated = (|| -> anyhow::Result<String> {
                        let root = glaze_widgets::files::user("widget-data")?;
                        duplicate_on(
                            &mut app.docs,
                            l,
                            &id,
                            cell,
                            (!target_device.is_empty()).then_some(target_device.as_str()),
                            Some(shown_size),
                            &root,
                        )
                    })();
                    match duplicated {
                        Ok(new_id) => {
                            app.nav.widget = Some(new_id);
                            app.dirty = true;
                        }
                        Err(error) => app.alert(format!("Could not duplicate: {error:#}")),
                    }
                }
                None => app.alert(format!(
                    "No room for another on Display {}",
                    app.nav.display + 1
                )),
            }
        }
        Action::RemoveWidget => {
            let Some(id) = app.nav.widget.clone() else {
                return;
            };
            let l = layout(app);
            if let (Some(n), Some(instance)) = (raw_index_of(app, &id), l.get(&id)) {
                let name = app
                    .registry
                    .get(&instance.widget)
                    .map_or("Widget".into(), |m| m.manifest.name.clone());
                app.apply(
                    "Remove widget",
                    vec![Op {
                        doc: DocId::Widgets,
                        path: format!("/instances/{n}"),
                        value: None,
                    }],
                );
                if layout(app).get(&id).is_none() {
                    app.nav.widget = None;
                    app.toast_undo(format!("Removed {name}"));
                }
            }
        }
        Action::ResizeWidget(dw, dh) => nudge(app, 0, 0, dw, dh),
        Action::ArrangeOnDesktop if app.panel.as_ref().is_some_and(|state| state.windowed) => {
            app.run(Action::Panel(crate::panel::Command::Open(crate::panel::Page::Widgets)));
        }
        Action::ArrangeOnDesktop => arrange(),
        Action::ListAdd(path) => {
            let new_id = FieldId::Text(DocId::Studio, format!("/list_new{path}").into());
            let text = app.text(&new_id).trim().to_owned();
            if text.is_empty() {
                app.focus_field(new_id);
                return;
            }
            let (instance, k) = split_setting(&path);
            let l = layout(app);
            let Some(i) = instance_at(app, &l, instance) else {
                return;
            };
            let Some(manifest) = app.registry.get(&i.widget).map(|m| m.manifest.clone()) else {
                return;
            };
            let resolved = manifest.resolve_settings(&i.settings);
            let mut items = resolved
                .get(&k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let first = manifest.settings.iter().find_map(|s| match s {
                WidgetSetting::List { key, fields, .. } if *key == k => {
                    fields.first().map(list_key)
                }
                _ => None,
            });
            if let Some(first) = first {
                items.push(json!({ first: text }));
                app.apply(
                    "Add item",
                    vec![Op {
                        doc: DocId::Widgets,
                        path,
                        value: Some(Value::Array(items)),
                    }],
                );
                app.texts.remove(&new_id);
            }
        }
        Action::ListRemove(path, n) => {
            let (instance, k) = split_setting(&path);
            let l = layout(app);
            let Some(i) = instance_at(app, &l, instance) else {
                return;
            };
            let Some(manifest) = app.registry.get(&i.widget).map(|m| m.manifest.clone()) else {
                return;
            };
            let mut items = manifest
                .resolve_settings(&i.settings)
                .get(&k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if n < items.len() {
                items.remove(n);
                app.apply(
                    "Remove item",
                    vec![Op {
                        doc: DocId::Widgets,
                        path,
                        value: Some(Value::Array(items)),
                    }],
                );
            }
        }
        Action::PlacePick(n) => {
            let Some(found) = app.places.get(n).cloned() else {
                return;
            };
            let Some(path) = place_path(app) else { return };
            let value = json!({
                "name": found.get("name").cloned().unwrap_or(Value::Null),
                "lat": found.get("lat").cloned().unwrap_or(Value::Null),
                "lon": found.get("lon").cloned().unwrap_or(Value::Null),
                "region": found.get("admin1").cloned().unwrap_or(Value::Null),
                "country": found.get("country").cloned().unwrap_or(Value::Null),
            });
            let value: Map<String, Value> = value
                .as_object()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, v)| !v.is_null())
                .collect();
            app.apply(
                "Location",
                vec![Op {
                    doc: DocId::Widgets,
                    path,
                    value: Some(Value::Object(value)),
                }],
            );
            app.places.clear();
            app.texts.remove(&FieldId::PlaceSearch);
            app.blur_field();
        }
        Action::PlaceAuto => {
            if let Some(path) = place_path(app) {
                app.apply(
                    "Location",
                    vec![Op {
                        doc: DocId::Widgets,
                        path,
                        value: Some(Value::Null),
                    }],
                );
            }
        }
        Action::PickFile(kind, path) => {
            let (folder, filters) = if kind == "cursors" {
                (true, &[][..])
            } else {
                (false, crate::dialogs::PICTURES)
            };
            if let Some(file) = crate::dialogs::pick(
                app.window,
                if folder {
                    "Choose a folder of pointers"
                } else {
                    "Choose a picture"
                },
                folder,
                filters,
            ) {
                let doc = if kind == "cursors" {
                    DocId::Config
                } else {
                    DocId::Widgets
                };
                app.apply(
                    "Picture",
                    vec![Op {
                        doc,
                        path,
                        value: Some(json!(file.display().to_string())),
                    }],
                );
            }
        }
        _ => {}
    }
}

/// Copy content before committing its layout; rollback only the new instance on a failed write.
fn duplicate(
    docs: &mut crate::docs::Docs,
    layout: Layout,
    id: &str,
    cell: [u32; 2],
    root: &std::path::Path,
) -> anyhow::Result<String> {
    duplicate_on(docs, layout, id, cell, None, None, root)
}

fn duplicate_on(
    docs: &mut crate::docs::Docs,
    mut layout: Layout,
    id: &str,
    cell: [u32; 2],
    monitor: Option<&str>,
    size: Option<[u32; 2]>,
    root: &std::path::Path,
) -> anyhow::Result<String> {
    let widget = layout
        .get(id)
        .ok_or_else(|| anyhow::anyhow!("no instance {id:?}"))?
        .widget
        .clone();
    let new_id = layout.new_id_avoiding(&widget, |candidate| {
        root.join(candidate).exists() || root.join(format!("{candidate}.json")).exists()
    });
    layout.duplicate_as(id, cell, &new_id)?;
    if let Some(added) = layout.instances.iter_mut().find(|i| i.instance == new_id) {
        if let Some(monitor) = monitor.filter(|m| !m.is_empty()) {
            added.monitor = monitor.to_owned();
        }
        if let Some(size) = size {
            added.size = size;
        }
    }
    let mut storage = glaze_widgets::storage::Storage::new(root.to_owned());
    storage.duplicate(id, &new_id)?;
    let copied = glaze_widgets::pick::copy_instance_checked(root, id, &new_id).and_then(|()| {
        let value = serde_json::to_value(layout.get(&new_id))?;
        let op = append_instance_op(&docs.doc(DocId::Widgets).raw, value);
        docs.edit("Duplicate widget", &[op])
    });
    if let Err(error) = copied {
        glaze_widgets::pick::remove_instance(root, &new_id);
        let _ = storage.remove(&new_id);
        return Err(error);
    }
    Ok(new_id)
}

#[cfg(test)]
mod duplication_tests {
    use super::*;
    #[test]
    fn studio_duplicates_owned_photos_and_rolls_back_when_the_layout_is_invalid() {
        let root = std::env::temp_dir().join(format!("glaze-studio-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("photo-1/files")).unwrap();
        std::fs::write(root.join("photo-1/files/picture.png"), b"picked picture").unwrap();
        let url = glaze_widgets::pick::data_url("photo", "photo-1", "picture.png");
        let raw = json!({"instances":[{"instance":"photo-1","widget":"photo","monitor":"primary","cell":[0,0],"size":[2,2],"settings":{"images":[url]}}]}).to_string();
        let mut storage = glaze_widgets::storage::Storage::new(root.clone());
        storage.set("photo-1", "current", Some(json!(url))).unwrap();
        let mut docs = crate::docs::Docs::fixture(["{}", "{\"version\":1}", &raw, "{}"]);
        let copied = duplicate(
            &mut docs,
            Layout::parse(&raw).unwrap(),
            "photo-1",
            [2, 0],
            &root,
        )
        .unwrap();
        let owned_url = glaze_widgets::pick::data_url("photo", &copied, "picture.png");
        assert_eq!(
            docs.doc(DocId::Widgets).raw["instances"][1]["settings"]["images"][0],
            owned_url
        );
        assert_eq!(storage.get(&copied, "current").unwrap(), json!(owned_url));
        glaze_widgets::pick::remove_instance(&root, "photo-1");
        assert_eq!(
            std::fs::read(root.join(&copied).join("files/picture.png")).unwrap(),
            b"picked picture"
        );
        let layout = Layout::parse(&docs.doc(DocId::Widgets).raw.to_string()).unwrap();
        let mut broken = crate::docs::Docs::fixture(["{}", "{\"version\":1}", "broken", "{}"]);
        assert!(duplicate(&mut broken, layout, &copied, [4, 0], &root).is_err());
        assert!(!root.join("photo-3").exists());
        assert!(!root.join("photo-3.json").exists());
        assert!(root.join(&copied).join("files/picture.png").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adding_to_an_empty_widgets_document_allows_immediate_editing_and_undo_redo() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.docs = crate::docs::Docs::fixture(["{}", "{\"version\":1}", "{}", "{}"]);
        app.nav.display = 0;
        app.run(Action::AddWidget("clock".into()));
        let added = app.nav.widget.clone().expect("selected newly added widget");
        assert_eq!(added, "clock-1");
        let l = layout(&app);
        assert_eq!(l.instances.len(), 1);
        assert_eq!(l.instances[0].monitor, r"\\.\DISPLAY1");
        // Edit a setting and resize the newly added widget immediately.
        app.set(
            &Edit::new(DocId::Widgets, "/instances/0/settings/format24", "24-hour"),
            json!(true),
        );
        app.run(Action::ResizeWidget(1, 0));
        let edited = layout(&app);
        assert_eq!(edited.get(&added).unwrap().settings["format24"], json!(true));
        assert_eq!(
            edited.get(&added).unwrap().size[0],
            l.instances[0].size[0] + 1
        );
        // Undo resize, undo setting, undo add -> cleanly back to `{}`.
        app.run(Action::Undo);
        assert_eq!(layout(&app).get(&added).unwrap().size, l.instances[0].size);
        app.run(Action::Undo);
        assert!(layout(&app).get(&added).unwrap().settings.is_empty());
        app.run(Action::Undo);
        assert!(layout(&app).instances.is_empty());
        // Redo restores the added widget cleanly.
        app.run(Action::Redo);
        assert_eq!(layout(&app).instances.len(), 1);
        assert_eq!(layout(&app).instances[0].instance, added);
    }

    #[test]
    fn duplicate_after_undo_avoids_colliding_with_retained_storage_and_preserves_redo() {
        let root = std::env::temp_dir().join(format!(
            "glaze-studio-dup-undo-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let raw = json!({"instances":[{"instance":"notes-1","widget":"notes","monitor":"D1","cell":[0,0],"size":[4,4]}]}).to_string();
        let mut storage = glaze_widgets::storage::Storage::new(root.clone());
        storage.set("notes-1", "text", Some(json!("hello"))).unwrap();
        let mut docs = crate::docs::Docs::fixture(["{}", "{\"version\":1}", &raw, "{}"]);
        let first_copy = duplicate(
            &mut docs,
            Layout::parse(&raw).unwrap(),
            "notes-1",
            [4, 0],
            &root,
        )
        .unwrap();
        assert_eq!(first_copy, "notes-2");
        // Undo removes notes-2 from widgets.json while keeping notes-2.json on disk for redo.
        docs.undo().unwrap();
        assert!(root.join("notes-2.json").exists());
        let after_undo = Layout::parse(&docs.doc(DocId::Widgets).raw.to_string()).unwrap();
        let second_copy = duplicate(&mut docs, after_undo, "notes-1", [4, 0], &root).unwrap();
        assert_eq!(second_copy, "notes-3");
        assert_eq!(storage.get(&second_copy, "text").unwrap(), json!("hello"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn offline_fallback_widgets_never_overlap_newly_added_widgets_and_nudge_assigns_active_display() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.monitors.truncate(1); // Only DISPLAY1 connected; DISPLAY2 is offline.
        let raw = json!({
            "version": 2,
            "instances": [
                {"instance": "clock-1", "widget": "clock", "monitor": r"\\.\DISPLAY1", "cell": [0, 0], "size": [6, 4]},
                {"instance": "weather-1", "widget": "weather", "monitor": r"\\.\DISPLAY2", "cell": [0, 0], "size": [6, 4]}
            ]
        })
        .to_string();
        app.docs = crate::docs::Docs::fixture(["{}", "{\"version\":1}", &raw, "{}"]);
        // `here` places offline weather-1 at [6, 0] on DISPLAY1, so a new clock must not land on [6, 0].
        app.run(Action::AddWidget("clock".into()));
        let after_add = layout(&app);
        let added = after_add.get("clock-2").expect("clock-2 added");
        assert_ne!(added.cell, [0, 0]);
        assert_ne!(added.cell, [6, 0]);
        // Explicitly nudging the offline weather-1 moves it from its shown cell [6, 0] onto DISPLAY1.
        app.nav.widget = Some("weather-1".into());
        nudge(&mut app, 0, 1, 0, 0);
        let after_nudge = layout(&app);
        let weather = after_nudge.get("weather-1").unwrap();
        assert_eq!(weather.monitor, r"\\.\DISPLAY1");
        assert_eq!(weather.cell, [6, 1]);
    }

    #[test]
    fn failed_add_or_remove_on_invalid_widgets_doc_preserves_selection() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.docs = crate::docs::Docs::fixture(["{}", "{\"version\":1}", "{ broken", "{}"]);
        app.nav.widget = None;
        app.run(Action::AddWidget("clock".into()));
        assert!(app.nav.widget.is_none(), "failed add must not select a missing id");
    }
}

/// A list column's key and label (the manifest keeps them per variant).
fn list_key(f: &glaze_widgets::manifest::ListField) -> String {
    serde_json::to_value(f)
        .ok()
        .and_then(|v| v.get("key")?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn list_label(f: &glaze_widgets::manifest::ListField) -> String {
    serde_json::to_value(f)
        .ok()
        .and_then(|v| v.get("label")?.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// `/instances/<n>/settings/<key>` → `(n, key)`.
fn split_setting(path: &str) -> (usize, String) {
    let parts: Vec<&str> = path.split('/').collect();
    let n = parts
        .get(2)
        .and_then(|n| n.parse().ok())
        .unwrap_or(usize::MAX);
    let k = parts
        .get(4)
        .map(|k| k.replace("~1", "/").replace("~0", "~"))
        .unwrap_or_default();
    (n, k)
}

/// The selected widget's place setting.
fn place_path(app: &App) -> Option<String> {
    let id = app.nav.widget.clone()?;
    let l = layout(app);
    let n = raw_index_of(app, &id)?;
    let manifest = &app.registry.get(&l.get(&id)?.widget)?.manifest;
    let k = manifest.settings.iter().find_map(|s| match s {
        WidgetSetting::Place { key, .. } => Some(key.clone()),
        _ => None,
    })?;
    Some(format!("/instances/{n}/settings/{}", token(&k)))
}

fn add(app: &mut App, id: &str) {
    let Some(manifest) = app.registry.get(id).map(|m| m.manifest.clone()) else {
        return;
    };
    let monitor = device(app);
    if monitor.is_empty() {
        return;
    }
    app.go(Page::Widgets);
    let l = layout(app);
    let total = l.instances.iter().filter(|i| i.widget == id).count();
    let here_instances = here(app, &l);
    let here_count = here_instances.iter().filter(|i| i.widget == id).count();
    if !manifest.instances.allows(total, here_count) {
        app.alert("This widget has reached its instance limit");
        return;
    }
    let size = display_grid(app, &l)
        .and_then(|g| manifest.fit_size(manifest.size.default.map(f64::from), [g.cols, g.rows]))
        .unwrap_or(manifest.size.default);
    match first_free(app, &l, size) {
        Some(cell) => {
            let root = (!app.fixture)
                .then(|| glaze_widgets::files::user("widget-data").ok())
                .flatten();
            let instance = l.new_id_avoiding(id, |candidate| {
                root.as_ref().is_some_and(|dir| {
                    dir.join(candidate).exists() || dir.join(format!("{candidate}.json")).exists()
                })
            });
            let value = json!({ "instance": instance, "widget": id, "monitor": monitor, "cell": cell, "size": size });
            let op = append_instance_op(&app.docs.doc(DocId::Widgets).raw, value);
            app.apply(&format!("Add {}", manifest.name), vec![op]);
            if layout(app).get(&instance).is_some() {
                app.overlay = None;
                app.blur_field();
                app.nav.widget = Some(instance);
                app.toast_undo(format!("Added {}", manifest.name));
            }
        }
        None => {
            app.overlay = None;
            let largest = here_instances
                .into_iter()
                .max_by_key(|i| i.size[0] * i.size[1])
                .map(|i| i.instance);
            app.toast(
                format!(
                    "No room for {} on Display {}.",
                    manifest.name,
                    app.nav.display + 1
                ),
                largest.map(|id| ("Make room".to_owned(), Action::SelectWidget(Some(id)))),
            );
        }
    }
}

/// Moves (dx, dy cells) or resizes (dw, dh) the selected widget, if the new place is free.
pub(crate) fn nudge(app: &mut App, dx: i32, dy: i32, dw: i32, dh: i32) {
    let Some(id) = app.nav.widget.clone() else {
        return;
    };
    let l = layout(app);
    let Some(n) = raw_index_of(app, &id) else {
        return;
    };
    let Some(saved) = l.get(&id) else {
        return;
    };
    let Some(manifest) = app.registry.get(&saved.widget).map(|m| m.manifest.clone()) else {
        return;
    };
    let occupied = here(app, &l);
    let (base_cell, base_size) = occupied
        .iter()
        .find(|i| i.instance == id)
        .map_or((saved.cell, saved.size), |shown| (shown.cell, shown.size));
    let cell = [
        base_cell[0].saturating_add_signed(dx),
        base_cell[1].saturating_add_signed(dy),
    ];
    let size = manifest.clamp_size([
        base_size[0].saturating_add_signed(dw).max(1),
        base_size[1].saturating_add_signed(dh).max(1),
    ]);
    let grid = display_grid(app, &l);
    if (cell, size) == (base_cell, base_size)
        || !spot_free(grid.as_ref(), &occupied, cell, size, &id)
    {
        return;
    }
    let label = if dw != 0 || dh != 0 {
        "Resize widget"
    } else {
        "Move widget"
    };
    let mut ops = vec![
        Op {
            doc: DocId::Widgets,
            path: format!("/instances/{n}/cell"),
            value: Some(json!(cell)),
        },
        Op {
            doc: DocId::Widgets,
            path: format!("/instances/{n}/size"),
            value: Some(json!(size)),
        },
    ];
    let current_device = device(app);
    if !current_device.is_empty() && saved.monitor != current_device {
        ops.push(Op {
            doc: DocId::Widgets,
            path: format!("/instances/{n}/monitor"),
            value: Some(json!(current_device)),
        });
    }
    app.apply(label, ops);
}

/// Arrows move the selected widget a cell, Shift+arrows resize it; Delete removes it.
pub fn on_key(app: &mut App, vk: u16, shift: bool) -> bool {
    if app.nav.widget.is_none() || app.field.is_some() || app.overlay.is_some() {
        return false;
    }
    // Only while the canvas has the focus (a stage item), not the inspector's controls.
    let on_stage = app.input.focus.is_some_and(|k| {
        app.frame
            .targets
            .iter()
            .any(|t| t.key == k && matches!(t.action, Action::SelectWidget(Some(_))))
    });
    if !on_stage {
        return false;
    }
    let (dx, dy) = match vk {
        0x25 => (-1, 0),
        0x27 => (1, 0),
        0x26 => (0, -1),
        0x28 => (0, 1),
        0x2E => {
            app.run(Action::RemoveWidget);
            return true;
        }
        _ => return false,
    };
    if shift {
        nudge(app, 0, 0, dx, dy)
    } else {
        nudge(app, dx, dy, 0, 0)
    }
    true
}


/// Toggles the shell's widget edit mode (a registered message to its widget host).
fn arrange() {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, HWND_MESSAGE, PostMessageW, RegisterWindowMessageW,
    };
    use windows::core::{PCWSTR, w};
    // SAFETY: lookups and a post; a missing host does nothing.
    unsafe {
        let message = RegisterWindowMessageW(w!("glaze.widgets.edit"));
        if let Ok(host) = FindWindowExW(
            Some(HWND_MESSAGE),
            None::<HWND>,
            w!("glaze.widgets.host"),
            PCWSTR::null(),
        ) && message != 0
        {
            let _ = PostMessageW(Some(host), message, WPARAM(2), LPARAM(0));
        }
    }
}
