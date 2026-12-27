use glaze_config::desktop_menu::{Builtin, Entry, default_items};
use glaze_config::dictation::{self, DictationConfig, SpeechModel};
use glaze_ui::Rect;
use glaze_ui::controls::Align;
use serde_json::Value;

use super::*;
use crate::panel::controls::{action_row, setting};

const RESET_PARTS: &[(&str, DocId, Option<&str>)] = &[
    ("Bars", DocId::Bars, None),
    ("Widgets", DocId::Widgets, None),
    ("Look", DocId::Config, Some("/look")),
    ("Windows", DocId::Config, Some("/look/windows")),
    ("Desktop menu", DocId::Config, Some("/desktop_menu")),
    ("Built-in connections", DocId::Integrations, None),
    ("App connections", DocId::Plugins, None),
    ("Settings", DocId::Config, None),
    ("Studio", DocId::Studio, None),
];

pub fn frame_cap(app: &App, b: &mut B, c: &mut Col, path: &str, inherit: &str) {
    let value = app.get(DocId::Config, path).cloned().unwrap_or(Value::Null);
    let custom_key = key(("panel-custom-fps", path));
    let custom = app.is_open(custom_key);
    let refresh = crate::panel::measure::refresh_rate(app);
    let mut options = vec![(Value::Null, inherit.into())];
    if let Some(hz) = refresh {
        options.push((serde_json::json!(hz), format!("Display ({hz} fps)")));
    }
    for fps in [24, 30, 60, 120] {
        if refresh != Some(fps) {
            options.push((serde_json::json!(fps), format!("{fps} fps")));
        }
    }
    let known = options.iter().any(|(v, _)| *v == value);
    options.push((serde_json::json!("custom"), "Custom…".into()));
    select(
        b,
        c,
        "Frame rate cap",
        if custom || !known {
            serde_json::json!("custom")
        } else {
            value.clone()
        },
        Edit::new(
            DocId::Studio,
            format!("/panel/frame-cap{path}"),
            "Frame rate",
        ),
        options,
    );
    if custom || !known {
        let current = value
            .as_f64()
            .unwrap_or_else(|| refresh.unwrap_or(60) as f64);
        crate::panel::material::row(
            b,
            c,
            "Custom cap",
            current,
            (1.0, 360.0, 1.0),
            &crate::panel::controls::unit(current, "fps"),
            Edit::new(DocId::Config, path, "Custom frame rate"),
        );
    }
}

pub fn intercept_set(app: &mut App, edit: &Edit, value: &Value) -> bool {
    if edit.doc == DocId::Config && edit.path.as_ref() == "/tiling/style" {
        // Windows side by side want some room between them, unless the person has chosen how much.
        let gap = (!value.is_null() && app.get(DocId::Config, "/arrange/gap").is_none()).then(|| ("/arrange/gap", serde_json::json!(TILING_GAP)));
        let ops = [("/tiling/style", value.clone())].into_iter().chain(gap);
        let ops = ops.map(|(path, value)| crate::docs::Op { doc: DocId::Config, path: path.into(), value: (!value.is_null()).then_some(value) });
        app.apply(&edit.label, ops.collect());
        return true;
    }
    if edit.doc != DocId::Studio {
        return false;
    }
    if edit.path.as_ref() == "/panel/start-over" {
        if let Some((_, doc, path)) = value.as_u64().and_then(|i| RESET_PARTS.get(i as usize)) {
            if app.docs.doc(*doc).issue.is_some() {
                app.run(Action::StartOver(*doc));
            } else {
                app.run(Action::Panel(Command::ResetPart(*doc, *path)));
            }
        }
        return true;
    }
    let Some(path) = edit.path.strip_prefix("/panel/frame-cap") else {
        return false;
    };
    let k = key(("panel-custom-fps", path));
    if value == "custom" {
        app.nav.more.insert(k);
    } else {
        app.nav.more.remove(&k);
        app.set(&Edit::new(DocId::Config, path, "Frame rate"), value.clone());
    }
    true
}

#[cfg(test)]
mod tiling_tests {
    use super::*;

    #[test]
    fn windows_side_by_side_get_room_between_them_once() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let style = |value: Value| Action::Set(Edit::new(DocId::Config, "/tiling/style", "Style"), value);
        app.run(style("share".into()));
        assert_eq!(app.get(DocId::Config, "/arrange/gap"), Some(&TILING_GAP.into()));
        app.set(&Edit::new(DocId::Config, "/arrange/gap", "Room"), 0.into());
        app.run(style("scroll".into()));
        assert_eq!(app.get(DocId::Config, "/arrange/gap"), Some(&0.into()), "what the person chose stays");
        app.run(style(Value::Null));
        assert_eq!(app.get(DocId::Config, "/tiling/style"), None);
    }
}

#[cfg(test)]
mod frame_cap_tests {
    use super::*;

    #[test]
    fn custom_frame_rate_is_staged_and_the_slider_spans_the_supported_range() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut app = crate::goldens::app(true, &ui);
        app.panel = Some(crate::panel::State::default());
        let before = app.docs.version;
        app.set(
            &Edit::new(DocId::Studio, "/panel/frame-cap/engine/fps", "Cap"),
            serde_json::json!("custom"),
        );
        assert_eq!(app.docs.version, before);
        app.panel.as_mut().unwrap().page = Page::Performance;
        let built = crate::panel::build(&app, &mut ui.text);
        assert!(built.targets.iter().any(|target| matches!(&target.action,
            Action::Choose(choices) if choices.edit.path.as_ref() == "/panel/frame-cap/engine/fps" && choices.options.len() > 4)));
        assert!(built.targets.iter().any(|target| matches!(&target.behavior, Behavior::Slider { min: 1.0, max: 360.0, .. }) && matches!(&target.action, Action::Slider(edit) if edit.path.as_ref() == "/engine/fps")));
        app.set(
            &Edit::new(DocId::Config, "/engine/fps", "Cap"),
            serde_json::json!(144),
        );
        assert_eq!(
            app.get(DocId::Config, "/engine/fps"),
            Some(&serde_json::json!(144))
        );
        app.run(Action::Undo);
        assert_eq!(app.docs.undo_count(), 0);
    }
}

pub fn general(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "General", "");
    let windowed = app.panel.as_ref().is_some_and(|state| state.windowed);
    group(b, c, "Startup", |b, c| {
        crate::ui::anchor(app, "autostart", c.view, c.y);
        let on = app.system.autostart.as_ref().is_some_and(|a| a.enabled);
        let hint = if app.system.autostart.is_some() { "When you sign in" } else { "Asking Windows whether it's on" };
        toggle(b, c, "Start with Windows", hint, on, Action::ToggleAutostart(!on));
        setting(app, b, c, "wallpaper_enabled", "Glaze wallpaper", "Turn off to keep your own background");
        if app.wallpaper_enabled() {
            setting(app, b, c, "static_snapshot", "Wallpaper at sign-in", "A still while Windows starts");
        }
    });
    group(b, c, "Studio", |b, c| {
        setting(app, b, c, "studio_appearance", "Appearance", "");
        if !windowed {
            let left = crate::panel::pick_client::panel_side(app) == Some("left");
            text(b, Rect::new(c.x, c.y, c.w, height(b, 24.0)), "Panel side", 13.0, 400, b.p.ink1, Align::Start);
            c.y += height(b, 28.0);
            let rect = Rect::new(c.x, c.y, c.w, height(b, 30.0));
            b.segmented(key("panel-side"), rect, &["Left", "Right"], Some(usize::from(!left)), "Panel side", true,
                |i| Action::Panel(Command::Side(i == 0)));
            c.y = rect.bottom + b.px(8.0);
        }
    });
    group(b, c, "Windows", |b, c| {
        for (id, icon, uri) in [
            ("windows_displays", glyph::MONITOR, "ms-settings:display"),
            ("windows_sound", glyph::SOUND, "ms-settings:sound"),
            ("windows_settings", glyph::SETTINGS, "ms-settings:"),
        ] {
            let s = crate::settings::Setting::get(id).unwrap();
            crate::ui::anchor(app, id, c.view, c.y);
            row(b, c, Some(icon), s.label, "", "", None, Action::Open(uri.into()));
        }
    });
}

pub fn extras(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Extras", "");
    group(b, c, "Just for fun", |b, c| rows(app, b, c, &["booby_mode", "booby_sound"]));
    group(b, c, "Experiments", |b, c| {
        rows(app, b, c, &["experimental_app_styler"]);
        c.y += b.px(6.0);
        notice(b, c, "New or unproven. Each one turns on and off live.");
    });
}

pub fn backup(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Backup", "");
    group(b, c, "Your setup", |b, c| {
        crate::ui::anchor(app, "setup_file", c.view, c.y);
        action_row(b, c, "Save it to a file", "Wallpaper, look, bars and widgets", "Export…", true, Action::ExportSetup);
        action_row(b, c, "Load one from a file", "From here or another PC. You can undo it", "Import…", true, Action::ImportSetup);
        row(b, c, Some(glyph::LOOK), "Ready-made desktops", "", "Pick one to start from", None, open(Page::Themes));
        c.y += b.px(6.0);
        notice(b, c, "Connections stay on this PC: they can hold sign-ins.");
    });
    group(b, c, "History", |b, c| {
        let readable = app.panel.as_ref().unwrap().history.borrow().error.is_none();
        crate::ui::anchor(app, "history_days", c.view, c.y);
        select(b, c, "Keep earlier desktops for",
            app.get(DocId::Studio, "/panel_history_days").cloned().unwrap_or(serde_json::json!(30)),
            Edit::new(DocId::Studio, "/panel_history_days", "Keep history"),
            [(7, "7 days"), (30, "30 days"), (90, "90 days")].into_iter().map(|(v, l)| (serde_json::json!(v), l.into())).collect());
        action_row(b, c, "Go back to an earlier desktop", "Up to 100 are kept", "Open history", true, open(Page::History));
        action_row(b, c, "Clear them all", if readable { "" } else { "Not until the history can be read" }, "Clear history", readable, Action::Panel(Command::ClearHistory));
    });
}

fn rows(app: &App, b: &mut B, c: &mut Col, ids: &[&'static str]) {
    for &id in ids {
        let s = crate::settings::Setting::get(id).unwrap();
        setting(app, b, c, id, s.label, s.hint);
    }
}

/// Zones that people use, with their names.
const ZONES: [(&str, &[[f32; 4]]); 8] = [
    ("None", &[]),
    ("Halves", &[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 1.0]]),
    ("Wide and narrow", &[[0.0, 0.0, 0.65, 1.0], [0.65, 0.0, 0.35, 1.0]]),
    ("One and two", &[[0.0, 0.0, 0.6, 1.0], [0.6, 0.0, 0.4, 0.5], [0.6, 0.5, 0.4, 0.5]]),
    ("Thirds", &[[0.0, 0.0, 0.3333, 1.0], [0.3333, 0.0, 0.3334, 1.0], [0.6667, 0.0, 0.3333, 1.0]]),
    ("Wide middle", &[[0.0, 0.0, 0.25, 1.0], [0.25, 0.0, 0.5, 1.0], [0.75, 0.0, 0.25, 1.0]]),
    ("Quarters", &[[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 0.5, 0.5], [0.0, 0.5, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]]),
    ("Middle and corners", &[
        [0.0, 0.0, 0.25, 0.5],
        [0.0, 0.5, 0.25, 0.5],
        [0.25, 0.0, 0.5, 1.0],
        [0.75, 0.0, 0.25, 0.5],
        [0.75, 0.5, 0.25, 0.5],
    ]),
];

/// What windows that arrange themselves start with, in px.
const TILING_GAP: u32 = 8;

/// How windows can arrange themselves: the value, its name, what it does and a small picture. The
/// last one goes on beside the screen.
const STYLES: [(&str, &str, &str, &[[f32; 4]]); 3] = [
    ("off", "Off", "", &[[0.06, 0.08, 0.6, 0.6], [0.24, 0.24, 0.6, 0.6], [0.4, 0.4, 0.54, 0.52]]),
    (
        "share",
        "Share the screen",
        "All windows share the screen, and each new one makes the others smaller.",
        &[[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 0.5, 0.5], [0.5, 0.5, 0.5, 0.5]],
    ),
    (
        "scroll",
        "In a row",
        "Windows keep their size in a row that goes on beside the screen, and the screen follows the one you use.",
        &[[-0.12, 0.0, 0.14, 1.0], [0.02, 0.0, 0.46, 1.0], [0.48, 0.0, 0.46, 1.0], [0.94, 0.0, 0.2, 1.0]],
    ),
];

/// The keys that windows which arrange themselves have.
const TILING_KEYS: [(&str, &str); 11] = [
    ("All windows from above", "Win W"),
    ("Go to another window", "Win + arrows"),
    ("Move the window", "Win Shift + arrows"),
    ("Workspace above or below", "Win PgUp / PgDn"),
    ("Take the window there", "Win Shift PgUp / PgDn"),
    ("Another width", "Win Z"),
    ("Another height", "Win Shift Z"),
    ("Full width", "Win F"),
    ("Maximize", "Win Shift F"),
    ("Let it float, or not any more", "Win Y"),
    ("Show windows above one another as tabs", "Win T"),
];

/// The first choice of the page, also in What's new. True when windows arrange themselves.
pub fn tiling(app: &App, b: &mut B, c: &mut Col) -> bool {
    let s = crate::settings::Setting::get("tiling").unwrap();
    crate::ui::anchor(app, s.id, c.view, c.y);
    crate::panel::controls::section(b, c, s.label);
    let now = app.get(DocId::Config, "/tiling/style").and_then(Value::as_str).unwrap_or("off");
    let tiles: Vec<_> = STYLES
        .iter()
        .map(|(id, name, ..)| {
            let value = if *id == "off" { Value::Null } else { Value::from(*id) };
            (*name, now == *id, Action::Set(Edit::new(DocId::Config, "/tiling/style", s.label), value))
        })
        .collect();
    crate::panel::choosers::tiles(app, b, c, key("panel-tiling"), 3, &tiles, &[], |b, i, picture| {
        let inside = picture.inflate(-b.px(8.0));
        let (gap, ink, ground) = (b.px(2.0), b.p.ink3, b.p.well);
        for [x, y, w, h] in STYLES[i].3 {
            let place = Rect::new(
                inside.left + inside.width() * x,
                inside.top + inside.height() * y,
                inside.width() * w,
                inside.height() * h,
            );
            let window = place.inflate(-gap);
            // One that lies over another covers it.
            b.fill(place, b.px(6.0), ground);
            b.fill(window, b.px(4.0), ink.with_alpha(0.3));
        }
    });
    let (.., what, _) = STYLES.iter().find(|s| s.0 == now).unwrap_or(&STYLES[0]);
    notice(b, c, if what.is_empty() { s.hint } else { what });
    now != "off"
}

/// What goes with windows that arrange themselves.
fn tiling_details(app: &App, b: &mut B, c: &mut Col) {
    group(b, c, "", |b, c| rows(app, b, c, &["arrange_gap", "arrange_drag"]));
    let float: Vec<String> = app
        .get(DocId::Config, "/tiling/float")
        .and_then(|float| serde_json::from_value(float.clone()).ok())
        .unwrap_or_default();
    if !float.is_empty() {
        group(b, c, "Left where they are", |b, c| {
            for exe in &float {
                let rest: Vec<&String> = float.iter().filter(|e| *e != exe).collect();
                let value = if rest.is_empty() { Value::Null } else { serde_json::json!(rest) };
                let edit = Edit::new(DocId::Config, "/tiling/float", "Arrange its windows");
                action_row(b, c, exe.trim_end_matches(".exe"), "", "Arrange", true, Action::Set(edit, value));
            }
        });
    }
    notice(b, c, "To leave a program where it is, right-click it in the dock.");
    if app.get(DocId::Config, "/tiling/keybindings").is_none() {
        group(b, c, "Keys", |b, c| shortcuts(b, c, &TILING_KEYS));
    }
}

pub fn arrange(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Moving windows", "");
    if tiling(app, b, c) {
        // The arrows and the zones are for windows that the person places.
        return tiling_details(app, b, c);
    }
    group(b, c, "With the Windows key", |b, c| rows(app, b, c, &["arrange_drag", "arrange_keys"]));
    group(b, c, "", |b, c| rows(app, b, c, &["arrange_gap"]));
    let s = crate::settings::Setting::get("arrange_zones").unwrap();
    crate::ui::anchor(app, s.id, c.view, c.y);
    crate::panel::controls::section(b, c, s.label);
    let now: Vec<[f32; 4]> = app
        .get(DocId::Config, "/arrange/zones")
        .and_then(|zones| serde_json::from_value(zones.clone()).ok())
        .unwrap_or_default();
    let same = |zones: &[[f32; 4]]| {
        zones.len() == now.len() && zones.iter().flatten().zip(now.iter().flatten()).all(|(a, b)| (a - b).abs() < 0.001)
    };
    let own = !ZONES.iter().any(|(_, zones)| same(zones));
    let mut choices: Vec<(&str, &[[f32; 4]])> = ZONES.to_vec();
    if own {
        choices.push(("Your own", &now));
    }
    let tiles: Vec<_> = choices
        .iter()
        .map(|(name, zones)| {
            let value = if zones.is_empty() { Value::Null } else { serde_json::json!(zones) };
            (*name, same(zones), Action::Set(Edit::new(DocId::Config, "/arrange/zones", s.label), value))
        })
        .collect();
    crate::panel::choosers::tiles(app, b, c, key("panel-zones"), 4, &tiles, &[], |b, i, picture| {
        let gap = b.px(2.0);
        let inside = picture.inflate(-b.px(8.0));
        // The card says which one is chosen; here only the parts of the screen.
        let fill = b.p.ink3.with_alpha(0.3);
        let whole = [[0.0, 0.0, 1.0, 1.0]];
        let zones: &[[f32; 4]] = if choices[i].1.is_empty() { &whole } else { choices[i].1 };
        for [x, y, w, h] in zones {
            let zone = Rect::new(
                inside.left + inside.width() * x,
                inside.top + inside.height() * y,
                inside.width() * w,
                inside.height() * h,
            );
            b.fill(zone.inflate(-gap), b.px(4.0), fill);
        }
    });
    notice(b, c, s.hint);
}

pub fn files(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Files & search", "");
    group(b, c, "Glaze Files and launcher", |b, c| {
        rows(app, b, c, &["experimental_files_default", "experimental_file_index"]);
    });
    group(b, c, "File Explorer", |b, c| {
        rows(app, b, c, &["extensions", "hidden", "separate_process"]);
    });
}

/// What Glaze's apps take the place of: shortcuts, folders and files.
const REPLACED: [(&str, &[&str]); 2] = [
    (
        "Shortcuts",
        &["experimental_files_default", "replace_file_dialogs", "replace_settings", "replace_tasks", "replace_search", "replace_switcher", "replace_volume", "capture_shortcuts", "replace_calculator"],
    ),
    ("Files and links", &["replace_notes", "replace_photos", "replace_media", "replace_clock"]),
];

fn replaced() -> impl Iterator<Item = &'static crate::settings::Setting> {
    REPLACED.iter().flat_map(|(_, ids)| *ids).map(|id| crate::settings::Setting::get(id).unwrap())
}

/// What a new installation puts in place of Windows' own. The open and save windows are apart:
/// they appear inside other programs, so they wait to be asked for.
fn replaced_by_default() -> impl Iterator<Item = &'static crate::settings::Setting> {
    replaced().filter(|s| s.id != "replace_file_dialogs")
}

pub fn replaces_all(app: &App) -> bool {
    replaced_by_default().all(|s| app.get(s.doc, s.path).and_then(Value::as_bool) == Some(true))
}

/// A new installation starts with Glaze's apps in place of Windows' own; the first run shows the
/// switch. One that is set up already keeps what it has.
pub fn replace_from_the_start(app: &mut App) {
    if app.get(DocId::Studio, "/first_run_done").is_some() || app.get(DocId::Studio, "/onboarding_revision").is_some() {
        return;
    }
    replace_with(app, replaced_by_default(), true);
}

pub fn replace_all(app: &mut App, on: bool) {
    replace_with(app, replaced(), on);
}

fn replace_with(app: &mut App, settings: impl Iterator<Item = &'static crate::settings::Setting>, on: bool) {
    let ops = settings
        .map(|s| crate::docs::Op { doc: s.doc, path: s.path.into(), value: on.then_some(Value::Bool(true)) })
        .collect();
    app.apply("In place of Windows", ops);
}

/// The one switch for all of it, here and in the first run.
pub fn replace_switch(app: &App, b: &mut B, c: &mut Col, caption: &str) {
    let s = crate::settings::Setting::get("replace_all").unwrap();
    let on = replaces_all(app);
    crate::ui::anchor(app, s.id, c.view, c.y);
    toggle(b, c, s.label, caption, on, Action::Panel(Command::ReplaceAll(!on)));
}

pub fn replace(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "In place of Windows", "");
    group(b, c, "", |b, c| replace_switch(app, b, c, "Glaze's apps open where Windows would open its own"));
    let [(shortcuts, keys), (files, kinds)] = REPLACED;
    group(b, c, shortcuts, |b, c| {
        for &id in keys {
            let s = crate::settings::Setting::get(id).unwrap();
            // On their own pages these two say what they do; among the others their names are enough.
            let (label, caption) = match id {
                "experimental_files_default" => ("Folders", "In Files, with Win+E"),
                "capture_shortcuts" => ("Screenshots", s.hint),
                _ => (s.label, s.hint),
            };
            setting(app, b, c, id, label, caption);
        }
    });
    group(b, c, files, |b, c| {
        for (&id, app_name) in kinds.iter().zip(["Notes", "Photos", "Media", "Clock"]) {
            rows(app, b, c, &[id]);
            let s = crate::settings::Setting::get(id).unwrap();
            if app.get(s.doc, s.path).and_then(Value::as_bool) == Some(true) {
                // Glaze opens these itself. Windows opens its list at our app; only the person
                // can change what other programs open them with.
                let choose = Action::Open(format!("ms-settings:defaultapps?registeredAppUser=Glaze%20{app_name}").into());
                action_row(b, c, &format!("Use {app_name} from other programs too"), "Windows lets only you choose that", "Choose…", true, choose);
            }
        }
    });
    group(b, c, "Running along", windows_apps_row);
    group(b, c, "Experimental", |b, c| rows(app, b, c, &["without_explorer"]));
    notice(b, c, "Turning one off gives it back to Windows. The Windows key is under Bars, Start menu.");
}

/// The way to Glaze's own Settings, where Windows' apps show their cost and can be turned off.
fn windows_apps_row(b: &mut B, c: &mut Col) {
    action_row(b, c, "Windows\u{2019} own apps", "What each one takes, and a switch to turn it off", "Look", true,
        Action::Open("glaze-settings:windows-apps".into()));
}

fn today(app: &App) -> String {
    let time: glaze_config::TimeConfig = app.get(DocId::Config, "/time")
        .and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    // SAFETY: reads the system's local date and time into a returned value.
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let elapsed = u64::from(now.wSecond) * 1000 + u64::from(now.wMilliseconds);
    let next = std::time::Instant::now() + std::time::Duration::from_millis(60_000 - elapsed);
    app.panel.as_ref().unwrap().next_minute.set(Some(next));
    today_text(&time, &now)
}

/// The time and the date in words ("07:42  ·  Tuesday 22 December 2026"), with the Hijri date on
/// the side the setting asks for.
fn today_text(time: &glaze_config::TimeConfig, now: &windows::Win32::Foundation::SYSTEMTIME) -> String {
    use glaze_bars::clock::{format, hijri_text, time_text};
    let clock = time_text(time, now.wHour.into(), now.wMinute.into(), None);
    let words = glaze_bars::config::ClockConfig { seconds: false, format: Some("dddd d MMMM yyyy".into()) };
    let gregorian = format(&words, now);
    let date = match hijri_text(time, now.wYear.into(), now.wMonth.into(), now.wDay.into()) {
        Some(hijri) if time.hijri == glaze_config::time::Hijri::Primary => format!("{hijri}  ·  {gregorian}"),
        Some(hijri) => format!("{gregorian}  ·  {hijri}"),
        None => gregorian,
    };
    format!("{clock}  ·  {date}")
}

#[test]
fn today_is_written_in_words_with_the_hijri_date_on_its_side() {
    use glaze_config::time::{Hijri, Hours};
    let now = windows::Win32::Foundation::SYSTEMTIME {
        wYear: 2026, wMonth: 12, wDayOfWeek: 2, wDay: 22, wHour: 7, wMinute: 42, ..Default::default()
    };
    let text = |hijri| today_text(&glaze_config::TimeConfig { hours: Hours::TwentyFour, hijri, ..Default::default() }, &now);
    let gregorian = text(Hijri::Off);
    assert!(gregorian.starts_with("07:42") && gregorian.ends_with("2026") && !gregorian.contains('-'), "{gregorian}");
    assert!(text(Hijri::Beside).starts_with(&gregorian));
    assert!(text(Hijri::Primary).ends_with(gregorian.trim_start_matches("07:42")));
}

pub fn time(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Time & calendar", "");
    group(b, c, "Today", |b, c| {
        let style = crate::panel::controls::font(b, 16.0, 500);
        let start = c.y;
        c.y += b.paragraph(c.x, c.y, c.w, &today(app), &style, height(b, 30.0), b.p.ink1);
        if b.clip_rect().is_some_and(|clip| start >= clip.bottom || c.y <= clip.top) {
            app.panel.as_ref().unwrap().next_minute.set(None);
        }
    });
    group(b, c, "Clock and calendar", |b, c| {
        rows(app, b, c, &["hours", "calendar_first_day", "week_numbers"]);
        if app.get(DocId::Config, "/time/first_day").is_none_or(|v| v == "auto")
            && let Some(day) = app.get(DocId::Bars, "/calendar/firstDay").and_then(Value::as_str)
        {
            notice(b, c, &format!("Automatic uses the previous calendar setting ({day})."));
        }
    });
    group(b, c, "Islamic calendar", |b, c| {
        rows(app, b, c, &["hijri"]);
        if app.get(DocId::Config, "/time/hijri").is_some_and(|v| v != "off") {
            rows(app, b, c, &["hijri_method", "hijri_offset"]);
        }
    });
}

pub fn capture(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Capture", "");
    group(b, c, "Screenshots", |b, c| {
        rows(app, b, c, &["capture_shortcuts", "capture_cursor", "capture_markup", "capture_copy", "capture_save", "capture_shelf", "capture_reader"]);
        crate::ui::anchor(app, "capture_folder", c.view, c.y);
        let s = crate::settings::Setting::get("capture_folder").unwrap();
        let folder = app.get(s.doc, s.path).and_then(Value::as_str);
        let own = folder.map(|_| Edit::new(s.doc, s.path, "Reset screenshot folder"));
        let kind = crate::settings::Kind::Switch { default: false };
        crate::panel::controls::with_reset(b, c, s.label, kind, own, |b, c| {
            action_row(b, c, s.label, folder.unwrap_or(r"Pictures\Screenshots"), "Change…", true, Action::Panel(Command::CaptureFolder));
        });
    });
    group(b, c, "Screen recordings", |b, c| {
        rows(app, b, c, &["record_sound", "record_mic", "record_pointer", "record_gif"]);
    });
    group(b, c, "Dictation", |b, c| {
        let chosen: DictationConfig = app
            .get(DocId::Config, "/dictation")
            .and_then(|value| serde_json::from_value(value.clone()).ok())
            .unwrap_or_default();
        let taken = if app.fixture { 0 } else { dictation::size() };
        rows(app, b, c, &["dictation_shortcut"]);
        if chosen.shortcut || taken > 0 {
            rows(app, b, c, &["dictation_language", "dictation_model"]);
            if chosen.language.is_some() && chosen.spoken().is_none() {
                notice(b, c, "This language needs “99 languages”.");
            }
            rows(app, b, c, &["dictation_pause", "dictation_tidy"]);
            let words = crate::settings::Setting::get("dictation_words").unwrap();
            crate::ui::anchor(app, words.id, c.view, c.y);
            if let crate::settings::Kind::Text { placeholder } = words.kind {
                super::snippets::text_area(app, b, c, FieldId::Text(words.doc, words.path.into()), words.label, placeholder, &chosen.words);
            }
        }
        crate::ui::anchor(app, "dictation_files", c.view, c.y);
        let label = crate::settings::Setting::get("dictation_files").unwrap().label;
        let size = glaze_theme::media::size_label;
        let missing = if app.fixture { SpeechModel::Quick.bytes() + dictation::ENGINE_BYTES } else { chosen.model().missing() };
        if missing > 0 {
            let hint = format!("{}, once. What you say never leaves this PC", size(missing));
            action_row(b, c, label, &hint, "Download…", true, Action::Panel(Command::Dictation(true)));
        }
        if taken > 0 {
            let label = if missing > 0 { "Other speech files" } else { label };
            action_row(b, c, label, &format!("{} on this PC", size(taken)), "Remove", true, Action::Panel(Command::Dictation(false)));
        }
    });
}

/// Gets the speech files, in dictation's own small window, or removes them.
pub fn dictation(app: &mut App, get: bool) {
    if app.fixture { return; }
    if get {
        let started = crate::system::find_exe("glaze-capture.exe").map(|exe| std::process::Command::new(exe).arg("--dictate").spawn());
        if !matches!(started, Some(Ok(_))) {
            app.alert("Dictation needs Glaze Capture, which isn’t installed");
        }
        return;
    }
    match dictation::folder().and_then(|dir| Ok(std::fs::remove_dir_all(dir)?)) {
        Ok(()) => app.toast("Speech files removed", None),
        Err(_) => app.alert("The speech files are in use. Try again in a moment"),
    }
}

pub fn privacy(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Privacy", "");
    group(b, c, "Reports", |b, c| {
        if !glaze_telemetry::available() {
            notice(b, c, "Not available in this build");
            for id in ["usage", "errors"] {
                let s = crate::settings::Setting::get(id).unwrap();
                crate::ui::anchor(app, id, c.view, c.y);
                crate::panel::controls::switch_row(b, c, s.label, s.hint, false, None);
            }
            return;
        }
        rows(app, b, c, &["usage", "errors"]);
    });
    if !glaze_telemetry::available() { return; }
    group(b, c, "Your data", |b, c| {
        let reports = app.panel.as_ref().unwrap().reports.as_ref();
        crate::ui::anchor(app, "reports", c.view, c.y);
        action_row(b, c, "What was sent", "The recent and waiting reports, word for word", if reports.is_some() { "Hide" } else { "Show" },
            true, Action::Panel(Command::Reports));
        crate::ui::anchor(app, "forget", c.view, c.y);
        action_row(b, c, "Delete my data", "This PC's reports and install ID. Sent reports can't be recalled", "Delete…",
            true, Action::Panel(Command::Forget));
        if let Some(reports) = reports {
            if reports.is_empty() { notice(b, c, "No recent or queued reports."); }
            for line in reports {
                notice(b, c, line);
            }
        }
    });
}

pub fn forget(app: &mut App) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDOK, MB_DEFBUTTON2, MB_ICONWARNING, MB_OKCANCEL, MessageBoxW,
    };
    use windows::core::w;
    if app.fixture || !glaze_telemetry::available() { return; }
    // SAFETY: modal, owned by Studio. Escape and the default button both cancel.
    let choice = unsafe {
        MessageBoxW(app.window,
            w!("Delete the local history, queued reports and install ID? Sharing preferences will stay the same."),
            w!("Delete my data"), MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2)
    };
    if choice != IDOK { return; }
    match glaze_telemetry::forget() {
        Ok(()) => {
            app.panel.as_mut().unwrap().reports = None;
            app.toast("Local reports and install ID deleted", None);
        }
        Err(e) => app.alert(format!("Couldn't delete reports: {e}")),
    }
}

pub fn keyboard(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Shortcuts", "");
    let sections = [
        (
            "Anywhere",
            &[
                ("Restore Windows desktop", "Ctrl Alt Shift Backspace"),
                ("Arrange widgets", "Ctrl Alt Shift W"),
                ("Widgets above windows", "Ctrl Alt Shift O"),
                ("Transparency Board (direct toggle)", "Ctrl Alt Shift B"),
                ("Transparency Board (Windows Capture extension)", "Win Shift S / Print Screen"),
            ][..],
        ),
        (
            "Transparency Board",
            &[
                ("Select & resize / Pen / Highlight", "V / P / H"),
                ("Line / Arrow / Box / Ellipse / Diamond", "L / A / R / O / D"),
                ("Text / Numbered step / Eraser", "T / N / E"),
                ("Toggle shape fill / Convert shape / Backdrop", "F / C / G"),
                ("Undo / Redo", "Ctrl Z / Ctrl Y"),
                ("Pin (click through to apps)", "Tab"),
                ("Share PNG / Copy screen + board", "Ctrl S / Ctrl C"),
                ("Switch board / New board / Next display", "1–9 / Ctrl N / M"),
                ("Remove selected / Close board", "Delete / Esc"),
            ][..],
        ),
        (
            "In Studio",
            &[
                ("Home", "Ctrl 0 / Ctrl Home"),
                ("Peek (hold)", "Ctrl D"),
                ("Search everything", "Ctrl K"),
                ("Search this page", "Ctrl F"),
                ("Wallpapers", "Ctrl 1"),
                ("Look", "Ctrl 2"),
                ("Bars", "Ctrl 3"),
                ("Widgets", "Ctrl 4"),
                ("Right-click menu", "Ctrl 5"),
                ("Windows", "Ctrl 6"),
                ("Connections", "Ctrl 7"),
                ("Themes", "Ctrl 8"),
                ("Settings", "Ctrl ,"),
                ("History", "Ctrl H"),
                ("Undo", "Ctrl Z"),
                ("Redo", "Ctrl Y / Ctrl Shift Z"),
                ("Duplicate widget", "Ctrl Shift D"),
                ("Close Studio", "Ctrl W"),
                ("Next / previous control", "Tab / Shift Tab"),
                ("Next / previous region", "F6 / Shift F6"),
                ("Open or apply", "Enter / Space"),
                ("Back / leave typing", "Esc"),
                ("Change slider", "← / →"),
                ("Slider minimum / maximum", "Home / End"),
            ][..],
        ),
        (
            "Selected widget",
            &[
                ("Move one cell", "Arrow keys"),
                ("Resize one cell", "Shift + arrows"),
                ("Remove widget", "Delete"),
            ][..],
        ),
        ("Lists", &[("Move selected row", "Alt ↑ / Alt ↓")][..]),
    ];
    for (heading, shortcuts) in sections {
        group(b, c, heading, |b, c| self::shortcuts(b, c, shortcuts));
    }
}

/// What keys do: the label and the keys of each.
fn shortcuts(b: &mut B, c: &mut Col, list: &[(&str, &str)]) {
    for (label, keys) in list {
        let style = crate::panel::controls::font(b, 10.5, 500);
        let key_w = b.measure(keys, &style).0;
        let title = crate::panel::controls::font(b, 12.0, 400);
        let room = c.w - key_w - b.px(12.0);
        if room < b.px(96.0) {
            c.y += b.paragraph(c.x, c.y, c.w, label, &title, height(b, 18.0), b.p.ink1);
            c.y += b.paragraph(c.x, c.y, c.w, keys, &style, height(b, 18.0), b.p.ink3) + b.px(8.0);
            continue;
        }
        let line = height(b, 18.0);
        let label_h = b.text.lines(label, &title, room, usize::MAX).len() as f32 * line;
        let h = height(b, 36.0).max(label_h + b.px(6.0));
        b.paragraph(c.x, c.y + (h - label_h) / 2.0, room, label, &title, line, b.p.ink1);
        text(b, Rect::new(c.right() - key_w, c.y, key_w, h), keys, 10.5, 500, b.p.ink3, Align::End);
        c.y += h;
    }
}

pub fn troubleshoot(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Troubleshoot", "");
    let on = app.system.running();
    group(b, c, "Glaze", |b, c| {
        action_row(b, c, if on { "Glaze is running" } else { "Glaze is off" },
            if on { "Changes show at once" } else { "Changes show when it starts" },
            if on { "Stop Glaze" } else { "Start Glaze" }, true,
            if on { Action::StopGlaze } else { Action::StartGlaze });
        for ((id, _), part) in crate::system::PARTS.iter().zip(app.system.parts) {
            let (label, restart) = match *id {
                "core" => ("Core", "Restart core"),
                "engine" => ("Wallpaper engine", "Restart engine"),
                _ => ("Bars and widgets", "Restart shell"),
            };
            let detail = if part.running {
                format!("Running · {:.0} MB · {:.1}% CPU", part.memory, part.cpu)
            } else {
                "Stopped".into()
            };
            action_row(b, c, label, &detail, restart, true, Action::Restart(id));
        }
        if let Some(memory) = crate::panel::measure::memory(app.fixture) {
            c.y += b.px(6.0);
            notice(b, c, &format!("Studio itself uses {:.0} MB, and nothing once you close it.", memory.working_mb));
        }
    });
    group(b, c, "Recovery", |b, c| {
        let running = matches!(app.system.restore, crate::system::Restore::Running);
        action_row(b, c, "Put the Windows desktop back", "Or press Ctrl Alt Shift Backspace, from anywhere",
            if running { "Restoring…" } else { "Restore" }, !running, Action::RestoreDesktop);
        if let crate::system::Restore::Finished(result) = &app.system.restore {
            c.y += b.px(6.0);
            match result {
                Ok(result) => {
                    notice(b, c, result.summary());
                    if !result.report.restored.is_empty() {
                        notice(b, c, &format!("Restored: {}.", result.report.restored.join(", ")));
                    }
                    for failure in &result.report.failed {
                        notice(b, c, &format!("{}: {}", failure.step, failure.error));
                    }
                }
                Err(error) => notice(b, c, &format!("Couldn't restore the Windows desktop: {error}")),
            }
        }
        let options = RESET_PARTS
            .iter()
            .enumerate()
            .filter(|(_, (_, doc, _))| {
                !matches!(
                    app.docs.doc(*doc).issue,
                    Some(crate::docs::ReadIssue::Newer | crate::docs::ReadIssue::Unavailable)
                )
            })
            .map(|(index, (name, _, _))| (serde_json::json!(index), (*name).to_owned()))
            .collect();
        action_row(b, c, "Start one part over", "Back to how it came. A backup is kept", "Choose…", true, Action::Choose(Choices {
            edit: Edit::new(DocId::Studio, "/panel/start-over", "Start over"),
            options,
            current: None,
        }));
    });
    group(b, c, "Getting help", |b, c| {
        action_row(b, c, "Diagnostics", "Versions, parts and settings, to paste into a report", "Copy", true, Action::CopyDiagnostics);
        action_row(b, c, "Logs", "", "Open logs", true, Action::OpenLogs);
        let how = app.system.autostart.as_ref().and_then(|a| a.method.as_deref()).unwrap_or("Not configured");
        c.y += b.px(6.0);
        notice(b, c, &format!("How it starts: {how}"));
        if let Some(path) = app.system.core_path.as_ref().and_then(|p| p.parent()) {
            notice(b, c, &format!("Installed at: {}", path.display()));
        }
    });
}

const ABOUT_LICENSE_TEXT: &str = "MIT licensed.";

pub fn about(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "About", "");
    group(b, c, "Glaze", |b, c| {
        c.y += b.px(6.0);
        notice(b, c, &format!("Version {}", env!("CARGO_PKG_VERSION")));
        notice(b, c, &format!("{ABOUT_LICENSE_TEXT} A native desktop, built with Rust and Direct2D."));
        notice(b, c, "Studio keeps your desktop settings on this PC. Connections describe their own data use.");
    });
    group(b, c, "Updates", |b, c| {
        let updater = app.fixture || crate::system::find_exe("GlazeUpdate.exe").is_some();
        let caption = if updater { "Glaze looks by itself once an hour" } else { "This copy was not installed by Setup" };
        action_row(b, c, "Check for updates", caption, "Check", updater, Action::Panel(Command::CheckUpdates));
        action_row(b, c, "What's new", "The latest additions, each with its switch", "Show", true, Action::Panel(Command::Introduce(crate::panel::whats_new::OPENING)));
        action_row(b, c, "Setup", "Go through the first steps again", "Start", true, Action::Panel(Command::Introduce(crate::panel::first_run::WELCOME)));
    });
    group(b, c, "Data sources", |b, c| {
        row(b, c, None, "Weather data by Open-Meteo.com", "", "CC BY 4.0", None,
            Action::Open("https://open-meteo.com/".into()));
        row(b, c, None, "CC BY 4.0 license", "", "Open-Meteo weather data", None,
            Action::Open("https://creativecommons.org/licenses/by/4.0/".into()));
        row(b, c, None, "Crypto prices by CoinGecko", "", "coingecko.com", None,
            Action::Open("https://www.coingecko.com/".into()));
    });
    group(b, c, "Wallpaper credits", |b, c| {
        for (i, wallpaper) in app.library.items.iter().enumerate() {
            let Some(credit) = &wallpaper.credit else { continue };
            let detail = [credit.author.as_deref(), credit.license.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            row(b, c, Some(glyph::WALLPAPERS), &wallpaper.name, "", &detail, None, Action::Panel(Command::Wallpaper(i)));
        }
    });
}

fn menu_name(entry: &Entry) -> String {
    match entry {
        Entry::Custom(custom) => custom.label.clone(),
        Entry::Builtin(builtin) => match builtin {
            Builtin::Separator => "Separator",
            Builtin::View => "View",
            Builtin::Sort => "Sort by",
            Builtin::Refresh => "Refresh",
            Builtin::New => "New",
            Builtin::Paste => "Paste",
            Builtin::Wallpaper => "Change wallpaper",
            Builtin::Widgets => "Edit widgets",
            Builtin::AddWidget => "Add widget",
            Builtin::Studio => "Glaze Studio",
            Builtin::Display => "Display settings",
            Builtin::Personalize => "Personalize",
            Builtin::Terminal => "Open in Terminal",
            Builtin::More => "Show more options",
        }
        .into(),
    }
}

pub fn add_menu_item(app: &mut App) {
    let label = app
        .text(&FieldId::Text(DocId::Studio, "/menu_label".into()))
        .trim()
        .to_owned();
    let command = app
        .text(&FieldId::Text(DocId::Studio, "/menu_command".into()))
        .trim()
        .to_owned();
    if label.is_empty() || command.is_empty() {
        app.alert("Give your item a name and a program");
        return;
    }
    let args = match crate::library::split_args(app.text(&FieldId::Text(
        DocId::Studio,
        "/panel/draft/menu_args".into(),
    ))) {
        Ok(args) => args,
        Err(error) => {
            app.alert(error.to_string());
            return;
        }
    };
    let mut items: Vec<Entry> = app
        .get(DocId::Config, "/desktop_menu/items")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(default_items);
    items.push(Entry::Custom(glaze_config::desktop_menu::Custom {
        label,
        command,
        args,
    }));
    app.set(
        &Edit::new(DocId::Config, "/desktop_menu/items", "Add menu item"),
        serde_json::to_value(items).unwrap(),
    );
    if !matches!(app.docs.saved, crate::docs::Saved::Failed(_)) {
        for path in ["/menu_label", "/menu_command", "/panel/draft/menu_args"] {
            app.texts.remove(&FieldId::Text(DocId::Studio, path.into()));
        }
    }
}

pub fn desktop_menu(app: &App, b: &mut B, outer: &mut Col) {
    let c = &mut *outer;
    page_title(app, b, c, "Right-click menu", "On the bare desktop");
    group(b, c, "", |b, c| {
        setting(app, b, c, "desktop_menu", "Use Glaze's menu", "")
    });
    let items: Vec<Entry> = app
        .get(DocId::Config, "/desktop_menu/items")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(default_items);
    crate::ui::anchor(app, "desktop_menu_items", c.view, c.y);
    // "Add": the built-in items that aren't in the menu, your own program, or a reset.
    let mut add = Vec::new();
    let mut shown = Vec::new();
    for item in default_items() {
        if shown.contains(&item) || items.contains(&item) && item != Entry::Builtin(Builtin::Separator) {
            continue;
        }
        shown.push(item.clone());
        if let Entry::Builtin(builtin) = &item
            && let Some(id) = serde_json::to_value(builtin).ok().and_then(|v| v.as_str().map(str::to_owned))
        {
            add.push(crate::actions::MenuItem::new(menu_name(&item), Action::MenuAdd(id)));
        }
    }
    add.extend([
        crate::actions::MenuItem::Separator,
        crate::actions::MenuItem::new("Your own program…", Action::More(key("panel-menu-add"))),
        crate::actions::MenuItem::new("Reset to the default menu", Action::MenuReset),
    ]);
    // The preview beside the items when there's room, so the list starts in view.
    let side = c.w >= b.px(720.0);
    let preview_w = if side { (c.w * 0.42).min(b.px(380.0)) } else { c.w };
    let top = c.y;
    let mut preview = Col { w: preview_w, ..*c };
    menu_preview(app, b, &mut preview, &items);
    let mut list = if side { Col { x: c.x + preview_w + b.px(24.0), w: c.w - preview_w - b.px(24.0), y: top, ..*c } } else { Col { y: preview.y, ..*c } };
    let c = &mut list;
    super::group_action(
        b,
        c,
        "Items",
        "Add",
        Action::Menu(add),
        |b, c| {
            if app.is_open(key("panel-menu-add")) {
                field(
                    app,
                    b,
                    c,
                    FieldId::Text(DocId::Studio, "/menu_label".into()),
                    "Your own item's name",
                    "Notes",
                    "",
                );
                field(
                    app,
                    b,
                    c,
                    FieldId::Text(DocId::Studio, "/menu_command".into()),
                    "Program",
                    "notepad.exe",
                    "",
                );
                field(
                    app,
                    b,
                    c,
                    FieldId::Text(DocId::Studio, "/panel/draft/menu_args".into()),
                    "Arguments",
                    "\"D:\\My notes.txt\"",
                    "",
                );
                action_button(b, c, "Add your item", Action::Panel(Command::AddMenuItem));
            }

            for (i, item) in items.iter().enumerate() {
                crate::panel::lists::row(
                    app,
                    b,
                    c,
                    &crate::panel::SortList::Menu,
                    i,
                    &menu_name(item),
                    *item == Entry::Builtin(Builtin::Separator),
                    None,
                    None,
                );
                if let Entry::Custom(custom) = item
                    && app.is_open(key(("panel-menu-item", i)))
                {
                    field(
                        app,
                        b,
                        c,
                        FieldId::Text(
                            DocId::Config,
                            format!("/desktop_menu/items/{i}/label").into(),
                        ),
                        "Name",
                        "Menu item",
                        &custom.label,
                    );
                    field(
                        app,
                        b,
                        c,
                        FieldId::Text(
                            DocId::Config,
                            format!("/desktop_menu/items/{i}/command").into(),
                        ),
                        "Program",
                        "notepad.exe",
                        &custom.command,
                    );
                    let args = custom
                        .args
                        .iter()
                        .map(|arg| {
                            if arg.contains(' ') {
                                format!("\"{arg}\"")
                            } else {
                                arg.clone()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    field(
                        app,
                        b,
                        c,
                        FieldId::Text(DocId::Studio, format!("/panel/menu_args/{i}").into()),
                        "Arguments",
                        "\"D:\\My notes.txt\"",
                        &args,
                    );
                }
            }
        },
    );
    group(b, c, "Explorer", |b, c| {
        setting(app, b, c, "classic_menu", "Full Windows menus", "")
    });
    let bottom = c.y.max(preview.y);
    outer.y = bottom;
}

/// The shell's actual menu drawing, reduced over the active wallpaper.
fn menu_preview(app: &App, b: &mut B, c: &mut Col, items: &[Entry]) {
    let config = glaze_config::DesktopMenu {
        enabled: true,
        items: items.to_vec(),
    };
    let items = glaze_shell::preview::menu::build(
        &config,
        glaze_shell::preview::menu::ViewState {
            icons_visible: true,
            ..Default::default()
        },
    );
    let mut tokens = glaze_shell::preview::menu::tokens(
        &crate::app::theme_name(&app.docs).unwrap_or_default(),
        b.text,
    );
    tokens.shadow = false;
    let layout = glaze_ui::menu::layout(&items, &tokens, b.s, b.text);
    let r = Rect::new(c.x, c.y + b.px(12.0), c.w, layout.height + b.px(16.0));
    crate::panel::specimens::backdrop(app, b, r);
    let list = glaze_ui::menu::view(&items, &layout, None, &tokens);
    b.list.ops.push(glaze_ui::Op::Clip { rect: r });
    b.list.ops.extend(crate::stage::offset(
        &list.ops,
        (r.left + (r.width() - layout.width) / 2.0).round(),
        (r.top + b.px(8.0)).round(),
    ));
    b.list.ops.push(glaze_ui::Op::Unclip);
    c.y = r.bottom + b.px(4.0);
}
