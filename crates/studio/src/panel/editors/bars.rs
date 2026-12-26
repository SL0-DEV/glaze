use crate::panel::tokens::radius;
use glaze_bars::style::NativeStyle;
use glaze_ui::Rect;
use glaze_ui::controls::Align;
use serde_json::{Value, json};

use super::modules;
use super::*;
use crate::actions::{Bar, Panel, Pins, Slot};

fn display_key(app: &App) -> String {
    app.display().map_or_else(
        || format!("DISPLAY{}", app.nav.display + 1),
        |m| {
            let overrides = app.docs.doc(DocId::Bars).raw.get("overrides").and_then(Value::as_object);
            overrides.and_then(|map| map.keys().find(|key| same_device(key, &m.device)))
                .cloned()
                .unwrap_or_else(|| m.device.trim_start_matches(r"\\.\").to_owned())
        },
    )
}

fn shared(path: &str) -> bool {
    path.starts_with("/taskbar")
        || path.starts_with("/icons")
        || path == "/dock/pinned"
        || path.ends_with("/clock/format")
        || path.starts_with("/performance")
}

fn split(app: &App) -> bool {
    app.docs.split_bars() && !matches!(app.overlay, Some(crate::app::Overlay::FirstRun { .. }))
}

fn scope_name(app: &App) -> String {
    if !split(app) && app.monitors.len() > 1 {
        "All displays".into()
    } else {
        crate::panel::controls::display_name(app, app.nav.display)
    }
}

/// Per-display edits are opt-in. Taskbar settings and pins always stay shared.
pub fn bar_path(app: &App, path: &str) -> String {
    if split(app) && !shared(path) && !path.starts_with("/overrides/") {
        let prefix = format!("/overrides/{}", crate::docs::token(&display_key(app)));
        // Unplugging a second monitor must not redirect edits under an existing
        // device/role override and make the visible controls stop responding.
        if app.monitors.len() > 1 || app.docs.doc(DocId::Bars).raw.pointer(&prefix).is_some()
            || applicable_role(app).is_some()
        {
            return format!("{prefix}{path}");
        }
    }
    path.into()
}

/// A page can ask for dozens of values per repaint. Resolve the selected display
/// once per document revision, including live slider edits and undo.
#[derive(Debug)]
pub(crate) struct BarValues {
    version: u64,
    device: Option<(String, bool)>,
    raw: Value,
    effective: Value,
}

fn values_for(app: &App, index: usize) -> BarValues {
    let raw = &app.docs.doc(DocId::Bars).raw;
    let monitor = app.monitors.get(index);
    let config = glaze_bars::BarsConfig::parse(&raw.to_string())
        .ok()
        .and_then(|mut config| {
            config.resolve(Vec::new);
            if let Some(monitor) = monitor {
                config.for_monitor(&monitor.device, monitor.primary).ok()
            } else {
                Some(config)
            }
        });
    BarValues {
        version: app.docs.version,
        device: monitor.map(|m| (m.device.clone(), m.primary)),
        raw: config.as_ref().map_or_else(|| raw.clone(), |c| Value::Object(c.raw().clone())),
        effective: config.and_then(|c| serde_json::to_value(c).ok()).unwrap_or_else(|| raw.clone()),
    }
}

fn bar_values(app: &App) -> std::rc::Rc<BarValues> {
    let Some(panel) = &app.panel else {
        return std::rc::Rc::new(values_for(app, app.nav.display));
    };
    let mut cache = panel.bar_values.borrow_mut();
    let monitor = app.monitors.get(app.nav.display).map(|m| (&m.device, m.primary));
    if let Some(values) = cache.as_ref()
        && values.version == app.docs.version
        && values.device.as_ref().map(|(name, primary)| (name, *primary)) == monitor
    {
        return values.clone();
    }
    let values = std::rc::Rc::new(values_for(app, app.nav.display));
    *cache = Some(values.clone());
    values
}

fn resolved(app: &App) -> Value {
    bar_values(app).effective.clone()
}

/// The shell still needs the distinction between explicit values and design defaults.
/// Use the selected monitor's merged inputs for the large preview and the gallery.
pub(crate) fn preview_bars(app: &App) -> Value {
    let mut raw = bar_values(app).raw.clone();
    if let Some(fields) = raw.as_object_mut() {
        fields.remove("overrides");
    }
    raw
}

fn resolved_for(app: &App, index: usize) -> Value {
    if index == app.nav.display { resolved(app) } else { values_for(app, index).effective }
}

pub fn bar_value(app: &App, path: &str) -> Option<Value> {
    let unscoped = path
        .strip_prefix("/overrides/")
        .and_then(|p| p.split_once('/'))
        .map(|(_, p)| format!("/{p}"));
    bar_values(app).effective
        .pointer(unscoped.as_deref().unwrap_or(path))
        .cloned()
}

pub fn field_initial(app: &App, id: &FieldId) -> Option<String> {
    let FieldId::Text(doc, path) = id else {
        return None;
    };
    if *doc == DocId::Bars {
        return bar_value(app, path)
            .filter(|value| !value.is_null())
            .map(|value| {
                value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned)
            });
    }
    if *doc != DocId::Studio {
        return None;
    }
    if let Some(path) = path.strip_prefix("/panel/gesture-target/") {
        let (kind, path) = path.split_once('/')?;
        return bar_value(app, &format!("/{path}"))?
            .get(kind)?
            .as_str()
            .map(str::to_owned);
    }
    let module = path.strip_prefix("/panel/module-args/")?;
    let args = bar_value(app, &format!("/modules/{module}/args"))?;
    Some(
        args.as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(|arg| {
                if arg.contains(' ') {
                    format!("\"{arg}\"")
                } else {
                    arg.into()
                }
            })
            .collect::<Vec<String>>()
            .join(" "),
    )
}

pub fn design_name(app: &App, bar: Option<Bar>) -> String {
    if bar.is_none() && !same_pair(app) {
        return format!(
            "{} + {}",
            design_name(app, Some(Bar::Top)),
            design_name(app, Some(Bar::Dock))
        );
    }
    let path = bar.map_or_else(|| "/preset".into(), |bar| format!("/{}/design", bar.key()));
    let value = bar_value(app, &path)
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_else(|| "monochrome".into());
    let designs: &[(&str, &str)] = match bar {
        Some(Bar::Top) => crate::editing::bars::TOP_DESIGNS,
        Some(Bar::Dock) => crate::editing::bars::DOCK_DESIGNS,
        None => crate::editing::bars::PRESETS,
    };
    designs
        .iter()
        .find(|(id, _)| *id == value)
        .map_or(value.clone(), |(_, label)| (*label).into())
}

fn same_pair(app: &App) -> bool {
    let current = resolved(app);
    let preset = current
        .get("preset")
        .and_then(Value::as_str)
        .unwrap_or("monochrome");
    glaze_bars::BarsConfig::parse(&json!({"preset":preset}).to_string())
        .ok()
        .and_then(|v| serde_json::to_value(v).ok())
        .is_none_or(|preset| {
            ["/top/design", "/dock/design"]
                .into_iter()
                .all(|path| current.pointer(path) == preset.pointer(path))
        })
}

fn setting(app: &App, b: &mut B, c: &mut Col, id: &'static str, label: &str, caption: &str) {
    let s = crate::settings::Setting::get(id).expect("bar setting");
    if s.doc != DocId::Bars
        || shared(s.path)
        || matches!(s.place, crate::settings::Place::BarsPanel(_))
    {
        crate::panel::controls::setting(
            app,
            b,
            c,
            id,
            label,
            if s.doc == DocId::Bars {
                "All displays"
            } else {
                caption
            },
        );
        return;
    }
    crate::ui::anchor(app, id, c.view, c.y);
    let top = c.y;
    let value = setting_value(app, s).unwrap_or_else(|| app.value(s));
    let edit = Edit::new(DocId::Bars, bar_path(app, s.path), s.label);
    // A value of the bar's own (this display's, with several) goes back to the design's.
    // The file's own value: `App::get` would also see the design's.
    let own = app
        .docs
        .doc(DocId::Bars)
        .raw
        .pointer(&edit.path)
        .is_some_and(|v| !v.is_null())
        .then(|| Edit::new(DocId::Bars, edit.path.clone(), format!("Reset {}", label.to_lowercase())));
    crate::panel::controls::with_reset(b, c, label, s.kind, own, |b, c| {
        bar_control(app, b, c, id, s, label, caption, value, edit);
    });
    crate::panel::controls::found(app, b, c, id, top);
}

/// The value of `full_window`'s row that hides the bar.
const HIDES: &str = "hide";

/// What a bar does while a window fills its display: it hides, or takes another look.
pub fn full_window(app: &App, b: &mut B, c: &mut Col, bar: Bar) {
    let id = if bar == Bar::Top { "top_maximized" } else { "dock_maximized" };
    let s = crate::settings::Setting::get(id).unwrap();
    crate::ui::anchor(app, id, c.view, c.y);
    let hides = bar_value(app, &format!("/{}/hide_when_maximized", bar.key())).and_then(|v| v.as_bool());
    let now = if hides.unwrap_or(bar == Bar::Dock) {
        json!(HIDES)
    } else {
        bar_value(app, s.path).unwrap_or_default()
    };
    // A floating dock's plate has no edge in common with the window.
    let blends = bar == Bar::Top || bar_value(app, "/dock/style") == Some(json!("taskbar"));
    let looks = crate::settings::FILLED.iter()
        .map(|(value, label)| (serde_json::from_str(value).expect("setting value"), (*label).to_owned()))
        .filter(|(value, _)| blends || value != "blend");
    let mut options = vec![(json!(HIDES), "Hides until pointed at".to_owned())];
    options.extend(looks);
    select(
        b, c, s.label, now,
        Edit::new(DocId::Studio, format!("/panel/{}-full", bar.key()), format!("{} and full windows", if bar == Bar::Top { "Top bar" } else { "Dock" })),
        options,
    );
}

/// One of a bar's colors: the design's, one that follows the theme, or any other.
fn color(app: &App, b: &mut B, c: &mut Col, label: &str, value: &Value, edit: Edit) {
    let raw = &app.docs.doc(DocId::Bars).raw;
    let own = raw.pointer(&edit.path).and_then(Value::as_str);
    // The card and the dot know plain colors; a design's may carry its opacity too.
    let hex = value.as_str().filter(|v| v.starts_with('#')).map(|v| v.get(..7).unwrap_or(v));
    let dot = match value.as_str() {
        Some("accent") => Some(b.p.solid),
        Some("text") => Some(b.p.ink1),
        _ => hex.and_then(glaze_config::Color::parse).map(|c| glaze_ui::Rgba::rgb8(c.0, 1.0)),
    };
    let shown = match own {
        None => "From the design".to_owned(),
        Some("accent") => "Accent".to_owned(),
        Some("text") => "Text".to_owned(),
        Some(other) => other.to_uppercase(),
    };
    use crate::actions::MenuItem;
    let top = c.y;
    crate::panel::controls::color_row(b, c, label, &shown, dot, vec![
        MenuItem::choice("From the design", own.is_none(), Action::Unset(edit.clone())),
        MenuItem::choice("Accent", own == Some("accent"), Action::Set(edit.clone(), json!("accent"))),
        MenuItem::choice("Text", own == Some("text"), Action::Set(edit.clone(), json!("text"))),
        MenuItem::Separator,
        MenuItem::choice("Pick a color…", own.is_some_and(|v| v.starts_with('#')), Action::Panel(Command::PickColor(edit.clone()))),
    ]);
    crate::panel::color_card::anchor(app, &edit, Rect::new(c.x, top, c.w, c.y - top), hex.unwrap_or(""));
}

fn assigned_here(app: &App, bar: Bar) -> bool {
    let Some(monitor) = app.display() else { return true };
    bar_value(app, &format!("/{}/monitors", bar.key()))
        .and_then(|value| serde_json::from_value::<glaze_bars::config::Monitors>(value).ok())
        .is_none_or(|monitors| monitors.includes(&monitor.device, monitor.primary))
}

fn setting_value(app: &App, s: &crate::settings::Setting) -> Option<Value> {
    if split(app) && matches!(s.id, "top_enabled" | "dock_enabled") {
        let bar = if s.id == "top_enabled" { Bar::Top } else { Bar::Dock };
        if !assigned_here(app, bar) {
            return Some(json!(false));
        }
    }
    let crate::settings::Place::Bars(Some(bar)) = s.place else {
        return bar_value(app, s.path);
    };
    match s.id {
        "top_style" | "dock_style_own" => return Some(json!(bar_style(app, bar))),
        // The file's own line: a design's would only read as "Custom".
        "top_edge_line" | "dock_edge_line" => {
            return Some(own_look(app, bar, "/border/rest").unwrap_or_default());
        }
        "top_scheme" if own_look(app, bar, "/scheme").is_none() => {
            if let Some(scheme) = app.get(DocId::Config, "/look/appearance") {
                return Some(scheme.clone());
            }
        }
        "top_radius" | "dock_radius" => {
            if let Some(radius) = own_look(app, bar, "/radius")
                .or_else(|| app.get(DocId::Config, "/look/shape/corners").cloned())
            {
                return Some(radius);
            }
            if bar == Bar::Top && bar_value(app, "/top/layout").as_ref().and_then(Value::as_str) == Some("strip") {
                return Some(json!(0));
            }
            if let Some(radius) = bar_values(app).raw.pointer("/appearance/radius") {
                return Some(radius.clone());
            }
        }
        _ => {}
    }
    // Show the inherited value until the user changes it. The most specific
    // animation node wins, including a preset's bar or menu transition.
    if let Some((root, tail)) = s.path.split_once("/animation/bar/")
        && let Some((kind, field)) = tail.split_once('/')
    {
        let base = format!("{root}/animation");
        let paths = |suffix: &str| {
            [format!("{base}/bar/{kind}/{suffix}"), format!("{base}/bar/{suffix}"), format!("{base}/{suffix}")]
                .iter().find_map(|p| bar_value(app, p))
        };
        return paths(field).or_else(|| field.strip_prefix("open/").and_then(paths));
    }
    bar_value(app, s.path)
}

/// One bar setting's control, at this display's path.
#[allow(clippy::too_many_arguments)]
fn bar_control(
    app: &App,
    b: &mut B,
    c: &mut Col,
    id: &'static str,
    s: &crate::settings::Setting,
    label: &str,
    caption: &str,
    value: Value,
    edit: Edit,
) {
    use crate::settings::Kind;
    match s.kind {
        Kind::Switch { default } => toggle(
            b,
            c,
            label,
            caption,
            value.as_bool().unwrap_or(default),
            Action::Toggle(edit, value.as_bool().unwrap_or(default)),
        ),
        Kind::Choice { options, .. } => segments(
            b,
            c,
            label,
            value,
            edit,
            options
                .iter()
                .map(|(value, label)| {
                    (
                        serde_json::from_str(value).expect("setting option"),
                        (*label).into(),
                    )
                })
                .collect(),
        ),
        Kind::Select { options, .. } => select(
            b,
            c,
            label,
            value,
            edit,
            options
                .iter()
                .map(|(v, l)| {
                    (
                        serde_json::from_str(v).expect("setting option"),
                        (*l).into(),
                    )
                })
                .collect(),
        ),
        Kind::Slider {
            min,
            max,
            step,
            factor,
            unit,
            default,
        } => {
            let value = value.as_f64().unwrap_or(default);
            let shown = crate::panel::controls::unit(value * factor, unit);
            let id = key(("panel-bar-setting", id));
            crate::panel::controls::slider_row(b, c, id, label, value, (min, max, step), &shown, Action::Slider(edit));
        }
        Kind::Text { placeholder } => field(
            app,
            b,
            c,
            FieldId::Text(DocId::Bars, edit.path),
            label,
            placeholder,
            value.as_str().unwrap_or(""),
        ),
        Kind::Color => color(app, b, c, label, &value, edit),
        Kind::Custom => {}
    }
}

pub fn overview(app: &App, b: &mut B, c: &mut Col) {
    page_title(app,
        b,
        c,
        "Bars",
        &format!(
            "Top bar and dock · {}",
            scope_name(app)
        ),
    );
    if split(app) { crate::panel::controls::displays(app, b, c); }
    group(b, c, "Desktop bars", |b, c| {
        for (bar, page, label) in [
            (Bar::Top, Page::Top, "Top bar"),
            (Bar::Dock, Page::Dock, "Dock"),
        ] {
            let on = (!split(app) || assigned_here(app, bar)) && bar_value(app, &format!("/{}/enabled", bar.key()))
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            row(
                b,
                c,
                Some(if bar == Bar::Top { glyph::BARS } else { glyph::APP }),
                label,
                &format!(
                    "{} · {}",
                    if on { "On" } else { "Off" },
                    design_name(app, Some(bar))
                ),
                "",
                None,
                open(page),
            );
        }
        row(
            b,
            c,
            Some(glyph::TOGGLES),
            "Panels",
            "",
            "Start, sound, calendar, tray and notifications",
            None,
            open(Page::Panels),
        );
    });
    group(b, c, "Windows' taskbar", |b, c| {
        crate::panel::controls::setting(app, b, c, "taskbar_mode", "Taskbar", "All displays");
        crate::panel::controls::setting(app, b, c, "taskbar_alignment", "Icons", "All displays");
    });
    group(b, c, "Design", |b, c| {
        // In a window the presets themselves are on the stage.
        if !app.panel.as_ref().is_some_and(|state| state.windowed) {
            crate::ui::anchor(app, "preset", c.view, c.y);
        }
        row(
            b,
            c,
            Some(glyph::LOOK),
            "Preset",
            &design_name(app, None),
            "",
            None,
            Action::Panel(Command::Design(None)),
        );
    });
    if !app.panel.as_ref().is_some_and(|state| state.windowed) && app.monitors.len() > 1 {
        group(b, c, "Advanced", |b, c| {
            row(b, c, Some(glyph::TOGGLES), "Edit displays separately",
                if split(app) { "On" } else { "Off" },
                "Off applies each new bar edit to all displays",
                Some(split(app)),
                Action::Set(Edit::new(DocId::Studio, "/split_bars", "Edit displays separately"), json!(!split(app))));
        });
    }
    display_differences(app, b, c);
}

fn display_differences(app: &App, b: &mut B, c: &mut Col) {
    if !split(app) || app.monitors.len() < 2 || app.nav.display == 0 {
        return;
    }
    let first = resolved_for(app, 0);
    let current = resolved(app);
    let difference = differences(&first, &current, "");
    let mut changed = Vec::new();
    collect_differences(&difference, "", &mut changed);
    changed.sort();
    changed.dedup();
    if changed.is_empty() {
        notice(
            b,
            c,
            &format!("Same as {}", crate::panel::controls::display_name(app, 0)),
        );
    } else {
        notice(b, c, &format!("Different here: {}", changed.join(", ")));
        action_button(
            b,
            c,
            &format!(
                "Use the same as {}",
                crate::panel::controls::display_name(app, 0)
            ),
            Action::Panel(Command::SameBars),
        );
    }
}

fn collect_differences(value: &Value, parent: &str, out: &mut Vec<String>) {
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            let path = format!("{parent}/{key}");
            if let Some(setting) = crate::settings::SETTINGS
                .iter()
                .find(|s| s.doc == DocId::Bars && s.path == path)
            {
                out.push(setting.label.into());
            } else if matches!(
                key.as_str(),
                "design" | "preset" | "left" | "center" | "right" | "look" | "animation"
            ) {
                out.push(
                    match key.as_str() {
                        "design" | "preset" => "Design",
                        "look" => "Look",
                        "animation" => "Motion",
                        _ => "Modules",
                    }
                    .into(),
                );
            } else {
                collect_differences(value, &path, out);
            }
        }
    }
}

// Partial objects keep only fields whose resolved values differ from the reference display.
fn differences(base: &Value, current: &Value, path: &str) -> Value {
    if let (Some(base), Some(current)) = (base.as_object(), current.as_object()) {
        let mut out = serde_json::Map::new();
        for (key, value) in current {
            let at = format!("{path}/{key}");
            if shared(&at)
                || path.is_empty()
                    && matches!(key.as_str(), "version" | "overrides" | "vars" | "icons")
            {
                continue;
            }
            let reference = base.get(key).unwrap_or(&Value::Null);
            if value == reference {
                continue;
            }
            let difference = differences(reference, value, &at);
            if difference.as_object().is_none_or(|v| !v.is_empty()) {
                out.insert(key.clone(), difference);
            }
        }
        Value::Object(out)
    } else {
        current.clone()
    }
}

fn merge(target: &mut Value, layer: &Value) {
    if let (Some(target), Some(layer)) = (target.as_object_mut(), layer.as_object()) {
        for (key, value) in layer {
            merge(target.entry(key.clone()).or_insert(Value::Null), value);
        }
    } else {
        *target = layer.clone();
    }
}

fn same_device(a: &str, b: &str) -> bool {
    a.trim_start_matches(r"\\.\")
        .eq_ignore_ascii_case(b.trim_start_matches(r"\\.\"))
}

/// Make Display 1 the inherited baseline, remove this display's differences, and preserve
/// every other connected display, including configs that used primary/secondary aliases.
pub fn same_bars(app: &mut App) {
    if app.nav.display == 0 || app.monitors.len() < 2 {
        return;
    }
    let raw = &app.docs.doc(DocId::Bars).raw;
    let original = raw
        .get("overrides")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let first = &app.monitors[0];
    let role = if first.primary {
        "primary"
    } else {
        "secondary"
    };
    let mut baseline = raw.clone();
    baseline.as_object_mut().unwrap().remove("overrides");
    // Role first, then the device, matching BarsConfig::for_monitor's precedence.
    for (_, layer) in original
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case(role))
    {
        merge(&mut baseline, layer);
    }
    for (_, layer) in original
        .iter()
        .filter(|(key, _)| same_device(key, &first.device))
    {
        merge(&mut baseline, layer);
    }
    for path in ["/top/clock/format", "/dock/clock/format"] {
        crate::docs::apply_op(
            &mut baseline,
            &crate::docs::Op {
                doc: DocId::Bars,
                path: path.into(),
                value: raw.pointer(path).cloned(),
            },
        );
    }
    let Some(mut base_config) = glaze_bars::BarsConfig::parse(&baseline.to_string()).ok() else {
        return;
    };
    base_config.resolve(Vec::new);
    let reference = serde_json::to_value(base_config).unwrap();
    let mut overrides: serde_json::Map<_, _> = original
        .into_iter()
        .filter(|(key, _)| {
            !key.eq_ignore_ascii_case("primary")
                && !key.eq_ignore_ascii_case("secondary")
                && !app.monitors.iter().any(|m| same_device(key, &m.device))
        })
        .collect();
    for (index, monitor) in app.monitors.iter().enumerate() {
        if index == 0 || index == app.nav.display {
            continue;
        }
        let difference = differences(&reference, &resolved_for(app, index), "");
        if difference.as_object().is_some_and(|v| !v.is_empty()) {
            overrides.insert(
                monitor.device.trim_start_matches(r"\\.\").into(),
                difference,
            );
        }
    }
    if !overrides.is_empty() {
        baseline["overrides"] = Value::Object(overrides);
    }
    app.apply(
        &format!(
            "Use the same as {}",
            crate::panel::controls::display_name(app, 0)
        ),
        vec![crate::docs::Op {
            doc: DocId::Bars,
            path: String::new(),
            value: Some(baseline),
        }],
    );
}

pub fn intercept_set(app: &mut App, edit: &Edit, value: &Value) -> bool {
    // A per-display Show switch can bring a bar back even when a shared
    // assignment says "Main display". Leave the other screens' filters alone.
    if edit.doc == DocId::Bars && split(app) && value.as_bool() == Some(true) {
        for bar in [Bar::Top, Bar::Dock] {
            if edit.path.as_ref() == bar_path(app, &format!("/{}/enabled", bar.key()))
                && !assigned_here(app, bar)
            {
                app.apply(&edit.label, vec![
                    crate::docs::Op {
                        doc: DocId::Bars, path: edit.path.to_string(), value: Some(json!(true)),
                    },
                    crate::docs::Op {
                        doc: DocId::Bars,
                        path: bar_path(app, &format!("/{}/monitors", bar.key())),
                        value: Some(json!("all")),
                    },
                ]);
                return true;
            }
        }
    }
    if edit.doc == DocId::Bars && (edit.path.ends_with("/top/design") || edit.path.ends_with("/dock/design"))
        && let Some(ops) = bar_design_ops(app, &edit.path, value)
    {
        app.apply(&edit.label, ops);
        return true;
    }
    if edit.doc == DocId::Bars
        && edit.path.ends_with("/interval")
        && let Some(text) = value.as_str()
    {
        match text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
        {
            Some(number) => app.apply(
                &edit.label,
                vec![crate::docs::Op {
                    doc: edit.doc,
                    path: edit.path.to_string(),
                    value: Some(Value::Number(number)),
                }],
            ),
            None => app.alert("Enter the interval as a number of seconds"),
        }
        return true;
    }
    if edit.doc != DocId::Studio {
        return false;
    }
    if let Some(key) = edit.path.strip_prefix("/panel/bar-body/") {
        let bar = if key == "dock" { Bar::Dock } else { Bar::Top };
        let ops = match value.as_str() {
            Some("reset") => ["/transparent", "/background"]
                .iter()
                .map(|p| bar_path(app, &format!("/{}/look{p}", bar.key())))
                .filter(|p| app.docs.doc(DocId::Bars).raw.pointer(p).is_some())
                .map(|path| crate::docs::Op { doc: DocId::Bars, path, value: None })
                .collect(),
            value => value.and_then(Body::parse).map_or_else(Vec::new, |body| body_ops(app, bar, body)),
        };
        if !ops.is_empty() {
            app.apply(&edit.label, ops);
        }
        return true;
    }
    if let Some(bar) = ["top", "dock"].into_iter().find(|bar| edit.path.as_ref() == format!("/panel/{bar}-full")) {
        let hides = value == HIDES;
        let op = |field: &str, value| crate::docs::Op {
            doc: DocId::Bars,
            path: bar_path(app, &format!("/{bar}/{field}")),
            value,
        };
        let mut ops = vec![op("hide_when_maximized", Some(json!(hides)))];
        if !hides {
            ops.push(op("maximized", Some(value.clone()).filter(|v| !v.is_null())));
        }
        app.apply(&edit.label, ops);
        return true;
    }
    if let Some(which) = edit.path.strip_prefix("/panel/pins/") {
        let which = if which == "dock" {
            Pins::Dock
        } else {
            Pins::Start
        };
        if value.as_bool() == Some(true) {
            app.run(Action::PinsOwn(which));
        } else {
            app.run(Action::Unset(Edit::new(
                DocId::Bars,
                which.path(),
                "Follow pins",
            )));
        }
        return true;
    }
    if let Some(module) = edit.path.strip_prefix("/panel/module-args/") {
        match crate::library::split_args(value.as_str().unwrap_or("")) {
            Ok(args) => app.set(
                &Edit::new(
                    DocId::Bars,
                    bar_path(app, &format!("/modules/{module}/args")),
                    "Module arguments",
                ),
                json!(args),
            ),
            Err(error) => app.alert(error.to_string()),
        }
        return true;
    }
    if let Some(path) = edit.path.strip_prefix("/panel/gesture") {
        if let Some(path) = path.strip_prefix("-target/") {
            let Some((kind, tail)) = path.split_once('/') else {
                return false;
            };
            if !matches!(kind, "exec" | "open" | "run") {
                return false;
            }
            let target = value.as_str().unwrap_or("").trim();
            if !target.is_empty() {
                let path = format!("/{tail}");
                let args = bar_value(app, &path)
                    .and_then(|v| v.get("args").cloned())
                    .unwrap_or_else(|| json!([]));
                let value = if kind == "exec" {
                    json!({"exec":target,"args":args})
                } else {
                    json!({ kind: target })
                };
                app.set(
                    &Edit::new(DocId::Bars, bar_path(app, &path), edit.label.clone()),
                    value,
                );
                app.texts.remove(&FieldId::Text(
                    DocId::Studio,
                    format!("/panel/draft/gesture{path}").into(),
                ));
            }
        } else {
            let mode = value.as_str().unwrap_or("default");
            let draft = FieldId::Text(DocId::Studio, format!("/panel/draft/gesture{path}").into());
            if matches!(mode, "program" | "open" | "run") {
                app.texts.insert(draft, mode.into());
            } else {
                app.texts.remove(&draft);
                app.set(
                    &Edit::new(DocId::Bars, bar_path(app, path), edit.label.clone()),
                    json!(mode),
                );
            }
        }
        return true;
    }
    if let Some(bar) = edit.path.strip_prefix("/panel/modules-reset/") {
        app.apply(&edit.label, own_modules(app, bar));
        return true;
    }
    if edit.path.as_ref() == "/panel/bar-preset" {
        if let Some(ops) = display_preset_ops(app, value) {
            app.apply(&edit.label, ops);
        }
        return true;
    }
    let Some(bar) = edit
        .path
        .strip_prefix("/panel/bar-reset/")
        .filter(|bar| matches!(*bar, "top" | "dock"))
    else {
        return false;
    };
    app.apply(
        &edit.label,
        ["look", "animation"]
            .into_iter()
            .map(|part| crate::docs::Op {
                doc: DocId::Bars,
                path: bar_path(app, &format!("/{bar}/{part}")),
                value: None,
            })
            .collect(),
    );
    true
}

/// A per-screen choice can inherit a flag from the shared or role layer.
/// Override it on just this screen. A shared pick can simply drop its flag.
fn top_transparency(app: &App, design_path: &str, transparent: bool) -> Option<crate::docs::Op> {
    let scope = design_path.strip_suffix("/top/design")?;
    if !scope.is_empty() {
        own_look(app, Bar::Top, "/transparent")?;
    }
    Some(crate::docs::Op {
        doc: DocId::Bars,
        path: format!("{scope}/top/look/transparent"),
        value: (!scope.is_empty()).then(|| json!(transparent)),
    })
}

pub(crate) fn bar_design_ops(app: &App, path: &str, design: &Value) -> Option<Vec<crate::docs::Op>> {
    let name = design.as_str()?;
    let (parent, _) = path.rsplit_once("/design")?;
    let (scope, bar) = parent.rsplit_once('/')?;
    let base = glaze_bars::BarsConfig::parse(&json!({bar:{"design":name}}).to_string()).ok()?;
    let mut ops = vec![crate::docs::Op {
        doc: DocId::Bars, path: path.into(), value: Some(design.clone()),
    }];
    ops.extend(crate::editing::bars::layout_ops(bar, scope, &base));
    ops.extend(top_transparency(app, path, base.top.look.is_transparent()));
    Some(ops)
}

/// Scoped presets must override any shared design and visibility choices.
/// Hover and commit use exactly the same change set.
pub(crate) fn display_preset_ops(app: &App, preset: &Value) -> Option<Vec<crate::docs::Op>> {
    let base = glaze_bars::BarsConfig::parse(&json!({"preset":preset}).to_string()).ok()?;
    let transparent = base.top.look.is_transparent();
    let fields = serde_json::to_value(&base).ok()?;
    let op = |path: &str, value| crate::docs::Op {
        doc: DocId::Bars, path: bar_path(app, path), value: Some(value),
    };
    let path = bar_path(app, "/preset");
    let scope = path.strip_suffix("/preset")?;
    let mut ops = vec![op("/preset", preset.clone())];
    for bar in ["top", "dock"] {
        ops.extend(crate::editing::bars::layout_ops(bar, scope, &base));
        for field in ["design", "enabled"] {
            let path = format!("/{bar}/{field}");
            let value = if path == "/dock/enabled" { json!(true) } else { fields.pointer(&path)?.clone() };
            ops.push(op(&path, value));
        }
    }
    ops.extend(top_transparency(app, &bar_path(app, "/top/design"), transparent));
    Some(ops)
}

pub fn designs(app: &App, b: &mut B, c: &mut Col) {
    let bar = app.nav.bar;
    page_title(app,
        b,
        c,
        if bar.is_some() { "Design" } else { "Preset" },
        &format!(
            "{} · {}",
            match bar {
                Some(Bar::Top) => "Top bar",
                Some(Bar::Dock) => "Dock",
                None => "Top bar and dock",
            },
            scope_name(app)
        ),
    );
    // Keep custom backgrounds visible and editable alongside the design cards.
    for (target, label) in [(Bar::Top, "Top bar background"), (Bar::Dock, "Dock background")] {
        if bar.is_none_or(|selected| selected == target)
            && (own_look(app, target, "/transparent").is_some()
                || own_look(app, target, "/background").is_some())
        {
            group(b, c, "", |b, c| background(app, b, c, target, label));
        }
    }
    design_cards(app, b, c, bar);
}

/// Pictured designs for one bar (or presets for both, with `None`); a pick applies at once.
/// Shared with onboarding.
pub fn design_cards(app: &App, b: &mut B, c: &mut Col, bar: Option<Bar>) {
    design_gallery(app, b, c, bar, "panel-bar-designs");
}

pub(crate) fn design_gallery(app: &App, b: &mut B, c: &mut Col, bar: Option<Bar>, group: &'static str) {
    let designs: &[(&str, &str)] = match bar {
        Some(Bar::Top) => crate::editing::bars::TOP_DESIGNS,
        Some(Bar::Dock) => crate::editing::bars::DOCK_DESIGNS,
        None => crate::editing::bars::PRESETS,
    };
    let path = bar.map_or_else(|| "/preset".into(), |bar| format!("/{}/design", bar.key()));
    let path = bar_path(app, &path);
    let current = bar_value(app, &path).unwrap_or(json!("monochrome"));
    let pair = bar.is_some() || same_pair(app);
    let choices: Vec<_> = designs
        .iter()
        .map(|(id, label)| {
            (
                *label,
                pair && current == *id,
                if bar.is_none() {
                    if path == "/preset" {
                        Action::Preset(id)
                    } else {
                        Action::Set(
                            Edit::new(DocId::Studio, "/panel/bar-preset", format!("{label} preset")),
                            json!(id),
                        )
                    }
                } else {
                    Action::Set(
                        Edit::new(DocId::Bars, path.clone(), format!("{label} design")),
                        json!(id),
                    )
                },
            )
        })
        .collect();
    crate::panel::choosers::strips(
        app,
        b,
        c,
        key((group, bar)),
        &choices,
        |b, index, pic| {
            // Preview the same edits the chooser commits, including removing stale
            // transparency. Keep the user's real pins, overrides and module choices.
            let mut raw = preview_bars(app);
            if let Some(index) = index {
                let ops = match &choices[index].2 {
                    Action::Preset(id) => crate::editing::bars::preset_ops(app, id),
                    Action::Set(edit, value) if edit.doc == DocId::Studio =>
                        display_preset_ops(app, value).unwrap_or_default(),
                    Action::Set(edit, value) => bar_design_ops(app, &edit.path, value).unwrap_or_default(),
                    _ => Vec::new(),
                };
                for mut op in ops {
                    // The input is already resolved for this monitor.
                    if let Some((_, field)) = op.path.strip_prefix("/overrides/").and_then(|p| p.split_once('/')) {
                        op.path = format!("/{field}");
                    }
                    crate::docs::apply_op(&mut raw, &op);
                }
            }
            crate::panel::specimens::bars(app, b, pic, &raw, bar);
        },
    );
}

pub fn bar(app: &App, b: &mut B, c: &mut Col, page: Page) {
    let bar = if page == Page::Dock {
        Bar::Dock
    } else {
        Bar::Top
    };
    page_title(app,
        b,
        c,
        page.title(),
        &format!(
            "{} · {}",
            design_name(app, Some(bar)),
            scope_name(app)
        ),
    );
    if split(app) { crate::panel::controls::displays(app, b, c); }
    let taskbar = bar == Bar::Dock && bar_value(app, "/dock/style") == Some(json!("taskbar"));
    group(b, c, "", |b, c| {
        let (enabled, displays) = if bar == Bar::Top {
            ("top_enabled", "top_displays")
        } else {
            ("dock_enabled", "dock_displays")
        };
        setting(app, b, c, enabled, "Show", "");
        if !split(app) && app.monitors.len() > 1 {
            setting(app, b, c, displays, "Show on", "");
        }
        crate::ui::anchor(app, if bar == Bar::Top { "top_design" } else { "dock_design" }, c.view, c.y);
        row(
            b, c, None, "Design", &design_name(app, Some(bar)), "", None,
            Action::Panel(Command::Design(Some(bar))),
        );
        if bar == Bar::Dock {
            setting(app, b, c, "dock_style", "Layout", "");
            setting(app, b, c, "dock_hide", "Hide until pointed at", "");
        } else {
            setting(app, b, c, "top_shape", "Shape", "");
            setting(app, b, c, "top_hide", "Hide until pointed at", "");
        }
        if bar_value(app, &format!("/{}/autohide", bar.key())) != Some(json!(true)) {
            full_window(app, b, c, bar);
        }
    });
    group(b, c, "Appearance", |b, c| {
        background(app, b, c, bar, "Background");
        let ids: &[&str] = if bar == Bar::Top {
            &["top_edge_line", "top_style", "top_radius", "top_button_radius"]
        } else {
            &["dock_edge_line", "dock_style_own", "dock_radius", "dock_button_radius"]
        };
        for &id in ids {
            let s = crate::settings::Setting::get(id).unwrap();
            setting(app, b, c, id, s.label, "");
        }
        let path = format!("/{}/look/shadow/rest", bar.key());
        let shadow = bar_value(app, &path).unwrap_or(Value::Null);
        let on = shadow.get("color").and_then(Value::as_str) != Some("transparent");
        crate::ui::anchor(app, if bar == Bar::Top { "top_shadow" } else { "dock_shadow" }, c.view, c.y);
        toggle(
            b,
            c,
            "Shadow",
            "",
            on,
            Action::Set(
                Edit::new(DocId::Bars, bar_path(app, &path), "Bar shadow"),
                if on {
                    json!({"color":"transparent"})
                } else {
                    json!({"color":"#00000059","y":4,"blur":16})
                },
            ),
        );
    });
    group(b, c, "Placement and behavior", |b, c| {
        let controls = if bar == Bar::Top {
            &["top_edge", "top_height"][..]
        } else {
            &["dock_edge", "dock_size", "dock_magnify"][..]
        };
        for &id in controls {
            if taskbar && id == "dock_magnify" {
                continue;
            }
            let s = crate::settings::Setting::get(id).unwrap();
            setting(app, b, c, id, s.label, "");
        }
    });
    display_differences(app, b, c);
    if bar == Bar::Dock {
        pinned_apps(app, b, c, Pins::Dock);
        group(b, c, "After the apps", |b, c| setting(app, b, c, "dock_extras", "Show", ""));
    }
    crate::ui::anchor(app, if bar == Bar::Top { "top_modules" } else { "dock_modules" }, c.view, c.y);
    super::group_action(
        b,
        c,
        "Modules",
        "Add a module",
        Action::AddModule(bar),
        |b, c| {
            for (list, label) in [("left", "Start"), ("center", "Middle"), ("right", "End")] {
                if bar == Bar::Dock && list == "center" {
                    continue;
                }
                text(
                    b,
                    Rect::new(c.x, c.y, c.w, b.px(26.0)),
                    label,
                    12.0,
                    600,
                    b.p.ink3,
                    Align::Start,
                );
                let zone_top = c.y;
                c.y += b.px(28.0);
                let modules = bar_value(app, &format!("/{}/{list}", bar.key()))
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                crate::panel::lists::zone_target(
                    app,
                    b,
                    Rect::new(c.x, zone_top, c.w, b.px(28.0)),
                    bar,
                    list,
                    modules.len(),
                );
                module_rows(app, b, c, bar, list, &modules);
                if modules.is_empty() {
                    let top = c.y;
                    notice(b, c, "No modules here");
                    crate::panel::lists::zone_target(
                        app,
                        b,
                        Rect::new(c.x, top, c.w, c.y - top),
                        bar,
                        list,
                        0,
                    );
                }
            }
            if !own_modules(app, bar.key()).is_empty() {
                let label = "Use the design's modules";
                let reset = Edit::new(DocId::Studio, format!("/panel/modules-reset/{}", bar.key()), label);
                action_button(b, c, label, Action::Set(reset, Value::Null));
            }
        },
    );
    {
        let place = crate::settings::Place::Bars(Some(bar));
        let magnify = !taskbar && bar_value(app, "/dock/magnify/enabled") == Some(json!(true));
        let previews = bar_value(app, "/dock/preview/enabled") == Some(json!(true));
        // Build headings from the rows we actually render. Background, visibility
        // and display assignment are already beside the main controls above.
        let rows = crate::settings::SETTINGS.iter().filter(|s| {
            s.place == place && s.more.is_some()
                && !matches!(s.kind, crate::settings::Kind::Custom)
                && (taskbar || s.more != Some("Taskbar"))
                && match s.id {
                    "top_shadow" | "dock_shadow" | "top_style" | "dock_style_own"
                    | "top_radius" | "dock_radius" | "top_button_radius" | "dock_button_radius"
                    | "top_displays" | "dock_displays" => false,
                    "dock_magnify_scale" | "dock_magnify_range" | "dock_motion_magnify" => magnify,
                    "dock_preview_delay" => previews,
                    // A bar as wide as its display has nowhere to sit but there.
                    "top_align" => bar_value(app, "/top/width").is_some_and(|w| w != json!("full")),
                    _ => true,
                }
        });
        let mut groups = Vec::new();
        for setting in rows.clone() {
            if let Some(group) = setting.more
                && !groups.contains(&group)
            {
                groups.push(group);
            }
        }
        for heading in groups {
            group(b, c, heading, |b, c| {
                for s in rows.clone().filter(|s| s.more == Some(heading)) {
                    setting(app, b, c, s.id, s.label, "");
                }
            });
        }
        modules::clicks(app, b, c, "Clicks on the empty bar", &format!("/{}", bar.key()), None, bar);
        action_button(
            b,
            c,
            "Follow the design's look and motion",
            Action::Set(
                Edit::new(
                    DocId::Studio,
                    format!("/panel/bar-reset/{}", bar.key()),
                    "Follow bar design",
                ),
                Value::Null,
            ),
        );
    }
}

/// A bar's body: no plate (the items straight on the wallpaper), the style's glass, or a flat fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Body {
    Transparent,
    Glass,
    Solid,
}

impl Body {
    const ALL: [(Body, &'static str, &'static str); 3] =
        [(Body::Transparent, "transparent", "Transparent"), (Body::Glass, "glass", "Glass"), (Body::Solid, "solid", "Solid")];

    fn parse(value: &str) -> Option<Body> {
        Body::ALL.iter().find(|(_, id, _)| *id == value).map(|(body, _, _)| *body)
    }

    fn id(self) -> &'static str {
        Body::ALL.iter().find(|(body, _, _)| *body == self).unwrap().1
    }
}

/// The bar's own `look` value at `path` (this display's, the bar's, or both bars'), if set.
fn own_look(app: &App, bar: Bar, path: &str) -> Option<Value> {
    let bars = bar_values(app);
    bars.raw.pointer(&format!("/{}/look{path}", bar.key()))
        .or_else(|| bars.raw.pointer(&format!("/look{path}")))
        .filter(|v| !v.is_null())
        .cloned()
}

fn bar_style(app: &App, bar: Bar) -> NativeStyle {
    own_look(app, bar, "/style")
        .or_else(|| app.get(DocId::Config, "/look/bars/style").cloned())
        .or_else(|| app.get(DocId::Config, "/look/style").cloned())
        .or_else(|| bar_value(app, &format!("/{}/look/style", bar.key())))
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_else(|| {
            let family = bar_value(app, &format!("/{}/look/family", bar.key()))
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            NativeStyle::of_family(family)
        })
}

/// Whether the bar's style draws a flat body instead of glass (Solid and Mono have no glass).
fn flat_style(app: &App, bar: Bar) -> bool {
    matches!(bar_style(app, bar), NativeStyle::Solid | NativeStyle::Mono)
}

/// Follow the shell's glass and appearance layers before the first drag. An
/// explicit zero is a real setting, including when inherited from another layer.
fn glass_blur(app: &App, bar: Bar) -> f64 {
    if let Some(blur) = own_look(app, bar, "/glass/blur").and_then(|v| v.as_f64()) {
        return blur;
    }
    for path in ["/look/bars/material/blur", "/look/material/blur"] {
        if let Some(blur) = app.get(DocId::Config, path).and_then(Value::as_f64) {
            return blur;
        }
    }
    let wallpaper = app.library.active()
        .map(|i| crate::panel::saving::theme_value(app, &app.library.items[i]));
    let skin = wallpaper.as_ref().and_then(|theme| theme.get("bars"));
    let values = bar_values(app);
    let blur = skin.and_then(|skin| skin.pointer("/glass/blur"))
        .or_else(|| values.raw.pointer("/appearance/blur"))
        .or_else(|| skin.and_then(|skin| skin.pointer("/appearance/blur")))
        .or_else(|| values.effective.pointer(&format!("/{}/look/glass/blur", bar.key())));
    if let Some(blur) = blur.and_then(Value::as_f64) {
        return blur;
    }
    let style = match bar_style(app, bar) {
        NativeStyle::Liquid => glaze_ui::Style::Liquid,
        NativeStyle::OneUi => glaze_ui::Style::OneUi,
        NativeStyle::Fluent => glaze_ui::Style::Fluent,
        NativeStyle::Solid | NativeStyle::Mono => return 0.0,
    };
    glaze_ui::theme::material(style, glaze_ui::Rgba::TRANSPARENT)
        .map_or(0.0, |material| f64::from(material.blur))
}

fn blur_control(app: &App, b: &mut B, c: &mut Col, bar: Bar) {
    let (id, label) = match bar {
        Bar::Top => ("top_blur", "Top bar blur"),
        Bar::Dock => ("dock_blur", "Dock blur"),
    };
    crate::ui::anchor(app, id, c.view, c.y);
    let top = c.y;
    let value = glass_blur(app, bar);
    let path = bar_path(app, &format!("/{}/look/glass/blur", bar.key()));
    crate::panel::material::row(
        b, c, label, value, (0.0, 32.0, 1.0),
        &crate::panel::controls::unit(value, "px"),
        Edit::new(DocId::Bars, path.clone(), label),
    );
    if app.docs.doc(DocId::Bars).raw.pointer(&path).is_some() {
        let edit = Edit::new(DocId::Bars, path, format!("Reset {}", label.to_lowercase()));
        crate::panel::controls::reset_mark(b, c, top, 13.0, label, Action::Unset(edit));
    }
}

/// What the bar draws now, and, when the bar has no choice of its own, the wider setting that
/// decides it. The order is the shell's (`look_settings::bar`, `bars::look::appearance_layer`):
/// the bar's own choice, your look's tint, your look's flat style, the shared appearance, the
/// wallpaper's look, then the bar's design.
fn body(app: &App, bar: Bar) -> (Body, Option<String>) {
    let flat = if flat_style(app, bar) { Body::Solid } else { Body::Glass };
    let from_fill = |fill: &Value| match fill.get("type").and_then(Value::as_str) {
        Some("none") => Body::Transparent,
        Some("solid" | "gradient" | "image") => Body::Solid,
        _ => flat,
    };
    if let Some(transparent) = own_look(app, bar, "/transparent").and_then(|v| v.as_bool()) {
        let fill = own_look(app, bar, "/background");
        return match (transparent, fill) {
            (true, _) => (Body::Transparent, None),
            (false, Some(fill)) if from_fill(&fill) == Body::Solid => (Body::Solid, None),
            (false, _) => (flat, None),
        };
    }
    if let Some(fill) = own_look(app, bar, "/background") {
        return (from_fill(&fill), None);
    }
    let config = |p: &str| app.docs.doc(DocId::Config).raw.pointer(p).filter(|v| !v.is_null());
    if config("/look/bars/material/tint").or_else(|| config("/look/material/tint")).is_some() {
        return (flat, Some("Set by your look's tint".into()));
    }
    if flat == Body::Solid {
        let name = if bar_style(app, bar) == NativeStyle::Solid { "Solid" } else { "Mono" };
        return (Body::Solid, Some(format!("Set by the {name} style")));
    }
    let surface = |v: Option<&Value>| match v.and_then(Value::as_str) {
        Some("none") => Some(Body::Transparent),
        Some("glass") => Some(flat),
        Some("solid") => Some(Body::Solid),
        _ => None,
    };
    if let Some(body) = surface(bar_values(app).raw.pointer("/appearance/surface")) {
        return (body, Some("Set for both bars".into()));
    }
    if let Some(i) = app.library.active() {
        let wallpaper = &app.library.items[i];
        let theme = crate::panel::saving::theme_value(app, wallpaper);
        if let Some(body) = surface(theme.pointer("/bars/appearance/surface")) {
            return (body, Some(format!("Set by {}'s look", wallpaper.name)));
        }
    }
    let design = resolved(app);
    let look = design.pointer(&format!("/{}/look", bar.key()));
    let transparent = look.and_then(|l| l.get("transparent")).and_then(Value::as_bool).unwrap_or_else(|| {
        look.and_then(|l| l.get("background")).is_some_and(|fill| from_fill(fill) == Body::Transparent)
    });
    let body = if transparent { Body::Transparent } else { look.and_then(|l| l.get("background")).map_or(flat, from_fill) };
    (body, Some(format!("Set by the {} design", design_name(app, Some(bar)))))
}

/// The edits that give the bar `body` of its own, as one undo step. It wins over your look,
/// the wallpaper's look and the design. Glass and Solid also pick a style that draws them,
/// when the bar's current one can't (Solid and Mono have no glass).
fn body_ops(app: &App, bar: Bar, body: Body) -> Vec<crate::docs::Op> {
    let op = |path: &str, value: Option<Value>| crate::docs::Op {
        doc: DocId::Bars,
        path: bar_path(app, &format!("/{}/look{path}", bar.key())),
        value,
    };
    let mut ops = vec![op("/transparent", Some(json!(body == Body::Transparent)))];
    if body != Body::Transparent {
        // Replace explicit fills, including those on other screens. A design's
        // own fill needs no override once the transparent flag is set.
        let look = format!("/{}/look", bar.key());
        let overrides = app.docs.doc(DocId::Bars).raw.get("overrides").and_then(Value::as_object);
        let overridden = |field: &str| !split(app) && overrides.is_some_and(|layers| {
            layers.values().any(|layer| layer.pointer(&format!("{look}/{field}")).is_some())
        });
        if own_look(app, bar, "/background").is_some() || overridden("background") {
            ops.push(op("/background", (body == Body::Glass).then(|| json!({"type":"blur"}))));
        }
        let style = bar_style(app, bar);
        let flat = matches!(style, NativeStyle::Solid | NativeStyle::Mono);
        if overridden("style") || flat != (body == Body::Solid) {
            let style = match (body, flat) {
                (Body::Glass, true) => NativeStyle::Liquid,
                (Body::Solid, false) => NativeStyle::Solid,
                _ => style,
            };
            ops.push(op("/style", Some(json!(style))));
        }
    }
    ops
}

/// Only offer a local reset if it can actually remove a setting. A shared
/// override can be cleared explicitly without replacing the rest of the look.
fn background(app: &App, b: &mut B, c: &mut Col, bar: Bar, label: &str) {
    crate::ui::anchor(app, if bar == Bar::Top { "top_background" } else { "dock_background" }, c.view, c.y);
    let top = c.y;
    let (body, decided) = body(app, bar);
    select(
        b,
        c,
        label,
        json!(body.id()),
        Edit::new(DocId::Studio, format!("/panel/bar-body/{}", bar.key()), "Bar background"),
        Body::ALL.iter().map(|(_, id, label)| (json!(id), (*label).to_owned())).collect(),
    );
    let raw = &app.docs.doc(DocId::Bars).raw;
    let has_local = ["transparent", "background"].iter().any(|field| {
        raw.pointer(&bar_path(app, &format!("/{}/look/{field}", bar.key()))).is_some()
    });
    if let Some(line) = decided {
        notice(b, c, &line);
    } else if has_local {
        crate::panel::controls::reset_mark(
            b, c, top, 17.5, label,
            Action::Set(Edit::new(DocId::Studio, format!("/panel/bar-body/{}", bar.key()), "Reset background"), json!("reset")),
        );
    } else {
        let path = format!("/{}/look/transparent", bar.key());
        if raw.pointer(&path).is_some_and(|v| v.is_boolean())
            && applicable_role(app).is_none_or(|role| role.pointer(&path).is_none())
        {
            notice(b, c, "Choose a background for this display, or reset the shared setting for all displays.");
            let reset = if bar == Bar::Top { "Reset shared top bar transparency" }
                else { "Reset shared dock transparency" };
            action_button(b, c, reset, Action::Unset(Edit::new(DocId::Bars, path, reset)));
        } else {
            notice(b, c, "Inherited from a wider setting. Choose a background to override it here.");
        }
    }
    if body == Body::Glass {
        blur_control(app, b, c, bar);
    }
}

fn applicable_role(app: &App) -> Option<&Value> {
    let role = if app.display()?.primary { "primary" } else { "secondary" };
    app.docs.doc(DocId::Bars).raw.get("overrides")?.as_object()?.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(role))
        .map(|(_, value)| value)
}

/// Edits that hand `bar`'s modules back to its design: empty while they already are.
fn own_modules(app: &App, bar: &str) -> Vec<crate::docs::Op> {
    ["left", "center", "right"]
        .into_iter()
        .map(|zone| bar_path(app, &format!("/{bar}/{zone}")))
        .filter(|path| app.docs.doc(DocId::Bars).raw.pointer(path).is_some())
        .map(|path| crate::docs::Op { doc: DocId::Bars, path, value: None })
        .collect()
}

fn module_rows(app: &App, b: &mut B, c: &mut Col, bar: Bar, list: &'static str, modules: &[Value]) {
    for (index, module) in modules.iter().enumerate() {
        let id = module.as_str().unwrap_or("Custom module");
        let action = click_label(app, id, bar);
        let pic = crate::panel::lists::row_detail(
            app,
            b,
            c,
            &crate::panel::SortList::Modules(bar, list),
            index,
            &modules::title(app, id),
            if id == "|" || action == default_click(app, id, bar) {
                ""
            } else {
                &action
            },
            id == "|",
            Some(modules::glyph_of(app, id)),
            Some(Action::SelectModule(Some(Slot { bar, list, index }))),
        );
        if let Some(image) = crate::panel::icons::plugin_image(app, id) {
            b.fill(pic, b.px(radius::XS), b.p.panel);
            crate::stage::image_round(b, pic, &image, 1.0, b.px(4.0));
        }
    }
}

pub fn selected_module_name(app: &App) -> Option<String> {
    let slot = app.nav.module.as_ref()?;
    let list = bar_value(app, &format!("/{}/{}", slot.bar.key(), slot.list))?;
    let id = list.as_array()?.get(slot.index)?.as_str()?;
    Some(modules::title(app, id))
}

pub fn module(app: &App, b: &mut B, c: &mut Col) {
    let Some(slot) = &app.nav.module else { return };
    let list = bar_value(app, &format!("/{}/{}", slot.bar.key(), slot.list));
    let Some(id) = list
        .as_ref()
        .and_then(Value::as_array)
        .and_then(|l| l.get(slot.index))
        .and_then(Value::as_str)
    else {
        return;
    };
    page_title(app,
        b,
        c,
        &modules::title(app, id),
        &format!(
            "{} · {}",
            if slot.bar == Bar::Top {
                "Top bar"
            } else {
                "Dock"
            },
            match slot.list {
                "left" => "Start",
                "center" => "Middle",
                _ => "End",
            }
        ),
    );
    group(b, c, "Place", |b, c| {
        for (bar, zone, label) in [
            (Bar::Top, "left", "Top bar \u{b7} Start"),
            (Bar::Top, "center", "Top bar \u{b7} Middle"),
            (Bar::Top, "right", "Top bar \u{b7} End"),
            (Bar::Dock, "left", "Dock \u{b7} Start"),
            (Bar::Dock, "right", "Dock \u{b7} End"),
        ] {
            row(
                b,
                c,
                None,
                label,
                "",
                "",
                Some(slot.bar == bar && slot.list == zone),
                Action::Panel(Command::MoveModuleTo(bar, zone)),
            );
        }
    });
    let base = format!("/modules/{}", crate::docs::token(id));
    let document = resolved(app);
    if id == "clock" {
        group(b, c, "Shows", |b, c| {
            setting(
                app,
                b,
                c,
                if slot.bar == Bar::Top {
                    "top_clock_seconds"
                } else {
                    "dock_clock_seconds"
                },
                "Seconds",
                "",
            );
            let path = format!("/{}/clock/format", slot.bar.key());
            notice(b, c, "Clock format · All displays");
            field(
                app,
                b,
                c,
                FieldId::Text(DocId::Bars, path.clone().into()),
                "Format",
                "HH:mm",
                document
                    .pointer(&path)
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
        });
    }
    modules::shows(app, b, c, id);
    let runs = document.pointer(&format!("{base}/command")).is_some_and(|v| !v.is_null());
    let own = id.starts_with("custom:") && !id.contains("--");
    if own && !runs {
        modules::button(app, b, c, id);
    }
    modules::clicks(app, b, c, "Clicks", &base, Some(id), slot.bar);
    if runs {
        group(b, c, "Program", |b, c| {
            for (key, label) in [("command", "Program"), ("interval", "Run every (seconds)")] {
                let path = format!("{base}/{key}");
                field(
                    app,
                    b,
                    c,
                    FieldId::Text(DocId::Bars, bar_path(app, &path).into()),
                    label,
                    "",
                    document
                        .pointer(&path)
                        .map(|value| {
                            value
                                .as_str()
                                .map_or_else(|| value.to_string(), str::to_owned)
                        })
                        .as_deref()
                        .unwrap_or(""),
                );
            }
            let args = document
                .pointer(&format!("{base}/args"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|arg| {
                    if arg.contains(' ') {
                        format!("\"{arg}\"")
                    } else {
                        arg.into()
                    }
                })
                .collect::<Vec<String>>()
                .join(" ");
            field(
                app,
                b,
                c,
                FieldId::Text(
                    DocId::Studio,
                    format!("/panel/module-args/{}", crate::docs::token(id)).into(),
                ),
                "Arguments",
                "No arguments",
                &args,
            );
        });
    }
    {
        group(b, c, "Look", |b, c| {
            let path = format!("{base}/icon");
            field(
                app,
                b,
                c,
                FieldId::Text(DocId::Bars, bar_path(app, &path).into()),
                "Icon",
                "Its own, an emoji or a picture file",
                document
                    .pointer(&path)
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            for (field, label) in [
                ("color", "Text color"),
                ("background", "Background"),
                ("border/color", "Edge color"),
            ] {
                let path = format!("{base}/style/{field}");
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
                crate::panel::colors::swatches(
                    app,
                    b,
                    c,
                    &Edit::new(DocId::Bars, bar_path(app, &path), label),
                    document.pointer(&path),
                    false,
                    false,
                    &[
                        [139, 158, 183],
                        [127, 174, 142],
                        [200, 141, 60],
                        [230, 230, 230],
                    ],
                );
            }
            for (field, label, range, default) in [
                ("padding", "Padding", (0.0, 32.0, 1.0), 8.0),
                ("radius", "Corners", (0.0, 32.0, 1.0), 6.0),
                ("size", "Text size", (8.0, 32.0, 1.0), 13.0),
                ("weight", "Text weight", (100.0, 900.0, 100.0), 400.0),
            ] {
                number(
                    app,
                    b,
                    c,
                    DocId::Bars,
                    &bar_path(app, &format!("{base}/style/{field}")),
                    label,
                    range,
                    default,
                );
            }
        });
    }
}

pub fn add(app: &App, b: &mut B, c: &mut Col) {
    let bar = app.nav.bar.unwrap_or(Bar::Top);
    let document = resolved(app);
    page_title(app,
        b,
        c,
        "Add a module",
        if bar == Bar::Top { "Top bar" } else { "Dock" },
    );
    group(b, c, "Goes in", |b, c| {
        let current = app.text(&FieldId::Text(DocId::Studio, "/add_module_list".into()));
        select(
            b,
            c,
            "Place",
            json!(if current.is_empty() { "right" } else { current }),
            Edit::new(DocId::Studio, "/add_module_list", "Place"),
            [("left", "Start"), ("center", "Middle"), ("right", "End")]
                .into_iter()
                .filter(|(id, _)| bar == Bar::Top || *id != "center")
                .map(|(v, l)| (json!(v), l.into()))
                .collect(),
        );
    });
    let selected = app.panel.as_ref().unwrap().add_module.as_deref();
    let present: Vec<_> = ["left", "center", "right"]
        .into_iter()
        .flat_map(|side| {
            document
                .pointer(&format!("/{}/{side}", bar.key()))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
        })
        .collect();
    let from_apps: Vec<_> = app
        .plugins
        .installed
        .iter()
        .filter(|plugin| super::connections::visible_plugin(plugin) && super::connections::connected(app, &plugin.id))
        .flat_map(|plugin| plugin.bars.iter().map(move |module| (plugin, module)))
        .filter(|(plugin, module)| {
            !present.contains(&format!("custom:{}--{}", plugin.id, module.id).as_str())
        })
        .collect();
    modules::own(app, b, c, selected);
    if !from_apps.is_empty() {
        group(b, c, "Your apps", |b, c| {
            for (plugin, module) in from_apps {
                let id = format!("custom:{}--{}", plugin.id, module.id);
                crate::panel::icons::row(
                    app,
                    b,
                    c,
                    &id,
                    glyph::APP,
                    &module.name,
                    &plugin.name,
                    selected == Some(id.as_str()),
                    Action::Panel(Command::PickModule(id.clone())),
                );
            }
        });
    }
    modules::catalog(b, c, &present, selected);
}

/// Draft fields become bars.json module options in the same edit as insertion: a program whose
/// output shows (`custom:`), or a button (`button:`).
fn custom_draft(app: &App, kind: &str) -> Option<(String, Value)> {
    let draft = |name| app.text(&modules::draft(name)).trim();
    let taken = |id: &str| resolved(app).pointer("/modules").is_some_and(|modules| modules.get(id).is_some());
    if kind == "button:" {
        let (label, icon) = (draft("label"), draft("icon"));
        let word = if label.is_empty() { icon } else { label };
        let id = format!("custom:{}", module_id(word));
        let free = std::iter::once(id.clone()).chain((2..).map(|n| format!("{id}-{n}"))).find(|id| !taken(id))?;
        let mut options = serde_json::Map::new();
        for (key, value) in [("text", label), ("icon", icon)] {
            if !value.is_empty() {
                options.insert(key.into(), json!(value));
            }
        }
        return (!word.is_empty()).then(|| (free, Value::Object(options)));
    }
    let id = module_id(draft("name"));
    let program = draft("program");
    if id.is_empty() || program.is_empty() {
        return None;
    }
    let args = crate::library::split_args(draft("args")).ok()?;
    let id = format!("custom:{id}");
    (!taken(&id)).then(|| (id, json!({"command":program,"args":args})))
}

/// Whether `id` stands for a module the user still has to describe.
fn is_draft(id: &str) -> bool {
    matches!(id, "custom:" | "button:")
}

pub fn insert_module(app: &mut App) {
    let bar = app.nav.bar.unwrap_or(Bar::Top);
    let list = match app.text(&FieldId::Text(DocId::Studio, "/add_module_list".into())) {
        "left" => "left",
        "center" if bar == Bar::Top => "center",
        _ => "right",
    };
    if let Some(id) = app.panel.as_ref().unwrap().add_module.clone()
        && can_insert_module(app, &id)
    {
        let custom = is_draft(&id).then(|| custom_draft(app, &id)).flatten();
        let id = custom.as_ref().map_or(id, |(id, _)| id.clone());
        let path = format!("/{}/{list}", bar.key());
        let mut items = bar_value(app, &path)
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let index = items.len();
        items.push(json!(id));
        let before = app.docs.version;
        let mut ops = vec![crate::docs::Op {
            doc: DocId::Bars,
            path: bar_path(app, &path),
            value: Some(json!(items)),
        }];
        if let Some((id, options)) = &custom {
            ops.push(crate::docs::Op {
                doc: DocId::Bars,
                path: bar_path(app, &format!("/modules/{}", crate::docs::token(id))),
                value: Some(options.clone()),
            });
        }
        app.apply("Add module", ops);
        if app.docs.version == before {
            return;
        }
        app.overlay = None;
        app.toast_undo("Added a module");
        app.panel.as_mut().unwrap().page = if custom.is_some() {
            app.nav.module = Some(Slot { bar, list, index });
            for name in ["name", "program", "args", "label", "icon"] {
                app.texts.remove(&modules::draft(name));
            }
            Page::Module
        } else if bar == Bar::Top {
            Page::Top
        } else {
            Page::Dock
        };
    }
}

pub fn can_insert_module(app: &App, id: &str) -> bool {
    let custom = is_draft(id).then(|| custom_draft(app, id)).flatten();
    if is_draft(id) && custom.is_none() {
        return false;
    }
    let id = custom.as_ref().map_or(id, |(id, _)| id.as_str());
    let bar = app.nav.bar.unwrap_or(Bar::Top);
    let document = resolved(app);
    !id.is_empty()
        && (id == "|"
            || ["left", "center", "right"].into_iter().all(|side| {
                !document
                    .pointer(&format!("/{}/{side}", bar.key()))
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .any(|v| v.as_str() == Some(id))
            }))
}

pub fn panels(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Panels", "The things your bars open");
    group(b, c, "", |b, c| {
        for (panel, icon, name, caption) in [
            (
                Panel::Start,
                glyph::START,
                "Start menu",
                "Layout, search and the Windows key",
            ),
            (
                Panel::Calendar,
                glyph::CALENDAR,
                "Calendar",
                "Time zones and week start",
            ),
            (
                Panel::Tray,
                glyph::CHEVRON_DOWN,
                "Tray",
                "Collect tray icons",
            ),
            (
                Panel::Notifications,
                glyph::BELL,
                "Notifications",
                "Windows' notifications",
            ),
        ] {
            row(
                b,
                c,
                Some(icon),
                name,
                "",
                caption,
                None,
                Action::SelectPanel(Some(panel)),
            );
        }
    });
}

pub fn panel(app: &App, b: &mut B, c: &mut Col) {
    let panel = app.nav.panel.unwrap_or(Panel::Start);
    let (name, ids): (&str, &[&str]) = match panel {
        Panel::Start => (
            "Start menu",
            &["start_layout", "start_size", "start_files", "start_web", "start_paste", "start_currency", "start_win_key"],
        ),
        Panel::Calendar => ("Calendar", &[]),
        Panel::Tray => ("Tray", &["tray_host"]),
        Panel::Notifications => ("Notifications", &[]),
    };
    page_title(app, b, c, name, "A panel the bars open · All displays");
    if panel == Panel::Start {
        pinned_apps(app, b, c, Pins::Start);
    }
    group(b, c, "", |b, c| {
        for &id in ids {
            let s = crate::settings::Setting::get(id).unwrap();
            setting(app, b, c, id, s.label, "");
        }
        if panel == Panel::Calendar {
            row(b, c, Some(glyph::CALENDAR), "Time & calendar", "", "Week starts, hours and Hijri dates", None, open(Page::Time));
            crate::ui::anchor(app, "calendar_zones", c.view, c.y);
            let zones = app
                .get(DocId::Bars, "/calendar/zones")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for (i, zone) in zones.iter().enumerate() {
                let mut remaining = zones.clone();
                remaining.remove(i);
                row(
                    b,
                    c,
                    Some(glyph::CLOCK),
                    &zone["label"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| {
                            crate::panel::pickers::city_name(zone["zone"].as_str().unwrap_or(""))
                        }),
                    "Remove",
                    "",
                    None,
                    Action::Set(
                        Edit::new(DocId::Bars, "/calendar/zones", "Time zones"),
                        Value::Array(remaining),
                    ),
                );
            }
            if zones.len() < 4 {
                crate::panel::pickers::zones(
                    app,
                    b,
                    c,
                    crate::panel::pickers::ZoneTarget::Calendar,
                    "Add a city",
                );
            }
        }
        if panel == Panel::Notifications {
            notice(
                b,
                c,
                "The bell opens Windows' notification center. Turn on access and choose what it shows under Connections.",
            );
            action_button(b, c, "Connections", open(Page::Connections));
        }
    });
    if panel == Panel::Start {
        super::snippets::section(app, b, c);
    }
}

fn pinned_apps(app: &App, b: &mut B, c: &mut Col, which: Pins) {
    crate::ui::anchor(app, if which == Pins::Dock { "dock_pinned" } else { "start_pinned" }, c.view, c.y);
    group(b, c, "Pinned apps · All displays", |b, c| {
        let own = app
            .get(DocId::Bars, which.path())
            .is_some_and(Value::is_array);
        let follows = if which == Pins::Dock {
            "Windows' pins"
        } else {
            "Dock's pins"
        };
        segments(
            b,
            c,
            "Use",
            json!(own),
            Edit::new(
                DocId::Studio,
                format!(
                    "/panel/pins/{}",
                    if which == Pins::Dock { "dock" } else { "start" }
                ),
                "Pinned apps",
            ),
            vec![
                (json!(true), "Your pins".into()),
                (json!(false), follows.into()),
            ],
        );
        let pins = app
            .get(
                DocId::Bars,
                if !own && which == Pins::Start {
                    "/dock/pinned"
                } else {
                    which.path()
                },
            )
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (i, pin) in pins.iter().enumerate() {
            let title = pin["name"].as_str().map(str::to_owned).unwrap_or_else(|| {
                glaze_bars::apps::file_stem(pin["path"].as_str().unwrap_or("App"))
            });
            let pic = if own {
                crate::panel::lists::row(
                    app,
                    b,
                    c,
                    &crate::panel::SortList::Pins(which),
                    i,
                    &title,
                    false,
                    Some(glyph::APP),
                    None,
                )
            } else {
                let r = Rect::new(c.x, c.y, c.w, height(b, 36.0));
                let pic = Rect::new(r.left, r.top + b.px(7.0), b.px(22.0), b.px(22.0));
                b.icon(pic, glyph::APP, 16.0, b.p.ink2);
                text(
                    b,
                    Rect::new(
                        pic.right + b.px(8.0),
                        r.top,
                        r.width() - b.px(30.0),
                        r.height(),
                    ),
                    &title,
                    13.0,
                    400,
                    b.p.ink2,
                    Align::Start,
                );
                c.y = r.bottom;
                pic
            };
            if let Some(path) = pin["path"].as_str()
                && let Some(image) = crate::panel::icons::image(app, path)
            {
                b.fill(pic, b.px(radius::XS), b.p.panel);
                crate::stage::image_round(b, pic, &image, 1.0, b.px(4.0));
            }
        }
        if own {
            action_button(b, c, "Pin an app", Action::PinAdd(which));
            if which == Pins::Dock {
                action_button(b, c, "Pin a folder", Action::PinFolder);
            }
        }
    });
}

/// Free names become schema-valid identifiers; punctuation and repeated separators collapse.
fn module_id(name: &str) -> String {
    if name.trim().is_empty() {
        return String::new();
    }
    let mut id = name
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_lowercase() && !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    id.truncate(64);
    let id = id.trim_matches('-');
    if id.is_empty() {
        "module".into()
    } else {
        id.into()
    }
}

pub fn move_module(app: &mut App, bar: Bar, zone: &'static str) {
    let Some(slot) = app.nav.module.clone() else {
        return;
    };
    if slot.bar == bar && slot.list == zone {
        return;
    }
    let index = bar_value(app, &format!("/{}/{zone}", bar.key()))
        .and_then(|v| v.as_array().map(Vec::len))
        .unwrap_or(0);
    crate::panel::lists::move_module(app, slot, bar, zone, index);
}

pub(super) fn click_label(app: &App, id: &str, bar: Bar) -> String {
    let document = resolved(app);
    let own = document.pointer(&format!("/modules/{}/click/left", crate::docs::token(id)));
    if let Some(program) = own
        .and_then(|value| value.get("exec"))
        .and_then(Value::as_str)
    {
        return format!("Run {}", glaze_bars::apps::file_stem(program));
    }
    if let Some(target) = own
        .and_then(|value| value.get("open"))
        .and_then(Value::as_str)
    {
        return format!("Open {target}");
    }
    if let Some(run) = own.and_then(|value| value.get("run")).and_then(Value::as_str) {
        let command = glaze_shell::flyouts::commands().find(|(id, ..)| *id == run);
        return command.map_or(run, |(_, name, _)| name).to_owned();
    }
    let builtin = own.and_then(|v| serde_json::from_value::<glaze_bars::config::BuiltinAction>(v.clone()).ok());
    builtin
        .and_then(|action| modules::ACTIONS.iter().find(|(a, _)| *a == action))
        .map_or_else(|| default_click(app, id, bar), |(_, name)| name)
        .into()
}

fn default_click(app: &App, id: &str, bar: Bar) -> &'static str {
    let document = resolved(app);
    let grouped = document
        .pointer(&format!("/{}/look/family", bar.key()))
        .and_then(Value::as_str)
        == Some("fluent");
    match id {
        "start" => "Launcher",
        "search" => "Windows Search",
        "clock" => "Calendar",
        "notifications" => "Notifications",
        "quick" | "brightness" => "Control Center",
        "network" | "network-speed" | "volume" | "battery" if grouped => "Control Center",
        "network" | "network-speed" => "Networks",
        "volume" => "Volume mixer",
        "battery" => "Power and battery",
        "power" => "Power menu",
        "language" => "Keyboard language",
        "stats" | "cpu" | "memory" | "gpu" | "uptime" => "Task Manager",
        "media" | "visualizer" => "Play or pause",
        "workspaces" => "Switch desktop",
        "tray" => "Tray icon's action",
        "windows" => "Switch to the app",
        "disk" => "What fills the drive",
        "weather" => "Forecast",
        "timer" => "Start or pause",
        "microphone" => "Mute the microphone",
        "bluetooth" => "Bluetooth devices",
        "dnd" | "awake" => "Turn on or off",
        "theme" => "Switch light and dark",
        "privacy" => "Privacy settings",
        "trash" => "Open the Recycle Bin",
        "desktop" => "Show the desktop",
        "fold" => "Show or hide items",
        _ if id.starts_with("custom:") => "Connection action",
        _ => "No action",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_edits_supersede_only_the_edited_display_fields() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        let old = json!({"dock":{"enabled":true},"overrides":{
            "secondary":{"dock":{"size":48,"margin":8}},
            "DISPLAY1":{"dock":{"size":32}}
        }});
        app.docs = crate::docs::Docs::fixture(["{}", &old.to_string(), "{}", "{}"]);
        app.panel = Some(crate::panel::State::default());
        let path = bar_path(&app, "/dock/size");
        assert_eq!(path, "/dock/size");
        app.set(&Edit::new(DocId::Bars, path, "Size"), json!(56));
        for i in 0..2 {
            assert_eq!(resolved_for(&app, i)["dock"]["size"].as_f64(), Some(56.0));
        }
        assert_eq!(app.get(DocId::Bars, "/overrides/secondary/dock/margin"), Some(&json!(8)));
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, old);
    }

    #[test]
    fn what_a_dock_does_for_full_windows_is_one_step_on_the_picked_display() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({"dock":{"hide_when_maximized":true},"top":{"height":40}}));
        app.nav.display = 1;
        let before = app.docs.doc(DocId::Bars).raw.clone();
        let full = Edit::new(DocId::Studio, "/panel/dock-full", "Dock and full windows");
        app.set(&full, json!("solid"));
        let after = &app.docs.doc(DocId::Bars).raw;
        assert_eq!((&after["dock"], &after["top"]), (&before["dock"], &before["top"]));
        assert_eq!(after["overrides"]["DISPLAY2"]["dock"], json!({"hide_when_maximized":false,"maximized":"solid"}));
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn render_dock_page_goldens() {
        let baseline = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/window");
        let mut ui = glaze_ui::Ui::new().unwrap();
        for dark in [true, false] {
            let mut app = crate::goldens::window_app(dark, &ui, (1280, 800));
            app.run(Action::Panel(Command::Open(Page::Dock)));
            let scheme = if dark { "dark" } else { "light" };
            let image = crate::goldens::shot(&mut app, &mut ui);
            let file = format!("dock-visibility-1280x800-{scheme}.png");
            if let Some(out) = std::env::var_os("GLAZE_STUDIO_WINDOW_SHOTS") {
                glaze_ui::golden::write(&image, &std::path::PathBuf::from(out).join(&file)).unwrap();
            }
            crate::goldens::check(&image, &baseline.join(file)).unwrap();
        }
    }

    #[test]
    fn bar_background_is_one_undo_step_each_and_reset_hands_it_back() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({"top":{"look":{"style":"solid"}}}));
        let choose = |app: &mut App, value: &str| {
            app.set(&Edit::new(DocId::Studio, "/panel/bar-body/top", "Bar background"), json!(value))
        };
        assert!(body(&app, Bar::Top).1.is_some(), "a wider setting decides it at first");
        let before = app.docs.doc(DocId::Bars).raw.clone();
        for (value, expected) in [("transparent", Body::Transparent), ("glass", Body::Glass), ("solid", Body::Solid)] {
            choose(&mut app, value);
            assert_eq!(body(&app, Bar::Top), (expected, None), "{value}");
        }
        // Glass on a solid style picked a glass style; Solid kept it so.
        assert_eq!(bar_value(&app, "/top/look/style"), Some(json!("solid")));
        app.run(Action::Undo);
        assert_eq!(body(&app, Bar::Top), (Body::Glass, None));
        choose(&mut app, "reset");
        assert!(body(&app, Bar::Top).1.is_some(), "reset hands the choice back");
        app.run(Action::Undo);
        app.run(Action::Undo);
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    fn fixture(ui: &glaze_ui::Ui, bars: Value) -> App {
        let mut app = crate::goldens::app(true, ui);
        app.docs = crate::docs::Docs::fixture(["{}", &bars.to_string(), "{}", r#"{"split_bars":true}"#]);
        app.panel = Some(crate::panel::State::default());
        app
    }

    #[test]
    fn glass_controls_follow_live_edits_and_reset_only_the_selected_bar_and_display() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        for (page, bar, other) in [(Page::Top, Bar::Top, Bar::Dock), (Page::Dock, Bar::Dock, Bar::Top)] {
            let mut app = fixture(&ui, json!({
                "look": {"glass": {"blur": 7}},
                "top": {"look": {"style": "solid"}},
                "dock": {"enabled": true, "look": {"style": "solid"}}
            }));
            app.nav.display = 1;
            app.panel.as_mut().unwrap().page = page;
            let path = format!("/overrides/DISPLAY2/{}/look/glass/blur", bar.key());
            let control = |app: &App, ui: &mut glaze_ui::Ui| {
                crate::panel::build(app, &mut ui.text).targets.into_iter().find_map(|target| {
                    match target.action {
                        Action::Slider(edit) if edit.path.as_ref() == path => Some(edit),
                        _ => None,
                    }
                })
            };
            assert!(control(&app, &mut ui).is_none());
            let pick = Edit::new(DocId::Studio, format!("/panel/bar-body/{}", bar.key()), "Background");
            app.set(&pick, json!("glass"));
            let edit = control(&app, &mut ui).expect("glass exposes its own blur slider");
            assert_eq!(glass_blur(&app, bar), 7.0);
            let before = app.docs.doc(DocId::Bars).raw.clone();
            for blur in [0, 32, 19] {
                app.docs.live(&[crate::docs::Op {
                    doc: edit.doc, path: edit.path.to_string(), value: Some(json!(blur)),
                }]).unwrap();
                assert_eq!(glass_blur(&app, bar), f64::from(blur));
                assert_eq!(glass_blur(&app, other), 7.0);
                assert_eq!(preview_bars(&app)[bar.key()]["look"]["glass"]["blur"], blur);
                assert_eq!(resolved_for(&app, 0)[bar.key()]["look"]["glass"]["blur"].as_f64(), Some(7.0));
            }
            app.docs.commit_live("Blur").unwrap();
            let reset = crate::panel::build(&app, &mut ui.text).targets.into_iter().find(|target| {
                matches!(&target.action, Action::Unset(edit) if edit.path.as_ref() == path)
            }).expect("local blur can return to its inherited value");
            app.run(reset.action);
            assert_eq!(app.docs.doc(DocId::Bars).raw, before);
            app.run(Action::Undo);
            assert_eq!(glass_blur(&app, bar), 19.0);
            app.run(Action::Undo);
            assert_eq!(app.docs.doc(DocId::Bars).raw, before);
        }
    }

    #[test]
    fn shared_design_releases_transparency_even_if_only_another_display_overrode_it() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::window_app(true, &ui, (1280, 800));
        let before = json!({"overrides":{"secondary":{"top":{"look":{"transparent":true,"radius":9}}}}});
        app.docs = crate::docs::Docs::fixture(["{}", &before.to_string(), "{}", "{}"]);
        app.run(Action::Preset("floating"));
        app.nav.display = 1;
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        assert_eq!(own_look(&app, Bar::Top, "/radius"), Some(json!(9)));
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn show_on_one_display_can_override_a_main_display_assignment_in_one_step() {
        let ui = glaze_ui::Ui::new().unwrap();
        let before = json!({"dock":{"enabled":true,"monitors":"primary"}});
        let mut app = fixture(&ui, before.clone());
        app.nav.display = 1;
        let show = crate::settings::Setting::get("dock_enabled").unwrap();
        assert_eq!(setting_value(&app, show), Some(json!(false)));
        let edit = Edit::new(DocId::Bars, bar_path(&app, show.path), "Show");
        app.run(Action::Toggle(edit, false));
        assert_eq!(setting_value(&app, show), Some(json!(true)));
        assert_eq!(app.docs.doc(DocId::Bars).raw["dock"], before["dock"]);
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn paired_picks_keep_the_dock_and_pins_and_undo_visibility_together() {
        let ui = glaze_ui::Ui::new().unwrap();
        let pins = json!([{"path":"test.exe"}]);
        let mut app = fixture(&ui, json!({"dock":{"enabled":false,"pinned":pins,"style":"taskbar","titles":true}}));
        let before = app.docs.doc(DocId::Bars).raw.clone();
        app.run(Action::Preset("paper"));
        assert_eq!(bar_value(&app, "/dock/enabled"), Some(json!(true)));
        assert_eq!(bar_value(&app, "/dock/pinned").unwrap()[0]["path"], "test.exe");
        assert_eq!(bar_value(&app, "/dock/style"), Some(json!("floating")));
        assert_eq!(bar_value(&app, "/dock/titles"), Some(json!(false)));
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
        app.nav.display = 1;
        app.set(&Edit::new(DocId::Studio, "/panel/bar-preset", "Design"), json!("midnight"));
        assert_eq!(bar_value(&app, "/dock/enabled"), Some(json!(true)));
        app.nav.display = 0;
        assert_eq!(bar_value(&app, "/dock/enabled"), Some(json!(false)));
    }

    #[test]
    fn design_picks_release_stale_transparency_only_on_the_selected_display() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({
            "preset":"macos", "top":{"look":{"transparent":true, "radius":9}}
        }));
        app.nav.display = 1;
        let before = app.docs.doc(DocId::Bars).raw.clone();
        app.set(&Edit::new(DocId::Studio, "/panel/bar-preset", "Design"), json!("floating"));
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        assert_eq!(own_look(&app, Bar::Top, "/radius"), Some(json!(9)));
        app.nav.display = 0;
        assert_eq!(body(&app, Bar::Top).0, Body::Transparent);
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
        let path = bar_path(&app, "/top/design");
        app.set(&Edit::new(DocId::Bars, path, "Bar design"), json!("fluent"));
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        app.run(Action::Undo);
        app.run(Action::Preset("floating"));
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn inherited_background_is_visible_and_can_be_released_without_resetting_the_design() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({
            "preset":"floating", "top":{"look":{"transparent":true, "radius":9}}
        }));
        app.nav.display = 1;
        assert_eq!(body(&app, Bar::Top).0, Body::Transparent);
        app.panel.as_mut().unwrap().page = Page::BarDesign;
        let built = crate::panel::build(&app, &mut ui.text);
        let reset = built.targets.iter().find(|t| matches!(&t.action,
            Action::Unset(edit) if edit.path.as_ref() == "/top/look/transparent"
        )).expect("offer a working shared reset instead of clearing an empty display layer");
        app.run(reset.action.clone());
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        assert_eq!(bar_value(&app, "/top/design"), Some(json!("floating")));
        assert_eq!(own_look(&app, Bar::Top, "/radius"), Some(json!(9)));
        app.run(Action::Undo);
        assert_eq!(body(&app, Bar::Top).0, Body::Transparent);
    }

    #[test]
    fn monitor_role_device_and_live_edits_share_the_same_cached_settings() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({
            "preset":"macos",
            "overrides":{
                "primary":{"top":{"look":{"transparent":false}}},
                "secondary":{"top":{"look":{"style":"solid"}}},
                "display2":{"top":{"look":{"radius":8}}}
            }
        }));
        let first = bar_values(&app);
        assert_eq!(body(&app, Bar::Top).0, Body::Glass);
        assert!(std::rc::Rc::ptr_eq(&first, &bar_values(&app)));
        app.nav.display = 1;
        assert_eq!(body(&app, Bar::Top).0, Body::Solid);
        let radius = crate::settings::Setting::get("top_radius").unwrap();
        let path = bar_path(&app, radius.path);
        assert_eq!(path, "/overrides/display2/top/look/radius");
        app.docs.live(&[crate::docs::Op {
            doc: DocId::Bars, path, value: Some(json!(22)),
        }]).unwrap();
        assert_eq!(setting_value(&app, radius), Some(json!(22)));
        app.docs.commit_live("Corners").unwrap();
        app.run(Action::Undo);
        assert_eq!(setting_value(&app, radius), Some(json!(8)));
        app.monitors.remove(0);
        app.nav.display = 0;
        assert_eq!(bar_path(&app, radius.path), "/overrides/display2/top/look/radius");
    }

    #[test]
    fn transition_dropdown_reads_the_design_and_writes_a_more_specific_display_override() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({"preset":"macos"}));
        app.panel.as_mut().unwrap().page = Page::Top;
        app.size = (480, 5000);
        let menu = crate::settings::Setting::get("top_menu_style").unwrap();
        let path = bar_path(&app, menu.path);
        let built = crate::panel::build(&app, &mut ui.text);
        let choices = built.targets.iter().find_map(|t| match &t.action {
            Action::Choose(c) if c.edit.path.as_ref() == path => Some(c),
            _ => None,
        }).unwrap();
        assert_eq!(choices.current, Some(json!("pop")));
        let fade = choices.options.iter().position(|(v, _)| v == "fade").unwrap();
        app.chose(choices, fade);
        assert_eq!(setting_value(&app, menu), Some(json!("fade")));
        app.nav.display = 1;
        assert_eq!(setting_value(&app, menu), Some(json!("pop")));
    }

    #[test]
    fn display_edits_are_isolated_and_reset_removes_layers_without_changing_other_displays() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(
            &ui,
            json!({"top":{"height":32},"overrides":{"primary":{"top":{"height":40}},"secondary":{"top":{"height":60}},"DISPLAY2":{"top":{"height":72}}}}),
        );
        let mut third = app.monitors[1].clone();
        third.device = r"\\.\DISPLAY3".into();
        app.monitors.push(third);
        app.nav.display = 0;
        assert_eq!(
            bar_path(&app, "/top/height"),
            "/overrides/DISPLAY1/top/height"
        );
        app.nav.display = 1;
        let before_first = resolved_for(&app, 0);
        let before_third = resolved_for(&app, 2);
        let edit = Edit::new(DocId::Bars, bar_path(&app, "/top/height"), "Height");
        app.set(&edit, json!(80));
        assert_eq!(bar_value(&app, "/top/height"), Some(json!(80.0)));
        assert_eq!(resolved_for(&app, 0), before_first);
        assert_eq!(resolved_for(&app, 2), before_third);
        same_bars(&mut app);
        assert!(app.get(DocId::Bars, "/overrides/DISPLAY2").is_none());
        assert_eq!(resolved_for(&app, 1), before_first);
        assert_eq!(resolved_for(&app, 2), before_third);
        assert_eq!(bar_path(&app, "/dock/pinned"), "/dock/pinned");
        assert_eq!(bar_path(&app, "/taskbar/mode"), "/taskbar/mode");
        app.run(Action::Undo);
        assert_eq!(bar_value(&app, "/top/height"), Some(json!(80.0)));
    }

    #[test]
    fn program_gestures_stay_drafts_until_valid_and_save_on_the_selected_display() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({}));
        app.nav.display = 1;
        let version = app.docs.version;
        app.set(
            &Edit::new(
                DocId::Studio,
                "/panel/gesture/modules/start/click/left",
                "Click",
            ),
            json!("program"),
        );
        assert_eq!(app.docs.version, version);
        app.set(
            &Edit::new(
                DocId::Studio,
                "/panel/gesture-target/exec/modules/start/click/left",
                "Program",
            ),
            json!("notepad.exe"),
        );
        assert_eq!(
            app.get(DocId::Bars, "/overrides/DISPLAY2/modules/start/click/left"),
            Some(&json!({"exec":"notepad.exe","args":[]}))
        );
        assert!(app.get(DocId::Bars, "/modules/start/click/left").is_none());
        app.run(Action::Undo);
        assert!(
            app.get(DocId::Bars, "/overrides/DISPLAY2/modules/start/click/left")
                .is_none()
        );
    }

    #[test]
    fn module_creation_uses_the_display_list_and_leaves_the_other_display_intact() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(
            &ui,
            json!({"top":{"left":["start"],"center":[],"right":[]}}),
        );
        let first = resolved_for(&app, 0);
        app.nav.display = 1;
        app.nav.bar = Some(Bar::Top);
        app.panel.as_mut().unwrap().add_module = Some("clock".into());
        insert_module(&mut app);
        assert_eq!(
            app.get(DocId::Bars, "/overrides/DISPLAY2/top/right"),
            Some(&json!(["clock"]))
        );
        assert_eq!(resolved_for(&app, 0), first);
        app.panel.as_mut().unwrap().page = Page::Module;
        app.nav.module = Some(Slot {
            bar: Bar::Top,
            list: "right",
            index: 0,
        });
        app.key_with(0x2E, (false, false, false));
        assert_eq!(bar_value(&app, "/top/right"), Some(json!([])));
        assert_eq!(resolved_for(&app, 0), first);
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Top);
    }

    #[test]
    fn free_module_names_produce_valid_bounded_ids() {
        assert_eq!(super::module_id(" Weather & CPU! (2) "), "weather-cpu-2");
        for name in ["!!!".to_owned(), "A".repeat(100)] {
            assert!(glaze_widgets::manifest::valid_id(&super::module_id(
                &name
            )));
        }
        assert!(super::module_id("   ").is_empty());
    }

    #[test]
    fn custom_module_creation_saves_program_and_arguments_in_one_display_edit_and_opens_it() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({"top":{"left":[],"center":[],"right":[]}}));
        app.nav.bar = Some(Bar::Top);
        app.nav.display = 1;
        app.panel.as_mut().unwrap().add_module = Some("custom:".into());
        assert!(!can_insert_module(&app, "custom:"));
        for (key, value) in [
            ("name", "Weather line"),
            ("program", "C:\\tools\\weather.exe"),
            ("args", "--city \"New York\""),
        ] {
            app.texts.insert(
                FieldId::Text(
                    DocId::Studio,
                    format!("/panel/draft/add-module/{key}").into(),
                ),
                value.into(),
            );
        }
        assert!(can_insert_module(&app, "custom:"));
        let before = app.docs.doc(DocId::Bars).raw.clone();
        insert_module(&mut app);
        assert_eq!(app.docs.undo_count(), 1);
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Module);
        assert_eq!(
            app.nav.module,
            Some(Slot {
                bar: Bar::Top,
                list: "right",
                index: 0
            })
        );
        assert_eq!(
            app.get(
                DocId::Bars,
                "/overrides/DISPLAY2/modules/custom:weather-line/command"
            ),
            Some(&json!("C:\\tools\\weather.exe"))
        );
        assert_eq!(
            app.get(
                DocId::Bars,
                "/overrides/DISPLAY2/modules/custom:weather-line/args"
            ),
            Some(&json!(["--city", "New York"]))
        );
        glaze_bars::BarsConfig::parse(&app.docs.doc(DocId::Bars).raw.to_string()).unwrap();
        app.run(Action::Undo);
        assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    }

    #[test]
    fn a_full_bar_leaves_no_empty_groups_in_the_catalog() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let modules: Vec<_> = glaze_bars::modules::MODULES.iter().map(|m| m.id).collect();
        let mut app = fixture(&ui, json!({"top":{"left":modules,"center":[],"right":[]}}));
        app.size = (480, 760);
        app.nav.bar = Some(Bar::Top);
        app.panel.as_mut().unwrap().page = Page::AddModule;
        let built = crate::panel::build(&app, &mut ui.text);
        let labels: Vec<_> = built
            .list
            .ops
            .iter()
            .filter_map(|op| {
                if let glaze_ui::Op::Text { text, .. } = op {
                    Some(text.as_ref())
                } else {
                    None
                }
            })
            .collect();
        for section in glaze_bars::modules::Section::ALL {
            let left = section == glaze_bars::modules::Section::Layout;
            assert_eq!(labels.contains(&section.name()), left, "{}", section.name());
        }
        assert!(!labels.contains(&"Your apps"));
        assert!(
            built
                .targets
                .iter()
                .any(|target| target.action == Action::Panel(Command::PickModule("|".into())))
        );
        app.panel.as_mut().unwrap().add_module = Some("|".into());
        insert_module(&mut app);
        assert_eq!(bar_value(&app, "/top/right"), Some(json!(["|"])));
    }

    #[test]
    fn render_complete_module_catalog_and_custom_flow() {
        let out = std::env::var_os("GLAZE_STUDIO_PANEL_SHOTS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| r"C:\glaze-targets\studio-panel\shots".into())
            .join("states");
        std::fs::create_dir_all(&out).unwrap();
        let mut ui = glaze_ui::Ui::new().unwrap();
        for dark in [true, false] {
            for (width, text_scale) in [(480, 1.0), (360, 1.5)] {
                for custom in [false, true] {
                    let modules: Vec<_> = glaze_bars::modules::MODULES.iter().map(|m| m.id).collect();
                    let mut app =
                        fixture(&ui, json!({"top":{"left":modules,"center":[],"right":[]}}));
                    app.size = (
                        width,
                        if custom && text_scale > 1.0 {
                            1100
                        } else {
                            760
                        },
                    );
                    app.theme.ty.text_scale = text_scale;
                    app.theme.palette = if dark {
                        crate::panel::tokens::palette(true)
                    } else {
                        crate::panel::tokens::palette(false)
                    };
                    app.nav.bar = Some(Bar::Top);
                    app.panel.as_mut().unwrap().page = Page::AddModule;
                    if custom {
                        app.panel.as_mut().unwrap().add_module = Some("custom:".into());
                        for (id, value) in [
                            ("name", "Weather line"),
                            ("program", r"C:\tools\weather.exe"),
                            ("args", "--compact"),
                        ] {
                            app.texts.insert(
                                FieldId::Text(
                                    DocId::Studio,
                                    format!("/panel/draft/add-module/{id}").into(),
                                ),
                                value.into(),
                            );
                        }
                    }
                    let built = crate::panel::build(&app, &mut ui.text);
                    let image =
                        glaze_ui::render(&mut ui, &built.list, width, app.size.1).unwrap();
                    glaze_ui::golden::write(
                        &image,
                        &out.join(format!(
                            "add-module-{}-{width}-{}.png",
                            if custom { "custom" } else { "full" },
                            if dark { "dark" } else { "light" }
                        )),
                    )
                    .unwrap();
                }
            }
        }
    }
}
