//! Goldens and hit tests use exactly the panels registered in the native flyout controller.
use super::*;
use crate::flyouts::{build, look::Look};
use glaze_integrations::{media, notifications};
use glaze_ui::{Point, Ui, render};

fn fixtures() -> Vec<(&'static str, Provider, Data)> {
    vec![
        (
            "notifications",
            Provider::Notifications,
            Data::Notifications(notifications::Snapshot {
                cards: vec![
                    notifications::Card {
                        id: 1,
                        app_id: "discord".into(),
                        app: "Discord".into(),
                        title: "Ada Lovelace".into(),
                        body: "The engine notes are ready for review.".into(),
                        at: 134_383_428_600_000_000,
                    },
                    notifications::Card {
                        id: 2,
                        app_id: "grok".into(),
                        app: "Grok Bot".into(),
                        title: "Daily brief is ready".into(),
                        body: "Your routine finished. Open Grok Bot to read it.".into(),
                        at: 134_383_428_000_000_000,
                    },
                ],
                counts: BTreeMap::from([("discord".into(), 1), ("grok".into(), 1)]),
            }),
        ),
        (
            "media",
            Provider::Media,
            Data::Media(media::Snapshot {
                title: "A Quiet Place".into(),
                artist: "Hania Rani".into(),
                playing: false,
                toggle: true,
                ..Default::default()
            }),
        ),
    ]
}

#[test]
fn integration_panels_match_goldens_receive_clicks_and_have_no_idle_damage() {
    STATE.with_borrow_mut(|s| {
        s.config = Config::default();
    });
    let mut ui = Ui::new().unwrap();
    let look = Look::default();
    for (name, provider, data) in fixtures() {
        let panel: Box<dyn crate::flyouts::Panel> = if provider == Provider::Notifications {
            Box::new(panels::NotificationCenter::fixture(data))
        } else {
            Box::new(panels::Integration::fixture(provider, data))
        };
        for scale in [1.0, 1.5] {
            let (list, size) = build(
                panel.as_ref(),
                &mut ui.text,
                &look,
                scale,
                1200.0,
                (None, None, None),
                false,
            );
            let (same, _) = build(
                panel.as_ref(),
                &mut ui.text,
                &look,
                scale,
                1200.0,
                (None, None, None),
                false,
            );
            assert!(list.damage(&same).is_none(), "{name} redraws at rest");
            let image = render(&mut ui, &list, size.0, size.1).unwrap();
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("src/integrations/golden/{name}-{scale}.png"));
            glaze_ui::golden::check(&image, &path).unwrap();
            let (glass, _) = build(
                panel.as_ref(),
                &mut ui.text,
                &look,
                scale,
                1200.0,
                (None, None, None),
                true,
            );
            let image = render(&mut ui, &glass, size.0, size.1).unwrap();
            let radius = look.radius * scale;
            for y in 0..size.1 {
                for x in 0..size.0 {
                    let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
                    if fx >= radius && fx <= size.0 as f32 - radius
                        || fy >= radius && fy <= size.1 as f32 - radius
                    {
                        assert!(
                            image.pixel(x, y)[3] >= 1,
                            "{name} body lets clicks through at {x},{y}"
                        );
                    }
                }
            }
            for hit in &list.hits {
                let rect = hit.rect;
                assert!(
                    rect.top >= 0.0
                        && rect.left >= 0.0
                        && rect.right <= size.0 as f32
                        && rect.bottom <= size.1 as f32,
                    "{name} control clipped: {}",
                    hit.label
                );
                let center = Point::new(
                    (rect.left + rect.right) / 2.0,
                    (rect.top + rect.bottom) / 2.0,
                );
                if hit.enabled {
                    assert_eq!(
                        list.hit_at(center).map(|h| h.id),
                        Some(hit.id),
                        "{name}: {}",
                        hit.label
                    );
                }
            }
        }
    }
}

fn bar_model() -> crate::bars::services::Model {
    use glaze_bars::{custom::Custom, wake::Waker};
    let (tx, _) = std::sync::mpsc::channel();
    crate::bars::services::Model {
        foreground: None,
        app_name: String::new(),
        window_title: String::new(),
        app_icon: None,
        media: Some(glaze_bars::media::MediaInfo {
            title: "A Quiet Place".into(),
            artist: "Hania Rani".into(),
            app: "Music".into(),
            playing: false,
        }),
        volume: None,
        network: None,
        network_speed: None,
        battery: None,
        stats: None,
        workspaces: glaze_bars::desktops::Workspaces {
            count: 1,
            current: 0,
        },
        language: String::new(),
        notifications: None,
        tray: vec![],
        clock: Default::default(),
        custom: Custom::new(Waker::new(tx, 0)),
        trash_full: false,
    }
}

#[test]
fn dock_notifications_follow_the_app_not_the_last_hit_or_a_sibling_profile() {
    use crate::bars::{look, view};
    use glaze_bars::apps::{Item, ItemWindow};
    let mut ui = Ui::new().unwrap();
    let mut config = glaze_bars::BarsConfig::parse(
        r#"{"preset":"macos","dock":{"counter":true,"extras":["trash"]}}"#,
    )
    .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.dock.look,
        &glaze_theme::Appearance::default(),
        &glaze_bars::accent::read(),
    );
    let app = Item {
        key: "pin:work".into(),
        name: "Work".into(),
        path: "work.lnk".into(),
        icon: None,
        pinned: true,
        aumid: Some("app.work".into()),
        exe: Some("browser.exe".into()),
        windows: [1, 2]
            .map(|hwnd| ItemWindow {
                hwnd,
                title: String::new(),
                active: false,
                minimized: false,
                attention: false,
            })
            .to_vec(),
    };
    let other = Item {
        key: "app:personal".into(),
        name: "Personal".into(),
        aumid: Some("app.personal".into()),
        path: "personal.lnk".into(),
        pinned: false,
        windows: vec![],
        ..app.clone()
    };
    let apps = [app, other];
    let set = |availability, counts| {
        STATE.with_borrow_mut(|s| {
            s.config.notifications.enabled = true;
            s.foreground_id = apps[0].aumid.clone();
            s.fixtures.insert(
                Provider::Notifications,
                Snapshot {
                    availability,
                    data: Some(Data::Notifications(notifications::Snapshot {
                        counts,
                        ..Default::default()
                    })),
                    ..Default::default()
                },
            );
        })
    };
    let mut draw = || {
        view::dock(
            &config,
            &bar_model(),
            &apps,
            &tokens,
            1.0,
            (1600, 120),
            &[],
            &[],
            &mut ui,
            &mut view::Images::default(),
            None,
        )
    };
    let counts = BTreeMap::from([("APP.Work".into(), 123)]);
    set(Availability::Cached, counts.clone());
    assert!(dock_badges(&apps).is_empty());
    set(Availability::Live, counts);
    assert_eq!(app_title("Work"), "Work · 123");
    let split = Item {
        key: "pin:work#2".into(),
        ..apps[0].clone()
    };
    assert_eq!(
        dock_badges(&[apps[0].clone(), split, apps[1].clone()]),
        [123, 0, 0]
    );
    let frame = draw();
    let labels: Vec<&str> = frame.list.hits.iter().map(|h| h.label.as_ref()).collect();
    assert!(labels[0].contains("123 retained"), "{labels:?}");
    assert!(labels[1..].iter().all(|label| !label.contains("retained")));
    let has_text = |frame: &view::Frame, value: &str| {
        frame
            .list
            .ops
            .iter()
            .any(|op| matches!(op, glaze_ui::Op::Text { text, .. } if text.as_ref() == value))
    };
    assert!(has_text(&frame, "99+"));
    assert!(!has_text(&frame, "2"));
    set(Availability::Live, BTreeMap::new());
    let cleared = draw();
    assert!(!has_text(&cleared, "99+"));
    assert!(has_text(&cleared, "2"));
    assert_eq!(app_title("Work"), "Work");
    assert!(
        cleared
            .list
            .hits
            .iter()
            .all(|hit| !hit.label.contains("retained"))
    );
}

#[test]
fn integration_bar_modules_match_their_golden_and_route_every_click() {
    use crate::bars::{look, view};
    use glaze_bars::BarsConfig;
    STATE.with_borrow_mut(|s| {
        s.config.notifications.enabled = true;
        for (_, provider, data) in fixtures() {
            s.fixtures.insert(
                provider,
                Snapshot {
                    availability: Availability::Live,
                    data: Some(data),
                    ..Default::default()
                },
            );
        }
    });
    let mut ui = Ui::new().unwrap();
    let mut config =
        BarsConfig::parse(r#"{"top":{"left":[],"center":[],"right":["notifications","media"]}}"#)
            .unwrap();
    config.resolve(Vec::new);
    let tokens = look::Tokens::resolve(
        &config.top.look,
        &glaze_theme::Appearance::default(),
        &glaze_bars::accent::read(),
    );
    let model = bar_model();
    let mut images = view::Images::default();
    let frame = view::top(
        1600,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut images,
        None,
    );
    let image = render(&mut ui, &frame.list, frame.size.0, frame.size.1).unwrap();
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/integrations/golden/modules.png");
    glaze_ui::golden::check(&image, &path).unwrap();
    assert_eq!(frame.list.hits.len(), 2);
    for hit in &frame.list.hits {
        let center = Point::new(
            (hit.rect.left + hit.rect.right) / 2.0,
            (hit.rect.top + hit.rect.bottom) / 2.0,
        );
        assert_eq!(frame.target(center).map(|(id, _)| id), Some(hit.id));
        assert!(image.pixel(center.x as u32, center.y as u32)[3] >= 1);
    }
    let same = view::top(
        1600,
        &config,
        &model,
        &tokens,
        1.0,
        &mut ui,
        &mut images,
        None,
    );
    assert!(frame.list.damage(&same.list).is_none());
    let app = glaze_bars::apps::Item {
        key: "discord".into(),
        name: "Discord".into(),
        path: "discord.exe".into(),
        icon: None,
        pinned: true,
        windows: vec![],
        aumid: Some("discord".into()),
        exe: None,
    };
    let dock = view::dock(
        &config,
        &model,
        &[app],
        &tokens,
        1.0,
        (1600, 100),
        &[],
        &[],
        &mut ui,
        &mut images,
        None,
    );
    let image = render(&mut ui, &dock.list, dock.size.0, dock.size.1).unwrap();
    glaze_ui::golden::check(
        &image,
        &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/integrations/golden/dock-notifications.png"),
    )
    .unwrap();
    assert!(
        dock.list
            .ops
            .iter()
            .any(|op| matches!(op,glaze_ui::Op::Text {text,..} if text.as_ref()=="1")),
        "dock retained-toast badge is missing"
    );
}

#[test]
fn action_panels_match_goldens_and_keep_controls_inside_the_surface() {
    let mut ui = Ui::new().unwrap();
    let look = Look::default();
    let panels: Vec<(&str, Box<dyn crate::flyouts::Panel>)> = vec![
        ("app-actions", Box::new(panels::AppActions::fixture())),
    ];
    for (name, panel) in panels {
        let (list, size) = build(
            panel.as_ref(),
            &mut ui.text,
            &look,
            1.0,
            900.0,
            (None, None, None),
            false,
        );
        let image = render(&mut ui, &list, size.0, size.1).unwrap();
        glaze_ui::golden::check(
            &image,
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join(format!("src/integrations/golden/{name}.png")),
        )
        .unwrap();
        for hit in list.hits {
            assert!(
                hit.rect.left >= 0.0
                    && hit.rect.top >= 0.0
                    && hit.rect.right <= size.0 as f32
                    && hit.rect.bottom <= size.1 as f32
            );
        }
    }
}
