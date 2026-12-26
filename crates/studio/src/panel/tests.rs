use std::path::PathBuf;

use glaze_ui::{Ui, golden, render};
use serde_json::json;

use super::{Command, Page, State};
use crate::actions::Action;
use crate::app::App;

/// The action a dropdown runs for the option `pick` accepts: a select's `Set` of that value.
fn dropdown_option(built: &super::Built, path: &str, pick: impl Fn(&serde_json::Value) -> bool) -> Action {
    built
        .targets
        .iter()
        .find_map(|t| match &t.action {
            Action::Choose(choices) if choices.edit.path.as_ref() == path => choices
                .options
                .iter()
                .find(|(value, _)| pick(value))
                .map(|(value, _)| Action::Set(choices.edit.clone(), value.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a dropdown for {path}"))
}
use crate::docs::DocId;

fn app(ui: &Ui, dark: bool) -> App {
    let mut app = crate::goldens::app(dark, ui);
    app.panel = Some(State::default());
    let mut bars = app.docs.doc(DocId::Bars).raw.clone();
    bars["dock"]["pinned"] = json!(super::icons::fixture_pins());
    let mut layout = crate::editing::widgets::layout(&app);
    layout.upgrade();
    app.docs = crate::docs::Docs::fixture([
        &app.docs.doc(DocId::Config).raw.to_string(),
        &bars.to_string(),
        &serde_json::to_string(&layout).unwrap(),
        &app.docs.doc(DocId::Studio).raw.to_string(),
    ]);
    crate::editing::plugins::fixture(&mut app.plugins);
    app.size = (480, 760);
    // Bare IDs resolve beside the executable. An isolated target isn't beside the repo's
    // themes; keep the fixture's bundled wallpaper active without touching any files.
    if app.library.active().is_none() && !app.library.items.is_empty() {
        let i = app
            .library
            .items
            .iter()
            .position(|w| w.id == "rain-city")
            .unwrap_or(0);
        app.library.items[i].active = true;
    }
    app
}

/// Review artifacts only: does not bless or replace the legacy Studio's golden baselines.
#[test]
fn render_panel_pages() {
    let out = std::env::var_os("GLAZE_STUDIO_PANEL_SHOTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\glaze-targets\studio-panel\shots"));
    let mut ui = Ui::new().unwrap();
    for dark in [true, false] {
        for (page, name) in [
            (Page::Root, "root"),
            (Page::Widgets, "widgets"),
            (Page::Bars, "bars"),
            (Page::Bars, "bars-display-2"),
            (Page::BarDesign, "bars-design"),
            (Page::Performance, "performance"),
            (Page::Performance, "performance-custom"),
            (Page::Top, "top-bar"),
            (Page::Top, "top-bar-designs"),
            (Page::Dock, "dock"),
            (Page::Dock, "dock-designs"),
            (Page::Widget, "weather"),
            (Page::Widget, "now-playing"),
            (Page::Widget, "system-monitor"),
            (Page::Widget, "clock"),
            (Page::Widget, "clock-world"),
            (Page::Widget, "clock-greeting"),
            (Page::Widget, "clock-own-look"),
            (Page::Widget, "photos"),
            (Page::Widget, "photos-polaroid"),
            (Page::AddWidget, "add-widget"),
            (Page::Look, "look"),
            (Page::Look, "look-more"),
            (Page::Look, "look-custom-color"),
            (Page::Look, "look-light-desktop"),
            (Page::Look, "newer-settings"),
            (Page::Look, "malformed-settings"),
            (Page::Look, "wallpaper-look"),
            (Page::Windows, "windows"),
            (Page::Windows, "windows-more"),
            (Page::Wallpapers, "wallpapers"),
            (Page::Wallpapers, "wallpapers-broken"),
            (Page::Wallpaper, "wallpaper"),
            (Page::Wallpaper, "wallpaper-own-look"),
            (Page::Wallpaper, "wallpaper-broken"),
            (Page::AddWallpaper, "add-wallpaper"),
            (Page::AddWallpaper, "add-wallpaper-app"),
            (Page::AddWallpaper, "add-wallpaper-file"),
            (Page::Connections, "connections"),
            (Page::Connection, "connection"),
            (Page::Connection, "connection-reconnect"),
            (Page::Settings, "settings"),
            (Page::General, "general"),
            (Page::Keyboard, "keyboard"),
            (Page::Troubleshoot, "troubleshoot"),
            (Page::About, "about"),
            (Page::DesktopMenu, "desktop-menu"),
            (Page::Arrange, "arrange"),
            (Page::Arrange, "arrange-tiling"),
            (Page::History, "history"),
            (Page::Search, "search"),
            (Page::Search, "search-widgets"),
            (Page::Look, "save-failed"),
            (Page::Wallpaper, "theme-save-failed"),
            (Page::FirstRun, "first-run"),
            (Page::FirstRun, "first-run-taskbar"),
            (Page::FirstRun, "first-run-look"),
            (Page::FirstRun, "first-run-wallpaper"),
            (Page::FirstRun, "first-run-recovery"),
            (Page::Module, "module"),
            (Page::Module, "module-more"),
            (Page::Module, "module-program"),
            (Page::AddModule, "add-module"),
            (Page::Panels, "panels"),
            (Page::BarPanel, "start-menu"),
            (Page::BarPanel, "calendar-panel"),
            (Page::BarPanel, "tray-panel"),
            (Page::BarPanel, "notifications-panel"),
            (Page::Capture, "capture"),
        ] {
            if std::env::var("GLAZE_STUDIO_PANEL_SHOT_FILTER").ok()
                .is_some_and(|filter| !filter.split(',').any(|wanted| wanted == name)) {
                continue;
            }
            let mut app = app(&ui, dark);
            app.panel.as_mut().unwrap().page = page;
            match name {
                "bars-display-2" => {
                    app.nav.display = 1;
                    for (path, value) in [("/top/height", json!(44)), ("/top/design", json!("fluent")), ("/dock/enabled", json!(false))] {
                        app.run(Action::Set(crate::actions::Edit::new(DocId::Bars, format!("/overrides/DISPLAY2{path}"), "This display"), value));
                    }
                }
                "capture" => {
                    for (path, value) in [("/dictation/shortcut", json!(true)), ("/dictation/language", json!("tr"))] {
                        app.run(Action::Set(crate::actions::Edit::new(DocId::Config, path, "Dictation"), value));
                    }
                }
                "arrange-tiling" => {
                    for (path, value) in [("/tiling/style", json!("scroll")), ("/tiling/float", json!(["spotify.exe"]))] {
                        app.run(Action::Set(crate::actions::Edit::new(DocId::Config, path, "Tiling"), value));
                    }
                }
                "performance-custom" => {
                    app.run(Action::Set(crate::actions::Edit::new(DocId::Config, "/engine/fps", "Frame rate"), json!(73)));
                    app.nav.more.insert(glaze_ui::controls::key(("panel-custom-fps", "/engine/fps")));
                }
                "wallpaper-own-look" => {
                    let mut wallpaper = app.library.items[app.library.active().unwrap()].clone();
                    wallpaper.id = "rain-copy".into();
                    wallpaper.name = "Rainy Hong Kong (copy)".into();
                    wallpaper.active = false;
                    wallpaper.origin = crate::library::Origin::User;
                    app.nav.more.insert(glaze_ui::controls::key(("panel-wallpaper-look", &wallpaper.id)));
                    app.nav.wallpaper = Some(app.library.items.len());
                    app.library.items.push(wallpaper);
                }
                "newer-settings" | "malformed-settings" => {
                    let source = if name == "newer-settings" {
                        "{\"future_setting\":true}"
                    } else {
                        "{\n broken\n}"
                    };
                    app.docs = crate::docs::Docs::fixture([source, "{\"version\":1}", "{}", "{}"]);
                }
                "look-light-desktop" => app.run(Action::Set(
                    crate::actions::Edit::new(DocId::Config, "/look/appearance", "Appearance"),
                    json!("light"),
                )),
                "look-custom-color" => {
                    app.nav.more.insert(glaze_ui::controls::key((
                        "panel-color-picker",
                        DocId::Config,
                        "/look/material/tint",
                    )));
                }
                "weather" => app.nav.widget = Some("weather-1".into()),
                "now-playing" => app.nav.widget = Some("now-playing-1".into()),
                "system-monitor" => app.nav.widget = Some("system-monitor-1".into()),
                "clock" | "clock-world" | "clock-greeting" | "clock-own-look" => {
                    app.nav.widget = Some("clock-1".into());
                    if name == "clock-own-look" {
                        app.run(Action::Set(
                            crate::actions::Edit::new(
                                DocId::Widgets,
                                "/instances/0/appearance/surface",
                                "Use a different look",
                            ),
                            json!("glass"),
                        ));
                        let layout = crate::editing::widgets::layout(&app);
                        let own = super::widget_look::appearance(&app, &layout.instances[0], super::widget_look::inherited_style(&app));
                        app.run(Action::Set(crate::actions::Edit::new(DocId::Widgets, "/instances/0/appearance", "Use a different look"), own));
                    } else if name != "clock" {
                        app.run(Action::Set(
                            crate::actions::Edit::new(
                                DocId::Widgets,
                                "/instances/0/settings/variant",
                                "Face",
                            ),
                            json!(if name == "clock-world" {
                                "world"
                            } else {
                                "words"
                            }),
                        ));
                    }
                }
                "photos" | "photos-polaroid" => {
                    let mut layout = crate::editing::widgets::layout(&app);
                    let mut photo = layout.instances[0].clone();
                    photo.widget = "photo".into();
                    photo.instance = "photo-1".into();
                    photo.size = [6, 4];
                    if name == "photos-polaroid" {
                        photo.settings.insert("variant".into(), json!("polaroid"));
                    }
                    for (n, item) in app
                        .library
                        .items
                        .iter()
                        .filter(|w| w.preview.is_some())
                        .take(3)
                        .enumerate()
                    {
                        photo.settings.insert(
                            format!("image{}", n + 1),
                            json!(glaze_widgets::pick::data_url(
                                "photo",
                                "photo-1",
                                &format!("{}.png", item.name)
                            )),
                        );
                    }
                    layout.instances.push(photo);
                    app.docs
                        .edit(
                            "Fixture",
                            &[crate::docs::Op {
                                doc: DocId::Widgets,
                                path: String::new(),
                                value: Some(serde_json::to_value(layout).unwrap()),
                            }],
                        )
                        .unwrap();
                    app.nav.widget = Some("photo-1".into());
                }
                "look-more" | "windows-more" => {
                    app.nav.more.insert(glaze_ui::controls::key((
                        "panel-more",
                        glaze_ui::controls::key(("studio-panel", page)),
                    )));
                }
                "wallpaper-look" => app.nav.look_theme = true,
                "wallpaper" => {
                    app.nav.wallpaper = app
                        .library
                        .items
                        .iter()
                        .position(|w| w.kind.is_some_and(crate::library::Kind::uses_fit));
                }
                "wallpapers-broken" | "wallpaper-broken" => {
                    let mut wallpaper = app.library.items[0].clone();
                    wallpaper.id = "missing".into();
                    wallpaper.name = "beach-loop.mp4".into();
                    wallpaper.active = false;
                    wallpaper.error = Some("The file was moved or is no longer available.".into());
                    wallpaper.origin = crate::library::Origin::User;
                    app.library.items.insert(0, wallpaper);
                    app.nav.filter = crate::actions::Filter::Yours;
                    app.nav.wallpaper = Some(0);
                }
                "add-wallpaper" => {
                    app.overlay = Some(crate::app::Overlay::AddWallpaper {
                        source: None,
                        picked: None,
                    })
                }
                "add-wallpaper-app" => {
                    app.overlay = Some(crate::app::Overlay::AddWallpaper {
                        source: Some(crate::actions::Source::App),
                        picked: Some(r"C:\Apps\visualizer.exe".into()),
                    });
                    app.texts
                        .insert(crate::actions::FieldId::AddName, "Visualizer".into());
                    app.texts
                        .insert(crate::actions::FieldId::AddArgs, "--embed {hwnd}".into());
                }
                "add-wallpaper-file" => {
                    let file = app
                        .library
                        .items
                        .iter()
                        .find_map(|w| w.preview.clone())
                        .unwrap();
                    app.overlay = Some(crate::app::Overlay::AddWallpaper {
                        source: Some(crate::actions::Source::File),
                        picked: Some(file.to_string_lossy().into()),
                    });
                    app.texts
                        .insert(crate::actions::FieldId::AddName, "Rain picture".into());
                }
                "connection" => app.nav.integration = crate::editing::integrations::LIST.len(),
                "connection-reconnect" => {
                    app.nav.integration = crate::editing::integrations::LIST.len() + 3
                }
                "history" => {
                    super::history::observe(&app);
                    app.run(Action::Preset("islands"));
                    app.run(Action::SetStyle(Some(glaze_config::look::Style::Solid)));
                    super::history::observe(&app);
                    app.panel.as_ref().unwrap().history.borrow_mut().selected = Some(1);
                    for (i, entry) in app
                        .panel
                        .as_ref()
                        .unwrap()
                        .history
                        .borrow_mut()
                        .entries
                        .iter_mut()
                        .enumerate()
                    {
                        std::sync::Arc::make_mut(entry).at = 1793958138 + i as u64 * 60;
                    }
                }
                "search" => {
                    app.texts
                        .insert(crate::actions::FieldId::Palette, "wallpaper".into());
                }
                "search-widgets" => {
                    app.texts
                        .insert(crate::actions::FieldId::Palette, "clock".into());
                }
                "save-failed" => {
                    super::save_failed(
                        &mut app,
                        Some(DocId::Config),
                        "The settings folder is read-only.",
                    );
                }
                "theme-save-failed" => {
                    let mut own = app.library.items[app.library.active().unwrap()].clone();
                    own.name = "Rain picture".into();
                    own.origin = crate::library::Origin::User;
                    own.active = false;
                    own.dir = PathBuf::from(r"C:\glaze-fixture-only\rain-picture");
                    super::theme_failed(&mut app, &own.dir, "The wallpaper folder is read-only.");
                    app.nav.wallpaper = Some(app.library.items.len());
                    app.library.items.push(own);
                }
                "first-run" | "first-run-taskbar" | "first-run-look" | "first-run-wallpaper"
                | "first-run-recovery" => {
                    use super::first_run::{DONE, LOOK, TASKBAR, WALLPAPER, WELCOME};
                    app.overlay = Some(crate::app::Overlay::FirstRun {
                        step: match name {
                            "first-run-taskbar" => TASKBAR,
                            "first-run-look" => LOOK,
                            "first-run-wallpaper" => WALLPAPER,
                            "first-run-recovery" => DONE,
                            _ => WELCOME,
                        },
                        starter: None,
                        taskbar: 0,
                    });
                }
                "top-bar" => app.nav.bar = Some(crate::actions::Bar::Top),
                "top-bar-designs" => {
                    app.panel.as_mut().unwrap().page = Page::BarDesign;
                    app.nav.bar = Some(crate::actions::Bar::Top);
                    app.nav.more.insert(glaze_ui::controls::key((
                        "panel-bar-designs",
                        crate::actions::Bar::Top,
                    )));
                }
                "dock" => app.nav.bar = Some(crate::actions::Bar::Dock),
                "dock-designs" => {
                    app.panel.as_mut().unwrap().page = Page::BarDesign;
                    app.nav.bar = Some(crate::actions::Bar::Dock);
                    app.nav.more.insert(glaze_ui::controls::key((
                        "panel-bar-designs",
                        crate::actions::Bar::Dock,
                    )));
                }
                "module" | "module-more" | "module-program" => {
                    app.nav.bar = Some(crate::actions::Bar::Top);
                    app.nav.module = Some(crate::actions::Slot {
                        bar: crate::actions::Bar::Top,
                        list: "right",
                        index: 0,
                    });
                    if name == "module-more" {
                        app.nav.more.insert(glaze_ui::controls::key((
                            "panel-more",
                            glaze_ui::controls::key(("studio-panel", page)),
                        )));
                    }
                    if name == "module-program" {
                        app.texts.insert(crate::actions::FieldId::Text(DocId::Studio, "/panel/draft/gesture/modules/media/click/left".into()), "program".into());
                        app.run(Action::Set(crate::actions::Edit::new(DocId::Bars, "/modules/media/click/left", "Program"), json!({"exec":"notepad.exe","args":[]})));
                        app.nav.more.insert(glaze_ui::controls::key((
                            "panel-trigger",
                            "/modules/media/click/left",
                        )));
                        app.texts.insert(
                            crate::actions::FieldId::Text(
                                DocId::Studio,
                                "/panel/draft/module-trigger/media/left".into(),
                            ),
                            "notepad.exe".into(),
                        );
                    }
                }
                "add-module" => {
                    app.nav.bar = Some(crate::actions::Bar::Top);
                    app.panel.as_mut().unwrap().add_module = Some("search".into());
                }
                "start-menu" => {
                    app.nav.panel = Some(crate::actions::Panel::Start);
                    let snippets = json!([
                        { "name": "Address", "text": "12 Example Street\n1234 Example Town", "short": ";addr" },
                        { "name": "Sign-off", "text": "Best regards, sent {date}" }
                    ]);
                    app.set(&crate::actions::Edit::new(DocId::Bars, "/launcher/snippets", ""), snippets);
                    app.nav.more.insert(super::editors::snippets::open_key(0));
                    app.size.1 = 1400;
                }
                "calendar-panel" => app.nav.panel = Some(crate::actions::Panel::Calendar),
                "tray-panel" => app.nav.panel = Some(crate::actions::Panel::Tray),
                "notifications-panel" => app.nav.panel = Some(crate::actions::Panel::Notifications),
                _ => {}
            }
            app.toast = None;
            let built = super::build(&app, &mut ui.text);
            let area = built.scrolls.last().unwrap();
            let content = area.content + area.viewport.top - 48.0;
            app.size.1 = (content + 48.0 + super::editors::footer_height(&app))
                .ceil()
                .clamp(160.0, 760.0) as u32;
            let built = super::build(&app, &mut ui.text);
            let image = render(&mut ui, &built.list, 480, app.size.1).unwrap();
            let path = out.join(format!(
                "{name}-{}.png",
                if dark { "dark" } else { "light" }
            ));
            golden::write(&image, &path).unwrap();
            // Full content is an additional review artifact for long pages, so every option
            // can be visually checked without synthesizing desktop input.
            if content + 48.0 + super::editors::footer_height(&app) > 760.0 {
                app.size.1 = (content + 48.0 + super::editors::footer_height(&app)).ceil() as u32;
                let built = super::build(&app, &mut ui.text);
                let image = render(&mut ui, &built.list, 480, app.size.1).unwrap();
                golden::write(
                    &image,
                    &out.join(format!(
                        "{name}-full-{}.png",
                        if dark { "dark" } else { "light" }
                    )),
                )
                .unwrap();
            } else {
                let obsolete = out.join(format!(
                    "{name}-full-{}.png",
                    if dark { "dark" } else { "light" }
                ));
                if obsolete.is_file() {
                    std::fs::remove_file(obsolete).unwrap();
                }
            }
        }
    }
}

#[test]
fn panel_navigation_has_three_levels_and_never_saves_a_page_or_quits_on_escape() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let before = app.docs.doc(DocId::Studio).raw.clone();
    super::run(&mut app, Command::Open(Page::Settings));
    super::run(&mut app, Command::Open(Page::Performance));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Performance);
    for expected in [Page::Settings, Page::Root, Page::Root] {
        app.key_with(0x1B, (false, false, false));
        assert_eq!(app.panel.as_ref().unwrap().page, expected);
        assert!(!app.quit);
    }
    app.key_with(0x33, (true, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Bars);
    app.key_with(0x34, (true, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Widgets);
    app.key_with(0xBC, (true, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Settings);
    app.key_with(0x4B, (true, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Root);
    assert_eq!(app.docs.doc(DocId::Studio).raw, before);
    assert!(!app.docs.can_undo());
    app.key_with(0x57, (true, false, false));
    assert!(app.quit);
}

#[test]
fn panel_controls_use_the_existing_validated_documents_and_undo() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.panel.as_mut().unwrap().page = Page::Performance;
    let built = super::build(&app, &mut ui.text);
    let toggle = built.targets.iter().find(|t| matches!(&t.action, Action::Toggle(edit, _) if edit.path.as_ref() == "/pause_on_battery")).unwrap().action.clone();
    let before = app.get(DocId::Config, "/pause_on_battery").cloned();
    app.run(toggle);
    assert_eq!(
        app.get(DocId::Config, "/pause_on_battery"),
        Some(&json!(false))
    );
    app.run(Action::Undo);
    assert_eq!(app.get(DocId::Config, "/pause_on_battery").cloned(), before);
    app.run(Action::Redo);
    assert_eq!(
        app.get(DocId::Config, "/pause_on_battery"),
        Some(&json!(false))
    );
    let gpu = dropdown_option(&built, "/engine/gpu", |value| value == "auto");
    app.run(gpu);
    assert_eq!(app.get(DocId::Config, "/engine/gpu"), Some(&json!("auto")));
    app.monitors.truncate(1);
    app.panel.as_mut().unwrap().page = Page::Bars;
    app.run(Action::Panel(Command::Design(None)));
    let built = super::build(&app, &mut ui.text);
    let preset = built
        .targets
        .iter()
        .find(|t| t.action == Action::Preset("islands"))
        .unwrap()
        .action
        .clone();
    app.run(preset);
    assert_eq!(app.get(DocId::Bars, "/preset"), Some(&json!("islands")));
    assert!(
        DocId::ALL.iter().all(|&id| app.docs.doc(id).path.is_none()),
        "only memory fixtures are edited"
    );
}

#[test]
fn panel_controls_stay_inside_laptop_and_scaled_widths() {
    let mut ui = Ui::new().unwrap();
    for (width, scale, text_scale) in [
        (480, 1.0, 1.0),
        (360, 1.0, 1.0),
        (720, 1.5, 1.0),
        (360, 1.0, 1.5),
    ] {
        let mut app = app(&ui, true);
        app.size = (width, 760);
        app.scale = scale;
        app.theme.ty.text_scale = text_scale;
        for page in [
            Page::Root,
            Page::Widgets,
            Page::Bars,
            Page::BarDesign,
            Page::Settings,
            Page::Time,
            Page::Capture,
            Page::Files,
            Page::Replace,
            Page::Privacy,
            Page::Performance,
            Page::Widget,
            Page::AddWidget,
            Page::Look,
            Page::Windows,
            Page::Wallpapers,
            Page::Wallpaper,
            Page::AddWallpaper,
            Page::Connections,
            Page::Connection,
            Page::General,
            Page::Keyboard,
            Page::Troubleshoot,
            Page::About,
            Page::DesktopMenu,
            Page::History,
            Page::Search,
            Page::Top,
            Page::Dock,
            Page::Module,
            Page::AddModule,
            Page::Panels,
            Page::BarPanel,
        ] {
            app.panel.as_mut().unwrap().page = page;
            if page == Page::Widget {
                app.nav.widget = Some("weather-1".into());
            }
            let built = super::build(&app, &mut ui.text);
            if page == Page::Performance && text_scale == 1.0 {
                // Three or more choices are a dropdown: its menu lists every label.
                let labels: Vec<_> = built.targets.iter().filter_map(|t| match &t.action {
                    Action::Choose(choices) => Some(choices.options.iter().map(|(_, l)| l.clone()).collect::<Vec<_>>()),
                    _ => None,
                }).flatten().collect();
                for label in ["On battery", "Like Windows", "Always", "Never"] {
                    assert!(labels.iter().any(|l| l == label), "{label} is offered at {width}/{scale}");
                }
            }
            for target in built.targets {
                assert!(
                    target.rect.left >= 0.0 && target.rect.right <= width as f32,
                    "{page:?} at {width}/{scale}/{text_scale}: {:?}",
                    target.rect
                );
            }
        }
    }
}

#[test]
fn placement_uses_work_area_and_display_dpi() {
    let screen = glaze_desktop::Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let work = glaze_desktop::Rect {
        x: 0,
        y: 32,
        width: 1920,
        height: 1048,
    };
    assert_eq!(super::bounds(screen, work, 1.0), (1432, 40, 480, 944));
    // 1920 physical px at 150% is a 1280-DIP laptop display: 360 DIPs, not 480.
    assert_eq!(super::bounds(screen, work, 1.5), (1368, 60, 540, 876));
}

#[test]
fn consecutive_live_picks_share_an_undo_step_and_history_row() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let bars = app.docs.doc(DocId::Bars).raw.clone();
    super::history::observe(&app);
    for preset in ["islands", "windows11", "floating"] {
        app.run(Action::Preset(preset));
    }
    assert_eq!(app.docs.undo_count(), 1);
    assert_eq!(
        app.panel.as_ref().unwrap().history.borrow().entries.len(),
        2
    );
    app.run(Action::Undo);
    assert_eq!(app.docs.doc(DocId::Bars).raw, bars);
    app.run(Action::Redo);
    assert_eq!(app.get(DocId::Bars, "/preset"), Some(&json!("floating")));
    super::run(&mut app, Command::Open(Page::Root));
    app.run(Action::Preset("macos"));
    assert_eq!(
        app.docs.undo_count(),
        2,
        "leaving the list ends the pick sequence"
    );
    let tint = crate::actions::Edit::new(DocId::Config, "/look/material/tint", "Tint");
    for color in ["#8b9eb7", "#7fae8e", "#c88d3c"] {
        app.run(Action::Set(tint.clone(), json!(color)));
    }
    assert_eq!(app.docs.undo_count(), 3, "material picks also coalesce");
    app.run(Action::Undo);
    assert_eq!(app.get(DocId::Config, "/look/material/tint"), None);
}

#[test]
fn restoring_a_desktop_preserves_settings_connections_and_later_rows() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let bars = app.docs.doc(DocId::Bars).raw.clone();
    super::history::observe(&app);
    app.run(Action::Preset("islands"));
    let count = app.panel.as_ref().unwrap().history.borrow().entries.len();
    for (doc, path, value) in [
        (DocId::Config, "/engine/fps", json!(60)),
        (DocId::Bars, "/performance", json!("on")),
        (DocId::Bars, "/animation/reduceMotion", json!("always")),
        (DocId::Integrations, "/media/enabled", json!(false)),
    ] {
        app.run(Action::Set(
            crate::actions::Edit::new(doc, path, "Settings"),
            value,
        ));
    }
    assert_eq!(
        app.panel.as_ref().unwrap().history.borrow().entries.len(),
        count
    );
    super::run(&mut app, Command::History(0));
    super::run(&mut app, Command::Restore);
    assert_eq!(app.get(DocId::Bars, "/preset"), bars.pointer("/preset"));
    assert_eq!(app.get(DocId::Config, "/engine/fps"), Some(&json!(60)));
    assert_eq!(app.get(DocId::Bars, "/performance"), Some(&json!("on")));
    assert_eq!(
        app.get(DocId::Bars, "/animation/reduceMotion"),
        Some(&json!("always"))
    );
    assert_eq!(
        app.get(DocId::Integrations, "/media/enabled"),
        Some(&json!(false))
    );
    assert!(
        app.panel
            .as_ref()
            .unwrap()
            .history
            .borrow()
            .entries
            .iter()
            .any(|e| e.title == "Islands preset")
    );
    app.run(Action::Undo);
    assert_eq!(
        app.get(DocId::Bars, "/preset"),
        Some(&json!("islands")),
        "restore is one undoable jump"
    );
}

#[test]
fn widget_creation_is_staged_and_search_opens_panel_pages() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let original = app.docs.doc(DocId::Widgets).raw.clone();
    super::run(&mut app, Command::Open(Page::AddWidget));
    super::run(&mut app, Command::PickWidget("notes".into()));
    assert_eq!(app.docs.doc(DocId::Widgets).raw, original);
    super::run(&mut app, Command::Back);
    assert_eq!(app.docs.doc(DocId::Widgets).raw, original);
    super::run(&mut app, Command::Open(Page::AddWidget));
    super::run(&mut app, Command::AddWidget);
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Widget);
    assert_eq!(crate::editing::widgets::layout(&app).instances.len(), 7);
    app.texts
        .insert(crate::actions::FieldId::Palette, "on battery".into());
    let results = crate::search::results(&app);
    let i = results
        .iter()
        .position(|e| e.id == "setting:pause_on_battery")
        .unwrap();
    super::run(&mut app, Command::Search(i));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Performance);
    assert!(
        DocId::ALL
            .into_iter()
            .all(|id| app.docs.doc(id).path.is_none())
    );
}

#[test]
fn windows_as_is_is_explicit_and_escape_leaves_the_add_page() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::run(&mut app, Command::Open(Page::Windows));
    for mode in ["default", "round", "small", "square"] {
        let built = super::build(&app, &mut ui.text);
        let expected = serde_json::Value::String(mode.into());
        let action = dropdown_option(&built, "/panel/windows/corners", |value| value == &expected);
        app.run(action);
        assert_eq!(app.docs.doc(DocId::Config).raw.pointer("/look/windows/corners"), Some(&expected));
    }
    let built = super::build(&app, &mut ui.text);
    let action = dropdown_option(&built, "/panel/windows/corners", serde_json::Value::is_null);
    app.run(action);
    assert_eq!(
        app.docs
            .doc(DocId::Config)
            .raw
            .pointer("/look/windows/corners"),
        Some(&serde_json::Value::Null)
    );
    super::run(&mut app, Command::Open(Page::AddWallpaper));
    app.key_with(0x1B, (false, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Wallpapers);
    assert!(app.overlay.is_none());
    assert!(!app.quit);
    let city =
        crate::actions::FieldId::Text(DocId::Widgets, "/instances/0/settings/zones/0/tz".into());
    assert_eq!(
        super::field_initial(&app, &city).as_deref(),
        Some("America/New_York")
    );
}

#[test]
fn snippets_are_added_and_keep_their_lines_and_their_own_shorts() {
    use crate::actions::{Edit, FieldId, Panel};
    use crate::docs::Docs;
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::run(&mut app, Command::Open(Page::BarPanel));
    app.nav.panel = Some(Panel::Start);
    for _ in 0..2 {
        super::run(&mut app, Command::AddSnippet);
    }
    let set = |app: &mut App, field: &str, text: serde_json::Value| {
        app.set(&Edit::new(DocId::Bars, format!("/launcher/snippets/{field}"), "Text"), text);
    };
    set(&mut app, "0/text", json!("Best,\nSnowy\n"));
    set(&mut app, "0/short", json!(" ;b ye "));
    set(&mut app, "1/short", json!(";BYE"));
    set(&mut app, "1/name", json!("new snippet"));
    set(&mut app, "1/name", serde_json::Value::Null);
    let kept = |docs: &Docs| docs.doc(DocId::Bars).raw["launcher"]["snippets"].clone();
    assert_eq!(
        kept(&app.docs),
        json!([
            { "name": "New snippet", "text": "Best,\nSnowy\n", "short": ";bye" },
            { "name": "New snippet 2", "text": "" }
        ])
    );
    set(&mut app, "0/short", serde_json::Value::Null);
    assert_eq!(kept(&app.docs)[0], json!({ "name": "New snippet", "text": "Best,\nSnowy\n" }));
    // The one just added shows its fields.
    let built = super::build(&app, &mut ui.text);
    let field = Action::Field(FieldId::Text(DocId::Bars, "/launcher/snippets/1/text".into()));
    assert!(built.targets.iter().any(|t| t.action == field));
}

#[test]
fn keyboard_can_reorder_menu_items_without_removing_them() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::run(&mut app, Command::Open(Page::DesktopMenu));
    let built = super::build(&app, &mut ui.text);
    app.frame.targets = built.targets;
    app.input.focus = Some(super::lists::row_key(&super::SortList::Menu, 0));
    app.key_with(0x28, (false, false, true));
    let items = app
        .get(DocId::Config, "/desktop_menu/items")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert_eq!(items[0], json!("sort"));
    assert_eq!(items[1], json!("view"));
    assert_eq!(
        items.len(),
        glaze_config::desktop_menu::default_items().len()
    );
    assert_eq!(
        app.input.focus,
        Some(super::lists::row_key(&super::SortList::Menu, 1))
    );
}

#[test]
fn a_list_drag_writes_once_on_drop_and_is_one_undo_step() {
    use glaze_ui::{Button, Event, Point, Pointer};
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.size.1 = 1400;
    super::run(&mut app, Command::Open(Page::DesktopMenu));
    let before = app.docs.doc(DocId::Config).raw.clone();
    let built = super::build(&app, &mut ui.text);
    let handle = built
        .targets
        .iter()
        .find(|t| t.action == Action::Panel(Command::SortHandle(super::SortList::Menu, 0)))
        .unwrap()
        .rect;
    let destination = built
        .targets
        .iter()
        .find(|t| t.action == Action::Panel(Command::SortRow(super::SortList::Menu, 2)))
        .unwrap()
        .rect;
    let pointer = |r: glaze_ui::Rect| Pointer {
        at: Point::new((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0),
        screen: (0, 0),
    };
    app.frame.targets = built.targets;
    app.event(Event::Press(pointer(handle), Button::Left));
    app.event(Event::Move(pointer(destination)));
    assert_eq!(
        app.docs.doc(DocId::Config).raw,
        before,
        "moving only paints the insertion marker"
    );
    assert_eq!(app.docs.undo_count(), 0);
    app.event(Event::Release(pointer(destination), Button::Left));
    let items = app
        .get(DocId::Config, "/desktop_menu/items")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(
        &items[..3],
        &[json!("sort"), json!("refresh"), json!("view")]
    );
    assert_eq!(app.docs.undo_count(), 1);
    app.run(Action::Undo);
    assert_eq!(app.docs.doc(DocId::Config).raw, before);
}

#[test]
fn sorting_modules_keeps_the_editor_on_the_same_module_and_removing_closes_it() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.monitors.truncate(1);
    app.nav.module = Some(crate::actions::Slot {
        bar: crate::actions::Bar::Top,
        list: "right",
        index: 0,
    });
    let list = super::SortList::Modules(crate::actions::Bar::Top, "right");
    let before = app.get(DocId::Bars, "/top/right/0").cloned().unwrap();
    super::lists::reorder(&mut app, &list, 0, 1);
    assert_eq!(app.nav.module.as_ref().unwrap().index, 1);
    assert_eq!(app.get(DocId::Bars, "/top/right/1"), Some(&before));
    super::lists::remove(&mut app, &list, 1);
    assert!(app.nav.module.is_none());
}

#[test]
fn save_failures_are_visible_on_the_affected_page_and_clear_after_a_valid_edit() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::run(&mut app, Command::Open(Page::Performance));
    let edit = crate::actions::Edit::new(DocId::Config, "/engine/fps", "Frame rate");
    app.run(Action::Set(edit.clone(), json!("invalid")));
    assert!(matches!(app.docs.saved, crate::docs::Saved::Failed(_)));
    let built = super::build(&app, &mut ui.text);
    assert!(
        built
            .targets
            .iter()
            .any(|t| t.action == Action::Panel(Command::RetryDoc(DocId::Config)))
    );
    assert!(
        !built
            .targets
            .iter()
            .any(|t| t.action == Action::StartOver(DocId::Config))
    );
    app.run(Action::Set(edit, json!(60)));
    assert!(app.panel.as_ref().unwrap().save_errors.borrow().is_empty());
    let built = super::build(&app, &mut ui.text);
    assert!(
        !built
            .targets
            .iter()
            .any(|t| t.action == Action::StartOver(DocId::Config))
    );
}

#[test]
fn display_navigation_and_home_shortcuts_do_not_edit_the_desktop() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.docs.edit("Split displays", &[crate::docs::Op {
        doc: DocId::Studio, path: "/split_bars".into(), value: Some(json!(true)),
    }]).unwrap();
    for page in [Page::Widgets, Page::Bars] {
        super::run(&mut app, Command::Open(page));
        let built = super::build(&app, &mut ui.text);
        assert!(
            built
                .targets
                .iter()
                .any(|t| t.action == Action::Panel(Command::Display(1)))
        );
    }
    let before = app.docs.version;
    super::run(&mut app, Command::Display(1));
    assert_eq!(app.nav.display, 1);
    app.key_with(0x30, (true, false, false));
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Root);
    assert_eq!(app.docs.version, before);
    app.monitors.truncate(1);
    app.nav.display = 0;
    super::run(&mut app, Command::Open(Page::Widgets));
    assert!(
        !super::build(&app, &mut ui.text)
            .targets
            .iter()
            .any(|t| matches!(t.action, Action::Panel(Command::Display(_))))
    );
}

#[test]
fn built_in_wallpaper_fit_requires_an_explicit_copy() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let index = app
        .library
        .items
        .iter()
        .position(|w| !w.editable() && w.kind.is_some_and(crate::library::Kind::uses_fit))
        .unwrap();
    super::run(&mut app, Command::Wallpaper(index));
    let built = super::build(&app, &mut ui.text);
    // The copy is offered in the details' "…" menu.
    assert!(built.targets.iter().any(|t| matches!(&t.action, Action::Menu(items)
        if items.iter().any(|item| matches!(item, crate::actions::MenuItem::Item { action, .. } if *action == Action::CopyWallpaper(index))))));
    assert!(
        !built.targets.iter().any(
            |t| matches!(&t.action,Action::Set(edit,_) if edit.path.ends_with("/wallpaper/fit"))
        )
    );
}

#[test]
fn first_run_stays_in_the_panel_and_finishes_through_its_footer() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::run(&mut app, Command::Open(Page::FirstRun));
    let built = super::build(&app, &mut ui.text);
    assert!(
        built
            .targets
            .iter()
            .any(|t| t.action == Action::FirstRunNext)
    );
    app.run(Action::FirstRunPick(0));
    app.run(Action::FirstRunNext);
    assert!(matches!(
        app.overlay,
        Some(crate::app::Overlay::FirstRun { step: super::first_run::TASKBAR, .. })
    ));
    app.run(Action::FirstRunTaskbar(1));
    app.run(Action::FirstRunNext);
    assert!(matches!(
        app.overlay,
        Some(crate::app::Overlay::FirstRun { step: super::first_run::LOOK, .. })
    ));
    // Keeping Windows' taskbar skips the bar steps: look, wallpaper, extras, the question about
    // reports in a build that can send them, then done.
    for _ in 0..4 + usize::from(glaze_telemetry::available()) {
        app.run(Action::FirstRunNext);
    }
    assert_eq!(app.panel.as_ref().unwrap().page, Page::Root);
    assert_eq!(
        app.get(DocId::Studio, "/first_run_done"),
        Some(&json!(true))
    );
    assert_eq!(app.get(DocId::Studio, "/onboarding_revision"), Some(&json!(glaze_config::ONBOARDING_REVISION)));
    assert!(
        DocId::ALL
            .into_iter()
            .all(|id| app.docs.doc(id).path.is_none())
    );
}

#[test]
fn history_summarizes_the_whole_coalesced_style_change_and_fields_ignore_typed_cache() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    super::history::observe(&app);
    app.run(Action::SetStyle(Some(glaze_config::look::Style::Solid)));
    app.run(Action::SetStyle(Some(glaze_config::look::Style::Fluent)));
    assert_eq!(
        app.panel
            .as_ref()
            .unwrap()
            .history
            .borrow()
            .entries
            .last()
            .unwrap()
            .summary,
        "Look: Liquid → Fluent"
    );
    let field =
        crate::actions::FieldId::Text(DocId::Widgets, "/instances/0/settings/zones/0/tz".into());
    app.texts.insert(field.clone(), "just-typed text".into());
    assert_eq!(
        super::field_initial(&app, &field).as_deref(),
        Some("America/New_York")
    );
}

#[test]
fn custom_module_interval_text_is_saved_as_a_number() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.run(Action::Set(
        crate::actions::Edit::new(DocId::Bars, "/modules/custom:example/command", "Program"),
        json!("example.exe"),
    ));
    app.run(Action::Set(
        crate::actions::Edit::new(DocId::Bars, "/modules/custom:example/interval", "Run every"),
        json!("60"),
    ));
    assert_eq!(
        app.get(DocId::Bars, "/modules/custom:example/interval"),
        Some(&json!(60.0)),
        "{:?}",
        app.docs.saved
    );
}

#[test]
fn moving_a_module_between_bars_and_disconnect_are_single_undo_steps() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.nav.module = Some(crate::actions::Slot {
        bar: crate::actions::Bar::Top,
        list: "right",
        index: 0,
    });
    let before = app.docs.doc(DocId::Bars).raw.clone();
    super::run(
        &mut app,
        Command::MoveModuleTo(crate::actions::Bar::Dock, "left"),
    );
    assert_eq!(app.docs.undo_count(), 1);
    assert_eq!(
        app.nav.module.as_ref().unwrap().bar,
        crate::actions::Bar::Dock
    );
    app.run(Action::Undo);
    assert_eq!(app.docs.doc(DocId::Bars).raw, before);
    let mut widgets = app.docs.doc(DocId::Widgets).raw.clone();
    let mut face = widgets["instances"][0].clone();
    face["instance"] = json!("t3-agents-1");
    face["widget"] = json!("t3--agents");
    face["cell"] = json!([10, 10]);
    widgets["instances"].as_array_mut().unwrap().push(face);
    let mut bars = before;
    for (bar, zone) in [("top", "left"), ("dock", "right")] {
        let mut modules = app
            .get(DocId::Bars, &format!("/{bar}/{zone}"))
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        modules.push(json!("custom:t3--status"));
        if !bars[bar].is_object() {
            bars[bar] = json!({});
        }
        bars[bar][zone] = json!(modules);
    }
    app.docs = crate::docs::Docs::fixture([
        &app.docs.doc(DocId::Config).raw.to_string(),
        &bars.to_string(),
        &widgets.to_string(),
        "{}",
    ]);
    assert!(app.docs.doc(DocId::Bars).error.is_none());
    assert!(app.docs.doc(DocId::Widgets).error.is_none());
    super::run(&mut app, Command::Disconnect("t3".into()));
    assert!(app.plugins.preferences.disabled.contains("t3"));
    assert_eq!(app.docs.undo_count(), 1);
    assert_eq!(
        app.get(DocId::Widgets, "/instances")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        widgets["instances"].as_array().unwrap().len() - 1
    );
    for pointer in ["/top/left", "/dock/right"] {
        assert!(
            !app.get(DocId::Bars, pointer)
                .unwrap()
                .as_array()
                .unwrap()
                .contains(&json!("custom:t3--status"))
        );
    }
    app.run(Action::Undo);
    assert!(!app.plugins.preferences.disabled.contains("t3"));
    assert_eq!(app.docs.doc(DocId::Widgets).raw, widgets);
    assert_eq!(app.docs.doc(DocId::Bars).raw, bars);
}

#[test]
fn style_specimens_ignore_the_current_material_and_native_windows_are_distinct() {
    use glaze_ui::Rect;
    use glaze_ui::controls::Builder;
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let render_material = |app: &App, text: &mut glaze_ui::Text| {
        let mut b = Builder::new(text, &app.theme.palette, &app.theme.ty, 1.0, &app.input);
        super::specimens::material(
            app,
            &mut b,
            Rect::new(0.0, 0.0, 160.0, 100.0),
            glaze_config::look::Style::Fluent,
        );
        b.list.ops
    };
    let before = render_material(&app, &mut ui.text);
    app.docs
        .edit(
            "Current material",
            &[crate::docs::Op {
                doc: DocId::Config,
                path: "/look/material/clarity".into(),
                value: Some(json!(1.0)),
            }],
        )
        .unwrap();
    assert_eq!(render_material(&app, &mut ui.text), before);
    let window = |look, text: &mut glaze_ui::Text| {
        let mut b = Builder::new(text, &app.theme.palette, &app.theme.ty, 1.0, &app.input);
        super::specimens::window(&app, &mut b, Rect::new(0.0, 0.0, 160.0, 100.0), look);
        b.list.ops
    };
    assert_ne!(window(0, &mut ui.text), window(1, &mut ui.text));
}

#[test]
fn unreadable_history_cannot_be_cleared_by_an_older_reader() {
    let ui = Ui::new().unwrap();
    let app = app(&ui, true);
    super::history::observe(&app);
    let count = app.panel.as_ref().unwrap().history.borrow().entries.len();
    app.panel.as_ref().unwrap().history.borrow_mut().error = Some(crate::docs::NEWER.into());
    super::history::clear(&app);
    let history = app.panel.as_ref().unwrap().history.borrow();
    assert_eq!(history.error.as_deref(), Some(crate::docs::NEWER));
    assert_eq!(history.entries.len(), count);
}

/// Edit mode is asked for, not entered, by pages: the window's loop does the Win32 part. While
/// editing, Done and Esc ask to leave instead of closing Studio, and the panel shows its places.
#[test]
fn edit_mode_requests_and_leaves_without_quitting() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.panel.as_mut().unwrap().windowed = true;
    super::run(&mut app, Command::Open(Page::Widgets));
    super::run(&mut app, Command::EditDesktop(true));
    assert_eq!(app.panel.as_mut().unwrap().edit_request.take(), Some(true));
    // What the loop does once the window has become the panel.
    let state = app.panel.as_mut().unwrap();
    state.windowed = false;
    state.editing = true;
    let built = super::build(&app, &mut ui.text);
    for place in ["Wallpaper", "Look", "Widgets", "Bars"] {
        assert!(built.list.hits.iter().any(|hit| hit.label.as_ref() == format!("Edit: {place}")), "{place} is a place to edit");
    }
    super::run(&mut app, Command::Done);
    assert!(!app.quit, "Done leaves edit mode, not Studio");
    assert_eq!(app.panel.as_mut().unwrap().edit_request.take(), Some(false));
    assert!(super::on_key(&mut app, 0x1B, (false, false, false)));
    assert_eq!(app.panel.as_mut().unwrap().edit_request.take(), Some(false));
    // A deeper page goes back first.
    super::run(&mut app, Command::Open(Page::Widget));
    app.nav.widget = Some("clock-1".into());
    super::on_key(&mut app, 0x1B, (false, false, false));
    assert_eq!(app.panel.as_ref().unwrap().edit_request, None);
}

/// An installed plugin that isn't set up offers no widgets in the gallery or search; once it
/// runs, it does. Connections still lists it, as the place to set it up.
#[test]
fn plugin_widgets_appear_only_once_the_plugin_is_set_up() {
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.plugins.installed.push(glaze_widgets::manifest::PluginManifest::parse(
        &json!({"id":"discord","name":"Discord","version":"1.0.0","component":"fixture.wasm","api":"0.1"}).to_string(), "discord").unwrap());
    let id = "discord--status";
    let manifest = glaze_widgets::manifest::WidgetManifest::parse(
        &json!({"id": id, "name": "Discord · Status", "size": {"default": [3, 2]}, "settings": []}).to_string(), id).unwrap();
    app.registry.widgets.insert(id.into(), glaze_widgets::registry::Installed { manifest });
    let offered = |app: &mut App, ui: &mut Ui| {
        super::run(app, Command::Open(Page::AddWidget));
        let built = super::build(app, &mut ui.text);
        // The card is named for its face; the plugin heads its section.
        let in_gallery = built.list.hits.iter().any(|hit| hit.label.trim() == "Status");
        app.texts.insert(crate::actions::FieldId::Palette, "Discord".into());
        let in_search = crate::search::results(app).iter().any(|entry| entry.action == Action::AddWidget(id.into()));
        (in_gallery, in_search)
    };
    assert_eq!(offered(&mut app, &mut ui), (false, false));
    super::run(&mut app, Command::Open(Page::Connections));
    let built = super::build(&app, &mut ui.text);
    assert!(built.list.hits.iter().any(|hit| hit.label.starts_with("Discord")), "Connections lists it to set up");
    app.plugins.snapshot.plugins.insert("discord".into(), glaze_widgets::plugin_manager::Metrics { status: "Live".into(), ..Default::default() });
    assert_eq!(offered(&mut app, &mut ui), (true, true));
}

#[test]
fn the_launcher_opens_one_setting() {
    let mut ui = Ui::new().unwrap();
    let mut app = crate::goldens::window_app(true, &ui, (1000, 700));
    let asked = |id: &str| crate::setting_index(["--no-activate".into(), "--setting".into(), id.into()].into_iter());
    assert_eq!(asked("no-such-setting"), None);
    let id = crate::settings::SETTINGS[asked("dock_size").unwrap()].id;
    // Also before the first steps are done, and it stays there.
    super::run(&mut app, Command::Open(Page::FirstRun));
    super::editors::open_setting(&mut app, id);
    super::after_action(&mut app);
    assert_eq!(super::current_page(&app), Page::Dock);
    crate::view::build(&app, &mut ui);
    assert!(app.anchors.borrow().contains_key(id));
}

/// Found by name, a setting scrolls into view: its page says where it is.
#[test]
fn every_setting_has_a_place_to_scroll_to() {
    use crate::settings::{SETTINGS, Setting};
    let mut ui = Ui::new().unwrap();
    let mut app = crate::goldens::window_app(true, &ui, (1000, 700));
    let mut missing = Vec::new();
    for (i, first) in SETTINGS.iter().enumerate() {
        if SETTINGS[..i].iter().any(|s| s.place == first.place) {
            continue;
        }
        app.anchors.borrow_mut().clear();
        super::editors::open_setting(&mut app, first.id);
        super::after_action(&mut app);
        crate::view::build(&app, &mut ui);
        let anchors = app.anchors.borrow();
        let shown = |id: &str| anchors.contains_key(id) || Setting::waits_for(id).is_some_and(|id| anchors.contains_key(id));
        missing.extend(SETTINGS.iter().filter(|s| s.place == first.place && !shown(s.id)).map(|s| s.id));
    }
    // These two have no row in a build that can't send reports.
    missing.retain(|id| glaze_telemetry::available() || !matches!(*id, "reports" | "forget"));
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn settings_links_and_search_reach_their_controls() {
    use crate::actions::{FieldId, Section};
    let mut ui = Ui::new().unwrap();
    let mut app = crate::goldens::window_app(true, &ui, (1000, 700));
    assert_eq!(crate::settings_section(["--settings".into()].into_iter()), Some(Section::General));
    for (name, section, query, id) in [
        ("time", Section::Time, "12 hour", "hours"),
        ("calendar", Section::Time, "am pm", "hours"),
        ("time", Section::Time, "islamic calendar", "hijri"),
        ("time", Section::Time, "first day", "calendar_first_day"),
        ("capture", Section::Capture, "screenshot", "capture_shortcuts"),
        ("capture", Section::Capture, "print screen", "capture_shortcuts"),
        ("privacy", Section::Privacy, "tracking", "usage"),
        ("performance", Section::Performance, "idle", "idle_fps"),
        ("files", Section::Files, "hidden files", "hidden"),
        ("replace", Section::Replace, "task manager", "replace_tasks"),
        ("arrange", Section::Arrange, "fancyzones", "arrange_zones"),
        ("tiling", Section::Arrange, "hyprland", "tiling"),
        ("replace", Section::Replace, "replace windows apps", "replace_all"),
        ("extras", Section::Extras, "jiggle", "booby_mode"),
        ("assistant", Section::Assistant, "ollama", "assistant"),
        ("backup", Section::Backup, "export", "setup_file"),
    ] {
        assert_eq!(crate::settings_section(["--settings".into(), name.into()].into_iter()), Some(section));
        crate::open_settings(&mut app, section);
        assert_eq!(super::current_page(&app), super::editors::section_page(section));
        super::run(&mut app, Command::Open(Page::Root));
        app.texts.insert(FieldId::Palette, query.into());
        let i = crate::search::results(&app).iter().position(|r| r.id == format!("setting:{id}"))
            .unwrap_or_else(|| panic!("Missing {query}"));
        super::run(&mut app, Command::Search(i));
        assert_eq!(super::current_page(&app), super::editors::section_page(section));
        let built = crate::view::build(&app, &mut ui);
        assert!(app.anchors.borrow().contains_key(id), "{query}");
        if section == Section::Privacy && !glaze_telemetry::available() {
            assert_eq!(built.list.hits.iter().filter(|h| h.role == glaze_ui::Role::Switch && !h.enabled).count(), 2);
            assert!(!crate::search::toggle(&mut app, i));
        }
    }
}

#[test]
fn one_switch_puts_glaze_in_place_of_windows_and_takes_it_back() {
    let ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    let before = app.docs.doc(DocId::Config).raw.clone();
    super::run(&mut app, Command::ReplaceAll(true));
    let config: glaze_config::Config = serde_json::from_value(app.docs.doc(DocId::Config).raw.clone()).unwrap();
    let mut replace = config.replace;
    assert!(!replace.file_dialogs);
    assert!(app.docs.doc(DocId::Config).raw.pointer("/replace/file_dialogs").is_none());
    replace.read_studio(&app.docs.doc(DocId::Studio).raw);
    let glaze_config::Replace { tasks, settings, search, notes, photos, media, calculator, clock, switcher, volume, file_dialogs } = replace;
    assert!(file_dialogs);
    assert!([tasks, settings, search, notes, photos, media, calculator, clock, switcher, volume].iter().all(|on| *on));
    assert!(config.experimental.files_default && config.capture.shortcuts);
    app.docs.edit("Studio preference", &[crate::docs::Op {
        doc: DocId::Studio, path: "/split_bars".into(), value: Some(json!(true)),
    }]).unwrap();
    app.docs.undo().unwrap();
    assert_eq!(app.docs.doc(DocId::Config).raw, before);
    assert!(app.docs.split_bars());
    assert!(app.docs.doc(DocId::Studio).raw.pointer("/replace/file_dialogs").is_none());
    app.docs.redo().unwrap();
    assert!(super::editors::replaces_all(&app));
    super::run(&mut app, Command::ReplaceAll(false));
    assert!(app.docs.doc(DocId::Studio).raw.pointer("/replace/file_dialogs").is_none());
}

#[test]
fn a_new_installation_starts_with_glazes_apps_and_a_set_up_one_is_left_alone() {
    let ui = Ui::new().unwrap();
    for (studio, new) in [("{}", true), (r#"{"first_run_done":true}"#, false), (r#"{"onboarding_revision":1}"#, false)] {
        let mut app = app(&ui, true);
        app.docs = crate::docs::Docs::fixture(["{}", "{}", "{}", studio]);
        super::editors::replace_from_the_start(&mut app);
        assert_eq!(super::editors::replaces_all(&app), new, "{studio}");
        assert!(app.get(DocId::Studio, "/replace/file_dialogs").and_then(serde_json::Value::as_bool) != Some(true));
    }
}

#[test]
fn settings_preserve_windows_defaults_and_slider_grab_point() {
    use glaze_ui::{Button, Event, Point, Pointer, controls::Behavior};
    let mut ui = Ui::new().unwrap();
    let mut app = app(&ui, true);
    app.size.1 = 1400;
    super::run(&mut app, Command::Open(Page::Performance));
    let built = super::build(&app, &mut ui.text);
    app.run(dropdown_option(&built, "/system/game_mode", |v| v == false));
    assert_eq!(app.get(DocId::Config, "/system/game_mode"), Some(&json!(false)));
    app.run(dropdown_option(&built, "/system/game_mode", |v| v.is_null()));
    assert!(app.docs.doc(DocId::Config).raw.pointer("/system/game_mode").is_none());
    app.set(&crate::actions::Edit::new(DocId::Config, "/engine/fps", "Cap"), json!(180));
    let built = super::build(&app, &mut ui.text);
    let track = built.targets.iter().find_map(|t| match (&t.action, &t.behavior) {
        (Action::Slider(e), Behavior::Slider { track, .. }) if e.path.as_ref() == "/engine/fps" => Some(*track),
        _ => None,
    }).unwrap();
    app.frame.targets = built.targets;
    for (x, expected) in [(track.left + track.width() * 179.0 / 359.0 + 5.0, 180), (track.right, 360)] {
        let p = Pointer { at: Point::new(x, (track.top + track.bottom) / 2.0), screen: (0, 0) };
        app.event(Event::Press(p, Button::Left));
        app.event(Event::Release(p, Button::Left));
        assert_eq!(app.get(DocId::Config, "/engine/fps"), Some(&json!(expected)));
    }
}
