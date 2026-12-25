//! Bar presets, module editing and pinned app actions shared by Studio pages.

use glaze_bars::{BarsConfig, ModuleRef};

use glaze_ui::controls::key;
use serde_json::{Value, json};

use crate::actions::{Action, Bar, Page, Pins, Slot};
use crate::app::{App, Overlay};
use crate::docs::{DocId, Op};

pub(crate) const PRESETS: &[(&str, &str)] = glaze_bars::presets::Preset::CHOICES;
pub const TOP_DESIGNS: &[(&str, &str)] = glaze_bars::presets::TopDesign::CHOICES;
pub const DOCK_DESIGNS: &[(&str, &str)] = glaze_bars::presets::DockDesign::CHOICES;

fn config(app: &App) -> Option<BarsConfig> {
    BarsConfig::parse(&serde_json::to_string(&app.docs.doc(DocId::Bars).raw).ok()?).ok()
}

/// Layout fields saved by older Studio versions otherwise turn a newly
/// chosen taskbar into a floating dock (and the reverse). On one display we
/// need a specific value to override a shared field, globally we can unset it.
/// `base` is the chosen design alone. One that is mainly its modules ("System monitor") also
/// takes the place of the user's own lists; every other design leaves them.
pub(crate) fn layout_ops(bar: &str, scope: &str, base: &BarsConfig) -> Vec<Op> {
    let (mut fields, brings_modules) = if bar == "top" {
        (vec!["layout"], base.top.design.brings_modules())
    } else {
        (
            vec!["style", "islands", "titles", "indicator", "app_icons", "dim"],
            base.dock.design.brings_modules(),
        )
    };
    if brings_modules {
        fields.extend(["left", "center", "right"]);
    }
    let resolved = (!scope.is_empty()).then(|| json!(base));
    fields.iter().map(|field| Op {
        doc: DocId::Bars,
        path: format!("{scope}/{bar}/{field}"),
        value: resolved.as_ref().map(|v| v[bar][*field].clone()),
    }).collect()
}

/// A pair owns both designs and their visibility. Drop the old top bar's
/// transparency flag in the same undo step. Keep colors, corners and modules.
pub(crate) fn preset_ops(app: &App, id: &str) -> Vec<Op> {
    let Ok(base) = BarsConfig::parse(&json!({ "preset": id }).to_string()) else { return Vec::new() };
    let mut ops = vec![Op { doc: DocId::Bars, path: "/preset".into(), value: Some(json!(id)) }];
    // Explicit pairs include the dock. An untouched installation still defaults to dock off.
    for bar in ["top", "dock"] {
        ops.extend(layout_ops(bar, "", &base));
        for field in ["design", "enabled"] {
            let value = (bar == "dock" && field == "enabled").then_some(json!(true));
            ops.push(Op { doc: DocId::Bars, path: format!("/{bar}/{field}"), value });
        }
    }
    let path = "/top/look/transparent";
    let raw = &app.docs.doc(DocId::Bars).raw;
    if raw.pointer(path).is_some() || raw.get("overrides").is_some() {
        ops.push(Op { doc: DocId::Bars, path: path.into(), value: None });
    }
    ops
}

pub fn run(app: &mut App, action: Action) {
    match action {
        Action::SelectModule(slot) => {
            app.go(Page::Bars);
            if let Some(s) = &slot {
                app.nav.bar = Some(s.bar);
            }
            app.nav.module = slot;
            app.nav.panel = None;
        }
        Action::SelectPanel(panel) => {
            app.go(Page::Bars);
            app.nav.panel = panel;
            app.nav.module = None;
            if panel.is_some() {
                app.nav.bar = None;
            }
        }
        Action::Preset(id) => {
            let ops = preset_ops(app, id);
            let name = PRESETS
                .iter()
                .find(|(p, _)| *p == id)
                .map_or(id, |(_, n)| n);
            let before = app.docs.version;
            app.apply(&format!("{name} preset"), ops);
            if app.docs.version != before {
                app.toast_undo(format!("Bars: {name}"));
            }
        }
        Action::AddModule(bar) => {
            app.overlay = Some(Overlay::AddModule { bar });
        }
        Action::RemoveModule(slot) => {
            let Some(config) = config(app) else { return };
            let mut items = list_of(&config, slot.bar, slot.list);
            if slot.index < items.len() {
                items.remove(slot.index);
                app.apply(
                    "Remove module",
                    vec![Op {
                        doc: DocId::Bars,
                        path: format!("/{}/{}", slot.bar.key(), slot.list),
                        value: Some(Value::Array(items)),
                    }],
                );
                app.nav.module = None;
                app.toast_undo("Removed the module");
            }
        }
        Action::MoveModule(slot, delta) => {
            let Some(config) = config(app) else { return };
            let mut items = list_of(&config, slot.bar, slot.list);
            let to = slot.index as i32 + delta;
            if to >= 0 && (to as usize) < items.len() {
                items.swap(slot.index, to as usize);
                app.apply(
                    "Move module",
                    vec![Op {
                        doc: DocId::Bars,
                        path: format!("/{}/{}", slot.bar.key(), slot.list),
                        value: Some(Value::Array(items)),
                    }],
                );
                let moved = Slot {
                    index: to as usize,
                    ..slot
                };
                app.input.focus = Some(key(("module", moved.bar.key(), moved.list, moved.index)));
                app.input.focus_visible = true;
            }
        }
        Action::StartBars => app.run(Action::StartGlaze),
        Action::PinsOwn(which) => {
            let Some(config) = config(app) else { return };
            let start = match which {
                Pins::Dock => glaze_shell::preview::bars::default_pins(),
                Pins::Start => config
                    .dock
                    .pinned
                    .unwrap_or_else(glaze_shell::preview::bars::default_pins),
            };
            set_pins(
                app,
                which,
                "Your own pins",
                start
                    .into_iter()
                    .filter_map(|p| serde_json::to_value(p).ok())
                    .collect(),
            );
        }
        Action::PinAdd(_) | Action::PinFolder => {
            let (which, picked) = match action {
                Action::PinAdd(which) => (which, crate::dialogs::pick(app.window, "Choose an app to pin", false, crate::dialogs::PROGRAMS)),
                _ => (Pins::Dock, crate::dialogs::pick(app.window, "Choose a folder to keep on the dock", true, &[])),
            };
            if let Some(path) = picked {
                let Some(config) = config(app) else { return };
                let mut pins = pin_values(&config, which);
                pins.push(json!({ "path": path.display().to_string() }));
                set_pins(app, which, "Pinned apps", pins);
            }
        }
        _ => {}
    }
}

/// A list's own pins (empty while it follows another list).
fn own_pins(config: &BarsConfig, which: Pins) -> Vec<glaze_bars::config::Pinned> {
    match which {
        Pins::Dock => config.dock.pinned.clone(),
        Pins::Start => config.launcher.pinned.clone(),
    }
    .unwrap_or_default()
}

fn pin_values(config: &BarsConfig, which: Pins) -> Vec<Value> {
    own_pins(config, which)
        .into_iter()
        .filter_map(|p| serde_json::to_value(p).ok())
        .collect()
}

fn set_pins(app: &mut App, which: Pins, label: &str, pins: Vec<Value>) {
    app.apply(
        label,
        vec![Op {
            doc: DocId::Bars,
            path: which.path().into(),
            value: Some(Value::Array(pins)),
        }],
    );
}

fn list_of(config: &BarsConfig, bar: Bar, list: &str) -> Vec<Value> {
    let items: &[ModuleRef] = match (bar, list) {
        (Bar::Top, "left") => &config.top.left,
        (Bar::Top, "center") => &config.top.center,
        (Bar::Top, _) => &config.top.right,
        (Bar::Dock, "left") => &config.dock.left,
        (Bar::Dock, _) => &config.dock.right,
    };
    items
        .iter()
        .filter_map(|m| serde_json::to_value(m).ok())
        .collect()
}

/// Delete removes the selected module.
pub fn on_key(app: &mut App, vk: u16) -> bool {
    if vk == 0x2E
        && app.field.is_none()
        && let Some(slot) = app.nav.module.clone()
    {
        app.run(Action::RemoveModule(slot));
        return true;
    }
    false
}

