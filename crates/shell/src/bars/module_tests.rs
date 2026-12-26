//! The modules with the user's own text, graphs, limits and places, and the dock's marks.
use super::readings::{Drive, Keys, Timer, Weather};
use super::tests::{apps, model};
use super::*;
use glaze_bars::style::{Family as BarFamily, NativeStyle, Scheme};
use glaze_ui::{DisplayList, Op, Rgba, render};

const GB: u64 = 1 << 30;

/// A PC where everything has something to say.
fn busy() -> services::Model {
    let mut model = model();
    model.window_title = "Trip to Lisbon — Notes".into();
    model.app_name = "Notes".into();
    model.stats = Some(providers::system::Stats {
        cpu: 42.0,
        memory: providers::system::Memory { used: 23 * GB, total: 32 * GB },
    });
    model.media = Some(providers::media::MediaInfo {
        title: "A Quiet Place".into(),
        artist: "Hania Rani".into(),
        app: "Music".into(),
        playing: true,
    });
    model.network = Some(providers::network::NetworkInfo {
        kind: providers::network::Kind::Wifi,
        name: Some("Studio".into()),
        signal: Some(80),
    });
    model.battery = Some(providers::system::Battery { percent: 64, charging: false });
    model.trash_full = true;
    let more = &mut model.more;
    more.gpu = Some(97.0);
    more.microphone = Some(providers::audio::Volume { level: 0.8, muted: true });
    more.drives = vec![
        Drive { letter: 'C', free: 84 * GB, total: 931 * GB },
        Drive { letter: 'D', free: 1230 * GB, total: 1862 * GB },
    ];
    more.weather = Some(Weather {
        temperature: 18.4,
        feels: 17.0,
        high: Some(21.0),
        low: Some(12.0),
        rain: Some(30.0),
        humidity: 62.0,
        wind: "14 km/h".into(),
        sky: "Partly cloudy".into(),
        symbol: "partly-cloudy-day".into(),
        place: "Lisbon".into(),
        ..Default::default()
    });
    more.brightness = Some(70);
    more.bluetooth = Some(true);
    more.dnd = Some(false);
    more.awake = true;
    more.dark = true;
    more.keys = Keys { caps: true };
    more.in_use = vec![providers::privacy::InUse { app: "Zoom".into(), camera: true, microphone: true }];
    more.spectrum = (0..readings::BANDS).map(|i| 0.15 + 0.8 * ((i as f32 * 1.7).sin().abs())).collect();
    for i in 0..readings::PAST {
        let wave = |phase: f64| 45.0 + 35.0 * (i as f64 * 0.45 + phase).sin();
        readings::Past::push(&mut more.past.cpu, wave(0.0));
        readings::Past::push(&mut more.past.memory, 60.0 + 0.4 * i as f64);
        readings::Past::push(&mut more.past.gpu, wave(2.0));
    }
    more.running = apps();
    more.running.retain(|a| !a.windows.is_empty());
    model
}

fn parse(json: &str) -> BarsConfig {
    let mut config = BarsConfig::parse(json).unwrap();
    config.resolve(Vec::new);
    config
}

fn tokens(config: &BarsConfig) -> look::Tokens {
    look::Tokens::resolve(&config.top.look, &Appearance::default(), &crate::flyouts::look::fixed_system())
}

fn top(config: &BarsConfig, model: &services::Model, tokens: &look::Tokens, width: u32) -> view::Frame {
    let mut ui = Ui::new().unwrap();
    view::top(width, config, model, tokens, 1.0, &mut ui, &mut Default::default(), None)
}

fn texts(frame: &view::Frame) -> Vec<(String, Rgba)> {
    let text = |op: &Op| match op {
        Op::Text { text, color, .. } => Some((text.to_string(), *color)),
        _ => None,
    };
    frame.list.ops.iter().filter_map(text).collect()
}

fn hit(frame: &view::Frame, module: Module) -> Rect {
    let at = frame
        .targets
        .iter()
        .position(|t| matches!(t, Target::Module(ModuleRef::Builtin(m)) if *m == module))
        .unwrap_or_else(|| panic!("{module:?} is missing"));
    frame.list.hits.iter().find(|h| h.id as usize == at + 1).unwrap().rect
}

#[test]
fn modules_say_what_the_user_wrote_and_turn_at_their_limits() {
    let model = busy();
    let config = parse(
        r#"{
            "top": { "left": ["cpu", "gpu"], "center": [], "right": ["disk", "volume", "clock", "weather"] },
            "modules": {
                "cpu": { "format": "CPU {percent}", "tooltip": "{percent} busy", "warn": 40 },
                "disk": { "drive": "d", "format": "{drive} {free}" },
                "volume": { "show": "text" },
                "clock": { "show": "icon" },
                "weather": { "format": "{temp} {sky} in {place}", "max": 60 }
            }
        }"#,
    );
    let tokens = tokens(&config);
    let c = tokens.theme.color;
    let frame = top(&config, &model, &tokens, 1280);
    let texts = texts(&frame);
    let said = |text: &str| texts.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("{text:?} in {texts:?}")).1;
    assert_eq!(said("CPU "), c.secondary, "what was typed stays quiet");
    assert_eq!(said("42%"), c.warning, "past the user's own limit");
    assert_eq!(said("97%"), c.warning, "graphics keep the built-in ones");
    said("D:");
    said("1.2 TB");
    said("50%");
    assert!(!texts.iter().any(|(t, _)| t.contains("24")), "the clock is an icon alone: {texts:?}");
    assert!(hit(&frame, Module::Weather).width() <= 60.0 + 16.0 + 6.0 + 12.0 + 1.0, "no wider than asked");
    assert!(frame.list.hits.iter().any(|h| h.label.as_ref() == "42% busy"));
}

#[test]
fn quiet_modules_only_show_up_when_they_have_something_to_say() {
    let quiet = r#"{ "top": { "left": [], "center": [], "right": ["cpu", "trash", "dnd", "microphone", "timer", "visualizer", "clock"] },
        "modules": { "cpu": {"quiet": true}, "trash": {"quiet": true}, "dnd": {"quiet": true}, "microphone": {"quiet": true},
                     "timer": {"quiet": true}, "visualizer": {"quiet": true} } }"#;
    let config = parse(quiet);
    let tokens = tokens(&config);
    let shown = |model: &services::Model| {
        top(&config, model, &tokens, 1280)
            .targets
            .into_iter()
            .map(|t| match t {
                Target::Module(ModuleRef::Builtin(m)) => m,
                t => panic!("{t:?}"),
            })
            .collect::<Vec<_>>()
    };
    let mut model = busy();
    assert_eq!(shown(&model), [Module::Trash, Module::Microphone, Module::Visualizer, Module::Clock]);
    model.stats.as_mut().unwrap().cpu = 91.0;
    model.trash_full = false;
    model.more.dnd = Some(true);
    model.more.microphone.as_mut().unwrap().muted = false;
    model.more.spectrum.clear();
    model.more.timer = Some(Timer::start("", Duration::from_secs(300), Instant::now()));
    assert_eq!(shown(&model), [Module::Cpu, Module::Dnd, Module::Timer, Module::Clock]);
}

#[test]
fn a_fold_hides_what_lies_between_it_and_the_middle_until_it_is_opened() {
    let config = parse(
        r#"{ "top": { "left": ["start", "fold", "app", "window"], "center": ["clock"], "right": ["volume", "network", "power"] } }"#,
    );
    let mut tokens = tokens(&config);
    let modules = |tokens: &look::Tokens| {
        let frame = top(&config, &busy(), tokens, 1280);
        frame.targets.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(" ")
    };
    let folded = modules(&tokens);
    for (name, shown) in [("Start", true), ("Fold", true), ("App", false), ("Window", false), ("Clock", true), ("Volume", true)] {
        assert_eq!(folded.contains(name), shown, "{name}: {folded}");
    }
    tokens.unfolded = true;
    assert!(modules(&tokens).contains("Window"));

    let right = parse(r#"{ "top": { "left": [], "center": [], "right": ["volume", "|", "network", "fold", "power"] } }"#);
    let mut tokens = self::tokens(&right);
    let frame = top(&right, &busy(), &tokens, 1280);
    assert_eq!(frame.targets.len(), 2, "the arrow and what follows it: {:?}", frame.targets);
    let arrow = hit(&frame, Module::Fold);
    tokens.unfolded = true;
    let frame = top(&right, &busy(), &tokens, 1280);
    assert_eq!(frame.targets.len(), 4);
    assert_eq!(hit(&frame, Module::Fold), arrow, "the arrow stays under the pointer");
}

#[test]
fn a_narrow_bar_sits_where_it_is_asked_to() {
    let left = |align: &str| {
        let config = parse(&format!(
            r#"{{ "top": {{ "layout": "floating", "margin": 8, "width": 400, "align": "{align}", "left": ["start"], "center": [], "right": [] }} }}"#
        ));
        top(&config, &busy(), &tokens(&config), 1280).shapes[0].0
    };
    let at = ["start", "center", "end"].map(|align| (left(align).left, left(align).right));
    assert_eq!(at, [(8.0, 408.0), (440.0, 840.0), (872.0, 1272.0)]);
}

#[test]
fn a_button_of_the_users_own_needs_no_command() {
    let config = parse(
        r#"{ "top": { "left": ["custom:mail"], "center": [], "right": [] },
            "modules": { "custom:mail": { "text": "Mail", "icon": "message", "click": { "left": { "run": "lock" } } } } }"#,
    );
    let frame = top(&config, &busy(), &tokens(&config), 800);
    assert_eq!(texts(&frame)[0].0, "Mail");
    assert!(frame.list.ops.iter().any(|op| matches!(op, Op::Icon { icon: glaze_ui::icons::Icon::Message, .. })));
}

/// Rows of bars and docks on one plain ground, for the pictures.
#[derive(Default)]
struct Sheet {
    list: DisplayList,
    height: f32,
}

impl Sheet {
    fn add(&mut self, frame: view::Frame) {
        self.list.ops.extend(frame.list.translated(12.0, self.height + 12.0).ops);
        self.height += frame.size.1 as f32 + 12.0;
    }

    fn check(mut self, name: &str, width: f32, ground: Rgba) {
        let size = (width + 24.0, self.height + 12.0);
        self.list.ops.insert(0, Op::Fill { rect: Rect::new(0.0, 0.0, size.0, size.1), radius: 0.0, color: ground });
        let mut ui = Ui::new().unwrap();
        let image = render(&mut ui, &self.list, size.0 as u32, size.1 as u32).unwrap();
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/bars");
        glaze_ui::golden::check(&image, &golden.join(format!("{name}.png"))).unwrap();
    }
}

#[test]
fn every_module_and_graph_matches_its_picture() {
    for (name, scheme, ground) in [("dark", Scheme::Dark, 0.22), ("light", Scheme::Light, 0.78)] {
        let mut sheet = Sheet::default();
        for bar in [
            // As designed.
            r#"{ "top": { "left": ["cpu", "memory", "gpu", "disk", "uptime"], "center": ["weather"], "right": ["timer", "microphone", "brightness", "bluetooth", "dnd", "awake", "theme", "privacy", "keys", "trash", "desktop"] } }"#,
            // Each graph.
            r#"{ "top": { "left": ["cpu", "memory", "gpu"], "center": ["visualizer"], "right": ["battery", "disk", "volume", "stats"] },
                "modules": { "cpu": {"graph": "line"}, "memory": {"graph": "bars"}, "gpu": {"graph": "ring"}, "battery": {"graph": "ring"},
                             "disk": {"graph": "level", "show": "icon"}, "volume": {"graph": "level"}, "stats": {"graph": "line", "show": "icon"} } }"#,
            // The user's own text.
            r#"{ "top": { "left": ["windows", "|", "app"], "center": ["media"], "right": ["network", "disk", "memory", "custom:mail", "clock"] },
                "modules": { "network": {"show": "both"}, "disk": {"drive": "D", "format": "{drive} {free} free"}, "memory": {"format": "RAM {used} / {total}", "show": "text"},
                             "custom:mail": {"text": "Mail", "icon": "message"}, "clock": {"show": "both"}, "media": {"max": 90} } }"#,
            // Running apps with titles, and a fold.
            r#"{ "top": { "left": ["windows"], "center": [], "right": ["volume", "network", "fold", "quick", "clock"] }, "modules": { "windows": {"show": "both"} } }"#,
        ] {
            let mut config = parse(bar);
            config.top.look.style = Some(NativeStyle::Solid);
            config.top.look.family = Some(BarFamily::Macos);
            config.top.look.scheme = Some(scheme);
            let mut model = busy();
            model.more.dark = scheme == Scheme::Dark;
            let tokens = tokens(&config);
            // The time since start is the PC's own.
            let mut frame = top(&config, &model, &tokens, 1100);
            let uptime = readings::uptime();
            for op in &mut frame.list.ops {
                if let Op::Text { text, .. } = op
                    && text.as_ref() == uptime
                {
                    *text = "3 d 4 h".into();
                }
            }
            sheet.add(frame);
        }
        sheet.check(&format!("modules-{name}"), 1100.0, Rgba::new(ground, ground, ground, 1.0));
    }
}

#[test]
fn ai_limits_match_their_picture() {
    let mut sheet = Sheet::default();
    let mut model = busy();
    model.more.limits = readings::Readings::sample().limits;
    for bar in [
        r#"{ "top": { "height": 28, "left": ["limits", "cpu"], "center": [], "right": ["clock"] } }"#,
        r#"{ "top": { "height": 28, "left": ["limits", "cpu"], "center": [], "right": ["clock"] }, "modules": { "limits": { "show": "both" } } }"#,
        r#"{ "top": { "height": 40, "left": ["limits", "cpu"], "center": [], "right": ["clock"] }, "modules": { "limits": { "show": "both" } } }"#,
        r#"{ "top": { "height": 28, "left": ["limits", "cpu"], "center": [], "right": ["clock"] }, "modules": { "limits": { "graph": "level" } } }"#,
    ] {
        let mut config = parse(bar);
        config.top.look.style = Some(NativeStyle::Solid);
        config.top.look.family = Some(BarFamily::Macos);
        config.top.look.scheme = Some(Scheme::Dark);
        let frame = top(&config, &model, &tokens(&config), 320);
        assert!(frame.list.hits.iter().any(|h| h.label.as_ref() == "Codex: week 84%"));
        sheet.add(frame);
    }
    sheet.check("limits", 320.0, Rgba::new(0.22, 0.22, 0.24, 1.0));
}

#[test]
fn the_shelf_counts_what_is_on_it_and_hides_empty_when_asked() {
    let mut sheet = Sheet::default();
    let mut model = busy();
    let quiet = r#"{ "top": { "height": 28, "left": ["shelf", "cpu"], "center": [], "right": ["clock"] }, "modules": { "shelf": { "quiet": true } } }"#;
    let plain = r#"{ "top": { "height": 28, "left": ["shelf", "cpu"], "center": [], "right": ["clock"] } }"#;
    for (bar, count, says) in [(plain, 0, "The shelf"), (plain, 1, "One thing"), (plain, 12, "12 things"), (quiet, 0, "")] {
        model.more.shelf = count;
        let mut config = parse(bar);
        config.top.look.style = Some(NativeStyle::Solid);
        config.top.look.scheme = Some(Scheme::Dark);
        let frame = top(&config, &model, &tokens(&config), 320);
        let told = frame.list.hits.iter().any(|h| h.label.starts_with("The shelf") || h.label.contains(" on the shelf"));
        assert_eq!(told, !says.is_empty());
        assert!(!told || frame.list.hits.iter().any(|h| h.label.starts_with(says)));
        sheet.add(frame);
    }
    sheet.check("shelf", 320.0, Rgba::new(0.22, 0.22, 0.24, 1.0));
}

#[test]
fn dock_marks_match_their_picture() {
    let mut sheet = Sheet::default();
    let mut items = apps();
    let extra = items[1].windows[0].clone();
    items[1].windows.extend([extra.clone(), extra]);
    for dock in [
        r#"{ "dock": { "indicator": "dots" } }"#,
        r#"{ "dock": { "indicator": "line" } }"#,
        r#"{ "dock": { "indicator": "tile" } }"#,
        r#"{ "dock": { "indicator": "pill", "dim": true } }"#,
        r#"{ "dock": { "style": "taskbar", "indicator": "tile", "left": [], "right": [] } }"#,
    ] {
        let mut config = parse(dock);
        config.dock.look.style = Some(NativeStyle::Solid);
        config.dock.look.scheme = Some(Scheme::Dark);
        let tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &crate::flyouts::look::fixed_system());
        let mut ui = Ui::new().unwrap();
        sheet.add(view::dock(&config, &busy(), &items, &tokens, 1.0, (400, 80), &[], &[], &mut ui, &mut Default::default(), None));
    }
    sheet.check("dock-marks", 400.0, Rgba::new(0.22, 0.22, 0.24, 1.0));
}

/// The designs that are mainly their modules, on a PC where everything has something to say and
/// on one where nothing has.
#[test]
fn designs_made_of_modules_match_their_picture() {
    let mut sheet = Sheet::default();
    for design in ["monitor", "tasks", "now", "quiet"] {
        for model in [busy(), model()] {
            let mut config = parse(&format!(r#"{{ "top": {{ "design": "{design}" }} }}"#));
            config.top.look.scheme = Some(Scheme::Dark);
            sheet.add(top(&config, &model, &tokens(&config), 1280));
        }
    }
    for design in ["lines", "tiles"] {
        let mut config = parse(&format!(r#"{{ "dock": {{ "design": "{design}" }} }}"#));
        config.dock.look.scheme = Some(Scheme::Dark);
        let tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &crate::flyouts::look::fixed_system());
        let mut ui = Ui::new().unwrap();
        sheet.add(view::dock(&config, &busy(), &apps(), &tokens, 1.0, (400, 80), &[], &[], &mut ui, &mut Default::default(), None));
    }
    sheet.check("module-designs", 1280.0, Rgba::new(0.22, 0.24, 0.28, 1.0));
}

/// The one row, with each thing its live pill can show, and with none of them.
#[test]
fn the_row_matches_its_pictures() {
    let now = Instant::now();
    let mut volume = busy();
    volume.volume = Some(providers::audio::Volume { level: 0.51, muted: false });
    volume.more.heard = Some(now);
    let mut timer = busy();
    timer.media = None;
    timer.more.timer = Some(Timer::start("Tea", Duration::from_secs(600), now - Duration::from_millis(150_400)));
    let said = |title: &str, body: &str| {
        let note = glaze_bars::flyouts::notifications::Notification {
            id: 1,
            app: "Mail".into(),
            aumid: None,
            package_family_name: None,
            icon: None,
            title: title.into(),
            body: body.into(),
            at: 0,
            offer: None,
        };
        let code = super::code::find(title, body);
        let mut model = busy();
        model.more.message = Some(super::readings::Message { note, icon: None, code, copied: false, until: now });
        model
    };
    let message = said("Ada", "The table is ours, see you at one by the river.");
    let code = said("Your code", "Use 482 913 to sign in.");
    let mut plan = busy();
    plan.more.near = Some((glaze_config::agenda::Event { title: "Lunch with Ada".into(), ..Default::default() }, 2));
    let mut call = busy();
    let link = "https://meet.google.com/abc-defg-hij".into();
    call.more.near = Some((glaze_config::agenda::Event { title: "Weekly planning".into(), link, ..Default::default() }, 0));
    let mut calm = model();
    calm.media = None;
    for (scheme, name, wall) in [
        (Scheme::Dark, "row", Rgba::new(0.22, 0.24, 0.28, 1.0)),
        (Scheme::Light, "row-light", Rgba::new(0.72, 0.78, 0.85, 1.0)),
    ] {
        let mut sheet = Sheet::default();
        for model in [&busy(), &volume, &timer, &message, &code, &plan, &call, &calm] {
            let mut config = parse(r#"{ "dock": { "design": "row" } }"#);
            config.dock.look.scheme = Some(scheme);
            // The plates without the blur, which is the desktop's own.
            config.dock.look.style = Some(NativeStyle::Solid);
            let tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &crate::flyouts::look::fixed_system());
            let mut ui = Ui::new().unwrap();
            sheet.add(view::dock(&config, model, &apps(), &tokens, 1.0, (1600, 80), &[], &[], &mut ui, &mut Default::default(), None));
        }
        sheet.check(name, 1500.0, wall);
    }
}

#[test]
fn every_icon_a_button_can_name_is_drawn() {
    let drawn: Vec<_> = modules::NAMED.iter().map(|(name, _)| *name).collect();
    assert_eq!(drawn, glaze_bars::modules::ICONS);
}
