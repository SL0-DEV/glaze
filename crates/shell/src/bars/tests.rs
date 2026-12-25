//! Goldens and alpha/hit tests use precisely the display lists the live surfaces present.
use super::*;
use glaze_bars::{
    apps::{Item, ItemWindow},
    style::{Family, NativeStyle, Scheme},
};
use glaze_ui::{Image, Op, Rgba, render};

#[test]
fn explorer_restart_filter_ignores_spurious_broadcasts_for_unchanged_taskbar() {
    assert!(!explorer_restarted(Some((100, 42)), Some((100, 42))));
    assert!(explorer_restarted(Some((100, 42)), Some((200, 42))));
    assert!(explorer_restarted(Some((100, 42)), Some((100, 99))));
    assert!(explorer_restarted(None, Some((100, 42))));
    assert!(explorer_restarted(Some((100, 42)), None));
}

#[test]
fn monitor_change_detection_catches_primary_role_swap_and_wanted_taskbar_tracks_durable_dock() {
    let rect = |x| glaze_desktop::Rect {
        x,
        y: 0,
        width: 2560,
        height: 1440,
    };
    let a = Monitor {
        device: r"\\.\DISPLAY1".into(),
        rect: rect(0),
        work: rect(0),
        dpi: 96,
        primary: true,
    };
    let b = Monitor {
        device: r"\\.\DISPLAY2".into(),
        rect: rect(2560),
        work: rect(2560),
        dpi: 96,
        primary: false,
    };
    assert!(!monitors_changed(&[a.clone(), b.clone()], &[b.clone(), a.clone()]));
    let mut swapped_a = a.clone();
    swapped_a.primary = false;
    let mut swapped_b = b.clone();
    swapped_b.primary = true;
    assert!(monitors_changed(&[a.clone(), b.clone()], &[swapped_a, swapped_b]));
    assert!(monitors_changed(&[a.clone(), b.clone()], &[a.clone()]));

    let config = BarsConfig::parse(r#"{"dock":{"enabled":true}}"#).unwrap();
    assert_eq!(wanted_taskbar_for(&config, true, true).mode, TaskbarMode::Hide);
    assert_eq!(wanted_taskbar_for(&config, false, false).mode, TaskbarMode::Keep);
    let keep = BarsConfig::parse(r#"{"dock":{"enabled":true},"taskbar":{"mode":"keep"}}"#).unwrap();
    assert_eq!(wanted_taskbar_for(&keep, true, true).mode, TaskbarMode::Keep);
}

#[test]
fn fullscreen_keeps_dock_reveal_available_except_while_asleep_or_gaming() {
    assert!(!hidden_for_fullscreen(BarKind::Dock, false, true, false));
    assert!(hidden_for_fullscreen(BarKind::Top, false, true, false));
    assert!(hidden_for_fullscreen(BarKind::Dock, true, true, false));
    assert!(hidden_for_fullscreen(BarKind::Dock, false, true, true));
    assert!(!hidden_for_fullscreen(BarKind::Dock, false, false, false));
}

#[test]
fn floating_dock_draws_added_modules_without_revealing_hidden_defaults() {
    let mut ui = Ui::new().unwrap();
    let base = BarsConfig::parse(r#"{"preset":"macos","dock":{"pinned":[]}}"#).unwrap();
    assert_eq!(glaze_bars::actions::bar_modules(BarKind::Dock, &base).count(), 0);
    let mut config =
        BarsConfig::parse(r#"{"preset":"macos","dock":{"left":["clock"],"right":[],"pinned":[]}}"#)
            .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.dock.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let frame = view::dock(
        &config,
        &model(),
        &apps(),
        &tokens,
        1.,
        (1280, 100),
        &[],
        &[],
        &mut ui,
        &mut icons::Images::default(),
        None,
    );
    let modules: Vec<_> = frame
        .targets
        .iter()
        .filter_map(|t| {
            if let Target::Module(m) = t {
                Some(m)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(modules, vec![&ModuleRef::Builtin(Module::Clock)]);
    assert!(frame.list.hits.iter().any(|hit| {
        frame
            .targets
            .get(hit.id as usize - 1)
            .is_some_and(|t| matches!(t, Target::Module(ModuleRef::Builtin(Module::Clock))))
    }));
}

#[test]
fn studio_dock_preview_matches_saved_override_resolution_without_mutating_the_base() {
    let config = BarsConfig::parse(r#"{"dock":{"size":48},"overrides":{"secondary":{"dock":{"size":40}}}}"#).unwrap();
    let before = crate::studio_pick::wire::revision(config.raw());
    let preview = Bars::studio_preview_config(&config, &[crate::studio_pick::wire::PreviewOp { path: "/dock/size".into(), value: serde_json::json!(72) }], &[]).unwrap();
    assert_eq!(preview.for_monitor("DISPLAY1", true).unwrap().dock.size(), 72.0);
    assert_eq!(preview.for_monitor("DISPLAY2", false).unwrap().dock.size(), 40.0);
    assert_eq!(crate::studio_pick::wire::revision(config.raw()), before);
}

#[test]
fn studio_fields_reach_the_shared_preview_and_native_bar_views() {
    use crate::preview::bars as shared;
    let mut ui = Ui::new().unwrap();
    let mut config = BarsConfig::parse(r##"{
        "top":{"left":["app"],"center":[],"right":[]},
        "modules":{"app":{"style":{"size":18,"weight":800,"color":"#112233","border":{"width":3}}}},
        "dock":{"style":"taskbar","titles":true,"button":212,"pinned":[]}
    }"##).unwrap();
    config.resolve(Vec::new);
    let system = providers::accent::read();
    let tokens = shared::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
    let mut model = shared::sample_model(model().clock, "Studio fields");
    model.app_icon = None;
    let mut images = shared::Images::default();
    let top = shared::top(1280, &config, &model, &tokens, 1.0, &mut ui, &mut images, None);
    assert!(top.list.ops.iter().any(|op| matches!(op, Op::Text { text, style, color, .. }
        if text.as_ref() == "Studio fields" && style.weight == 800 && style.size == 18.0
        && *color == Rgba::rgb8([0x11,0x22,0x33], 1.0))));
    assert!(top.list.ops.iter().any(|op| matches!(op, Op::Stroke { width, color, .. }
        if *width == 3.0 && *color == tokens.theme.color.separator)), "a width-only module edge follows the bar");
    let dock = shared::dock(&config, &model, &apps(), &tokens, 1.0, (1280, 80), &[], &[], &mut ui, &mut images, None);
    let index = dock.targets.iter().position(|target| matches!(target, shared::Target::Dock(_))).unwrap();
    let hit = dock.list.hits.iter().find(|hit| hit.id == index as u32 + 1).unwrap();
    assert_eq!(hit.rect.width(), 212.0, "explicit button length wins over the titled default");
}

#[test]
fn module_status_tooltips_keep_provider_details_and_custom_failures() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    model.network = Some(providers::network::NetworkInfo {
        kind: providers::network::Kind::Wifi,
        name: Some("Studio".into()),
        signal: Some(42),
    });
    model.custom.outputs.insert(
        "test".into(),
        providers::custom::Output {
            text: "ignored".into(),
            tooltip: Some("Command timed out".into()),
            error: true,
            ..Default::default()
        },
    );
    let mut config = BarsConfig::parse(
        r#"{"top":{"left":["network","volume","custom:test"],"center":[],"right":[]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let frame = view::top(
        1280,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut Default::default(),
        None,
    );
    assert!(
        frame
            .list
            .hits
            .iter()
            .any(|h| h.label.as_ref() == "Command timed out")
    );
    assert!(
        frame
            .list
            .hits
            .iter()
            .any(|h| h.label.contains("Studio") && h.label.contains("42%"))
    );
    assert!(
        frame
            .list
            .hits
            .iter()
            .any(|h| h.label.contains("Volume 50%"))
    );
}

#[test]
fn future_deadlines_never_turn_into_busy_polling() {
    assert_eq!(services::wait_ms(Duration::ZERO), 0);
    assert_eq!(services::wait_ms(Duration::from_nanos(1)), 1);
    assert_eq!(services::wait_ms(Duration::from_micros(1000)), 1);
    assert_eq!(services::wait_ms(Duration::from_micros(1001)), 2);
    assert_eq!(services::wait_ms(Duration::MAX), u32::MAX - 1);
}

#[test]
fn island_crops_route_clicks_to_original_targets_and_keep_focus_inside_their_tree() {
    let mut ui = Ui::new().unwrap();
    let mut config = BarsConfig::parse(r#"{"top":{"layout":"islands","left":["start"],"center":["clock"],"right":["quick","power"]}}"#).unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let mut frame = view::top(
        1280,
        &config,
        &model(),
        &tokens,
        1.0,
        &mut ui,
        &mut Default::default(),
        None,
    );
    let focused = frame.list.hits.last().unwrap().id;
    frame.list.focus = Some(focused);
    for (shape, _) in &frame.shapes {
        let (list, offset, _) = frame.crop(shape.inflate(1.0));
        let mut depth = 0;
        for op in &list.ops {
            match op {
                Op::Clip { .. } => depth += 1,
                Op::Unclip => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0);
        }
        assert_eq!(depth, 0, "a label's clip must end inside its island");
        assert_eq!(
            list.focus.is_some(),
            list.hits.iter().any(|h| h.id == focused)
        );
        for hit in &list.hits {
            let center = Point::new(
                (hit.rect.left + hit.rect.right) / 2.0,
                (hit.rect.top + hit.rect.bottom) / 2.0,
            );
            assert_eq!(
                frame
                    .target(Point::new(center.x + offset.x, center.y + offset.y))
                    .unwrap()
                    .0,
                hit.id
            );
        }
    }
}

#[test]
fn explicit_native_actions_bypass_custom_panels_and_hover_respects_overrides() {
    for action in [
        BuiltinAction::NativeStart,
        BuiltinAction::NativeNotifications,
        BuiltinAction::NativeQuickSettings,
    ] {
        assert_eq!(builtin_flyout(action), None);
    }
    assert_eq!(
        builtin_flyout(BuiltinAction::Calendar),
        Some(flyouts::Kind::Calendar)
    );
    let config = BarsConfig::parse(r#"{"modules":{"quick":{"click":{"left":"none"}}}}"#).unwrap();
    assert!(!opens_flyout(
        &Target::Module(ModuleRef::Builtin(Module::Quick)),
        &config
    ));
    assert!(opens_flyout(
        &Target::Module(ModuleRef::Builtin(Module::Clock)),
        &config
    ));
}

#[test]
fn liquid_material_uses_the_resolved_style_controls() {
    let config = BarsConfig::parse(r##"{"look":{"style":"liquid","glass":{"clarity":0.91,"tint":0.17,"blur":8,"refraction":0.3,"highlight":0.4}},"appearance":{"tint":"#123456"}}"##).unwrap();
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &config.appearance,
        &providers::accent::read(),
    );
    let material = tokens.material.unwrap();
    assert_eq!(
        (
            material.clarity,
            material.blur,
            material.refraction,
            material.highlight
        ),
        (0.91, 8.0, 0.3, 0.4)
    );
    assert_eq!(material.tint, Rgba::rgb8([0x12, 0x34, 0x56], 0.17));
}

pub(super) fn model() -> services::Model {
    let (tx, _) = std::sync::mpsc::channel();
    services::Model {
        foreground: Some(1),
        app_name: "File Explorer".into(),
        window_title: String::new(),
        app_icon: None,
        media: None,
        volume: Some(providers::audio::Volume {
            level: 0.5,
            muted: false,
        }),
        network: None,
        network_speed: None,
        battery: None,
        stats: None,
        workspaces: providers::desktops::Workspaces {
            count: 3,
            current: 0,
        },
        language: "ENG\nUS".into(),
        notifications: Some(2),
        tray: vec![],
        clock: windows::Win32::Foundation::SYSTEMTIME {
            wYear: 2026,
            wMonth: 11,
            wDay: 4,
            wDayOfWeek: 3,
            wHour: 13,
            wMinute: 24,
            ..Default::default()
        },
        custom: providers::custom::Custom::new(providers::wake::Waker::new(tx, 0)),
        trash_full: false,
        more: Default::default(),
    }
}
pub(super) fn apps() -> Vec<Item> {
    ["Explorer", "Terminal", "Studio"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Item {
            key: name.into(),
            name: name.into(),
            path: format!("{name}.exe"),
            icon: None,
            pinned: i < 2,
            windows: if i == 2 {
                vec![]
            } else {
                vec![ItemWindow {
                    hwnd: i as isize + 1,
                    title: name.into(),
                    active: i == 0,
                    minimized: false,
                    attention: false,
                }]
            },
            aumid: None,
            exe: None,
        })
        .collect()
}

#[test]
fn windows_taskbar_centres_start_through_last_app_and_protects_the_tray() {
    let mut config = BarsConfig::parse(r#"{"preset":"windows11","dock":{"pinned":[]}}"#).unwrap();
    config.resolve(Vec::new);
    let system = crate::flyouts::look::fixed_system();
    let mut tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &system);
    let mut ui = Ui::new().unwrap();
    let model = model();
    for (width, count) in [(1920, 3), (1024, 14)] {
        let apps = apps().into_iter().cycle().take(count).collect::<Vec<_>>();
        tokens.activation.insert(0, 0.5);
        let frame = view::dock(&config, &model, &apps, &tokens, 1.0, (width, 48),
            &[], &[], &mut ui, &mut Default::default(), None);
        let mut hits = frame.list.hits.iter().collect::<Vec<_>>();
        hits.sort_by(|a, b| a.rect.left.total_cmp(&b.rect.left));
        for pair in hits.windows(2) {
            assert!(pair[0].rect.right <= pair[1].rect.left, "{pair:?}");
        }
        let buttons = hits.iter().filter(|h| matches!(frame.targets[h.id as usize - 1], Target::Dock(_)))
            .collect::<Vec<_>>();
        assert_eq!(buttons.len(), count);
        assert_eq!(buttons[0].rect.height(), 48.0, "task buttons reach the screen edge");
        if width == 1920 {
            let center = (hits[0].rect.left + buttons.last().unwrap().rect.right) * 0.5;
            assert!((center - width as f32 * 0.5).abs() <= 0.5);
        }
        assert!(frame.list.ops.iter().any(|op| matches!(op, Op::Fill { rect, .. }
            if rect.width() == 11.0 && rect.height() == 3.0 && buttons[0].rect.contains(rect.center()))),
            "halfway between the 6 and 16 DIP selection marks");
    }
}

/// Booby mode: a squashed icon gets wider and lower but keeps standing where it stood, and what
/// can be clicked does not move.
#[test]
fn a_jiggling_dock_icon_keeps_its_foot_and_its_hit_area() {
    let mut config = BarsConfig::parse(r#"{"preset":"macos","dock":{"pinned":[]}}"#).unwrap();
    config.resolve(Vec::new);
    let mut tokens =
        look::Tokens::resolve(&config.dock.look, &Appearance::default(), &crate::flyouts::look::fixed_system());
    let mut ui = Ui::new().unwrap();
    let mut first_icon = |tokens: &look::Tokens| {
        let frame = view::dock(&config, &model(), &apps(), tokens, 1.0, (1600, 200), &[], &[], &mut ui,
            &mut Default::default(), None);
        let tile = frame.list.ops.iter().find_map(|op| match op {
            Op::Fill { rect, radius, .. } if (*radius - rect.width() * 0.225).abs() < 2.0 && rect.width() > 30.0
                && rect.width() < 90.0 => Some(*rect),
            _ => None,
        });
        (tile.expect("an icon"), frame.list.hits.iter().map(|h| h.rect).collect::<Vec<_>>())
    };
    let (rest, hits) = first_icon(&tokens);
    tokens.squash.insert(0, 1.0);
    let (flat, flat_hits) = first_icon(&tokens);
    tokens.squash.insert(0, -0.5);
    let (tall, _) = first_icon(&tokens);
    assert!(flat.width() > rest.width() && flat.height() < rest.height(), "{rest:?} {flat:?}");
    assert!(tall.width() < rest.width() && tall.height() > rest.height(), "{rest:?} {tall:?}");
    for shape in [flat, tall] {
        assert!((shape.bottom - rest.bottom).abs() < 0.01, "{rest:?} {shape:?}");
        assert!((shape.center().x - rest.center().x).abs() < 0.01, "{rest:?} {shape:?}");
    }
    assert_eq!(hits, flat_hits);
}

fn assert_shape_hit_pixels(frame: &view::Frame, image: &Image) {
    for &(rect, radius) in &frame.shapes {
        for y in rect.top.ceil() as u32..rect.bottom.floor().max(0.0) as u32 {
            for x in rect.left.ceil() as u32..rect.right.floor().max(0.0) as u32 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let dx = (radius - (px - rect.left).min(rect.right - px)).max(0.0);
                let dy = (radius - (py - rect.top).min(rect.bottom - py)).max(0.0);
                if dx * dx + dy * dy < (radius - 0.5).max(0.0).powi(2) || radius == 0.0 {
                    assert!(
                        image.pixel(x, y)[3] >= 1,
                        "surface body clicks through at {x},{y}"
                    );
                }
            }
        }
        assert!(
            frame.list.ops.iter().any(
                |op| matches!(op,Op::Fill { rect: r,color,.. } if *r == rect && *color == Rgba::HIT)
            ),
            "every shape explicitly fills HIT"
        );
    }
    for hit in &frame.list.hits {
        let p = Point::new(
            (hit.rect.left + hit.rect.right) / 2.0,
            (hit.rect.top + hit.rect.bottom) / 2.0,
        );
        assert!(
            frame.target(p).is_some(),
            "{} has no click target",
            hit.label
        );
        assert!(
            image.pixel(p.x as u32, p.y as u32)[3] > 0,
            "{} is invisible to Windows hit testing",
            hit.label
        );
    }
}

#[test]
fn bars_match_goldens_in_each_style_and_keep_glass_bodies_hit_testable() {
    let mut ui = Ui::new().unwrap();
    let model = model();
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/bars");
    // Every kit style through the bar's look (look.rs), dark; and liquid light.
    for (name, style, family, scheme) in [
        ("liquid", NativeStyle::Liquid, Family::Macos, Scheme::Dark),
        ("liquid-light", NativeStyle::Liquid, Family::Macos, Scheme::Light),
        ("oneui", NativeStyle::OneUi, Family::Material, Scheme::Dark),
        ("fluent", NativeStyle::Fluent, Family::Fluent, Scheme::Dark),
        ("mono", NativeStyle::Mono, Family::Mono, Scheme::Dark),
        ("solid", NativeStyle::Solid, Family::Macos, Scheme::Dark),
    ] {
        let mut config = BarsConfig::parse(r#"{"top":{"layout":"floating","left":["start","workspaces","app"],"center":["clock"],"right":["network","volume","quick","power"]},"dock":{"extras":["trash"]}}"#).unwrap();
        config.resolve(Vec::new);
        for look in [&mut config.top.look, &mut config.dock.look] {
            look.style = Some(style);
            look.family = Some(family);
            look.scheme = Some(scheme);
        }
        let tokens = look::Tokens::resolve(
            &config.top.look,
            &Appearance::default(),
            &providers::accent::read(),
        );
        let mut images = view::Images::default();
        let top = view::top(
            1280,
            &config,
            &model,
            &tokens,
            1.0,
            &mut ui,
            &mut images,
            None,
        );
        let dock = view::dock(
            &config,
            &model,
            &apps(),
            &tokens,
            1.0,
            (1280, 80),
            &[],
            &[],
            &mut ui,
            &mut images,
            None,
        );
        for (surface, frame) in [("top", top), ("dock", dock)] {
            let image = render(&mut ui, &frame.list, frame.size.0, frame.size.1).unwrap();
            assert_shape_hit_pixels(&frame, &image);
            glaze_ui::golden::check(&image, &golden.join(format!("{surface}-{name}.png")))
                .unwrap();
        }
    }
}

#[test]
fn a_bar_without_a_background_still_catches_the_mouse_between_its_items() {
    let mut ui = Ui::new().unwrap();
    let mut config = BarsConfig::parse(r#"{"top":{"layout":"strip","look":{"transparent":true},"left":["start"],"center":[],"right":["clock"]}}"#).unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &providers::accent::read());
    assert!(tokens.bare);
    let bar = view::top(1280, &config, &model(), &tokens, 1.0, &mut ui, &mut view::Images::default(), None);
    let image = render(&mut ui, &bar.list, bar.size.0, bar.size.1).unwrap();
    assert!(image.pixel(640, 10)[3] > 0);
}

#[test]
fn islands_leave_the_gaps_click_through_and_minute_clock_damages_only_its_module() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    let mut config = BarsConfig::parse(
        r#"{"top":{"layout":"islands","left":["start"],"center":["clock"],"right":["power"]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let mut images = view::Images::default();
    let a = view::top(
        1280,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut images,
        None,
    );
    let image = render(&mut ui, &a.list, a.size.0, a.size.1).unwrap();
    assert_shape_hit_pixels(&a, &image);
    let p = Point::new(250.0, 16.0);
    assert_eq!(image.pixel(p.x as u32, p.y as u32)[3], 0);
    assert!(a.target(p).is_none());
    let same = view::top(
        1280,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut images,
        None,
    );
    assert_eq!(same.list.damage(&a.list), None);
    model.clock.wMinute += 1;
    let b = view::top(
        1280,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut images,
        None,
    );
    let damage = b.list.damage(&a.list).unwrap();
    assert!(
        damage.width() < 250.0,
        "minute tick repaints the full bar: {damage:?}"
    );
}

#[test]
fn a_magnification_sweep_keeps_all_dock_items_on_screen() {
    let mut config = BarsConfig::parse(
        r#"{"preset":"macos","dock":{"extras":["desktop","trash"],"pinned":[]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let mut ui = Ui::new().unwrap();
    let model = model();
    let tokens = look::Tokens::resolve(
        &config.dock.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let mut images = view::Images::default();
    let apps: Vec<_> = apps()
        .into_iter()
        .cycle()
        .take(20)
        .enumerate()
        .map(|(i, mut app)| {
            app.key = i.to_string();
            app.pinned = i < 6;
            app
        })
        .collect();
    for width in [1280, 1024] {
        let mut draw = |zoom: &[(f32, f32)]| {
            view::dock(
                &config,
                &model,
                &apps,
                &tokens,
                1.0,
                (width, 100),
                zoom,
                &[],
                &mut ui,
                &mut images,
                None,
            )
        };
        let base = draw(&[]);
        assert_eq!(base.list.hits.len(), apps.len() + 2);
        for &pointer in &base.rest {
            let frame = draw(&motion::magnify(&base.rest, pointer, 48.0, 1.65, 144.0));
            assert_eq!(
                frame.list.hits.len(),
                base.list.hits.len(),
                "pointer at {pointer}"
            );
            assert!(
                frame
                    .list
                    .hits
                    .iter()
                    .all(|h| h.rect.left >= 0.0 && h.rect.right <= frame.size.0 as f32)
            );
        }
    }
}

#[test]
fn docks_on_all_edges_and_taskbar_module_clicks_have_alpha() {
    let mut ui = Ui::new().unwrap();
    let model = model();
    let apps = apps();
    for position in [
        config::DockPosition::Top,
        config::DockPosition::Bottom,
        config::DockPosition::Left,
        config::DockPosition::Right,
    ] {
        for style in [config::DockStyle::Floating, config::DockStyle::Taskbar] {
            let mut config = BarsConfig::parse("{}").unwrap();
            config.resolve(Vec::new);
            config.dock.position = position;
            config.dock.style = style;
            let tokens = look::Tokens::resolve(
                &config.dock.look,
                &Appearance::default(),
                &providers::accent::read(),
            );
            let mut images = view::Images::default();
            let frame = view::dock(
                &config,
                &model,
                &apps,
                &tokens,
                1.0,
                (1280, 1280),
                &[],
                &[],
                &mut ui,
                &mut images,
                None,
            );
            let image = render(&mut ui, &frame.list, frame.size.0, frame.size.1).unwrap();
            assert_shape_hit_pixels(&frame, &image);
        }
    }
}

/// Every preset in every style, top bar and dock, over a wallpaper, one PNG per preset and
/// style. Glass is a stand-in (the style's tint at its strength, a rim line where it has a
/// highlight); layout, sizes and which material each style picks are exact.
#[test]
fn top_bar_overflow_shrinks_flexible_modules_without_zone_overlap() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    model.app_name = "Visual Studio Code Insiders".into();
    model.window_title = "crates/shell/src/bars/view.rs — glaze-desktop-workspace".into();
    model.media = Some(providers::media::MediaInfo {
        title: "Long Ambient Track Title That Must Ellipsize".into(),
        artist: "Electronic Composer Collective".into(),
        app: "Spotify".into(),
        playing: true,
    });
    model.stats = Some(providers::system::Stats {
        cpu: 14.0,
        memory: providers::system::Memory {
            used: 18 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        },
    });
    model.network_speed = Some(providers::network::NetworkSpeed {
        down_bps: 1_850_000,
        up_bps: 420_000,
    });
    let mut config = BarsConfig::parse(
        r#"{"preset":"macos","top":{"left":["start","workspaces","app","window"],"center":["media"],"right":["stats","network-speed","network","volume","clock","power"]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    for (width, scale) in [(520_u32, 1.0_f32), (720, 1.0), (1080, 1.5)] {
        let hot = glaze_ui::Interaction {
            hover: None,
            pressed: None,
            focus: Some(1),
            focus_visible: true,
        };
        let frame = view::top(
            width,
            &config,
            &model,
            &tokens,
            scale,
            &mut ui,
            &mut Default::default(),
            Some(&hot),
        );
        let mut rects: Vec<_> = frame.list.hits.iter().map(|h| h.rect).collect();
        rects.sort_by(|a, b| a.left.total_cmp(&b.left));
        for pair in rects.windows(2) {
            assert!(
                pair[0].right <= pair[1].left + 0.5,
                "overlapping bar hits at width={width} scale={scale}: {:?} vs {:?}",
                pair[0],
                pair[1]
            );
        }
        for r in &rects {
            assert!(
                r.left >= -0.5 && r.right <= width as f32 + 0.5,
                "bar hit escaped viewport at width={width} scale={scale}: {r:?}"
            );
        }
        // Keyboard focus ring on compact 24 px macOS bars stays unclipped inside frame height.
        for op in &frame.list.ops {
            if let Op::Stroke { rect, width: sw, color, .. } = op
                && color.a > 0.0
            {
                assert!(
                    rect.top - sw / 2.0 >= -0.5
                        && rect.bottom + sw / 2.0 <= frame.size.1 as f32 + 0.5,
                    "focus ring clipped at scale={scale}: {rect:?} width={sw} frame={:?}",
                    frame.size
                );
            }
        }
    }
}

#[test]
fn long_media_titles_are_contained_with_artist_and_without_at_fractional_dpi() {
    let mut ui = Ui::new().unwrap();
    let system = providers::accent::read();
    let mut config=BarsConfig::parse(r#"{"preset":"macos","top":{"left":[],"center":[],"right":["media","|","tray","|","network","volume","|","quick","power"]}}"#).unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
    let mut model = model();
    for title in [
        "معنى أو سياق، ومشاهد متشابهة تتفق مع الموسيقى ",
        "Studio 54 • ٢٠٢٦ أغنية جديدة 🎶 ",
        "Long title and subtitle ",
    ] {
        for artist in ["", "المؤلف"] {
            let full = title.repeat(12);
            model.media = Some(providers::media::MediaInfo {
                title: full.clone(),
                artist: artist.into(),
                app: "Player".into(),
                playing: true,
            });
            for scale in [1.0, 1.25, 1.5, 2.0] {
                for width in [350.0, 800.0] {
                    let frame = view::top(
                        (width * scale) as u32,
                        &config,
                        &model,
                        &tokens,
                        scale,
                        &mut ui,
                        &mut Default::default(),
                        None,
                    );
                    let hit = frame
                        .list
                        .hits
                        .iter()
                        .find(|h| h.label.contains(&full))
                        .expect("full title retained");
                    let mut collapsed = false;
                    for op in &frame.list.ops {
                        if let Op::Text { rect, text, .. } = op
                            && text.contains('…')
                        {
                            assert!(
                                rect.left >= hit.rect.left && rect.right <= hit.rect.right + 0.5,
                                "{rect:?} outside {:?}",
                                hit.rect
                            );
                            assert!(text.chars().count() > 2, "unnecessary collapse: {text}");
                            collapsed = true;
                        }
                    }
                    assert!(collapsed);
                    if scale == 1.5
                        && width == 350.0
                        && artist.is_empty()
                        && let Ok(dir) = std::env::var("GLAZE_REVIEW_MEDIA")
                    {
                        let image =
                            render(&mut ui, &frame.list, frame.size.0, frame.size.1).unwrap();
                        let filename =
                            format!("title-{}.png", title.chars().next().unwrap() as u32);
                        glaze_ui::golden::write(&image, &std::path::Path::new(&dir).join(filename))
                            .unwrap();
                    }
                }
            }
        }
    }
}

#[test]
fn top_bar_spacing_rhythm_and_separator_collapse_hold_across_designs_styles_and_dpi() {
    use glaze_bars::presets::TopDesign;
    let mut ui = Ui::new().unwrap();
    let system = providers::accent::read();
    let mut model = model();
    model.app_name = "Glaze Studio".into();
    model.workspaces = providers::desktops::Workspaces { count: 1, current: 0 };
    model.clock.wHour = 14;
    model.clock.wMinute = 17;
    model.clock.wSecond = 8;
    model.stats = Some(providers::system::Stats {
        cpu: 12.0,
        memory: providers::system::Memory {
            used: 20 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        },
    });
    model.media = Some(providers::media::MediaInfo {
        title: "Midnight City".into(),
        artist: "M83".into(),
        app: "Spotify".into(),
        playing: true,
    });
    model.network = Some(providers::network::NetworkInfo {
        kind: providers::network::Kind::Wifi,
        name: Some("Studio 5G".into()),
        signal: Some(88),
    });
    model.battery = Some(providers::system::Battery { percent: 82, charging: false });
    model.notifications = Some(86);

    // Separators next to hidden modules, consecutive separators, and zone edges all collapse.
    let mut config = BarsConfig::parse(
        r#"{
            "preset": "macos",
            "top": {
                "left": ["|", "start", "search", "|", "workspaces", "|", "|", "app", "|"],
                "center": ["|", "clock", "stats", "language", "|"],
                "right": ["|", "media", "|", "tray", "|", "network", "volume", "battery", "notifications", "|", "quick", "power", "|"],
                "clock": { "seconds": true }
            }
        }"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
    for scale in [1.0_f32, 1.5] {
        let frame = view::top(
            (1920.0 * scale) as u32,
            &config,
            &model,
            &tokens,
            scale,
            &mut ui,
            &mut Default::default(),
            None,
        );
        // Expected surviving hairlines:
        // left: 1 (search | app; workspaces is hidden and edges/doubles collapse)
        // center: 0
        // right: 3 (media | tray | network..notifications | quick..power)
        // Total = 4 hairlines.
        let sep_count = frame
            .list
            .ops
            .iter()
            .filter(|op| matches!(
                op,
                Op::Fill { rect, color, .. }
                    if rect.width() <= 2.0 && rect.height() >= 9.0 && *color == tokens.theme.color.quaternary
            ))
            .count();
        assert_eq!(sep_count, 4, "expected 4 collapsed hairlines at scale={scale}");

        // Hit gap between search and app is a single modest separator slot (~9 DIP), not ~35 px.
        let hit_of = |m: Module| {
            let idx = frame
                .targets
                .iter()
                .position(|t| matches!(t, Target::Module(ModuleRef::Builtin(x)) if *x == m))
                .unwrap();
            frame.list.hits.iter().find(|h| h.id == idx as u32 + 1).unwrap().rect
        };
        let search = hit_of(Module::Search);
        let app = hit_of(Module::App);
        let sep_gap = app.left - search.right;
        assert!(
            (sep_gap - (9.0 * scale).round()).abs() <= 1.0,
            "separator slot between search and app should be ~9 DIP (got {sep_gap} at scale={scale})"
        );
        // Adjacent modules without a separator have equal hit spacing (config spacing = 0 on macOS)
        // whether icon-icon (start->search, network->volume) or text-text (clock->stats->language).
        let start = hit_of(Module::Start);
        let network = hit_of(Module::Network);
        let volume = hit_of(Module::Volume);
        let battery = hit_of(Module::Battery);
        let clock = hit_of(Module::Clock);
        let stats = hit_of(Module::Stats);
        let lang = hit_of(Module::Language);
        for (pair, d) in [
            ("start->search", search.left - start.right),
            ("network->volume", volume.left - network.right),
            ("volume->battery", battery.left - volume.right),
            ("clock->stats", stats.left - clock.right),
            ("stats->language", lang.left - stats.right),
        ] {
            assert!(d.abs() <= 0.5, "uneven module hit gap for {pair}: {d} at scale={scale}");
        }
    }

    // Verify every top bar design x every kit style x dark/light x 100%/150% x few/many modules.
    for design in TopDesign::ALL {
        let design_name = serde_json::to_value(design).unwrap();
        for style in NativeStyle::ALL {
            let style_name = serde_json::to_value(style).unwrap();
            for scheme in ["dark", "light"] {
                for (few, layout_json) in [
                    (true, r#""left":["start","|","app"],"center":["clock"],"right":["power"]"#),
                    (false, r#""left":["start","search","|","workspaces","|","app"],"center":["clock","stats","language"],"right":["media","|","tray","|","network","volume","battery","notifications","|","quick","power"]"#),
                ] {
                    let mut cfg = BarsConfig::parse(&format!(
                        r#"{{"top":{{"design":{design_name},{layout_json},"clock":{{"seconds":true}},"look":{{"style":{style_name},"scheme":"{scheme}"}}}}}}"#
                    ))
                    .unwrap();
                    cfg.resolve(Vec::new);
                    let tok = look::Tokens::resolve(&cfg.top.look, &Appearance::default(), &system);
                    for scale in [1.0_f32, 1.5] {
                        let w = (1440.0 * scale) as u32;
                        let frame = view::top(w, &cfg, &model, &tok, scale, &mut ui, &mut Default::default(), None);
                        let mut rects: Vec<_> = frame.list.hits.iter().map(|h| h.rect).collect();
                        rects.sort_by(|a, b| a.left.total_cmp(&b.left));
                        for pair in rects.windows(2) {
                            assert!(
                                pair[0].right <= pair[1].left + 0.5,
                                "overlap in {design:?}/{style:?}/{scheme} few={few} @{scale}x: {:?} vs {:?}",
                                pair[0],
                                pair[1]
                            );
                        }
                        for r in &rects {
                            assert!(
                                r.left >= -0.5 && r.right <= w as f32 + 0.5,
                                "escaped in {design:?}/{style:?}/{scheme} few={few} @{scale}x: {r:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn clock_options_reach_rendered_text_with_primary_time_ink() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    model.clock.wHour = 14;
    model.clock.wMinute = 17;
    model.clock.wSecond = 8;
    let system = providers::accent::read();
    let render_clock = |ui: &mut Ui, json: &str| {
        let mut config = BarsConfig::parse(json).unwrap();
        config.resolve(Vec::new);
        let tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
        let frame = view::top(
            1280,
            &config,
            &model,
            &tokens,
            1.0,
            ui,
            &mut Default::default(),
            None,
        );
        let texts: Vec<(String, Rgba, u16)> = frame
            .list
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Text {
                    text, style, color, ..
                } if !text.trim().is_empty() && *color != tokens.theme.color.shadow => {
                    Some((text.to_string(), *color, style.weight))
                }
                _ => None,
            })
            .collect();
        (texts, tokens)
    };

    // macOS preset sets format "HH:mm"; `seconds: true` must still show seconds in bold primary ink,
    // even if a theme sets muted `items.rest.color`.
    let (texts, tokens) = render_clock(
        &mut ui,
        r#"{"preset":"macos","top":{"left":[],"center":["clock"],"right":[],"clock":{"seconds":true},"look":{"items":{"rest":{"color":"var(--t1)"}}}}}"#,
    );
    let headline = tokens.theme.font.font(glaze_ui::TextRole::Headline).weight;
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert_eq!(texts[0].0, "14:17:08");
    assert_eq!(texts[0].1, tokens.theme.color.label, "time must use primary ink");
    assert_eq!(texts[0].2, headline, "time must use headline weight");

    // macOS preset with `seconds: false` renders HH:mm without seconds in bold primary ink.
    let (texts, tokens) = render_clock(
        &mut ui,
        r#"{"preset":"macos","top":{"left":[],"center":["clock"],"right":[],"clock":{"seconds":false}}}"#,
    );
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].0, "14:17");
    assert_eq!(texts[0].1, tokens.theme.color.label);

    // Date + time default format with `seconds: true`: secondary date, primary bold time with seconds.
    let (texts, tokens) = render_clock(
        &mut ui,
        r#"{"top":{"left":[],"center":["clock"],"right":[],"clock":{"seconds":true}}}"#,
    );
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(texts[0].1, tokens.theme.color.secondary, "date uses secondary ink");
    assert_eq!(texts[1].0, "14:17:08");
    assert_eq!(texts[1].1, tokens.theme.color.label, "time uses primary ink");
    assert_eq!(texts[1].2, headline);

    // Explicit custom format with date & time, time first.
    let (texts, tokens) = render_clock(
        &mut ui,
        r#"{"top":{"left":[],"center":["clock"],"right":[],"clock":{"format":"HH:mm  yyyy-MM-dd","seconds":true}}}"#,
    );
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert_eq!(texts[0].0, "14:17:08");
    assert_eq!(texts[0].1, tokens.theme.color.label);
    assert_eq!(texts[1].0, "2026-11-04");
    assert_eq!(texts[1].1, tokens.theme.color.secondary);

    // Explicit date-only format keeps date-only even when `seconds: true`.
    let (texts, _) = render_clock(
        &mut ui,
        r#"{"top":{"left":[],"center":["clock"],"right":[],"clock":{"format":"yyyy-MM-dd","seconds":true}}}"#,
    );
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].0, "2026-11-04");
}

#[test]
fn new_and_refined_modules_render_structured_spans_states_and_tooltips() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    model.window_title = "README.md — Glaze".into();
    model.network_speed = Some(providers::network::NetworkSpeed {
        down_bps: 2_621_440,
        up_bps: 131_072,
    });
    model.stats = Some(providers::system::Stats {
        cpu: 7.0,
        memory: providers::system::Memory {
            used: 27 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        },
    });
    model.battery = Some(providers::system::Battery {
        percent: 8,
        charging: false,
    });
    let mut config = BarsConfig::parse(
        r#"{"top":{"left":["app","window"],"center":[],"right":["stats","network-speed","battery","clock"]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let frame = view::top(
        1440,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut Default::default(),
        None,
    );
    assert!(frame.list.hits.iter().any(|h| h.label.contains("File Explorer — README.md")));
    assert!(frame.list.hits.iter().any(|h| h.label.as_ref() == "README.md — Glaze"));
    assert!(frame.list.hits.iter().any(|h| h.label.contains("Download 2.5 MB/s") && h.label.contains("Upload 128 KB/s")));
    assert!(frame.list.hits.iter().any(|h| h.label.contains("CPU 7%") && h.label.contains("GB")));
    assert!(frame.list.hits.iter().any(|h| h.label.contains("Battery 8% · On battery")));
    // Low battery at 8% uses the theme's destructive state colour.
    assert!(frame.list.ops.iter().any(|op| matches!(
        op,
        Op::Text { text, color, .. } if text.as_ref() == "8%" && *color == tokens.theme.color.destructive
    )));
    // Empty states for Window and NetworkSpeed hide cleanly without leaving phantom hits.
    model.window_title.clear();
    model.network_speed = None;
    let empty = view::top(
        1440,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut Default::default(),
        None,
    );
    assert!(
        !empty.targets.iter().any(|t| matches!(
            t,
            Target::Module(ModuleRef::Builtin(Module::Window | Module::NetworkSpeed))
        )),
        "empty window title and absent speed should omit their hits"
    );
}

#[test]
fn dock_drag_shows_insertion_bar_and_helpers_order_pins_and_windows() {
    let mut ui = Ui::new().unwrap();
    let mut config = BarsConfig::parse(r#"{"preset":"macos","dock":{"pinned":[]}}"#).unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.dock.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let items = apps();
    let base = view::dock(
        &config,
        &model(),
        &items,
        &tokens,
        1.0,
        (1280, 120),
        &[],
        &[],
        &mut ui,
        &mut Default::default(),
        None,
    );
    // Dragging Explorer (pinned[0]) past Terminal (pinned[1]) computes slot 1, not unpinned.
    let term_hit = base
        .list
        .hits
        .iter()
        .find(|h| h.label.as_ref() == "Terminal")
        .unwrap();
    let (slot, unpin) = pin_drop_slot(
        &base,
        true,
        "Explorer.exe",
        Point::new(term_hit.rect.right + 4.0, term_hit.rect.top + 10.0),
    );
    assert_eq!((slot, unpin), (1, false));
    let (_, far) = pin_drop_slot(&base, true, "Explorer.exe", Point::new(term_hit.rect.left, -100.0));
    assert!(far);

    let dragging = view::dock_with_drag(
        &config,
        &model(),
        &items,
        &tokens,
        1.0,
        (1280, 120),
        &[],
        &[],
        &mut ui,
        &mut Default::default(),
        None,
        Some(&view::DockDrag {
            key: "Explorer".into(),
            insert_before: Some(slot),
            unpin: false,
        }),
    );
    assert!(
        dragging.list.ops.iter().any(|op| matches!(
            op,
            Op::Fill { color, rect, .. }
                if *color == tokens.theme.color.accent && rect.width() <= 4.0 && rect.height() >= 20.0
        )),
        "dragging a dock pin should render an accent insertion bar"
    );

    // Dock scroll cycling wraps forwards and backwards across a grouped app's windows.
    let windows = vec![
        ItemWindow { hwnd: 10, title: "A".into(), active: false, minimized: false, attention: false },
        ItemWindow { hwnd: 20, title: "B".into(), active: true, minimized: false, attention: false },
        ItemWindow { hwnd: 30, title: "C".into(), active: false, minimized: false, attention: false },
    ];
    assert_eq!(cycle_window_hwnd(&windows, true), Some(30));
    assert_eq!(cycle_window_hwnd(&windows, false), Some(10));
    assert_eq!(cycle_window_hwnd(&windows[..1], true), None);
}

#[test]
#[ignore = "writes images: GLAZE_BAR_SHOWCASE=<dir> [GLAZE_BAR_BACKDROP=<image>]"]
fn showcase_refinements() {
    let Ok(dir) = std::env::var("GLAZE_BAR_SHOWCASE") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut ui = Ui::new().unwrap();
    let backdrop = std::env::var("GLAZE_BAR_BACKDROP")
        .ok()
        .and_then(|p| Image::load(&ui, std::path::Path::new(&p)).ok())
        .map(std::sync::Arc::new);
    let mut model = model();
    model.app_name = "Glaze Studio".into();
    model.window_title = "view.rs — top bar & dock".into();
    model.media = Some(providers::media::MediaInfo {
        title: "Midnight City".into(),
        artist: "M83".into(),
        app: "Spotify".into(),
        playing: true,
    });
    model.stats = Some(providers::system::Stats {
        cpu: 7.0,
        memory: providers::system::Memory {
            used: 27 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        },
    });
    model.network = Some(providers::network::NetworkInfo {
        kind: providers::network::Kind::Wifi,
        name: Some("Studio 5G".into()),
        signal: Some(88),
    });
    model.network_speed = Some(providers::network::NetworkSpeed {
        down_bps: 1_850_000,
        up_bps: 240_000,
    });
    model.battery = Some(providers::system::Battery {
        percent: 18,
        charging: false,
    });
    model.notifications = Some(3);
    for (label, preset, scheme, style, scale) in [
        ("rich-dark-100", "monochrome", "dark", "liquid", 1.0_f32),
        ("rich-light-100", "monochrome", "light", "liquid", 1.0_f32),
        ("rich-dark-150", "monochrome", "dark", "liquid", 1.5_f32),
        ("rich-solid-light", "floating", "light", "solid", 1.0_f32),
    ] {
        let width = (1440.0 * scale) as u32;
        let height = (220.0 * scale) as u32;
        let mut config = BarsConfig::parse(&format!(
            r#"{{"preset":"{preset}","look":{{"style":"{style}","scheme":"{scheme}"}},
                "top":{{"enabled":true,"left":["start","workspaces","app","window"],"center":["media"],"right":["stats","network-speed","network","volume","battery","notifications","clock","power"]}},
                "dock":{{"enabled":true,"extras":["trash"]}}}}"#
        ))
        .unwrap();
        config.resolve(Vec::new);
        let mut images = view::Images::default();
        let system = providers::accent::read();
        let top_tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
        let dock_tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &system);
        let focus = glaze_ui::Interaction {
            hover: Some(6),
            pressed: None,
            focus: Some(8),
            focus_visible: true,
        };
        let top = view::top(
            width,
            &config,
            &model,
            &top_tokens,
            scale,
            &mut ui,
            &mut images,
            Some(&focus),
        );
        let drag = view::DockDrag {
            key: "Explorer".into(),
            insert_before: Some(1),
            unpin: false,
        };
        let dock = view::dock_with_drag(
            &config,
            &model,
            &apps(),
            &dock_tokens,
            scale,
            (width, (120.0 * scale) as u32),
            &[],
            &[],
            &mut ui,
            &mut images,
            None,
            Some(&drag),
        );
        let mut list = glaze_ui::DisplayList::default();
        if let Some(image) = &backdrop {
            let k = (image.width as f32 / width as f32).min(image.height as f32 / height as f32);
            list.ops.push(Op::Image {
                rect: glaze_ui::Rect::new(0.0, 0.0, width as f32, height as f32),
                image: image.clone(),
                opacity: 1.0,
                source: Some(glaze_ui::Rect::new(0.0, 0.0, width as f32 * k, height as f32 * k)),
            });
        }
        let dock_y = height as f32 - dock.size.1 as f32;
        for (frame, tokens, dy) in [(&top, &top_tokens, 0.0), (&dock, &dock_tokens, dock_y)] {
            let dx = ((width - frame.size.0) / 2) as f32;
            if let Some(m) = tokens.material {
                for &(rect, radius) in &frame.shapes {
                    let veil = (1.0 - m.clarity).max(m.tint.a).clamp(0.25, 0.92);
                    list.ops.push(Op::Fill {
                        rect: rect.offset(dx, dy),
                        radius,
                        color: m.tint.with_alpha(veil),
                    });
                }
            }
            list.ops.extend(frame.list.translated(dx, dy).ops);
        }
        let image = render(&mut ui, &list, width, height).unwrap();
        glaze_ui::golden::write(&image, &dir.join(format!("{label}.png"))).unwrap();
    }
}

#[test]
#[ignore = "writes images: GLAZE_BAR_GRID=<dir> [GLAZE_BAR_BACKDROP=<image>]"]
fn preset_style_grid() {
    let Ok(dir) = std::env::var("GLAZE_BAR_GRID") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut ui = Ui::new().unwrap();
    let backdrop = std::env::var("GLAZE_BAR_BACKDROP")
        .ok()
        .and_then(|p| Image::load(&ui, std::path::Path::new(&p)).ok())
        .map(std::sync::Arc::new);
    let mut model = model();
    model.notifications = None;
    let (width, height) = (1280_u32, 300_u32);
    for preset in glaze_bars::presets::Preset::ALL {
        let preset_name = serde_json::to_value(preset).unwrap();
        for style in NativeStyle::ALL {
            let style_name = serde_json::to_value(style).unwrap();
            let mut config = BarsConfig::parse(&format!(
                r#"{{"preset":{preset_name},"look":{{"style":{style_name},"scheme":"dark"}},
                    "top":{{"enabled":true}},"dock":{{"enabled":true,"extras":["trash"]}}}}"#
            ))
            .unwrap();
            config.resolve(Vec::new);
            let mut images = view::Images::default();
            let system = providers::accent::read();
            let top_tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
            let dock_tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &system);
            let top = view::top(width, &config, &model, &top_tokens, 1.0, &mut ui, &mut images, None);
            let dock = view::dock(
                &config, &model, &apps(), &dock_tokens, 1.0, (width, 120), &[], &[], &mut ui,
                &mut images, None,
            );
            let mut list = glaze_ui::DisplayList::default();
            if let Some(image) = &backdrop {
                let k = (image.width as f32 / width as f32).min(image.height as f32 / height as f32);
                list.ops.push(Op::Image {
                    rect: glaze_ui::Rect::new(0.0, 0.0, width as f32, height as f32),
                    image: image.clone(),
                    opacity: 1.0,
                    source: Some(glaze_ui::Rect::new(0.0, 0.0, width as f32 * k, height as f32 * k)),
                });
            }
            let dock_y = height as f32 - dock.size.1 as f32;
            for (frame, tokens, dy) in [(&top, &top_tokens, 0.0), (&dock, &dock_tokens, dock_y)] {
                let dx = ((width - frame.size.0) / 2) as f32;
                if let Some(m) = tokens.material {
                    for &(rect, radius) in &frame.shapes {
                        // Stand-in glass: the tint at its strength, a frosted veil when clear.
                        let veil = (1.0 - m.clarity).max(m.tint.a).clamp(0.25, 0.92);
                        list.ops.push(Op::Fill {
                            rect: rect.offset(dx, dy),
                            radius,
                            color: m.tint.with_alpha(veil),
                        });
                        if m.highlight > 0.0 {
                            list.ops.push(Op::Stroke {
                                rect: rect.offset(dx, dy).inflate(-0.5),
                                radius,
                                width: 1.0,
                                color: Rgba::rgb8([255; 3], 0.35 * m.highlight),
                            });
                        }
                    }
                }
                list.ops.extend(frame.list.translated(dx, dy).ops);
            }
            let image = render(&mut ui, &list, width, height).unwrap();
            let name = format!(
                "{}-{}.png",
                preset_name.as_str().unwrap(),
                style_name.as_str().unwrap()
            );
            glaze_ui::golden::write(&image, &dir.join(name)).unwrap();
        }
    }
}

/// The docs' headless renders (`docs/media/native/bar-*.png`): the macOS preset's top bar and
/// dock at 100 % and 150 %, dark and light, over `GLAZE_BAR_BACKDROP` (a wallpaper PNG) with a
/// flat stand-in for the engine's glass. Run with `GLAZE_BAR_SHOTS=<dir>`.
/// `GLAZE_BAR_CONTENT_ONLY=1` draws only the bars' content on transparency, to lay over the
/// engine's real glass from its frame lab, and prints each bar's glass shapes and material.
#[test]
#[ignore = "writes images: GLAZE_BAR_SHOTS=<dir> [GLAZE_BAR_BACKDROP=<png>]"]
fn headless_bar_renders() {
    let Ok(dir) = std::env::var("GLAZE_BAR_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut ui = Ui::new().unwrap();
    let backdrop = std::env::var("GLAZE_BAR_BACKDROP")
        .ok()
        .and_then(|p| Image::load(&ui, std::path::Path::new(&p)).ok())
        .map(std::sync::Arc::new);
    let mut model = model();
    model.notifications = None;
    for scheme in ["dark", "light"] {
        let mut config = BarsConfig::parse(&format!(
            r#"{{"preset":"macos","look":{{"style":"liquid","scheme":"{scheme}"}},
                "top":{{"left":["start","search","workspaces","app"],"center":[],
                        "right":["media","network","volume","quick","clock","power"]}},
                "dock":{{"enabled":true,"extras":["desktop","trash"],"magnify":false}}}}"#
        ))
        .unwrap();
        config.resolve(Vec::new);
        for scale in [1.0_f32, 1.5] {
            let width = (1280.0 * scale) as u32;
            let mut images = view::Images::default();
            let top_tokens = look::Tokens::resolve(
                &config.top.look,
                &Appearance::default(),
                &providers::accent::read(),
            );
            let dock_tokens = look::Tokens::resolve(
                &config.dock.look,
                &Appearance::default(),
                &providers::accent::read(),
            );
            let top = view::top(width, &config, &model, &top_tokens, scale, &mut ui, &mut images, None);
            let dock = view::dock(
                &config, &model, &apps(), &dock_tokens, scale, (width, 400), &[], &[], &mut ui,
                &mut images, None,
            );
            let content_only = std::env::var_os("GLAZE_BAR_CONTENT_ONLY").is_some();
            for (name, frame, tokens) in [("top", top, &top_tokens), ("dock", dock, &dock_tokens)] {
                let (w, h) = frame.size;
                let mut list = glaze_ui::DisplayList::default();
                if content_only {
                    eprintln!("{name} {scheme} {scale}: shapes {:?}, material {:?}", frame.shapes, tokens.material);
                    list.ops.extend(frame.list.ops.iter().cloned());
                    let image = render(&mut ui, &list, w, h).unwrap();
                    let pct = (scale * 100.0) as u32;
                    glaze_ui::golden::write(&image, &dir.join(format!("content-{name}-{scheme}-{pct}.png")))
                        .unwrap();
                    continue;
                }
                if let Some(image) = &backdrop {
                    list.ops.push(Op::Image {
                        rect: glaze_ui::Rect::new(0.0, 0.0, w as f32, h as f32),
                        image: image.clone(),
                        opacity: 1.0,
                        source: Some(glaze_ui::Rect::new(0.0, 720.0, w as f32 / scale, h as f32 / scale)),
                    });
                }
                for &(rect, radius) in &frame.shapes {
                    let tint = tokens.theme.color.surface;
                    list.ops.push(Op::Fill { rect, radius, color: tint.with_alpha(0.55) });
                }
                list.ops.extend(frame.list.ops.iter().cloned());
                let image = render(&mut ui, &list, w, h).unwrap();
                let pct = (scale * 100.0) as u32;
                glaze_ui::golden::write(&image, &dir.join(format!("bar-{name}-{scheme}-{pct}.png")))
                    .unwrap();
            }
        }
    }
}

/// The README's desktop scene, bars half (`docs/media/readme`): the macOS preset's top bar and
/// dock on a 2560×1440 screen at 150 %, dark, content only on transparency, plus their glass
/// plates in the frame lab's `GLAZE_LAB_PLATES` form (each bar's own material). Run with
/// `GLAZE_README_SCENE=<dir>` (the widgets half is in `widgets::tests`).
#[test]
#[ignore = "writes images: GLAZE_README_SCENE=<dir>"]
fn readme_scene_bars() {
    let Ok(dir) = std::env::var("GLAZE_README_SCENE") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let (width, height, scale) = (2560_u32, 1440_u32, 1.5_f32);
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    model.notifications = None;
    // The widgets half's clock (`widgets::tests::now`), so the bar and the clock widget agree.
    (model.clock.wHour, model.clock.wMinute) = (14, 37);
    let mut config = BarsConfig::parse(
        r#"{"preset":"macos","look":{"style":"liquid","scheme":"dark"},
            "dock":{"enabled":true,"extras":["desktop","trash"],"magnify":false}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let system = providers::accent::read();
    let top_tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
    let dock_tokens = look::Tokens::resolve(&config.dock.look, &Appearance::default(), &system);
    let mut images = view::Images::default();
    let top = view::top(width, &config, &model, &top_tokens, scale, &mut ui, &mut images, None);
    let dock = view::dock(
        &config, &model, &readme_apps(&dir), &dock_tokens, scale, (width, 400), &[], &[], &mut ui,
        &mut images, None,
    );
    let mut list = glaze_ui::DisplayList::default();
    let mut plates = String::new();
    let dock_y = height as f32 - dock.size.1 as f32;
    for (frame, tokens, dy) in [(&top, &top_tokens, 0.0), (&dock, &dock_tokens, dock_y)] {
        let dx = ((width - frame.size.0) / 2) as f32;
        // The bar's own material where it resolves one (blur in physical pixels), else the
        // engine's default glass.
        let m = tokens.material.map_or_else(glaze_glass_ipc::Material::default, |m| {
            glaze_glass_ipc::Material {
                clarity: m.clarity,
                blur: m.blur * scale,
                refraction: m.refraction,
                highlight: m.highlight,
                tint: [m.tint.r, m.tint.g, m.tint.b, m.tint.a],
            }
        });
        for &(rect, radius) in &frame.shapes {
            let (r, [tr, tg, tb, ta]) = (rect.offset(dx, dy), m.tint);
            plates.push_str(&format!(
                "{},{},{},{},{radius},{},{},{},{},{tr},{tg},{tb},{ta}\n",
                r.left,
                r.top,
                r.width(),
                r.height(),
                m.clarity,
                m.blur,
                m.refraction,
                m.highlight
            ));
        }
        list.ops.extend(frame.list.translated(dx, dy).ops);
    }
    let image = render(&mut ui, &list, width, height).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    glaze_ui::golden::write(&image, &dir.join("bars.png")).unwrap();
    std::fs::write(dir.join("bars.plates"), plates).unwrap();
}

/// The README dock's apps: stock Windows programs and Studio, with the icons the shell draws for
/// them (written as PNGs under `dir/icons`); an icon that can't be read drops its app, so the
/// dock never shows a letter placeholder.
fn readme_apps(dir: &std::path::Path) -> Vec<Item> {
    let _apartment = glaze_desktop::desktop_wallpaper::Apartment::enter().unwrap();
    let studio = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/logo/png/mark-256.png");
    let apps = [
        ("File Explorer", r"C:\Windows\explorer.exe", true, true),
        ("Microsoft Edge", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", true, true),
        ("PowerShell", r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", true, true),
        ("Notepad", r"C:\Windows\notepad.exe", true, false),
        ("Task Manager", r"C:\Windows\System32\Taskmgr.exe", true, false),
    ];
    let mut items: Vec<Item> = apps
        .into_iter()
        .enumerate()
        .filter_map(|(i, (name, exe, pinned, open))| {
            let icon = crate::desktop_menu::shell_menu::file_icon(std::path::Path::new(exe), 256)?;
            let png = dir.join("icons").join(format!("{i}.png"));
            glaze_ui::golden::write(&icon, &png).ok()?;
            Some(Item {
                key: name.into(),
                name: name.into(),
                path: exe.into(),
                icon: Some(png.display().to_string()),
                pinned,
                windows: if open {
                    vec![ItemWindow {
                        hwnd: i as isize + 1,
                        title: name.into(),
                        active: i == 0,
                        minimized: false,
                        attention: false,
                    }]
                } else {
                    vec![]
                },
                aumid: None,
                exe: None,
            })
        })
        .collect();
    items.push(Item {
        key: "Glaze Studio".into(),
        name: "Glaze Studio".into(),
        path: "glaze-studio.exe".into(),
        icon: Some(studio.display().to_string()),
        pinned: true,
        windows: vec![],
        aumid: None,
        exe: None,
    });
    items
}

/// Tray icons stay hidden behind the overflow chevron by default; only icons listed in
/// `tray.pinned` are drawn on the bar.
#[test]
fn tray_hides_icons_by_default_and_shows_only_user_pinned_icons() {
    let mut ui = Ui::new().unwrap();
    let mut model = model();
    let security = providers::tray_data::TrayItem {
        id: "gba82e2dcf40547adb032cf0faa0e3933".into(),
        name: "Windows Security".into(),
        icon: None,
        pinned: true, // Even a stale pinned flag must not auto-promote onto the bar.
        guid: Some(0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933),
        exe: Some(r"C:\Windows\System32\SecurityHealthSystray.exe".into()),
        uid: Some(1),
    };
    let bluetooth = providers::tray_data::TrayItem {
        id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
        name: "Bluetooth Devices".into(),
        icon: None,
        pinned: true,
        guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
        exe: Some(r"C:\Windows\explorer.exe".into()),
        uid: Some(2),
    };
    let discord = providers::tray_data::TrayItem {
        id: "12345:1".into(),
        name: "Discord".into(),
        icon: None,
        pinned: false,
        guid: None,
        exe: Some(r"C:\Users\me\AppData\Local\Discord\Discord.exe".into()),
        uid: Some(1),
    };
    model.tray = vec![security.clone(), bluetooth.clone(), discord.clone()];

    // Default config: no tray.pinned -> only the overflow chevron appears on the bar.
    let mut config = BarsConfig::parse(
        r#"{"preset":"macos","top":{"left":["start"],"center":[],"right":["tray"]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let tray_ids = |cfg: &BarsConfig, ui: &mut Ui| -> Vec<String> {
        let frame = view::top(1280, cfg, &model, &tokens, 1.0, ui, &mut Default::default(), None);
        frame
            .targets
            .into_iter()
            .filter_map(|t| match t {
                Target::Tray(id) => Some(id),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        tray_ids(&config, &mut ui),
        vec![providers::tray::OVERFLOW.to_string()],
        "default tray must show only the overflow chevron"
    );
    assert!(
        model
            .tray
            .iter()
            .all(|i| !providers::tray_data::is_pinned(i, &config.tray.pinned)),
        "all icons must be unpinned by default"
    );

    // Pin Bluetooth via toggle_pin and Discord via exe name in config.
    assert!(providers::tray_data::toggle_pin(&mut config.tray.pinned, &bluetooth));
    assert!(providers::tray_data::toggle_pin(&mut config.tray.pinned, &discord));
    assert_eq!(
        tray_ids(&config, &mut ui),
        vec![
            bluetooth.id.clone(),
            discord.id.clone(),
            providers::tray::OVERFLOW.to_string(),
        ]
    );
    assert!(!providers::tray_data::is_pinned(&security, &config.tray.pinned));

    // Unpinning returns the bar to chevron-only.
    assert!(!providers::tray_data::toggle_pin(&mut config.tray.pinned, &bluetooth));
    assert!(!providers::tray_data::toggle_pin(&mut config.tray.pinned, &discord));
    assert!(config.tray.pinned.is_empty());
    assert_eq!(
        tray_ids(&config, &mut ui),
        vec![providers::tray::OVERFLOW.to_string()]
    );
}

/// Pinned well-known Windows system tray icons draw Glaze's monochrome kit icons (tinted for
/// warning/error badges), while unidentified third-party apps keep their own bitmap.
#[test]
fn pinned_system_tray_icons_use_monochrome_kit_icons_and_state_tints() {
    let mut ui = Ui::new().unwrap();
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("glaze-tray-icon-test");
    std::fs::create_dir_all(&dir).unwrap();
    let write_png = |name: &str, base: [u8; 3], badge: Option<[u8; 3]>| -> String {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 2..14 {
            for x in 2..14 {
                let rgb = if let Some(b) = badge
                    && x >= 9
                    && y >= 9
                {
                    b
                } else {
                    base
                };
                let i = (y * 16 + x) * 4;
                pixels[i] = rgb[2];
                pixels[i + 1] = rgb[1];
                pixels[i + 2] = rgb[0];
                pixels[i + 3] = 255;
            }
        }
        let path = dir.join(format!("{name}.png"));
        glaze_ui::golden::write(
            &Image {
                width: 16,
                height: 16,
                pixels,
            },
            &path,
        )
        .unwrap();
        path.display().to_string()
    };
    let bt_png = write_png("bt", [0, 120, 255], None);
    let sec_warn_png = write_png("sec_warn", [40, 140, 240], Some([255, 185, 0]));
    let app_png = write_png("third_party", [100, 80, 220], None);

    let mut model = model();
    model.tray = vec![
        providers::tray_data::TrayItem {
            id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
            name: "Bluetooth Devices".into(),
            icon: Some(bt_png),
            guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
            exe: Some(r"C:\Windows\explorer.exe".into()),
            ..Default::default()
        },
        providers::tray_data::TrayItem {
            id: "gba82e2dcf40547adb032cf0faa0e3933".into(),
            name: "Windows Security".into(),
            icon: Some(sec_warn_png),
            guid: Some(0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933),
            exe: Some(r"C:\Windows\System32\SecurityHealthSystray.exe".into()),
            ..Default::default()
        },
        providers::tray_data::TrayItem {
            id: "99:1".into(),
            name: "Third Party App".into(),
            icon: Some(app_png),
            exe: Some(r"C:\Apps\ThirdParty\custom.exe".into()),
            ..Default::default()
        },
    ];
    let mut config = BarsConfig::parse(
        r#"{
            "preset": "macos",
            "tray": {
                "pinned": [
                    "guid:6da68f06-00f1-4e6e-8158-7f1ffd4f9db9",
                    "guid:ba82e2dc-f405-47ad-b032-cf0faa0e3933",
                    "custom.exe"
                ]
            },
            "top": { "left": [], "center": [], "right": ["tray"] }
        }"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &Appearance::default(),
        &providers::accent::read(),
    );
    let mut images = view::Images::default();
    let frame = view::top(1280, &config, &model, &tokens, 1.0, &mut ui, &mut images, None);
    let icon_ops: Vec<_> = frame
        .list
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Icon { icon, color, .. } if *color != tokens.theme.color.shadow => {
                Some((*icon, *color))
            }
            _ => None,
        })
        .collect();
    assert!(
        icon_ops
            .iter()
            .any(|(icon, color)| *icon == glaze_ui::icons::Icon::Bluetooth
                && *color == tokens.theme.color.label),
        "Bluetooth must draw monochrome kit Bluetooth icon, got {icon_ops:?}"
    );
    assert!(
        icon_ops
            .iter()
            .any(|(icon, color)| matches!(icon, glaze_ui::icons::Icon::Path(p) if p.name == "glaze-tray-shield-alert")
                && *color == tokens.theme.color.warning),
        "Windows Security with warning badge must draw warning-tinted shield-alert icon, got {icon_ops:?}"
    );
    let image_count = frame
        .list
        .ops
        .iter()
        .filter(|op| matches!(op, Op::Image { .. }))
        .count();
    assert_eq!(
        image_count, 1,
        "only the unidentified third-party app should draw as a bitmap Op::Image"
    );
}

/// Renders the owner's exact top bar layout at 100% and 150% into `GLAZE_OWNER_SHOTS=<dir>`.
#[test]
#[ignore = "writes images: GLAZE_OWNER_SHOTS=<dir>"]
fn owner_layout_renders() {
    let Ok(dir) = std::env::var("GLAZE_OWNER_SHOTS") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut ui = Ui::new().unwrap();
    // Write two coloured 16x16 PNGs representing Windows Security and bright-blue Bluetooth.
    let make_png = |name: &str, rgb: [u8; 3]| -> String {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 2..14 {
            for x in 2..14 {
                let i = (y * 16 + x) * 4;
                pixels[i] = rgb[2];
                pixels[i + 1] = rgb[1];
                pixels[i + 2] = rgb[0];
                pixels[i + 3] = 255;
            }
        }
        let img = Image {
            width: 16,
            height: 16,
            pixels,
        };
        let path = dir.join(format!("{name}.png"));
        glaze_ui::golden::write(&img, &path).unwrap();
        path.display().to_string()
    };
    let sec_png = make_png("_fixture_security", [50, 140, 240]);
    let bt_png = make_png("_fixture_bluetooth", [0, 120, 255]);
    let mut model = model();
    model.app_name = "Glaze Studio".into();
    model.workspaces = providers::desktops::Workspaces {
        count: 1,
        current: 0,
    };
    model.clock.wHour = 14;
    model.clock.wMinute = 17;
    model.clock.wSecond = 8;
    model.stats = Some(providers::system::Stats {
        cpu: 12.0,
        memory: providers::system::Memory {
            used: 20 * 1024 * 1024 * 1024,
            total: 32 * 1024 * 1024 * 1024,
        },
    });
    model.language = "ENG\nUS".into();
    model.media = Some(providers::media::MediaInfo {
        title: "Midnight City".into(),
        artist: "M83".into(),
        app: "Spotify".into(),
        playing: true,
    });
    model.network = Some(providers::network::NetworkInfo {
        kind: providers::network::Kind::Wifi,
        name: Some("Studio 5G".into()),
        signal: Some(88),
    });
    model.volume = Some(providers::audio::Volume {
        level: 0.65,
        muted: false,
    });
    model.battery = Some(providers::system::Battery {
        percent: 82,
        charging: false,
    });
    model.notifications = Some(86);
    model.tray = vec![
        providers::tray_data::TrayItem {
            id: "gba82e2dcf40547adb032cf0faa0e3933".into(),
            name: "Windows Security".into(),
            icon: Some(sec_png),
            guid: Some(0xba82_e2dc_f405_47ad_b032_cf0f_aa0e_3933),
            exe: Some(r"C:\Windows\System32\SecurityHealthSystray.exe".into()),
            ..Default::default()
        },
        providers::tray_data::TrayItem {
            id: "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
            name: "Bluetooth Devices".into(),
            icon: Some(bt_png),
            guid: Some(0x6da6_8f06_00f1_4e6e_8158_7f1f_fd4f_9db9),
            exe: Some(r"C:\Windows\explorer.exe".into()),
            ..Default::default()
        },
    ];
    let mut config = BarsConfig::parse(
        r#"{
            "preset": "macos",
            "icons": "mono",
            "top": {
                "left": ["start", "search", "|", "workspaces", "|", "app"],
                "center": ["clock", "stats", "language"],
                "right": ["media", "|", "tray", "|", "network", "volume", "battery", "notifications", "|", "quick", "power", "t3"],
                "clock": { "seconds": true },
                "look": { "scheme": "dark" }
            }
        }"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let system = providers::accent::read();
    let tokens = look::Tokens::resolve(&config.top.look, &Appearance::default(), &system);
    let mut images = view::Images::default();
    images.configure(config.icons.as_deref(), std::path::PathBuf::new());
    for scale in [1.0_f32, 1.5] {
        let width = (1920.0 * scale) as u32;
        let frame = view::top(width, &config, &model, &tokens, scale, &mut ui, &mut images, None);
        let mut list = glaze_ui::DisplayList::default();
        // Dark wallpaper backdrop so the transparent macOS strip reads clearly.
        list.ops.push(Op::Fill {
            rect: Rect::new(0.0, 0.0, frame.size.0 as f32, frame.size.1 as f32),
            radius: 0.0,
            color: Rgba::rgb8([24, 30, 42], 1.0),
        });
        list.ops.extend(frame.list.ops.iter().cloned());
        let image = render(&mut ui, &list, frame.size.0, frame.size.1).unwrap();
        let pct = (scale * 100.0) as u32;
        glaze_ui::golden::write(&image, &dir.join(format!("owner-{pct}.png"))).unwrap();
    }
    // Also render 100% with Bluetooth + warning Windows Security pinned to show themed tray icons.
    let warn_png = {
        let mut pixels = vec![0u8; 16 * 16 * 4];
        for y in 2..14 {
            for x in 2..14 {
                let rgb = if x >= 9 && y >= 9 {
                    [255u8, 185, 0]
                } else {
                    [50, 140, 240]
                };
                let i = (y * 16 + x) * 4;
                pixels[i] = rgb[2];
                pixels[i + 1] = rgb[1];
                pixels[i + 2] = rgb[0];
                pixels[i + 3] = 255;
            }
        }
        let path = dir.join("_fixture_security_warn.png");
        glaze_ui::golden::write(
            &Image {
                width: 16,
                height: 16,
                pixels,
            },
            &path,
        )
        .unwrap();
        path.display().to_string()
    };
    model.tray[0].icon = Some(warn_png);
    config.tray.pinned = vec![
        "gba82e2dcf40547adb032cf0faa0e3933".into(),
        "g6da68f0600f14e6e81587f1ffd4f9db9".into(),
    ];
    let frame = view::top(1920, &config, &model, &tokens, 1.0, &mut ui, &mut images, None);
    let mut list = glaze_ui::DisplayList::default();
    list.ops.push(Op::Fill {
        rect: Rect::new(0.0, 0.0, frame.size.0 as f32, frame.size.1 as f32),
        radius: 0.0,
        color: Rgba::rgb8([24, 30, 42], 1.0),
    });
    list.ops.extend(frame.list.ops.iter().cloned());
    let image = render(&mut ui, &list, frame.size.0, frame.size.1).unwrap();
    glaze_ui::golden::write(&image, &dir.join("owner-pinned-100.png")).unwrap();
}

/// Going back to an older Glaze, or a slip while editing by hand, must still give a desktop.
#[test]
fn an_unreadable_bars_file_starts_with_the_defaults() {
    let later = BarsConfig::parse(r#"{"top": {"maximized": "someday"}}"#);
    assert!(later.is_err());
    let config = super::or_defaults(later, &[]).unwrap();
    assert_eq!(config.top.maximized, BarsConfig::parse("{}").unwrap().top.maximized);
}
