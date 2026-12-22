use glaze_config::desktop_menu::{Builtin, Entry, default_items};
use glaze_ui::Rect;
use glaze_ui::controls::Align;
use serde_json::Value;

use super::*;
use crate::panel::controls::setting;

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
    page_title(app, b, c, "General", "Glaze and Studio");
    columns(
        b,
        c,
        |b, c| {
            group(b, c, "Startup", |b, c| {
                let on = app.system.autostart.as_ref().is_some_and(|a| a.enabled);
                toggle(
                    b,
                    c,
                    "Start with Windows",
                    "When you sign in",
                    on,
                    Action::ToggleAutostart(!on),
                );
                setting(
                    app,
                    b,
                    c,
                    "static_snapshot",
                    "Wallpaper at sign-in",
                    "A still while Windows starts",
                );
            });
            crate::ui::anchor(app, "presets", c.view, c.y);
            if !app.panel.as_ref().is_some_and(|state| state.windowed) {
                crate::panel::presets::view(app, b, c);
            }
            group(b, c, "Your setup", |b, c| {
                if app.panel.as_ref().is_some_and(|state| state.windowed) {
                    row(
                        b,
                        c,
                        Some(glyph::LOOK),
                        "Desktop presets",
                        "Home",
                        "Browse starter desktops on Your desktop",
                        None,
                        open(Page::Root),
                    );
                }
                notice(b, c, "Wallpaper, look, bars and widgets in one file, to keep or to move to another PC. Connections stay here.");
                // Two actions of one kind, side by side.
                let gap = b.px(8.0);
                let w = (c.w - gap) / 2.0;
                // They grow with Windows' text size, like every other control.
                let (y, h) = (c.y + b.px(4.0), height(b, 32.0));
                button(b, Rect::new(c.x, y, w, h), "Export…", None, false, true, Action::ExportSetup);
                button(b, Rect::new(c.x + w + gap, y, w, h), "Import…", None, false, true, Action::ImportSetup);
                c.y = y + h + b.px(10.0);
            });
            group(b, c, "Studio", |b, c| {
                setting(app, b, c, "studio_appearance", "Appearance", "");
                if !app.panel.as_ref().unwrap().windowed {
                    let left = crate::panel::pick_client::panel_side(app) == Some("left");
                    text(
                        b,
                        Rect::new(c.x, c.y, c.w, height(b, 24.0)),
                        "Panel side",
                        13.0,
                        400,
                        b.p.ink1,
                        Align::Start,
                    );
                    c.y += height(b, 28.0);
                    let rect = Rect::new(c.x, c.y, c.w, height(b, 30.0));
                    b.segmented(
                        key("panel-side"),
                        rect,
                        &["Left", "Right"],
                        Some(usize::from(!left)),
                        "Panel side",
                        true,
                        |i| Action::Panel(Command::Side(i == 0)),
                    );
                    c.y = rect.bottom + b.px(8.0);
                }
            });
        },
        |b, c| {
            group(b, c, "Experimental", |b, c| {
                notice(
                    b,
                    c,
                    "New or unproven features. Each one turns on and off live.",
                );
                setting(
                    app,
                    b,
                    c,
                    "experimental_file_index",
                    "File index",
                    "Instant search and folder sizes",
                );
                setting(
                    app,
                    b,
                    c,
                    "experimental_files_default",
                    "Open folders in Files",
                    "Folders and Win+E",
                );
                setting(
                    app,
                    b,
                    c,
                    "experimental_app_styler",
                    "Restyle Explorer and Settings",
                    "Can crash some Settings pages and grow Explorer's memory",
                );
            });
            group(b, c, "History", |b, c| {
                select(
                    b,
                    c,
                    "Keep",
                    app.get(DocId::Studio, "/panel_history_days")
                        .cloned()
                        .unwrap_or(serde_json::json!(30)),
                    Edit::new(DocId::Studio, "/panel_history_days", "Keep history"),
                    [(7, "7 days"), (30, "30 days"), (90, "90 days")]
                        .into_iter()
                        .map(|(v, l)| (serde_json::json!(v), l.into()))
                        .collect(),
                );
                notice(b, c, "Up to 100 desktops, saved between Studio sessions.");
                // Two actions of one kind, side by side.
                let gap = b.px(8.0);
                let w = (c.w - gap) / 2.0;
                let y = c.y + b.px(4.0);
                button(b, Rect::new(c.x, y, w, b.px(32.0)), "Open history", None, false, true, open(Page::History));
                button(b, Rect::new(c.x + w + gap, y, w, b.px(32.0)), "Clear history", None, false,
                    app.panel.as_ref().unwrap().history.borrow().error.is_none(), Action::Panel(Command::ClearHistory));
                c.y = y + b.px(32.0) + b.px(10.0);
            });
        },
    );
}

pub fn keyboard(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Keyboard", "");
    notice(b, c, "A reference: shortcuts can't be changed yet.");
    let sections = [
        (
            "Anywhere",
            &[
                ("Restore Windows desktop", "Ctrl Alt Shift Backspace"),
                ("Arrange widgets", "Ctrl Alt Shift W"),
                ("Widgets above windows", "Ctrl Alt Shift O"),
                ("Transparency Board", "Ctrl Alt Shift B"),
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
                ("Desktop menu", "Ctrl 5"),
                ("Windows", "Ctrl 6"),
                ("Connections", "Ctrl 7"),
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
            "Transparency Board",
            &[
                ("Share as PNG", "Ctrl S"),
                ("Copy screen + board", "Ctrl C"),
                ("Pin / click-through", "Tab"),
                ("Tools", "0–9 / V P H L A R O D T E"),
                ("Snap 45° / 1:1 shape", "Shift + drag"),
                ("Convert selected shape", "C"),
                ("Toggle shape fill", "F"),
                ("Cycle backdrop", "B"),
                ("Stroke width", "[ / ] / Scroll"),
                ("New / switch board", "Ctrl N / Ctrl 1–9"),
                ("Undo / Redo", "Ctrl Z / Ctrl Y"),
                ("Next display", "M"),
                ("Done (keep boards)", "Esc"),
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
    let section = |b: &mut B, c: &mut Col, index: usize| {
        let (heading, shortcuts) = sections[index];
        group(b, c, heading, |b, c| {
            for (label, keys) in shortcuts {
                let h = height(b, 36.0);
                let style = crate::panel::controls::font(b, 10.5, 500);
                let key_w = b.measure(keys, &style).0.min(c.w * 0.58);
                text(
                    b,
                    Rect::new(c.x, c.y, (c.w - key_w - b.px(12.0)).max(1.0), h),
                    label,
                    12.0,
                    400,
                    b.p.ink1,
                    Align::Start,
                );
                text(
                    b,
                    Rect::new(c.right() - key_w, c.y, key_w, h),
                    keys,
                    10.5,
                    500,
                    b.p.ink3,
                    Align::End,
                );
                c.y += h;
            }
        });
    };
    columns(
        b,
        c,
        |b, c| {
            for index in [0, 2, 3, 4] {
                section(b, c, index);
            }
        },
        |b, c| section(b, c, 1),
    );
}

pub fn troubleshoot(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "Troubleshoot", "Status and recovery");
    columns(
        b,
        c,
        |b, c| {
            group(b, c, "Glaze", |b, c| {
                notice(
                    b,
                    c,
                    if app.system.running() {
                        "Running · changes apply live"
                    } else {
                        "Off · changes apply when Glaze starts"
                    },
                );
                action_button(
                    b,
                    c,
                    if app.system.running() {
                        "Stop Glaze"
                    } else {
                        "Start Glaze"
                    },
                    if app.system.running() {
                        Action::StopGlaze
                    } else {
                        Action::StartGlaze
                    },
                );
            });
            group(b, c, "Parts", |b, c| {
                if let Some(memory) = crate::panel::measure::memory(app.fixture) {
                    row(
                        b,
                        c,
                        Some(glyph::APP),
                        "Studio",
                        "",
                        &format!(
                            "{:.0} MB working set \u{b7} {:.0} MB private",
                            memory.working_mb, memory.private_mb
                        ),
                        None,
                        Action::None,
                    );
                    notice(b, c, "Software rendering");
                }
                for ((id, _), part) in crate::system::PARTS.iter().zip(app.system.parts) {
                    let label = match *id {
                        "core" => "Core",
                        "engine" => "Engine",
                        _ => "Shell",
                    };
                    let detail = if part.running {
                        format!("Running · {:.0} MB · {:.1}% CPU", part.memory, part.cpu)
                    } else {
                        "Stopped".into()
                    };
                    let r = Rect::new(c.x, c.y, c.w, height(b, 58.0));
                    text(
                        b,
                        Rect::new(r.left, r.top, r.width() - b.px(104.0), height(b, 28.0)),
                        label,
                        13.0,
                        500,
                        b.p.ink1,
                        Align::Start,
                    );
                    text(
                        b,
                        Rect::new(
                            r.left,
                            r.top + height(b, 28.0),
                            r.width() - b.px(104.0),
                            height(b, 22.0),
                        ),
                        &detail,
                        11.0,
                        400,
                        b.p.ink3,
                        Align::Start,
                    );
                    button(
                        b,
                        Rect::new(
                            r.right - b.px(98.0),
                            r.top + b.px(12.0),
                            b.px(98.0),
                            b.px(30.0),
                        ),
                        &format!("Restart {}", label.to_lowercase()),
                        None,
                        false,
                        true,
                        Action::Restart(id),
                    );
                    c.y = r.bottom;
                }
            });
        },
        |b, c| {
            group(b, c, "Recovery", |b, c| {
                notice(
                    b,
                    c,
                    "Ctrl Alt Shift Backspace restores the Windows desktop from anywhere.",
                );
                let running = matches!(app.system.restore, crate::system::Restore::Running);
                let r = Rect::new(c.x, c.y + b.px(6.0), c.w, height(b, 30.0));
                button(b, r, if running { "Restoring Windows desktop…" } else { "Restore Windows desktop" },
                    None, false, !running, Action::RestoreDesktop);
                c.y = r.bottom + b.px(8.0);
                if let crate::system::Restore::Finished(result) = &app.system.restore {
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
                            Some(
                                crate::docs::ReadIssue::Newer | crate::docs::ReadIssue::Unavailable
                            )
                        )
                    })
                    .map(|(index, (name, _, _))| (serde_json::json!(index), (*name).to_owned()))
                    .collect();
                row(
                    b,
                    c,
                    Some(glyph::RESET),
                    "Start over…",
                    "",
                    "Choose a part · A backup is kept",
                    None,
                    Action::Choose(Choices {
                        edit: Edit::new(DocId::Studio, "/panel/start-over", "Start over"),
                        options,
                        current: None,
                    }),
                );
            });
            group(b, c, "Help", |b, c| {
                action_button(b, c, "Copy diagnostics", Action::CopyDiagnostics);
                action_button(b, c, "Open logs", Action::OpenLogs);
                let how = app
                    .system
                    .autostart
                    .as_ref()
                    .and_then(|a| a.method.as_deref())
                    .unwrap_or("Not configured");
                notice(b, c, &format!("How it starts: {how}"));
                if let Some(path) = app.system.core_path.as_ref().and_then(|p| p.parent()) {
                    notice(b, c, &format!("Installed at: {}", path.display()));
                }
            });
        },
    );
}

const ABOUT_LICENSE_TEXT: &str = "MIT licensed.";

pub fn about(app: &App, b: &mut B, c: &mut Col) {
    page_title(app, b, c, "About", "Glaze Studio");
    columns(
        b,
        c,
        |b, c| {
            group(b, c, "Glaze", |b, c| {
                notice(b, c, &format!("Version {}", env!("CARGO_PKG_VERSION")));
                notice(
                    b,
                    c,
                    &format!("{ABOUT_LICENSE_TEXT} A native desktop, built with Rust and Direct2D."),
                );
                notice(
                    b,
                    c,
                    "Studio keeps your desktop settings on this PC. Connections describe their own data use.",
                );
            });
            group(b, c, "Data sources", |b, c| {
                row(b, c, None, "Weather data by Open-Meteo.com", "", "CC BY 4.0", None,
                    Action::Open("https://open-meteo.com/".into()));
                row(b, c, None, "CC BY 4.0 licence", "", "Open-Meteo weather data", None,
                    Action::Open("https://creativecommons.org/licenses/by/4.0/".into()));
                row(b, c, None, "Crypto prices by CoinGecko", "", "coingecko.com", None,
                    Action::Open("https://www.coingecko.com/".into()));
            });
        },
        |b, c| {
            group(b, c, "Wallpaper credits", |b, c| {
                for (i, wallpaper) in app
                    .library
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, w)| w.credit.is_some())
                {
                    let credit = wallpaper.credit.as_ref().unwrap();
                    let detail = [credit.author.as_deref(), credit.license.as_deref()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · ");
                    row(
                        b,
                        c,
                        Some(glyph::WALLPAPERS),
                        &wallpaper.name,
                        "",
                        &detail,
                        None,
                        Action::Panel(Command::Wallpaper(i)),
                    );
                }
            });
        },
    );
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
    page_title(app, b, c, "Desktop menu", "Right-click on bare wallpaper");
    group(b, c, "", |b, c| {
        setting(app, b, c, "desktop_menu", "Use Glaze's menu", "")
    });
    let items: Vec<Entry> = app
        .get(DocId::Config, "/desktop_menu/items")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(default_items);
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
