//! What a bar's modules show and do: the module page's own options and the list to add from, both
//! from the catalog the shell draws with (`glaze_bars::modules`).
use glaze_bars::modules::{self, About, Section};
use glaze_bars::{Module, config::BuiltinAction};
use serde_json::json;

use super::bars::{bar_value, click_label};
use super::*;
use crate::actions::Bar;

/// The built-in module, a gap or a custom module as people know it.
pub fn name(id: &str) -> &str {
    if id == "|" {
        return "Gap";
    }
    modules::by_id(id).map_or(id.strip_prefix("custom:").unwrap_or(id), |about| about.name)
}

/// [`name`], with a button of the user's own called by its text.
pub fn title(app: &App, id: &str) -> String {
    let text = id.starts_with("custom:").then(|| bar_value(app, &format!("/modules/{}/text", crate::docs::token(id))));
    let text = text.flatten().and_then(|v| v.as_str().map(str::to_owned));
    text.unwrap_or_else(|| name(id).to_owned())
}

/// The icon a button of the user's own picked by name.
pub fn glyph_of(app: &App, id: &str) -> glaze_ui::controls::Glyph {
    let own = id.starts_with("custom:").then(|| bar_value(app, &format!("/modules/{}/icon", crate::docs::token(id))));
    let named = |v: &Value| glaze_shell::bars::BUTTON_ICONS.iter().find(|(name, _)| v == name);
    own.flatten().as_ref().and_then(named).map_or_else(|| crate::panel::icons::module(id), |(_, icon)| (*icon).into())
}

fn edit(app: &App, path: &str, label: &str) -> Edit {
    Edit::new(DocId::Bars, bar_path(app, path), label.to_owned())
}

/// A select over `path`; `Null` is the module's design.
fn choice(app: &App, b: &mut B, c: &mut Col, path: &str, label: &str, options: Vec<(Value, String)>) {
    let value = bar_value(app, path).unwrap_or(Value::Null);
    select(b, c, label, value, edit(app, path, label), options);
}

fn options(list: &[(&str, &str)]) -> Vec<(Value, String)> {
    let value = |v: &str| if v.is_empty() { Value::Null } else { json!(v) };
    list.iter().map(|(v, l)| (value(v), (*l).to_owned())).collect()
}

fn words(app: &App, b: &mut B, c: &mut Col, path: &str, label: &str, placeholder: &str) {
    let value = bar_value(app, path);
    let id = FieldId::Text(DocId::Bars, bar_path(app, path).into());
    field(app, b, c, id, label, placeholder, value.as_ref().and_then(Value::as_str).unwrap_or(""));
}

/// `text` with `token` added at its end, or taken out where it has it.
fn toggled(text: &str, token: &str) -> String {
    if text.contains(token) {
        text.replace(token, " ").split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        format!("{} {token}", text.trim_end()).trim_start().to_owned()
    }
}

/// The text a module shows and a button for each value it can hold.
fn format(app: &App, b: &mut B, c: &mut Col, base: &str, about: &About) {
    let path = format!("{base}/format");
    let designed = if about.text.is_empty() { "As designed" } else { about.text };
    words(app, b, c, &path, "Text", designed);
    let own = bar_value(app, &path).and_then(|v| v.as_str().map(str::to_owned));
    let text = own.unwrap_or_else(|| about.text.to_owned());
    // One value that is there already leaves nothing to choose.
    if let [(field, _)] = about.fields && text.contains(&format!("{{{field}}}")) {
        return;
    }
    let chips = about
        .fields
        .iter()
        .map(|(field, says)| {
            let token = format!("{{{field}}}");
            let next = toggled(&text, &token);
            let next = if next.is_empty() || next == about.text { Value::Null } else { json!(next) };
            ((*says).to_owned(), text.contains(&token), Action::Set(edit(app, &path, "Module text"), next))
        })
        .collect();
    super::super::controls::chips(b, c, "module-fields", chips);
}

/// Drives to pick from, as letters.
fn drives(app: &App) -> Vec<char> {
    if app.fixture {
        return vec!['C', 'D'];
    }
    // SAFETY: a plain query.
    let mask = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char).collect()
}

/// What the module `id` shows: icon, text, graph, limits and when.
pub fn shows(app: &App, b: &mut B, c: &mut Col, id: &str) {
    let Some(about) = modules::by_id(id) else { return };
    let base = format!("/modules/{}", crate::docs::token(id));
    let worded = !about.fields.is_empty();
    let apps = about.module == Module::Windows;
    if about.module == Module::Live {
        return group(b, c, "Shows", |b, c| {
            let messages = options(&[
                ("", "All, or just codes where Windows shows them too"),
                ("all", "All"),
                ("codes", "Only sign-in codes"),
                ("off", "None"),
            ]);
            choice(app, b, c, &format!("{base}/messages"), "Notifications", messages);
        });
    }
    if !worded && !apps && about.quiet.is_empty() {
        return;
    }
    group(b, c, "Shows", |b, c| {
        if about.module == Module::Disk {
            let mut list = vec![(Value::Null, "The one Windows is on".to_owned())];
            list.extend(drives(app).into_iter().map(|d| (json!(d.to_string()), format!("{d}:"))));
            choice(app, b, c, &format!("{base}/drive"), "Drive", list);
        }
        if about.module == Module::Weather {
            words(app, b, c, &format!("{base}/place"), "Place", "Where this PC is");
            let units = options(&[("", "Your region's"), ("metric", "Celsius, km/h"), ("imperial", "Fahrenheit, mph")]);
            choice(app, b, c, &format!("{base}/units"), "Units", units);
        }
        if about.module == Module::Limits {
            let show = options(&[("", "Rings"), ("both", "Rings and numbers")]);
            choice(app, b, c, &format!("{base}/show"), "Each plan", show);
        } else if apps {
            let show = options(&[("", "Icons"), ("both", "Icons and titles"), ("text", "Titles")]);
            choice(app, b, c, &format!("{base}/show"), "Each app", show);
        } else if worded {
            let show = options(&[("", "As designed"), ("both", "Icon and text"), ("icon", "Icon only"), ("text", "Text only")]);
            choice(app, b, c, &format!("{base}/show"), "Icon and text", show);
            format(app, b, c, &base, about);
        }
        if about.level.is_some() {
            let mut graphs = vec![("", if about.module == Module::Limits { "A ring around each mark" } else { "None" })];
            if about.history {
                graphs.extend([("line", "The last minute, as a line"), ("bars", "The last minute, as bars")]);
            }
            graphs.extend([("ring", "A ring"), ("level", "A small meter")].into_iter().skip(usize::from(about.module == Module::Limits)));
            choice(app, b, c, &format!("{base}/graph"), "Graph", options(&graphs));
        }
        if worded || apps {
            let mut widths = options(&[("", "As designed")]);
            widths.extend([80, 120, 180, 260, 400].map(|w| (json!(w), format!("{w} px"))));
            choice(app, b, c, &format!("{base}/max"), "Longest text", widths);
        }
        if !about.quiet.is_empty() {
            let path = format!("{base}/quiet");
            let on = bar_value(app, &path) == Some(json!(true));
            let says = format!("Only shows up when {}", about.quiet);
            toggle(b, c, "Hide until needed", &says, on, Action::Toggle(edit(app, &path, "Hide until needed"), on));
        }
        if let Some(level) = about.level.filter(|l| !l.calm) {
            let side = if level.falling { "below" } else { "from" };
            for (key, label, fallback) in [("warn", "Orange", level.warn), ("alert", "Red", level.alert)] {
                let path = bar_path(app, &format!("{base}/{key}"));
                number(app, b, c, DocId::Bars, &path, &format!("{label} {side}"), (0.0, 100.0, 1.0), fallback);
            }
        }
        if worded {
            words(app, b, c, &format!("{base}/tooltip"), "When pointed at", "As designed");
        }
    });
}

/// A button of the user's own: its text and its icon.
pub fn button(app: &App, b: &mut B, c: &mut Col, id: &str) {
    let base = format!("/modules/{}", crate::docs::token(id));
    group(b, c, "Button", |b, c| {
        words(app, b, c, &format!("{base}/text"), "Text", "None, an icon alone");
        let path = format!("{base}/icon");
        let now = bar_value(app, &path);
        icons(b, c, now.as_ref().and_then(Value::as_str), edit(app, &path, "Button icon"));
    });
}

/// Every icon a button can have; the chosen one again takes it off.
fn icons(b: &mut B, c: &mut Col, now: Option<&str>, edit: Edit) {
    let (size, gap) = (b.px(36.0), b.px(4.0));
    let line = height(b, 22.0);
    text(b, Rect::new(c.x, c.y, c.w, line), "Icon", 13.0, 400, b.p.ink1, Align::Start);
    c.y += line + b.px(4.0);
    let columns = (((c.w + gap) / (size + gap)).floor() as usize).max(1);
    b.group(key(("module-icons", c.view)), |b| {
        for (i, (name, icon)) in glaze_shell::bars::BUTTON_ICONS.iter().enumerate() {
            let at = ((i % columns) as f32 * (size + gap), (i / columns) as f32 * (size + gap));
            let r = Rect::new(c.x + at.0, c.y + at.1, size, size);
            let (k, on) = (key(("module-icon", c.view, *name)), now == Some(*name));
            if on {
                b.fill(r, b.control_radius(r), b.p.selected);
            } else {
                b.wash(k, r, b.control_radius(r));
            }
            b.icon(r, *icon, 18.0, if on { b.p.ink1 } else { b.p.ink2 });
            let value = if on { Value::Null } else { json!(*name) };
            let action = Action::Set(edit.clone(), value);
            b.hit_checked(k, r, Role::RadioButton, *name, Some(on), action, Behavior::Click);
            b.focus_ring(k, r, b.control_radius(r));
        }
    });
    let rows = glaze_shell::bars::BUTTON_ICONS.len().div_ceil(columns);
    c.y += rows as f32 * (size + gap) + b.px(8.0);
}

const TRIGGERS: [(&str, &str); 6] = [
    ("left", "Click"),
    ("double", "Double click"),
    ("middle", "Middle click"),
    ("right", "Right click"),
    ("wheelUp", "Scroll up"),
    ("wheelDown", "Scroll down"),
];

/// Built-in actions, as people know them.
pub const ACTIONS: [(BuiltinAction, &str); 32] = [
    (BuiltinAction::Start, "Launcher"),
    (BuiltinAction::Search, "Windows Search"),
    (BuiltinAction::Home, "Today"),
    (BuiltinAction::Calendar, "Calendar"),
    (BuiltinAction::Notifications, "Notifications"),
    (BuiltinAction::QuickSettings, "Control Center"),
    (BuiltinAction::Mixer, "Volume mixer"),
    (BuiltinAction::Network, "Networks"),
    (BuiltinAction::TaskManager, "Task Manager"),
    (BuiltinAction::Explorer, "File Explorer"),
    (BuiltinAction::Settings, "Windows Settings"),
    (BuiltinAction::ShowDesktop, "Show the desktop"),
    (BuiltinAction::ThemeToggle, "Switch light and dark"),
    (BuiltinAction::MediaToggle, "Play or pause"),
    (BuiltinAction::MediaNext, "Next track"),
    (BuiltinAction::MediaPrevious, "Previous track"),
    (BuiltinAction::VolumeUp, "Volume up"),
    (BuiltinAction::VolumeDown, "Volume down"),
    (BuiltinAction::VolumeMute, "Mute the sound"),
    (BuiltinAction::AppVolumeUp, "App in front louder"),
    (BuiltinAction::AppVolumeDown, "App in front quieter"),
    (BuiltinAction::AppVolumeMute, "Mute the app in front"),
    (BuiltinAction::MicrophoneMute, "Mute the microphone"),
    (BuiltinAction::BrightnessUp, "Brighter"),
    (BuiltinAction::BrightnessDown, "Darker"),
    (BuiltinAction::WorkspaceNext, "Next desktop"),
    (BuiltinAction::WorkspacePrevious, "Previous desktop"),
    (BuiltinAction::Lock, "Lock"),
    (BuiltinAction::NativeStart, "Windows' Start menu"),
    (BuiltinAction::NativeNotifications, "Windows' notifications"),
    (BuiltinAction::NativeQuickSettings, "Windows' quick settings"),
    (BuiltinAction::None, "Nothing"),
];

/// What a click on the module `id`, or on the empty part of `bar`, does. `base` holds its
/// `click` object.
pub fn clicks(app: &App, b: &mut B, c: &mut Col, heading: &str, base: &str, id: Option<&str>, bar: Bar) {
    group(b, c, heading, |b, c| {
        for (trigger, label) in TRIGGERS {
            click(app, b, c, &format!("{base}/click/{trigger}"), trigger, label, id, bar);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn click(app: &App, b: &mut B, c: &mut Col, at: &str, trigger: &str, label: &str, id: Option<&str>, bar: Bar) {
    let current = bar_value(app, at).unwrap_or(Value::Null);
    let path = bar_path(app, at);
    let draft = FieldId::Text(DocId::Studio, format!("/panel/draft/gesture{path}").into());
    let has = |key: &str| current.get(key).is_some();
    let mode = match app.texts.get(&draft) {
        Some(mode) => mode.as_str(),
        None if has("exec") => "program",
        None if has("open") => "open",
        None if has("run") => "run",
        None => current.as_str().unwrap_or("default"),
    };
    // A button does only what it is told.
    let bare = id.is_some_and(|id| id.starts_with("custom:") && !id.contains("--"));
    let own = match (id, trigger) {
        (Some(_), "left" | "middle" | "wheelUp" | "wheelDown") if bare => "Nothing",
        (Some(_), "double") => "Same as two clicks",
        (Some(_), _) => "Its own action",
        (None, "right") => "A menu for the bar",
        (None, _) => "Nothing",
    };
    let mut options = options(&[
        ("default", own),
        ("run", "A launcher command\u{2026}"),
        ("open", "A file, folder or link\u{2026}"),
        ("program", "A program\u{2026}"),
    ]);
    // On an empty bar the default already is nothing.
    let actions = ACTIONS.iter().filter(|(a, _)| *a != BuiltinAction::None || (id.is_some() && !bare) || trigger == "right");
    options.extend(actions.map(|(action, label)| (json!(action), (*label).to_owned())));
    if !options.iter().any(|(value, _)| value == mode) {
        options.push((json!(mode), id.map_or_else(|| mode.to_owned(), |id| click_label(app, id, bar))));
    }
    select(b, c, label, json!(mode), Edit::new(DocId::Studio, format!("/panel/gesture{path}"), label), options);
    let target = |key: &str| format!("/panel/gesture-target/{key}{path}");
    match mode {
        "run" => {
            let now = current.get("run").cloned().unwrap_or(Value::Null);
            let mut list: Vec<_> = glaze_shell::flyouts::commands().map(|(id, name, _)| (json!(id), name.to_owned())).collect();
            if now.is_null() {
                list.insert(0, (Value::Null, "Choose one\u{2026}".into()));
            }
            select(b, c, "Command", now, Edit::new(DocId::Studio, target("run"), label), list);
        }
        "program" | "open" => {
            let (key, name, example) = if mode == "program" {
                ("exec", "Program", "notepad.exe")
            } else {
                ("open", "File, folder or link", "https:// or a file path")
            };
            let value = current.get(key).and_then(Value::as_str).unwrap_or("");
            field(app, b, c, FieldId::Text(DocId::Studio, target(key).into()), name, example, value);
        }
        _ => {}
    }
}

/// The built-in modules that aren't on the bar yet, by what they are about.
pub fn catalog(b: &mut B, c: &mut Col, present: &[&str], selected: Option<&str>) {
    for section in Section::ALL {
        let left: Vec<_> = modules::MODULES.iter().filter(|m| m.section == section && !present.contains(&m.id)).collect();
        if left.is_empty() && section != Section::Layout {
            continue;
        }
        group(b, c, section.name(), |b, c| {
            for about in left {
                let icon = crate::panel::icons::module(about.id);
                let pick = Action::Panel(Command::PickModule(about.id.into()));
                row(b, c, Some(icon), about.name, "", about.says, Some(selected == Some(about.id)), pick);
            }
            if section == Section::Layout {
                gap(b, c, selected);
            }
        });
    }
}

fn gap(b: &mut B, c: &mut Col, selected: Option<&str>) {
    let top = c.y;
    let pick = Action::Panel(Command::PickModule("|".into()));
    let blank = glaze_ui::controls::Glyph::Font(' ');
    row(b, c, Some(blank), "Gap", "", "Space between groups; islands split here", Some(selected == Some("|")), pick);
    let size = b.px(18.0);
    crate::panel::controls::spacing_glyph(b, Rect::new(c.x, top + (c.y - top - size) / 2.0, size, size));
}

/// Where the draft of a module being added keeps `field`.
pub fn draft(field: &str) -> FieldId {
    FieldId::Text(DocId::Studio, format!("/panel/draft/add-module/{field}").into())
}

/// The two kinds of module people make themselves, each with its fields once picked.
pub fn own(app: &App, b: &mut B, c: &mut Col, selected: Option<&str>) {
    group(b, c, "Your own", |b, c| {
        let pick = |id: &str| Action::Panel(Command::PickModule(id.into()));
        let icon = Some(glaze_ui::icons::Icon::Star.into());
        row(b, c, icon, "A button", "", "Opens an app, a link or a command you choose", Some(selected == Some("button:")), pick("button:"));
        if selected == Some("button:") {
            field(app, b, c, draft("label"), "Text", "None, an icon alone", "");
            let now = app.texts.get(&draft("icon")).map(String::as_str);
            icons(b, c, now, Edit::new(DocId::Studio, "/panel/draft/add-module/icon", "Button icon"));
        }
        let icon = Some(glaze_ui::icons::Icon::Terminal.into());
        row(b, c, icon, "Your own program", "", "Shows what a program prints", Some(selected == Some("custom:")), pick("custom:"));
        if selected == Some("custom:") {
            for (id, label, placeholder) in [
                ("name", "Name", "Weather line"),
                ("program", "Program", "C:\\tools\\weather.exe"),
                ("args", "Arguments (optional)", "--compact"),
            ] {
                field(app, b, c, draft(id), label, placeholder, "");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_goes_in_and_out_of_the_text() {
        assert_eq!(toggled("{percent}", "{used}"), "{percent} {used}");
        assert_eq!(toggled("", "{used}"), "{used}");
        assert_eq!(toggled("RAM {used} of {total}", "{used}"), "RAM of {total}");
        assert_eq!(toggled("{used}", "{used}"), "");
    }

    fn fixture(ui: &glaze_ui::Ui, bars: Value) -> App {
        let mut app = crate::goldens::window_app(true, ui, (1280, 1500));
        app.docs = crate::docs::Docs::fixture(["{}", &bars.to_string(), "{}", "{}"]);
        app
    }

    fn open(app: &mut App, id: &str) {
        let list = "right";
        let at = bar_value(app, "/top/right").unwrap();
        let index = at.as_array().unwrap().iter().position(|v| v == id).unwrap_or_else(|| panic!("{id} in {at}"));
        app.run(Action::SelectModule(Some(crate::actions::Slot { bar: Bar::Top, list, index })));
        app.panel.as_mut().unwrap().page = Page::Module;
    }

    #[test]
    fn a_button_needs_a_text_or_an_icon_and_a_click_can_run_a_launcher_command() {
        let ui = glaze_ui::Ui::new().unwrap();
        let mut app = fixture(&ui, json!({"top":{"center":[],"right":["clock"]},"modules":{"custom:mail":{"text":"Mail"}}}));
        app.nav.bar = Some(Bar::Top);
        app.panel.as_mut().unwrap().page = Page::AddModule;
        app.panel.as_mut().unwrap().add_module = Some("button:".into());
        assert!(!super::super::bars::can_insert_module(&app, "button:"));
        app.texts.insert(draft("label"), "Mail".into());
        app.set(&Edit::new(DocId::Studio, "/panel/draft/add-module/icon", "Button icon"), json!("message"));
        insert_module(&mut app);
        // The name was taken, so this one gets a number.
        assert_eq!(app.get(DocId::Bars, "/modules/custom:mail-2"), Some(&json!({"text":"Mail","icon":"message"})));
        assert_eq!(app.panel.as_ref().unwrap().page, Page::Module);

        let click = "/panel/gesture/modules/custom:mail-2/click/left";
        app.set(&Edit::new(DocId::Studio, click, "Click"), json!("run"));
        assert_eq!(bar_value(&app, "/modules/custom:mail-2/click/left"), None, "nothing to run yet");
        let target = click.replace("gesture", "gesture-target/run");
        app.set(&Edit::new(DocId::Studio, target, "Click"), json!("clipboard"));
        assert_eq!(bar_value(&app, "/modules/custom:mail-2/click/left"), Some(json!({"run":"clipboard"})));
        assert_eq!(click_label(&app, "custom:mail-2", Bar::Top), "Clipboard history");
        glaze_bars::BarsConfig::parse(&app.docs.doc(DocId::Bars).raw.to_string()).unwrap();
    }

    /// Every choice a module's page offers is one bars.json takes.
    #[test]
    fn everything_a_module_page_offers_is_valid() {
        let mut ui = glaze_ui::Ui::new().unwrap();
        let mut all = 0;
        for about in modules::MODULES {
            let mut app = fixture(&ui, json!({"top":{"left":[],"center":[],"right":[about.id]}}));
            open(&mut app, about.id);
            crate::goldens::shot(&mut app, &mut ui);
            let before = app.docs.doc(DocId::Bars).raw.clone();
            let base = format!("/modules/{}/", about.id);
            let mut edits = Vec::new();
            for target in &app.frame.targets {
                match &target.action {
                    Action::Choose(c) if c.edit.path.starts_with(&base) => {
                        edits.extend(c.options.iter().map(|(v, _)| (c.edit.clone(), v.clone())));
                    }
                    Action::Set(edit, value) if edit.path.starts_with(&base) => edits.push((edit.clone(), value.clone())),
                    Action::Toggle(edit, on) if edit.path.starts_with(&base) => edits.push((edit.clone(), json!(!on))),
                    _ => {}
                }
            }
            all += edits.len();
            for (edit, value) in edits {
                app.set(&edit, value.clone());
                let raw = app.docs.doc(DocId::Bars).raw.to_string();
                glaze_bars::BarsConfig::parse(&raw).unwrap_or_else(|e| panic!("{} = {value}: {e}", edit.path));
                app.docs = crate::docs::Docs::fixture(["{}", &before.to_string(), "{}", "{}"]);
            }
        }
        assert!(all > 150, "{all} choices");
    }

    #[test]
    #[ignore = "writes images: GLAZE_STUDIO_WINDOW_SHOTS=<dir>"]
    fn render_module_pages() {
        let out = std::path::PathBuf::from(std::env::var_os("GLAZE_STUDIO_WINDOW_SHOTS").unwrap());
        let mut ui = glaze_ui::Ui::new().unwrap();
        let bars = json!({
            "top": {"center": [], "right": ["cpu", "weather", "disk", "windows", "custom:mail", "clock"]},
            "modules": {
                "cpu": {"format": "CPU {percent}", "graph": "line"},
                "custom:mail": {"text": "Mail", "icon": "message", "click": {"left": {"run": "clipboard"}}}
            }
        });
        let mut shoot = |app: &mut App, name: &str| {
            let image = crate::goldens::shot(app, &mut ui);
            glaze_ui::golden::write(&image, &out.join(format!("bars-{name}.png"))).unwrap();
        };
        let probe = glaze_ui::Ui::new().unwrap();
        for id in ["cpu", "weather", "disk", "windows", "custom:mail"] {
            let mut app = fixture(&probe, bars.clone());
            open(&mut app, id);
            shoot(&mut app, id.trim_start_matches("custom:"));
        }
        let mut app = fixture(&probe, bars.clone());
        app.nav.bar = Some(Bar::Top);
        app.panel.as_mut().unwrap().page = Page::AddModule;
        app.panel.as_mut().unwrap().add_module = Some("button:".into());
        shoot(&mut app, "add");
        for (page, name) in [(Page::Top, "top"), (Page::Dock, "dock"), (Page::BarDesign, "designs"), (Page::BarDesign, "presets")] {
            let mut app = fixture(&probe, bars.clone());
            app.nav.bar = (name != "presets").then_some(Bar::Top);
            app.size = (1280, 2600);
            app.run(Action::Panel(Command::Open(page)));
            shoot(&mut app, name);
        }
    }

    /// Picking a design leaves the user's items, unless the design is its items.
    #[test]
    fn only_a_design_made_of_modules_brings_its_own() {
        let probe = glaze_ui::Ui::new().unwrap();
        let mine = json!({"top": {"left": ["start"], "center": [], "right": ["clock"]}});
        for (design, kept) in [("nord", true), ("monitor", false)] {
            let app = fixture(&probe, mine.clone());
            let ops = super::super::bar_design_ops(&app, "/top/design", &json!(design)).unwrap();
            let mut raw = mine.clone();
            for op in &ops {
                crate::docs::apply_op(&mut raw, op);
            }
            assert_eq!(raw.pointer("/top/right").is_some(), kept, "{design}: {raw}");
            glaze_bars::BarsConfig::parse(&raw.to_string()).unwrap();
        }
    }

    #[test]
    fn every_action_the_bars_know_has_a_name_once() {
        let mut ids: Vec<_> = ACTIONS.iter().map(|(a, _)| json!(a).to_string()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ACTIONS.len());
    }
}
